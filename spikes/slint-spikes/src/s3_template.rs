//! S3: can a plain TextInput be combined with a read-only coloured mirror so
//! template tokens appear coloured and errors marked, with caret and
//! selection aligned? Also shows the fallback: a coloured line beneath.
//!
//! Check: alignment in light and dark theme, no lag while typing, overlong
//! text (does the mirror follow horizontal scrolling?), IME pre-edit.
//! Run: cargo run --release --bin s3_template

use std::rc::Rc;

use edict_engine::template::{Part, Template};
use slint::{ModelRc, SharedString, VecModel};

slint::slint! {
    #[edition = "1.19"]
    export struct Span { text: string, kind: int }

    component Spans inherits HorizontalLayout {
        in property <[Span]> spans;
        in property <length> size;
        spacing: 0;
        alignment: start;
        for s in root.spans: Text {
            text: s.text;
            font-size: root.size;
            vertical-alignment: center;
            color: s.kind == 1 ? #3b82f6 : s.kind == 2 ? #e5484d : #888888;
            font-weight: s.kind == 1 ? 600 : 400;
        }
    }

    export component App inherits Window {
        title: "S3 – template field";
        preferred-width: 820px;
        preferred-height: 300px;
        in-out property <string> pattern: "{artist} - {track:02} {title|title}";
        in property <[Span]> spans;
        in property <string> message;
        callback edited(string);
        VerticalLayout {
            padding: 16px;
            spacing: 10px;
            Text { text: "A: mirror behind a transparent TextInput (same font and size)"; color: #888; }
            Rectangle {
                height: 40px;
                border-width: 1px;
                border-radius: 6px;
                border-color: input.has-focus ? #3b82f6 : #8886;
                clip: true;
                Spans { x: 10px; height: parent.height; spans: root.spans; size: 16px; }
                input := TextInput {
                    x: 10px;
                    width: parent.width - 20px;
                    height: parent.height;
                    font-size: 16px;
                    vertical-alignment: center;
                    single-line: true;
                    color: transparent;
                    selection-foreground-color: white;
                    text <=> root.pattern;
                    edited => { root.edited(self.text); }
                }
            }
            Text { text: "B (fallback): plain input, coloured line beneath"; color: #888; }
            Rectangle {
                height: 40px;
                border-width: 1px;
                border-radius: 6px;
                border-color: #8886;
                clip: true;
                TextInput {
                    x: 10px;
                    width: parent.width - 20px;
                    font-size: 16px;
                    vertical-alignment: center;
                    single-line: true;
                    text <=> root.pattern;
                    edited => { root.edited(self.text); }
                }
            }
            Spans { height: 24px; spans: root.spans; size: 14px; }
            Text { text: root.message; color: #e5484d; wrap: word-wrap; }
        }
    }
}

/// Splits the pattern into literal (0), expression (1) and error (2) spans,
/// using the engine's real parser and its byte spans.
fn spans(pattern: &str) -> (Vec<Span>, String) {
    let mut out = Vec::new();
    let push = |out: &mut Vec<Span>, text: &str, kind: i32| {
        if !text.is_empty() {
            out.push(Span { text: SharedString::from(text), kind });
        }
    };
    match Template::parse(pattern) {
        Ok(t) => {
            let mut pos = 0;
            for part in &t.parts {
                if let Part::Expr(e) = part {
                    push(&mut out, &pattern[pos..e.span.start], 0);
                    push(&mut out, &pattern[e.span.clone()], 1);
                    pos = e.span.end;
                }
            }
            push(&mut out, &pattern[pos..], 0);
            let filter_errors: Vec<String> = t.check_filters().into_iter().map(|e| e.message).collect();
            (out, filter_errors.join("; "))
        }
        Err(e) => {
            let (a, b) = (e.span.start.min(pattern.len()), e.span.end.min(pattern.len()));
            push(&mut out, &pattern[..a], 0);
            push(&mut out, &pattern[a..b], 2);
            push(&mut out, &pattern[b..], 0);
            (out, format!("{} (at {})", e.message, a + 1))
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
    }
    let app = App::new()?;
    let model = Rc::new(VecModel::<Span>::default());
    app.set_spans(ModelRc::from(model.clone()));
    let update = {
        let weak = app.as_weak();
        move |text: &str| {
            let t = std::time::Instant::now();
            let (s, msg) = spans(text);
            model.set_vec(s);
            if let Some(app) = weak.upgrade() {
                app.set_message(msg.into());
            }
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if ms > 1.0 {
                eprintln!("slow update: {ms:.2} ms");
            }
        }
    };
    update(&app.get_pattern());
    app.on_edited(move |t| update(&t));
    app.run()
}
