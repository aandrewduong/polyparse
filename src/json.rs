use crate::ast::{Ast, JsonOptions, Node, Value};
use crate::kind::Kind;
use std::fmt::Write;

enum Work<'t, 'a> {
    Value(Value<'t, 'a>),
    Key(&'static str, bool),
    Item(bool),
    Close(char, bool),
}

/// Byte offset to UTF-16 offset, as sorted (byte, delta) steps.
struct Utf16(Vec<(u32, u32)>);

impl Utf16 {
    fn new(src: &str) -> Self {
        let mut v = Vec::new();
        let mut delta = 0u32;
        if !src.is_ascii() {
            for (i, c) in src.char_indices().filter(|c| !c.1.is_ascii()) {
                delta += (c.len_utf8() - c.len_utf16()) as u32;
                v.push(((i + c.len_utf8()) as u32, delta));
            }
        }
        Utf16(v)
    }
    fn get(&self, pos: u32) -> u32 {
        match self.0.partition_point(|s| s.0 <= pos) {
            0 => pos,
            i => pos - self.0[i - 1].1,
        }
    }
}

pub(crate) fn write(ast: &Ast<'_>, opt: JsonOptions) -> String {
    let mut out = String::with_capacity(ast.len() * 64);
    let map = opt.utf16.then(|| Utf16::new(ast.source()));
    let conv = |p: u32| map.as_ref().map_or(p, |m| m.get(p));
    let mut depth = 0usize;
    let nl = |out: &mut String, depth: usize| {
        if opt.pretty {
            out.push('\n');
            for _ in 0..depth {
                out.push_str("  ");
            }
        }
    };
    let mut stack: Vec<Work> = vec![Work::Value(Value::Node(ast.root()))];
    while let Some(w) = stack.pop() {
        match w {
            Work::Key(k, first) => {
                if !first {
                    out.push(',');
                }
                nl(&mut out, depth);
                string(&mut out, k);
                out.push(':');
                if opt.pretty {
                    out.push(' ');
                }
            }
            Work::Item(first) => {
                if !first {
                    out.push(',');
                }
                nl(&mut out, depth);
            }
            Work::Close(c, empty) => {
                depth -= 1;
                if !empty {
                    nl(&mut out, depth);
                }
                out.push(c);
            }
            Work::Value(v) => match v {
                Value::Null => out.push_str("null"),
                Value::Bool(b) => out.push_str(if b { "true" } else { "false" }),
                Value::Number(n) if n.is_finite() => {
                    if n != 0.0 && !(1e-7..1e21).contains(&n.abs()) {
                        let _ = write!(out, "{n:e}");
                    } else {
                        let _ = write!(out, "{n}");
                    }
                }
                Value::Number(_) => out.push_str("null"),
                Value::Str(s) => string(&mut out, s),
                Value::List(l) => {
                    out.push('[');
                    depth += 1;
                    stack.push(Work::Close(']', l.is_empty()));
                    for (i, n) in l.iter().enumerate().rev() {
                        stack.push(Work::Value(n.map_or(Value::Null, Value::Node)));
                        stack.push(Work::Item(i == 0));
                    }
                }
                Value::Node(n) => {
                    out.push('{');
                    depth += 1;
                    let plain = n.kind() == Kind::Record;
                    if !plain {
                        header(&mut out, n, &conv, |o| nl(o, depth), opt.pretty);
                    }
                    let fields: Vec<_> = n.fields().collect();
                    stack.push(Work::Close('}', plain && fields.is_empty()));
                    for (i, (k, v)) in fields.into_iter().enumerate().rev() {
                        stack.push(Work::Value(v));
                        stack.push(Work::Key(k, plain && i == 0));
                    }
                }
            },
        }
    }
    out
}

fn header(out: &mut String, n: Node, conv: &dyn Fn(u32) -> u32, nl: impl Fn(&mut String), pretty: bool) {
    let sp = if pretty { " " } else { "" };
    let s = n.span();
    nl(out);
    let _ = write!(out, "\"type\":{sp}\"{:?}\",", n.kind());
    nl(out);
    let _ = write!(out, "\"start\":{sp}{},", conv(s.start));
    nl(out);
    let _ = write!(out, "\"end\":{sp}{}", conv(s.end));
}

fn string(out: &mut String, s: &str) {
    out.push('"');
    let mut last = 0;
    for (i, b) in s.bytes().enumerate() {
        if b >= 0x20 && b != b'"' && b != b'\\' {
            continue;
        }
        out.push_str(&s[last..i]);
        last = i + 1;
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => {
                let _ = write!(out, "\\u{b:04x}");
            }
        }
    }
    out.push_str(&s[last..]);
    out.push('"');
}
