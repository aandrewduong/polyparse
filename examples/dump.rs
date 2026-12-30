//! Reads file paths from standard input and prints one line of JSON per file:
//! `{"path", "errors", "ast"}`. Used by the comparison scripts in `tools/`.

use polyparse::{JsonOptions, Parser, Source, SourceType};
use std::io::{BufRead, Write};

fn main() {
    let utf16 = std::env::args().any(|a| a == "--utf16");
    let script = std::env::args().any(|a| a == "--script");
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    let mut parser = Parser::new();
    for path in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Some(ty) = SourceType::from_path(&path) else { continue };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                // Never skip a file silently: the comparison would look complete.
                eprintln!("skipped {path}: {e}");
                continue;
            }
        };
        let ret = parser.parse(Source::from_str(&text, if script { ty.with_module(false) } else { ty }));
        let errors: Vec<_> = ret.diagnostics.iter().take(3).map(|d| quote(&d.render("", &text))).collect();
        let json = ret.program.to_json(JsonOptions { pretty: false, utf16 });
        let (errors, path) = (errors.join(","), quote(&path));
        writeln!(out, "{{\"path\":{path},\"errors\":[{errors}],\"ast\":{json}}}").unwrap();
        parser.recycle(ret);
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}
