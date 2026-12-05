use std::ops::Range;

use super::cond::{CmpOp, CondExpr, Operand};
use super::lexer::{Lexed, Tok, lex, lex_mode};
use super::{Arg, Expr, FilterCall, Format, Part, Pipeline, Primary, Slice, Template, TemplateError};

/// Parses a condition (`ext in ['jpg', 'png'] and not exists(exif.date)`).
pub fn parse_condition(source: &str) -> Result<CondExpr, TemplateError> {
    let toks = lex_mode(source, 0, true)?;
    if toks.is_empty() {
        return Err(TemplateError::new("empty condition", 0..source.len()));
    }
    let mut p = Parser { toks, pos: 0, end: source.len() };
    let c = p.cond_or()?;
    if let Some(t) = p.peek() {
        return Err(TemplateError::new("unexpected text (expected and, or, or the end)", t.span.clone()));
    }
    Ok(c)
}

pub fn parse(source: &str) -> Result<Template, TemplateError> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' if bytes.get(i + 1) == Some(&b'{') => {
                lit.push('{');
                i += 2;
            }
            b'}' if bytes.get(i + 1) == Some(&b'}') => {
                lit.push('}');
                i += 2;
            }
            b'}' => return Err(TemplateError::new("unmatched } (write }} for a literal })", i..i + 1)),
            b'{' => {
                let end = find_close(source, i)?;
                if !lit.is_empty() {
                    parts.push(Part::Lit(std::mem::take(&mut lit)));
                }
                parts.push(Part::Expr(parse_expr(source, i, end)?));
                i = end + 1;
            }
            _ => {
                let ch = source[i..].chars().next().unwrap_or_default();
                lit.push(ch);
                i += ch.len_utf8().max(1);
            }
        }
    }
    if !lit.is_empty() {
        parts.push(Part::Lit(lit));
    }
    Ok(Template { source: source.to_owned(), parts })
}

/// Index of the `}` closing the expression opened at `open`, skipping quoted text.
fn find_close(source: &str, open: usize) -> Result<usize, TemplateError> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (off, ch) in source[open + 1..].char_indices() {
        let i = open + 1 + off;
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                '{' => return Err(TemplateError::new("{ inside an expression", i..i + 1)),
                '}' => return Ok(i),
                _ => {}
            },
        }
    }
    Err(TemplateError::new("unclosed { (write {{ for a literal {)", open..source.len()))
}

/// Byte index of the format `:` (outside quotes), if any.
fn find_format(body: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, ch) in body.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => quote = Some(ch),
                ':' => return Some(i),
                _ => {}
            },
        }
    }
    None
}

fn parse_expr(source: &str, open: usize, close: usize) -> Result<Expr, TemplateError> {
    let body_start = open + 1;
    let body = &source[body_start..close];
    let (expr_src, format) = match find_format(body) {
        Some(c) => {
            let spec = &body[c + 1..];
            let span = body_start + c + 1..close;
            (&body[..c], Some(parse_format(spec, span)?))
        }
        None => (body, None),
    };
    let toks = lex(expr_src, body_start)?;
    if toks.is_empty() {
        return Err(TemplateError::new("empty expression", open..close + 1));
    }
    let mut p = Parser { toks, pos: 0, end: body_start + expr_src.len() };
    let mut alts = vec![p.pipeline()?];
    while p.eat(&Tok::Coalesce) {
        alts.push(p.pipeline()?);
    }
    if let Some(t) = p.peek() {
        return Err(TemplateError::new("unexpected text", t.span.clone()));
    }
    Ok(Expr { alts, format, span: open..close + 1 })
}

fn parse_format(spec: &str, span: Range<usize>) -> Result<Format, TemplateError> {
    let s = spec.trim();
    if s.is_empty() {
        return Err(TemplateError::new("empty format after :", span));
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        let w: usize = s.parse().map_err(|_| TemplateError::new("width too large", span.clone()))?;
        if w > 64 {
            return Err(TemplateError::new("width too large (max 64)", span));
        }
        return Ok(Format::Width(w));
    }
    if s == "auto" {
        return Ok(Format::Auto);
    }
    if s.contains('%') {
        return Ok(Format::Date(s.to_owned()));
    }
    Err(TemplateError::new(
        format!("unknown format \"{s}\" (use digits like 02, auto, or a date format like %Y-%m-%d)"),
        span,
    ))
}

struct Parser {
    toks: Vec<Lexed>,
    pos: usize,
    end: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Lexed> {
        self.toks.get(self.pos)
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek().is_some_and(|l| l.tok == *t) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn here(&self) -> Range<usize> {
        self.peek().map_or(self.end..self.end, |l| l.span.clone())
    }

    fn next(&mut self, what: &str) -> Result<Lexed, TemplateError> {
        let l = self.peek().cloned().ok_or_else(|| TemplateError::new(format!("expected {what}"), self.here()))?;
        self.pos += 1;
        Ok(l)
    }

    fn ident(&mut self, what: &str) -> Result<(String, Range<usize>), TemplateError> {
        let l = self.next(what)?;
        match l.tok {
            Tok::Ident(s) => Ok((s, l.span)),
            _ => Err(TemplateError::new(format!("expected {what}"), l.span)),
        }
    }

    fn pipeline(&mut self) -> Result<Pipeline, TemplateError> {
        let start = self.here().start;
        let first = self.next("a token, $parameter, text or number")?;
        let primary = match first.tok {
            Tok::Ident(name) => {
                let mut path = vec![name];
                while self.eat(&Tok::Dot) {
                    path.push(self.ident("a name after .")?.0);
                }
                if path[0] == "n" {
                    match path.len() {
                        1 => Primary::Counter(None),
                        2 => Primary::Counter(path.pop()),
                        _ => return Err(TemplateError::new("counters are written {n} or {n.name}", first.span)),
                    }
                } else {
                    Primary::Token(path.join("."))
                }
            }
            Tok::Dollar => Primary::Param(self.ident("a parameter name after $")?.0),
            Tok::Str(s) => Primary::Str(s),
            Tok::Int(i) => Primary::Int(i),
            Tok::Float(f) => Primary::Float(f),
            _ => return Err(TemplateError::new("expected a token, $parameter, text or number", first.span)),
        };
        let slice = if self.eat(&Tok::LBracket) {
            let start_i = self.opt_int();
            if !self.eat(&Tok::DotDot) {
                return Err(TemplateError::new("expected .. in slice, e.g. [0..8]", self.here()));
            }
            let end_i = self.opt_int();
            if !self.eat(&Tok::RBracket) {
                return Err(TemplateError::new("expected ] to close the slice", self.here()));
            }
            Some(Slice { start: start_i, end: end_i })
        } else {
            None
        };
        let mut filters = Vec::new();
        while self.eat(&Tok::Pipe) {
            let (name, span) = self.ident("a filter name after |")?;
            let mut args = Vec::new();
            let mut end = span.end;
            if self.eat(&Tok::LParen) {
                if !self.eat(&Tok::RParen) {
                    loop {
                        let a = self.next("an argument")?;
                        args.push(match a.tok {
                            Tok::Str(s) => Arg::Str(s),
                            Tok::Int(i) => Arg::Int(i),
                            Tok::Float(f) => Arg::Float(f),
                            _ => return Err(TemplateError::new("arguments are 'text' or numbers", a.span)),
                        });
                        if self.eat(&Tok::Comma) {
                            continue;
                        }
                        let close = self.next(")")?;
                        if close.tok != Tok::RParen {
                            return Err(TemplateError::new("expected , or )", close.span));
                        }
                        end = close.span.end;
                        break;
                    }
                } else {
                    end = self.toks[self.pos - 1].span.end;
                }
            }
            filters.push(FilterCall { name, args, span: span.start..end });
        }
        let end = self.toks.get(self.pos.saturating_sub(1)).map_or(start, |l| l.span.end);
        Ok(Pipeline { primary, slice, filters, span: start..end })
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Lexed { tok: Tok::Ident(s), .. }) if s == kw)
    }

    fn cond_or(&mut self) -> Result<CondExpr, TemplateError> {
        let mut v = vec![self.cond_and()?];
        while self.is_kw("or") {
            self.pos += 1;
            v.push(self.cond_and()?);
        }
        Ok(if v.len() == 1 { v.remove(0) } else { CondExpr::Or(v) })
    }

    fn cond_and(&mut self) -> Result<CondExpr, TemplateError> {
        let mut v = vec![self.cond_not()?];
        while self.is_kw("and") {
            self.pos += 1;
            v.push(self.cond_not()?);
        }
        Ok(if v.len() == 1 { v.remove(0) } else { CondExpr::And(v) })
    }

    fn cond_not(&mut self) -> Result<CondExpr, TemplateError> {
        if self.is_kw("not") {
            self.pos += 1;
            return Ok(CondExpr::Not(Box::new(self.cond_not()?)));
        }
        self.cond_cmp()
    }

    fn cond_cmp(&mut self) -> Result<CondExpr, TemplateError> {
        let start = self.here();
        let lhs = self.operand()?;
        let op = match self.peek() {
            Some(Lexed { tok: Tok::Cmp(op), .. }) => Some(*op),
            _ if self.is_kw("in") => Some(CmpOp::In),
            _ => None,
        };
        let Some(op) = op else {
            return Ok(match lhs {
                Operand::Group(c) => *c,
                Operand::List(_) => return Err(TemplateError::new("a list needs \"in\" before it", start)),
                other => CondExpr::Truthy(other),
            });
        };
        if matches!(lhs, Operand::Group(_) | Operand::List(_)) {
            return Err(TemplateError::new("only values can be compared", start));
        }
        self.pos += 1;
        let rhs_span = self.here();
        let rhs = self.operand()?;
        match (&rhs, op) {
            (Operand::List(_), CmpOp::In) => {}
            (_, CmpOp::In) => {
                return Err(TemplateError::new("in expects a list, e.g. ext in ['jpg', 'png']", rhs_span));
            }
            (Operand::List(_) | Operand::Group(_), _) => {
                return Err(TemplateError::new("only values can be compared", rhs_span));
            }
            _ => {}
        }
        let mut regex = None;
        if op == CmpOp::Match
            && let Operand::Expr(e) = &rhs
            && let [Pipeline { primary: Primary::Str(s), slice: None, filters, .. }] = e.alts.as_slice()
            && filters.is_empty()
        {
            regex =
                Some(regex::Regex::new(s).map_err(|err| {
                    TemplateError::new(format!("invalid regular expression: {err}"), rhs_span.clone())
                })?);
        }
        Ok(CondExpr::Cmp { lhs, op, rhs, regex })
    }

    fn operand(&mut self) -> Result<Operand, TemplateError> {
        match self.peek().map(|l| &l.tok) {
            Some(Tok::LParen) => {
                self.pos += 1;
                let c = self.cond_or()?;
                if !self.eat(&Tok::RParen) {
                    return Err(TemplateError::new("expected ) to close (", self.here()));
                }
                Ok(Operand::Group(Box::new(c)))
            }
            Some(Tok::LBracket) => {
                self.pos += 1;
                let mut items = Vec::new();
                if self.eat(&Tok::RBracket) {
                    return Ok(Operand::List(items));
                }
                loop {
                    items.push(self.expr_alts()?);
                    if self.eat(&Tok::Comma) {
                        continue;
                    }
                    if self.eat(&Tok::RBracket) {
                        return Ok(Operand::List(items));
                    }
                    return Err(TemplateError::new("expected , or ] in the list", self.here()));
                }
            }
            Some(Tok::Ident(s))
                if s == "exists" && matches!(self.toks.get(self.pos + 1), Some(Lexed { tok: Tok::LParen, .. })) =>
            {
                let start = self.here().start;
                self.pos += 2;
                let (first, _) = self.ident("a token name")?;
                let mut path = vec![first];
                while self.eat(&Tok::Dot) {
                    path.push(self.ident("a name after .")?.0);
                }
                let close = self.here();
                if !self.eat(&Tok::RParen) {
                    return Err(TemplateError::new("expected ) after the token name", close));
                }
                Ok(Operand::Exists(path.join("."), start..close.end))
            }
            Some(Tok::Ident(s)) if matches!(s.as_str(), "and" | "or" | "in") => {
                Err(TemplateError::new(format!("expected a value before \"{s}\""), self.here()))
            }
            _ => Ok(Operand::Expr(self.expr_alts()?)),
        }
    }

    /// `pipeline ( ?? pipeline )*` without a format.
    fn expr_alts(&mut self) -> Result<Expr, TemplateError> {
        let start = self.here().start;
        let mut alts = vec![self.pipeline()?];
        while self.eat(&Tok::Coalesce) {
            alts.push(self.pipeline()?);
        }
        let end = alts.last().map_or(start, |p| p.span.end);
        Ok(Expr { alts, format: None, span: start..end })
    }

    fn opt_int(&mut self) -> Option<i64> {
        if let Some(Lexed { tok: Tok::Int(i), .. }) = self.peek() {
            let i = *i;
            self.pos += 1;
            Some(i)
        } else {
            None
        }
    }
}
