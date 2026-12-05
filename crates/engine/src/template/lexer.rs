//! Tokens inside one `{ ... }` expression.

use std::ops::Range;

use super::TemplateError;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Dollar,
    Dot,
    DotDot,
    Pipe,
    Coalesce,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Str(String),
    Int(i64),
    Float(f64),
    /// Comparison operators, only in conditions.
    Cmp(super::cond::CmpOp),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lexed {
    pub tok: Tok,
    pub span: Range<usize>,
}

/// Lexes `src`, whose first byte sits at `offset` in the whole template.
pub fn lex(src: &str, offset: usize) -> Result<Vec<Lexed>, TemplateError> {
    lex_mode(src, offset, false)
}

/// `cond`: also lexes comparison operators (`== != < <= > >= ~`).
pub fn lex_mode(src: &str, offset: usize, cond: bool) -> Result<Vec<Lexed>, TemplateError> {
    use super::cond::CmpOp;
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let span = |a: usize, b: usize| offset + a..offset + b;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        let simple = match c {
            b' ' | b'\t' => {
                i += 1;
                continue;
            }
            b'$' => Some(Tok::Dollar),
            b'|' => Some(Tok::Pipe),
            b'(' => Some(Tok::LParen),
            b')' => Some(Tok::RParen),
            b'[' => Some(Tok::LBracket),
            b']' => Some(Tok::RBracket),
            b',' => Some(Tok::Comma),
            _ => None,
        };
        if let Some(tok) = simple {
            i += 1;
            out.push(Lexed { tok, span: span(start, i) });
            continue;
        }
        if cond {
            let next = bytes.get(i + 1).copied();
            let op = match (c, next) {
                (b'=', Some(b'=')) => Some((CmpOp::Eq, 2)),
                (b'!', Some(b'=')) => Some((CmpOp::Ne, 2)),
                (b'<', Some(b'=')) => Some((CmpOp::Le, 2)),
                (b'>', Some(b'=')) => Some((CmpOp::Ge, 2)),
                (b'<', _) => Some((CmpOp::Lt, 1)),
                (b'>', _) => Some((CmpOp::Gt, 1)),
                (b'~', _) => Some((CmpOp::Match, 1)),
                (b'=', _) => return Err(TemplateError::new("use == to compare", span(start, i + 1))),
                (b'!', _) => {
                    return Err(TemplateError::new("use not or != (a single ! is not allowed)", span(start, i + 1)));
                }
                _ => None,
            };
            if let Some((op, len)) = op {
                i += len;
                out.push(Lexed { tok: Tok::Cmp(op), span: span(start, i) });
                continue;
            }
        }
        if c == b'?' {
            if bytes.get(i + 1) == Some(&b'?') {
                i += 2;
                out.push(Lexed { tok: Tok::Coalesce, span: span(start, i) });
                continue;
            }
            return Err(TemplateError::new("expected ?? (fallback)", span(start, i + 1)));
        }
        if c == b'.' {
            if bytes.get(i + 1) == Some(&b'.') {
                i += 2;
                out.push(Lexed { tok: Tok::DotDot, span: span(start, i) });
            } else {
                i += 1;
                out.push(Lexed { tok: Tok::Dot, span: span(start, i) });
            }
            continue;
        }
        if c == b'\'' || c == b'"' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            loop {
                let Some(ch) = src[i..].chars().next() else {
                    return Err(TemplateError::new("unterminated text", span(start, bytes.len())));
                };
                i += ch.len_utf8();
                if ch as u32 == u32::from(quote) {
                    break;
                }
                if ch == '\\' {
                    let Some(next) = src[i..].chars().next() else {
                        return Err(TemplateError::new("unterminated text", span(start, bytes.len())));
                    };
                    i += next.len_utf8();
                    s.push(next);
                } else {
                    s.push(ch);
                }
            }
            out.push(Lexed { tok: Tok::Str(s), span: span(start, i) });
            continue;
        }
        if c.is_ascii_digit() || (c == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            // `1.5` is a float; `1..3` is int, range, int.
            let float = bytes.get(i) == Some(&b'.')
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                && bytes.get(i + 1) != Some(&b'.');
            if float {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let v: f64 = src[start..i].parse().map_err(|_| TemplateError::new("invalid number", span(start, i)))?;
                out.push(Lexed { tok: Tok::Float(v), span: span(start, i) });
            } else {
                let v: i64 =
                    src[start..i].parse().map_err(|_| TemplateError::new("number too large", span(start, i)))?;
                out.push(Lexed { tok: Tok::Int(v), span: span(start, i) });
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or('?');
        if ch.is_alphabetic() || ch == '_' {
            while let Some(ch) = src[i..].chars().next() {
                if ch.is_alphanumeric() || ch == '_' {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            out.push(Lexed { tok: Tok::Ident(src[start..i].to_owned()), span: span(start, i) });
            continue;
        }
        return Err(TemplateError::new(format!("unexpected character {ch:?}"), span(start, i + ch.len_utf8())));
    }
    Ok(out)
}
