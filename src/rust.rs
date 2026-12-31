//! Rust (2015 to 2024 editions). Node names follow the `syn` crate. Macro
//! arguments are kept as source text, since only the macro knows their grammar.

use crate::ast::{IntoRaw, NodeId, Opt, Raw};
use crate::common::*;
use crate::kind::Kind as K;
use crate::{Diagnostic, Span};

struct Rs<'a> {
    c: Core<'a>,
    /// In a condition or scrutinee, where `x {` is not a struct literal.
    no_struct: bool,
    /// Directly inside a trait, where the 2015 edition allows `fn f(u8);`.
    in_trait: bool,
}

pub(crate) fn parse(src: &str, stack: u32, buffers: crate::ast::Buffers) -> Core<'_> {
    let mut p = Rs { c: Core::new(src, stack, buffers), no_struct: false, in_trait: false };
    if src.starts_with('\u{feff}') {
        p.c.pos = 3;
    }
    if p.c.rest().starts_with("#!") && !p.c.rest()[2..].trim_start().starts_with('[') {
        p.c.eat_line();
    }
    p.c.tok = p.lex();
    let attrs = p.inner_attrs().unwrap_or_else(|e| {
        p.recover(e);
        Vec::new()
    });
    let items = p.items(true);
    p.c.prev_end = src.len() as u32;
    let root = node!(p, File, 0, { attrs: attrs, items: items });
    p.c.ast.set_root(root);
    p.c
}

const PUNCT: [Op; 24] = operators([
    "<<=", ">>=", "...", "..=", "::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "..",
    "<<", ">>",
]);

fn is_keyword(t: &str) -> bool {
    matches!(
        t,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
    )
}

fn binary_precedence(t: &str) -> Option<u8> {
    Some(match t {
        "||" => 3,
        "&&" => 4,
        "==" | "!=" | "<" | ">" | "<=" | ">=" => 5,
        "|" => 6,
        "^" => 7,
        "&" => 8,
        "<<" | ">>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        _ => return None,
    })
}

#[derive(Default)]
struct FnQualifiers {
    default: bool,
    /// Unstable, like `restriction`, but used by the standard library.
    is_final: bool,
    /// `impl(crate) trait` limits where a trait can be implemented.
    restriction: Option<NodeId>,
    is_const: bool,
    is_async: bool,
    is_unsafe: bool,
    safe: bool,
    abi: Option<Raw>,
}

impl<'a> Rs<'a> {
    common_methods!();

    // ---- lexer -----------------------------------------------------------------

    fn token(&self, kind: Tk, s: usize, nl: bool) -> Token {
        let keyword = kind == Tk::Word && is_keyword(&self.c.src[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl, keyword }
    }

    fn bad(&mut self, s: usize, msg: &'static str) -> Token {
        self.c.lex_error = msg;
        self.token(Tk::Bad, s, false)
    }

    fn lex(&mut self) -> Token {
        loop {
            match self.c.byte(0) {
                b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => self.c.pos += 1,
                b'/' if self.c.byte(1) == b'/' => {
                    let s = self.c.pos;
                    self.c.eat_line();
                    self.c.comment(s, false);
                }
                b'/' if self.c.byte(1) == b'*' => {
                    let s = self.c.pos;
                    let mut depth = 0;
                    loop {
                        match (self.c.byte(0), self.c.byte(1)) {
                            (b'/', b'*') => {
                                depth += 1;
                                self.c.pos += 2;
                            }
                            (b'*', b'/') => {
                                depth -= 1;
                                self.c.pos += 2;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ if self.c.pos >= self.c.src.len() => return self.bad(s, "Unterminated comment"),
                            _ => {
                                self.c.pos += 1;
                                self.c.eat_plain();
                            }
                        }
                    }
                    self.c.comment(s, true);
                }
                0x80.. if matches!(self.c.rest().chars().next(), Some('\u{85}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}')) => {
                    self.c.eat_char()
                }
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = &self.c.src.as_bytes()[s..];
        match self.c.byte(0) {
            0 if b.is_empty() => self.token(Tk::Eof, s, false),
            b'r' | b'b' | b'c' if self.string_prefix(b).is_some() => {
                let (n, raw) = self.string_prefix(b).unwrap();
                self.c.pos += n;
                if raw {
                    self.raw_string(s)
                } else {
                    self.string(s)
                }
            }
            b'b' if b.get(1) == Some(&b'\'') => {
                self.c.pos += 1;
                self.char(s)
            }
            b'r' if b.get(1) == Some(&b'#') && b.get(2).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_' || *c >= 0x80) => {
                self.c.pos += 2;
                self.c.eat_word();
                self.token(Tk::Special, s, false)
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => {
                if b[0] >= 0x80 && !is_ident_start(self.c.rest().chars().next().unwrap()) {
                    self.c.eat_char();
                    return self.bad(s, "Unexpected character");
                }
                self.c.eat_word();
                self.token(Tk::Word, s, false)
            }
            b'0'..=b'9' => self.number(s),
            b'"' => self.string(s),
            b'\'' => {
                // A lifetime unless a closing quote follows the first character.
                let mut it = self.c.rest()[1..].chars();
                let (first, second) = (it.next(), it.next());
                if first.is_some_and(|c| is_ident_start(c) || c.is_ascii_digit()) && second != Some('\'') {
                    self.c.pos += 1;
                    if self.c.rest().starts_with("r#") {
                        self.c.pos += 2;
                    }
                    self.c.eat_word();
                    return self.token(Tk::Lifetime, s, false);
                }
                self.char(s)
            }
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b';' | b',' | b'.' | b'@' | b'#' | b'~' | b'?' | b':' | b'$' | b'=' | b'!' | b'<'
            | b'>' | b'-' | b'&' | b'|' | b'+' | b'*' | b'/' | b'^' | b'%' => {
                self.c.pos += operator_len(b, &PUNCT);
                self.token(Tk::Punct, s, false)
            }
            _ => {
                self.c.pos += 1;
                self.bad(s, "Unexpected character")
            }
        }
    }

    /// Length of a string prefix, and whether the string is raw.
    fn string_prefix(&self, b: &[u8]) -> Option<(usize, bool)> {
        let n = usize::from(matches!(b[0], b'b' | b'c'));
        let raw = b.get(n) == Some(&b'r');
        let n = n + usize::from(raw);
        let hashes = b[n..].iter().take_while(|c| **c == b'#').count();
        (b.get(n + hashes) == Some(&b'"') && (raw || (hashes == 0 && n > 0))).then_some((n, raw))
    }

    fn string(&mut self, s: usize) -> Token {
        self.c.pos += 1;
        loop {
            match self.c.byte(0) {
                0 if self.c.pos >= self.c.src.len() => return self.bad(s, "Unterminated string"),
                b'\\' => {
                    self.c.pos += 1;
                    self.c.eat_char();
                }
                b'"' => break,
                _ => {
                    self.c.pos += 1;
                    self.c.eat_plain();
                }
            }
        }
        self.c.pos += 1;
        self.suffixed(Tk::Str, s)
    }

    /// The end of a literal, with any suffix, as in `"x"foo`, which only macros may accept.
    fn suffixed(&mut self, kind: Tk, s: usize) -> Token {
        let from = self.c.pos;
        if !self.c.byte(0).is_ascii_digit() {
            self.c.eat_word();
        }
        if &self.c.src[from..self.c.pos] == "_" {
            return self.bad(s, "`_` cannot be a suffix");
        }
        self.token(kind, s, false)
    }

    fn raw_string(&mut self, s: usize) -> Token {
        let mut hashes = 0;
        while self.c.byte(0) == b'#' {
            hashes += 1;
            self.c.pos += 1;
        }
        self.c.pos += 1;
        let close = format!("\"{}", "#".repeat(hashes));
        match self.c.rest().find(&close) {
            Some(i) => self.c.pos += i + close.len(),
            None => {
                self.c.pos = self.c.src.len();
                return self.bad(s, "Unterminated raw string");
            }
        }
        self.suffixed(Tk::Str, s)
    }

    fn char(&mut self, s: usize) -> Token {
        self.c.pos += 1;
        if self.c.byte(0) == b'\\' {
            self.c.pos += 1;
            if self.c.rest().starts_with("u{") {
                self.c.pos += self.c.rest().find(['}', '\'', '\n']).unwrap_or(1);
            } else if self.c.byte(0) == b'x' {
                self.c.pos += 2;
            }
        }
        self.c.eat_char();
        if self.c.byte(0) != b'\'' {
            return self.bad(s, "Unterminated character literal");
        }
        self.c.pos += 1;
        self.suffixed(Tk::Char, s)
    }

    fn number(&mut self, s: usize) -> Token {
        if self.c.byte(0) == b'0' && matches!(self.c.byte(1), b'x' | b'o' | b'b') {
            let radix = match self.c.byte(1) {
                b'x' => 16,
                b'o' => 8,
                _ => 2,
            };
            self.c.pos += 2;
            let digits = self.c.pos;
            while self.c.byte(0) == b'_' || char::from(self.c.byte(0)).is_digit(radix) {
                self.c.pos += 1;
            }
            let none = self.c.src.as_bytes()[digits..self.c.pos].iter().all(|b| *b == b'_');
            let wrong = self.c.byte(0).is_ascii_digit();
            self.c.eat_word();
            if none || wrong {
                return self.bad(s, if wrong { "Invalid digit for this radix" } else { "Expected digits after the radix prefix" });
            }
            // `0x1.0` is one bad number, but `0x1..2` and `0x1.max(2)` are fine.
            let next = self.c.rest().chars().nth(1);
            if self.c.byte(0) == b'.' && next != Some('.') && !next.is_some_and(is_ident_start) {
                self.c.pos += 1;
                self.c.eat_word();
                return self.bad(s, "Only decimal numbers can have a fraction");
            }
            return self.token(Tk::Num, s, false);
        }
        let digits = |p: &mut Self| {
            while p.c.byte(0).is_ascii_digit() || p.c.byte(0) == b'_' {
                p.c.pos += 1;
            }
        };
        digits(self);
        let next = self.c.rest()[..].chars().nth(1);
        if self.c.byte(0) == b'.' && next != Some('.') && !next.is_some_and(is_ident_start) {
            self.c.pos += 1;
            digits(self);
        }
        let sign = usize::from(matches!(self.c.byte(1), b'+' | b'-'));
        if matches!(self.c.byte(0), b'e' | b'E') && self.c.byte(1 + sign).is_ascii_digit() {
            self.c.pos += 1 + sign;
            digits(self);
        } else if matches!(self.c.byte(0), b'e' | b'E')
            && !self.c.rest()[1..].trim_start_matches('_').starts_with(|c: char| c.is_ascii_digit())
        {
            self.c.eat_word();
            return self.bad(s, "Expected digits in the exponent");
        }
        self.c.eat_word();
        self.token(Tk::Num, s, false)
    }

    // ---- helpers ------------------------------------------------------------------

    fn is_name(&self) -> bool {
        self.is(Tk::Special) || (self.is(Tk::Word) && !self.c.tok.keyword && self.text() != "_")
    }

    fn name(&mut self) -> R<Span> {
        if !self.is_name() {
            return self.fail(format!("Expected an identifier but found {}", self.found()));
        }
        let t = self.bump();
        Ok(Span::new(t.start, t.end))
    }

    /// Like `at`, but also splits a longer operator such as `>>` or `&&`.
    fn at_split(&mut self, s: &str) -> bool {
        if self.is(Tk::Punct) && self.text().len() > s.len() && self.text().starts_with(s) && matches!(s, "<" | ">" | "&" | "|") {
            self.split(s.len() as u32);
        }
        self.at(s)
    }

    fn list(&mut self, close: &'static str, mut f: impl FnMut(&mut Self) -> R<NodeId>) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while !self.at(close) {
            v.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(v)
    }

    /// Runs `f` with struct literals allowed or not.
    fn structs<T>(&mut self, allowed: bool, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = std::mem::replace(&mut self.no_struct, !allowed);
        let r = f(self);
        self.no_struct = saved;
        r
    }

    /// Skips to a plausible boundary after an error.
    fn skip(&mut self, from: u32) {
        let mut depth = 0;
        if self.start() == from {
            depth += i32::from(self.at("{"));
            self.bump();
        }
        while !self.is(Tk::Eof) {
            if depth == 0 && (self.eat(";") || self.at("}")) {
                return;
            }
            let (open, close) = (self.at("{"), self.at("}"));
            self.bump();
            depth += i32::from(open) - i32::from(close);
            if close && depth == 0 {
                return;
            }
        }
    }

    /// A balanced token tree; returns the text between its delimiters.
    fn token_tree(&mut self) -> R<(Span, &'static str)> {
        let open = self.start();
        let delim = match self.text() {
            "(" => "()",
            "[" => "[]",
            "{" => "{}",
            _ => return self.fail(format!("Expected `(`, `[` or `{{` but found {}", self.found())),
        };
        let mut stack = Vec::new();
        loop {
            match self.c.tok.kind {
                Tk::Eof => return self.fail("Unclosed delimiter in macro arguments"),
                Tk::Bad => return self.unexpected(),
                Tk::Str | Tk::Char if !valid_escapes(self.text()) => return self.fail("Invalid escape sequence"),
                _ => {}
            }
            match self.text() {
                "(" => stack.push(")"),
                "[" => stack.push("]"),
                "{" => stack.push("}"),
                t @ (")" | "]" | "}") => {
                    if stack.pop() != Some(t) {
                        return self.fail("Mismatched delimiter in macro arguments");
                    }
                }
                _ => {}
            }
            self.bump();
            if stack.is_empty() {
                return Ok((Span::new(open + 1, self.c.prev_end - 1), delim));
            }
        }
    }

    // ---- attributes, visibility, paths -----------------------------------------------

    fn inner_attrs(&mut self) -> R<Vec<NodeId>> {
        let mut v = Vec::new();
        while self.at("#") && self.peek().0 == "!" {
            v.push(self.attribute()?);
        }
        Ok(v)
    }

    fn attrs(&mut self) -> R<Vec<NodeId>> {
        let mut v = Vec::new();
        while self.at("#") {
            v.push(self.attribute()?);
        }
        Ok(v)
    }

    fn attribute(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("#")?;
        let inner = self.eat("!");
        self.expect("[")?;
        let wrapped = self.at("unsafe") && self.peek().0 == "(";
        if wrapped {
            self.bump();
            self.bump();
        }
        let path = self.simple_path()?;
        let mut tokens = None;
        if self.at_any(&["(", "[", "{"]) {
            tokens = Some(self.token_tree()?.0);
        } else if self.eat("=") {
            let vs = self.start();
            self.structs(true, Self::expr)?;
            tokens = Some(Span::new(vs, self.c.prev_end));
        }
        if wrapped {
            self.expect(")")?;
        }
        self.expect("]")?;
        Ok(node!(self, Attribute, s, { inner: inner, unsafe: Opt(wrapped), path: path, tokens: tokens }))
    }

    fn visibility(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        if !self.eat("pub") {
            return Ok(None);
        }
        let mut scope = None;
        if self.at("(") {
            let (n, _) = self.peek();
            let m = self.c.mark();
            self.bump();
            let simple = matches!(n, "crate" | "self" | "super") && self.peek().0 == ")";
            if simple || n == "in" {
                self.eat("in");
                scope = Some(self.simple_path()?);
                self.expect(")")?;
            } else {
                // A tuple field such as `pub (A, B)`.
                self.c.reset(m);
            }
        }
        Ok(Some(node!(self, Visibility, s, { scope: scope })))
    }

    /// Whether the current token can start a path.
    fn at_path(&mut self) -> bool {
        self.is_name() || self.at_any(&["::", "self", "Self", "super", "crate", "<", "<<"])
    }

    /// A path. In expressions generic arguments need `::`.
    fn path(&mut self, expr: bool) -> R<NodeId> {
        self.nest(|p| p.path_inner(expr))
    }

    /// A path without generic arguments, so that parentheses after it are left alone: `cfg(x)`.
    fn simple_path(&mut self) -> R<NodeId> {
        let s = self.start();
        let leading = self.eat("::");
        let mut segments = self.c.ast.list();
        loop {
            let ss = self.start();
            let t = self.c.tok;
            if self.at_any(&["self", "Self", "super", "crate"]) {
                self.bump();
            } else {
                self.name()?;
            }
            segments.push(node!(self, PathSegment, ss, { name: Span::new(t.start, t.end) }));
            if !self.eat("::") {
                return Ok(node!(self, Path, s, { leadingColon: Opt(leading), segments: segments }));
            }
        }
    }

    fn path_inner(&mut self, expr: bool) -> R<NodeId> {
        let s = self.start();
        let mut segments = self.c.ast.list();
        let (mut qself, mut as_trait) = (None, None);
        let mut leading = false;
        if self.at_split("<") {
            self.bump();
            qself = Some(self.ty()?);
            if self.eat("as") {
                as_trait = Some(self.path(false)?);
            }
            self.expect_gt()?;
            self.expect("::")?;
        } else {
            leading = self.eat("::");
        }
        loop {
            let ss = self.start();
            let t = self.c.tok;
            if self.at_any(&["self", "Self", "super", "crate"]) {
                self.bump();
            } else {
                self.name()?;
            }
            let mut args = None;
            if expr {
                if self.at("::") && self.peek().0.starts_with('<') {
                    self.bump();
                    args = Some(self.angle_args()?);
                }
            } else {
                if self.at("::") && matches!(self.peek().0, "<" | "<<" | "(") {
                    self.bump();
                }
                if self.at_any(&["<", "<<"]) {
                    args = Some(self.angle_args()?);
                } else if self.at("(") {
                    args = Some(self.paren_args()?);
                }
            }
            segments.push(node!(self, PathSegment, ss, { name: Span::new(t.start, t.end), args: Opt(args) }));
            if !self.at("::") || matches!(self.peek().0, "{" | "*") {
                break;
            }
            self.bump();
        }
        Ok(node!(self, Path, s, { leadingColon: Opt(leading), qself: Opt(qself), asTrait: Opt(as_trait), segments: segments }))
    }

    fn expect_gt(&mut self) -> R<()> {
        self.at_split(">");
        self.expect(">").map(|_| ())
    }

    fn paren_args(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        if self.at("..") {
            // Return type notation: `method(..)`.
            self.bump();
            self.expect(")")?;
            return Ok(node!(self, ParenthesizedArgs, s, { inputs: Vec::<NodeId>::new(), output: None::<NodeId> }));
        }
        let inputs = self.list(")", Self::ty)?;
        let output = if self.eat("->") { Some(self.ty_no_bounds()?) } else { None };
        Ok(node!(self, ParenthesizedArgs, s, { inputs: inputs, output: output }))
    }

    fn angle_args(&mut self) -> R<NodeId> {
        let s = self.start();
        self.at_split("<");
        self.expect("<")?;
        let mut v = self.c.ast.list();
        while !self.at_split(">") {
            v.push(self.nest(Self::generic_arg)?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect_gt()?;
        Ok(node!(self, AngleBracketedArgs, s, { args: v }))
    }

    fn generic_arg(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is(Tk::Lifetime) {
            return Ok(self.lifetime());
        }
        if self.at_any(&["{", "-", "true", "false"]) || matches!(self.c.tok.kind, Tk::Num | Tk::Str | Tk::Char) {
            let e = if self.at("{") { self.block_expr(s)? } else { self.unary()? };
            return Ok(node!(self, ConstArg, s, { value: e }));
        }
        if self.is_name() && matches!(self.peek().0, "=" | ":" | "<" | "(") {
            // `Item = T`, `Item: Bound` or `Item<'a> = T`.
            let m = self.c.mark();
            let name = self.name()?;
            let args = if self.at("<") {
                Some(self.angle_args()?)
            } else if self.at("(") {
                Some(self.paren_args()?)
            } else {
                None
            };
            if self.eat("=") {
                let value = self.generic_arg()?;
                return Ok(node!(self, AssocArg, s, { name: name, args: Opt(args), value: value }));
            }
            if self.eat(":") {
                let bounds = self.bounds()?;
                return Ok(node!(self, Constraint, s, { name: name, args: Opt(args), bounds: bounds }));
            }
            self.c.reset(m);
        }
        self.ty()
    }

    fn lifetime(&mut self) -> NodeId {
        let t = self.bump();
        node!(self, Lifetime, t.start, { name: Span::new(t.start + 1, t.end) })
    }

    // ---- generics ------------------------------------------------------------------------

    fn generics(&mut self) -> R<Vec<NodeId>> {
        if !self.at("<") {
            return Ok(Vec::new());
        }
        self.bump();
        let mut v = self.c.ast.list();
        while !self.at_split(">") {
            let s = self.start();
            let attrs = self.attrs()?;
            v.push(if self.is(Tk::Lifetime) {
                let t = self.bump();
                let bounds = if self.eat(":") { self.bounds()? } else { Vec::new() };
                node!(self, LifetimeParam, s, { attrs: Opt(attrs), name: Span::new(t.start + 1, t.end), bounds: bounds })
            } else if self.eat("const") {
                let name = self.name()?;
                self.expect(":")?;
                let ty = self.ty()?;
                let default = if self.eat("=") { Some(self.generic_arg()?) } else { None };
                node!(self, ConstParam, s, { attrs: Opt(attrs), name: name, ty: ty, default: default })
            } else {
                let name = self.name()?;
                let bounds = if self.eat(":") { self.bounds()? } else { Vec::new() };
                let default = if self.eat("=") { Some(self.ty()?) } else { None };
                node!(self, TypeParam, s, { attrs: Opt(attrs), name: name, bounds: bounds, default: default })
            });
            if !self.eat(",") {
                break;
            }
        }
        self.expect_gt()?;
        Ok(v)
    }

    fn where_clause(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        if !self.eat("where") {
            return Ok(v);
        }
        while !self.at_any(&["{", ";", "="]) && !self.is(Tk::Eof) {
            let s = self.start();
            if self.is(Tk::Lifetime) {
                let l = self.lifetime();
                self.expect(":")?;
                let bounds = self.bounds()?;
                v.push(node!(self, WherePredicate, s, { target: l, bounds: bounds }));
            } else {
                let lifetimes = self.for_lifetimes()?;
                let ty = self.ty_no_bounds()?;
                self.expect(":")?;
                let bounds = self.bounds()?;
                v.push(node!(self, WherePredicate, s, { lifetimes: Opt(lifetimes), target: ty, bounds: bounds }));
            }
            if !self.eat(",") {
                break;
            }
        }
        Ok(v)
    }

    fn for_lifetimes(&mut self) -> R<Vec<NodeId>> {
        if self.at("for") && self.peek().0 == "<" {
            self.bump();
            return self.generics();
        }
        Ok(Vec::new())
    }

    fn bounds(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        loop {
            let starts = matches!(self.c.tok.kind, Tk::Lifetime)
                || self.at_path()
                || self.at_any(&["?", "(", "for", "~", "const", "async", "use", "!", "["]);
            if !starts {
                return Ok(v);
            }
            v.push(self.nest(Self::bound)?);
            if !self.eat("+") {
                return Ok(v);
            }
        }
    }

    fn bound(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is(Tk::Lifetime) {
            return Ok(self.lifetime());
        }
        if self.at("use") {
            self.bump();
            let args = self.list_angle()?;
            return Ok(node!(self, PreciseCapture, s, { params: args }));
        }
        if self.eat("(") {
            let b = self.bound()?;
            self.expect(")")?;
            return Ok(b);
        }
        let mut lifetimes = self.for_lifetimes()?;
        let modifier = if self.at("?") {
            self.bump();
            Some("?")
        } else if self.at("!") {
            self.bump();
            Some("!")
        } else if self.at("~") {
            self.bump();
            self.expect("const")?;
            Some("~const")
        } else if self.at("[") {
            self.bump();
            self.expect("const")?;
            self.expect("]")?;
            Some("[const]")
        } else if self.eat("const") {
            Some("const")
        } else if self.eat("async") {
            Some("async")
        } else {
            None
        };
        if lifetimes.is_empty() {
            lifetimes = self.for_lifetimes()?;
        }
        let path = self.path(false)?;
        Ok(node!(self, TraitBound, s, { modifier: Opt(modifier), lifetimes: Opt(lifetimes), path: path }))
    }

    /// `<'a, T, Self>` in `use<...>` bounds.
    fn list_angle(&mut self) -> R<Vec<NodeId>> {
        self.expect("<")?;
        let mut v = self.c.ast.list();
        while !self.at_split(">") {
            v.push(if self.is(Tk::Lifetime) { self.lifetime() } else { self.path(false)? });
            if !self.eat(",") {
                break;
            }
        }
        self.expect_gt()?;
        Ok(v)
    }

    // ---- types ---------------------------------------------------------------------------------

    fn ty(&mut self) -> R<NodeId> {
        self.nest(|p| p.ty_inner(true))
    }

    /// A type where a following `+` belongs to something else.
    fn ty_no_bounds(&mut self) -> R<NodeId> {
        self.nest(|p| p.ty_inner(false))
    }

    fn ty_inner(&mut self, plus: bool) -> R<NodeId> {
        let s = self.start();
        if self.at_split("&") {
            self.bump();
            let lt = if self.is(Tk::Lifetime) { Some(self.lifetime()) } else { None };
            let m = self.eat("mut");
            let elem = self.ty_no_bounds()?;
            return Ok(node!(self, TypeReference, s, { lifetime: Opt(lt), mutable: m, elem: elem }));
        }
        match self.text() {
            "(" => {
                self.bump();
                let mut comma = false;
                let mut v = self.c.ast.list();
                while !self.at(")") {
                    v.push(self.ty()?);
                    comma = self.eat(",");
                    if !comma {
                        break;
                    }
                }
                self.expect(")")?;
                if v.len() == 1 && !comma {
                    let t = node!(self, TypeParen, s, { elem: v[0] });
                    return self.maybe_bare_object(s, t, v[0], plus);
                }
                return Ok(node!(self, TypeTuple, s, { elems: v }));
            }
            "[" => {
                self.bump();
                let elem = self.ty()?;
                if self.eat(";") {
                    let len = self.structs(true, Self::expr)?;
                    self.expect("]")?;
                    return Ok(node!(self, TypeArray, s, { elem: elem, len: len }));
                }
                self.expect("]")?;
                return Ok(node!(self, TypeSlice, s, { elem: elem }));
            }
            "*" => {
                self.bump();
                let m = self.eat("mut");
                if !m {
                    self.expect("const")?;
                }
                let elem = self.ty_no_bounds()?;
                return Ok(node!(self, TypePtr, s, { mutable: m, elem: elem }));
            }
            "!" => {
                self.bump();
                return Ok(node!(self, TypeNever, s, {}));
            }
            "_" => {
                self.bump();
                return Ok(node!(self, TypeInfer, s, {}));
            }
            "impl" => {
                self.bump();
                let b = if plus { self.bounds()? } else { vec![self.bound()?] };
                return Ok(node!(self, TypeImplTrait, s, { bounds: b }));
            }
            "dyn" => {
                self.bump();
                let b = if plus { self.bounds()? } else { vec![self.bound()?] };
                return Ok(node!(self, TypeTraitObject, s, { dyn: true, bounds: b }));
            }
            "fn" | "unsafe" | "extern" => return self.bare_fn(s, Vec::new()),
            "for" => {
                let m = self.c.mark();
                let lts = self.for_lifetimes()?;
                if self.at_any(&["fn", "unsafe", "extern"]) {
                    return self.bare_fn(s, lts);
                }
                self.c.reset(m);
                let b = self.bounds()?;
                return Ok(node!(self, TypeTraitObject, s, { dyn: false, bounds: b }));
            }
            _ => {}
        }
        if self.is(Tk::Lifetime) || self.at("?") {
            let b = self.bounds()?;
            return Ok(node!(self, TypeTraitObject, s, { dyn: false, bounds: b }));
        }
        if !self.at_path() {
            return self.fail(format!("Expected a type but found {}", self.found()));
        }
        let path = self.path(false)?;
        if self.at("!") && matches!(self.peek().0, "(" | "[" | "{") {
            self.bump();
            let (tokens, delim) = self.token_tree()?;
            let mac = node!(self, Macro, s, { path: path, delimiter: delim, tokens: tokens });
            return Ok(node!(self, TypeMacro, s, { mac: mac }));
        }
        let t = node!(self, TypePath, s, { path: path });
        self.maybe_bare_object(s, t, path, plus)
    }

    /// 2015-style `Trait + Send` objects without `dyn`.
    fn maybe_bare_object(&mut self, s: u32, t: NodeId, first: NodeId, plus: bool) -> R<NodeId> {
        if !plus || !self.at("+") {
            return Ok(t);
        }
        let b = node!(self, TraitBound, s, { path: first });
        self.bump();
        let mut v = self.c.ast.list_of(b);
        v.extend(self.bounds()?);
        Ok(node!(self, TypeTraitObject, s, { dyn: false, bounds: v }))
    }

    fn bare_fn(&mut self, s: u32, lifetimes: Vec<NodeId>) -> R<NodeId> {
        let is_unsafe = self.eat("unsafe");
        let abi = self.abi()?;
        self.expect("fn")?;
        self.expect("(")?;
        let mut variadic = false;
        let mut inputs = self.c.ast.list();
        while !self.at(")") {
            let ps = self.start();
            let attrs = self.attrs()?;
            let named = (self.is_name() || self.at("_") || self.at("self")) && self.peek().0 == ":";
            let mut name = None;
            if named {
                let t = self.bump();
                name = Some(Span::new(t.start, t.end));
                self.bump();
            }
            if self.eat("...") {
                variadic = true;
            } else {
                let ty = self.ty()?;
                inputs.push(node!(self, BareFnArg, ps, { attrs: Opt(attrs), name: name, ty: ty }));
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        let output = if self.eat("->") { Some(self.ty_no_bounds()?) } else { None };
        Ok(node!(self, TypeBareFn, s, {
            lifetimes: Opt(lifetimes), unsafe: is_unsafe, abi: abi, inputs: inputs, variadic: Opt(variadic), output: output }))
    }

    /// `extern "abi"`: null if absent, and `"C"` when the string is omitted.
    fn abi(&mut self) -> R<Raw> {
        if !self.eat("extern") {
            return Ok(Raw::Null);
        }
        if self.is(Tk::Str) {
            let t = self.bump();
            let text = self.c.slice(t.start, t.end);
            let q = text.find('"').unwrap() as u32;
            let e = text.rfind('"').unwrap() as u32;
            return Ok(Raw::Text(Span::new(t.start + q + 1, t.start + e)));
        }
        Ok(Raw::Static("C"))
    }

    // ---- items --------------------------------------------------------------------------------------

    fn items(&mut self, top: bool) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.is(Tk::Eof) && !self.c.gave_up {
            if self.at("}") {
                if !top {
                    break;
                }
                let e = self.unexpected::<()>().unwrap_err();
                self.recover(e);
                self.bump();
                continue;
            }
            if self.at(";") {
                let e = self.fail::<()>("Expected an item but found `;`").unwrap_err();
                self.recover(e);
                self.bump();
                continue;
            }
            let (s, depth) = (self.start(), self.c.depth);
            let r = self.attrs().and_then(|a| match self.item(s, a)? {
                Ok(i) => Ok(i),
                Err(_) => self.fail(format!("Expected an item but found {}", self.found())),
            });
            match r {
                Ok(i) => v.push(i),
                Err(e) => {
                    self.c.depth = depth;
                    if self.recover(e) {
                        self.skip(s);
                    }
                    v.push(node!(self, Error, s, {}));
                }
            }
        }
        v
    }

    /// Whether an item (rather than an expression) starts at the current token.
    fn at_item(&mut self) -> bool {
        if !self.is(Tk::Word) {
            return self.at("::") && {
                // `::path::mac! { ... }`
                false
            };
        }
        match self.text() {
            "pub" | "mod" | "use" | "fn" | "struct" | "enum" | "trait" | "impl" | "type" => true,
            "const" => {
                !matches!(self.peek().0, "{" | "|" | "||" | "move" | "static") && !(self.peek().0 == "async" && self.closure_follows())
            }
            "static" => !matches!(self.peek().0, "|" | "||" | "move" | "async"),
            "unsafe" => self.peek().0 != "{",
            "async" => matches!(self.peek().0, "fn" | "unsafe" | "extern"),
            "extern" => true,
            "union" | "auto" | "safe" | "default" | "final" | "macro" | "macro_rules" => {
                let w = self.text();
                let (n, t) = self.peek();
                match w {
                    "union" => matches!(t.kind, Tk::Word | Tk::Special) && !is_keyword(n),
                    "auto" => n == "trait",
                    "safe" => matches!(n, "fn" | "extern" | "static"),
                    "default" => matches!(n, "fn" | "impl" | "type" | "const" | "async" | "unsafe" | "extern"),
                    "final" => matches!(n, "fn" | "const" | "async" | "unsafe" | "extern"),
                    "macro" => matches!(t.kind, Tk::Word | Tk::Special),
                    _ => n == "!",
                }
            }
            _ => false,
        }
    }

    fn closure_follows(&mut self) -> bool {
        let m = self.c.mark();
        while self.at_any(&["const", "static", "async", "move"]) {
            self.bump();
        }
        let r = self.at_any(&["|", "||"]);
        self.c.reset(m);
        r
    }

    /// Parses an item. The inner `Err` returns the attributes if none starts here.
    #[allow(clippy::type_complexity)]
    fn item(&mut self, s: u32, attrs: Vec<NodeId>) -> R<Result<NodeId, Vec<NodeId>>> {
        if !self.at_item() {
            // Item-position macro call.
            if self.at_path() && !self.at_any(&["<", "<<"]) {
                let m = self.c.mark();
                let ms = self.start();
                let path = self.path(true)?;
                if self.eat("!") {
                    let ident = if self.is_name() { Some(self.name()?) } else { None };
                    let (tokens, delim) = self.token_tree()?;
                    if delim != "{}" {
                        self.expect(";")?;
                    }
                    let mac = node!(self, Macro, ms, { path: path, delimiter: delim, tokens: tokens });
                    return Ok(Ok(node!(self, ItemMacro, s, { attrs: attrs, name: Opt(ident), mac: mac })));
                }
                self.c.reset(m);
            }
            return Ok(Err(attrs));
        }
        self.nest(|p| p.item_inner(s, attrs)).map(Ok)
    }

    fn item_inner(&mut self, s: u32, attrs: Vec<NodeId>) -> R<NodeId> {
        let vis = self.visibility()?;
        let mut q = FnQualifiers::default();
        if self.at("default") && self.peek().0 != "!" && self.peek().0 != "::" {
            self.bump();
            q.default = true;
        } else if self.at("final") && matches!(self.peek().0, "fn" | "const" | "async" | "unsafe" | "extern") {
            self.bump();
            q.is_final = true;
        } else if self.at("impl") && self.peek().0 == "(" {
            let m = self.c.mark();
            match self.impl_restriction() {
                Ok(path) if self.at_any(&["trait", "unsafe", "const", "auto"]) => q.restriction = Some(path),
                _ => self.c.reset(m),
            }
        }
        match self.text() {
            "mod" => return self.item_mod(s, attrs, vis, false),
            "unsafe" if self.peek().0 == "mod" => {
                self.bump();
                return self.item_mod(s, attrs, vis, true);
            }
            "use" => {
                self.bump();
                let tree = self.use_tree()?;
                self.expect(";")?;
                return Ok(node!(self, ItemUse, s, { attrs: attrs, vis: vis, tree: tree }));
            }
            "extern" if self.peek().0 == "crate" => {
                self.bump();
                self.bump();
                let t = self.c.tok;
                if !self.eat("self") {
                    self.name()?;
                }
                let rename = if self.eat("as") { Some(self.name_or_underscore()?) } else { None };
                self.expect(";")?;
                return Ok(node!(self, ItemExternCrate, s, { attrs: attrs, vis: vis, name: Span::new(t.start, t.end), rename: rename }));
            }
            "struct" | "union" if self.peek().0 != "!" => return self.item_struct(s, attrs, vis),
            "enum" => return self.item_enum(s, attrs, vis),
            "type" => return self.item_type(s, attrs, vis, q.default),
            "macro_rules" => {
                let ms = self.start();
                let path = self.path(true)?;
                self.expect("!")?;
                let name = self.name()?;
                let (tokens, delim) = self.token_tree()?;
                if delim != "{}" {
                    self.expect(";")?;
                }
                let mac = node!(self, Macro, ms, { path: path, delimiter: delim, tokens: tokens });
                return Ok(node!(self, ItemMacro, s, { attrs: attrs, name: name, mac: mac }));
            }
            "macro" => {
                self.bump();
                let name = self.name()?;
                let args = if self.at("(") { Some(self.token_tree()?.0) } else { None };
                let body = self.token_tree()?.0;
                return Ok(node!(self, ItemMacro2, s, { attrs: attrs, vis: vis, name: name, args: args, body: body }));
            }
            "static" => return self.item_static(s, attrs, vis, false, false),
            "const" if !matches!(self.peek().0, "fn" | "unsafe" | "async" | "extern" | "trait" | "impl" | "safe") => {
                self.bump();
                let name = self.name_or_underscore()?;
                let generics = self.generics()?;
                let ty = if self.eat(":") { Some(self.ty()?) } else { None };
                let value = if self.eat("=") { Some(self.structs(true, Self::expr)?) } else { None };
                let wh = self.where_clause()?;
                self.expect(";")?;
                return Ok(node!(self, ItemConst, s, {
                    attrs: attrs, vis: vis, default: Opt(q.default), final: Opt(q.is_final), name: name, generics: Opt(generics), ty: Opt(ty), value: value, whereClause: Opt(wh) }));
            }
            _ => {}
        }
        // Qualifiers, then `fn`, `trait`, `impl` or an extern block.
        q.is_const = self.eat("const");
        q.is_async = self.eat("async");
        if self.at("safe") {
            self.bump();
            q.safe = true;
        }
        q.is_unsafe = self.eat("unsafe");
        match self.text() {
            "static" => return self.item_static(s, attrs, vis, q.is_unsafe, q.safe),
            "auto" | "trait" => return self.item_trait(s, attrs, vis, q),
            "impl" => return self.item_impl(s, attrs, vis, q),
            _ => {}
        }
        if self.at("extern") {
            let abi = self.abi()?;
            if self.eat("{") {
                let inner = self.inner_attrs()?;
                let items = self.items(false);
                self.expect("}")?;
                let attrs = [attrs, inner].concat();
                return Ok(node!(self, ItemForeignMod, s, { attrs: attrs, unsafe: q.is_unsafe, abi: abi, items: items }));
            }
            q.abi = Some(abi);
        }
        self.item_fn(s, attrs, vis, q)
    }

    fn impl_restriction(&mut self) -> R<NodeId> {
        self.expect("impl")?;
        self.expect("(")?;
        self.eat("in");
        let path = self.simple_path()?;
        self.expect(")")?;
        Ok(path)
    }

    fn item_mod(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, is_unsafe: bool) -> R<NodeId> {
        self.bump();
        let name = self.name()?;
        if self.eat(";") {
            return Ok(node!(self, ItemMod, s, { attrs: attrs, vis: vis, unsafe: Opt(is_unsafe), name: name, items: None::<NodeId> }));
        }
        self.expect("{")?;
        let attrs = [attrs, self.inner_attrs()?].concat();
        let items = self.items(false);
        self.expect("}")?;
        Ok(node!(self, ItemMod, s, { attrs: attrs, vis: vis, unsafe: Opt(is_unsafe), name: name, items: items }))
    }

    fn name_or_underscore(&mut self) -> R<Span> {
        if self.at("_") {
            let t = self.bump();
            return Ok(Span::new(t.start, t.end));
        }
        self.name()
    }

    fn use_tree(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let leading = p.eat("::");
            let mut prefix = p.c.ast.list();
            loop {
                if p.at("*") {
                    p.bump();
                    return Ok(node!(p, UseGlob, s, { leadingColon: Opt(leading), prefix: prefix }));
                }
                if p.eat("{") {
                    let items = p.list("}", Self::use_tree)?;
                    return Ok(node!(p, UseGroup, s, { leadingColon: Opt(leading), prefix: prefix, items: items }));
                }
                let t = p.c.tok;
                if p.at_any(&["self", "super", "crate"]) {
                    p.bump();
                } else {
                    p.name()?;
                }
                let sp = Span::new(t.start, t.end);
                if !p.eat("::") {
                    let rename = if p.eat("as") { Some(p.name_or_underscore()?) } else { None };
                    return Ok(node!(p, UseName, s, { leadingColon: Opt(leading), prefix: prefix, name: sp, rename: rename }));
                }
                let id = p.c.ast.push(K::Ident, t.start, t.end, &[(name!("name"), Raw::Text(sp))]);
                prefix.push(id);
            }
        })
    }

    fn fields_named(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        let v = self.list("}", |p| {
            let fs = p.start();
            let attrs = p.attrs()?;
            let vis = p.visibility()?;
            let is_unsafe = p.eat("unsafe");
            let name = p.name()?;
            p.expect(":")?;
            let ty = p.ty()?;
            let default = if p.eat("=") { Some(p.structs(true, Self::expr)?) } else { None };
            Ok(node!(p, Field, fs, { attrs: attrs, vis: vis, unsafe: Opt(is_unsafe), name: name, ty: ty, default: Opt(default) }))
        })?;
        Ok(node!(self, FieldsNamed, s, { fields: v }))
    }

    fn fields_unnamed(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("(")?;
        let v = self.list(")", |p| {
            let fs = p.start();
            let attrs = p.attrs()?;
            let vis = p.visibility()?;
            let ty = p.ty()?;
            Ok(node!(p, Field, fs, { attrs: attrs, vis: vis, name: None::<Span>, ty: ty }))
        })?;
        Ok(node!(self, FieldsUnnamed, s, { fields: v }))
    }

    fn item_struct(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>) -> R<NodeId> {
        let is_union = self.at("union");
        self.bump();
        let name = self.name()?;
        let generics = self.generics()?;
        let mut wh = self.where_clause()?;
        let mut fields = None;
        if self.at("{") {
            fields = Some(self.fields_named()?);
        } else {
            if self.at("(") {
                fields = Some(self.fields_unnamed()?);
                if wh.is_empty() {
                    wh = self.where_clause()?;
                }
            }
            self.expect(";")?;
        }
        Ok(if is_union {
            node!(self, ItemUnion, s, { attrs: attrs, vis: vis, name: name, generics: generics, whereClause: Opt(wh), fields: fields })
        } else {
            node!(self, ItemStruct, s, { attrs: attrs, vis: vis, name: name, generics: generics, whereClause: Opt(wh), fields: fields })
        })
    }

    fn item_enum(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>) -> R<NodeId> {
        self.bump();
        let name = self.name()?;
        let generics = self.generics()?;
        let wh = self.where_clause()?;
        self.expect("{")?;
        let variants = self.list("}", |p| {
            let vs = p.start();
            let attrs = p.attrs()?;
            let _ = p.visibility()?;
            let name = p.name()?;
            let fields = if p.at("{") {
                Some(p.fields_named()?)
            } else if p.at("(") {
                Some(p.fields_unnamed()?)
            } else {
                None
            };
            let disc = if p.eat("=") { Some(p.structs(true, Self::expr)?) } else { None };
            Ok(node!(p, Variant, vs, { attrs: attrs, name: name, fields: fields, discriminant: disc }))
        })?;
        Ok(node!(self, ItemEnum, s, { attrs: attrs, vis: vis, name: name, generics: generics, whereClause: Opt(wh), variants: variants }))
    }

    fn item_type(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, default: bool) -> R<NodeId> {
        self.bump();
        let name = self.name()?;
        let generics = self.generics()?;
        let bounds = if self.eat(":") { self.bounds()? } else { Vec::new() };
        let mut wh = self.where_clause()?;
        let ty = if self.eat("=") { Some(self.ty()?) } else { None };
        wh.extend(self.where_clause()?);
        self.expect(";")?;
        Ok(node!(self, ItemType, s, {
            attrs: attrs, vis: vis, default: Opt(default), name: name, generics: generics, bounds: Opt(bounds), whereClause: Opt(wh), ty: ty }))
    }

    fn item_static(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, is_unsafe: bool, safe: bool) -> R<NodeId> {
        self.bump();
        let m = self.eat("mut");
        let name = self.name()?;
        self.expect(":")?;
        let ty = self.ty()?;
        let value = if self.eat("=") { Some(self.structs(true, Self::expr)?) } else { None };
        self.expect(";")?;
        Ok(node!(self, ItemStatic, s, {
            attrs: attrs, vis: vis, unsafe: Opt(is_unsafe), safe: Opt(safe), mutable: m, name: name, ty: ty, value: value }))
    }

    fn item_trait(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, q: FnQualifiers) -> R<NodeId> {
        let auto = self.eat("auto");
        self.expect("trait")?;
        let name = self.name()?;
        let generics = self.generics()?;
        if self.eat("=") {
            let bounds = self.bounds()?;
            let wh = self.where_clause()?;
            self.expect(";")?;
            return Ok(node!(self, ItemTraitAlias, s, {
                attrs: attrs, vis: vis, name: name, generics: generics, bounds: bounds, whereClause: Opt(wh) }));
        }
        let supers = if self.eat(":") { self.bounds()? } else { Vec::new() };
        let wh = self.where_clause()?;
        self.expect("{")?;
        let attrs = [attrs, self.inner_attrs()?].concat();
        let saved = std::mem::replace(&mut self.in_trait, true);
        let items = self.items(false);
        self.in_trait = saved;
        self.expect("}")?;
        Ok(node!(self, ItemTrait, s, {
            attrs: attrs, vis: vis, restriction: Opt(q.restriction), const: Opt(q.is_const), unsafe: q.is_unsafe, auto: Opt(auto), name: name, generics: generics,
            supertraits: supers, whereClause: Opt(wh), items: items }))
    }

    fn item_impl(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, q: FnQualifiers) -> R<NodeId> {
        self.bump();
        // `impl<T>` has generics, `impl <T as X>::Y` does not.
        let (n, t) = self.peek();
        let generic = self.at("<")
            && (matches!(n, ">" | "#" | "const") || t.kind == Tk::Lifetime || {
                let m = self.c.mark();
                self.bump();
                let r = self.is_name() && matches!(self.peek().0, "," | ":" | "=" | ">");
                self.c.reset(m);
                r
            });
        let generics = if generic { self.generics()? } else { Vec::new() };
        let is_const = q.is_const || self.eat("const");
        let negative = self.at("!")
            && {
                let n = self.peek().0;
                n != "{" && n != "for"
            }
            && self.eat("!");
        let mut ty = self.ty()?;
        let mut of = None;
        if self.eat("for") {
            of = Some(ty);
            ty = self.ty()?;
        }
        let wh = self.where_clause()?;
        self.expect("{")?;
        let attrs = [attrs, self.inner_attrs()?].concat();
        let items = self.items(false);
        self.expect("}")?;
        Ok(node!(self, ItemImpl, s, {
            attrs: attrs, vis: Opt(vis), default: Opt(q.default), const: Opt(is_const), unsafe: q.is_unsafe, generics: generics,
            negative: Opt(negative), trait: of, selfTy: ty, whereClause: Opt(wh), items: items }))
    }

    fn item_fn(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, q: FnQualifiers) -> R<NodeId> {
        // Functions inside this one are not in the trait.
        let in_trait = std::mem::take(&mut self.in_trait);
        let r = self.item_fn_inner(s, attrs, vis, q, in_trait);
        self.in_trait = in_trait;
        r
    }

    fn item_fn_inner(&mut self, s: u32, attrs: Vec<NodeId>, vis: Option<NodeId>, q: FnQualifiers, in_trait: bool) -> R<NodeId> {
        self.expect("fn")?;
        let name = self.name()?;
        let generics = self.generics()?;
        self.expect("(")?;
        let inputs = self.list(")", |p| p.fn_arg(in_trait))?;
        let output = if self.eat("->") { Some(self.ty()?) } else { None };
        let wh = self.where_clause()?;
        let mut attrs = attrs;
        let body = if self.eat(";") {
            None
        } else {
            let bs = self.start();
            self.expect("{")?;
            attrs.extend(self.inner_attrs()?);
            Some(self.block_rest(bs)?)
        };
        Ok(node!(self, ItemFn, s, {
            attrs: attrs, vis: vis, default: Opt(q.default), final: Opt(q.is_final), const: q.is_const, async: q.is_async, unsafe: q.is_unsafe,
            safe: Opt(q.safe), abi: q.abi, name: name, generics: generics, inputs: inputs, output: output, whereClause: Opt(wh), body: body }))
    }

    fn fn_arg(&mut self, in_trait: bool) -> R<NodeId> {
        let s = self.start();
        let attrs = self.attrs()?;
        // `self`, `mut self`, `&self`, `&'a mut self`, `self: T`.
        let m = self.c.mark();
        let reference = self.eat("&");
        let lt = if reference && self.is(Tk::Lifetime) { Some(self.lifetime()) } else { None };
        let mutable = self.eat("mut");
        if self.at("self") && self.peek().0 != "::" {
            self.bump();
            let ty = if self.eat(":") { Some(self.ty()?) } else { None };
            return Ok(node!(self, Receiver, s, { attrs: Opt(attrs), reference: reference, lifetime: Opt(lt), mutable: mutable, ty: ty }));
        }
        self.c.reset(m);
        if self.eat("...") {
            return Ok(node!(self, Variadic, s, { attrs: Opt(attrs) }));
        }
        // 2015-edition trait methods may omit the pattern: `fn f(u8);`.
        let m = self.c.mark();
        let pat = self.pattern_no_or();
        if pat.is_ok() && self.eat(":") {
            if self.eat("...") {
                return Ok(node!(self, Variadic, s, { attrs: Opt(attrs), pat: pat? }));
            }
            let ty = self.ty()?;
            return Ok(node!(self, FnArg, s, { attrs: Opt(attrs), pat: pat?, ty: ty }));
        }
        if !in_trait {
            pat?;
            return self.fail(format!("Expected `:` and a type but found {}", self.found()));
        }
        self.c.reset(m);
        let ty = self.ty()?;
        if !self.at_any(&[",", ")"]) {
            return self.fail(format!("Expected `:` and a type but found {}", self.found()));
        }
        Ok(node!(self, FnArg, s, { attrs: Opt(attrs), pat: None::<NodeId>, ty: ty }))
    }

    // ---- patterns -----------------------------------------------------------------------------------

    fn pattern(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let lead = p.eat("|");
            let first = p.pattern_no_or()?;
            if !p.at("|") {
                return Ok(if lead { node!(p, PatOr, s, { cases: vec![first] }) } else { first });
            }
            let mut v = p.c.ast.list_of(first);
            while p.eat("|") {
                v.push(p.pattern_no_or()?);
            }
            Ok(node!(p, PatOr, s, { cases: v }))
        })
    }

    fn pattern_no_or(&mut self) -> R<NodeId> {
        self.nest(Self::pattern_inner)
    }

    fn pattern_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_split("&") {
            self.bump();
            let m = self.eat("mut");
            let p = self.pattern_no_or()?;
            return Ok(node!(self, PatReference, s, { mutable: m, pat: p }));
        }
        match self.text() {
            "_" => {
                self.bump();
                return Ok(node!(self, PatWild, s, {}));
            }
            ".." => {
                self.bump();
                if self.at_range_end() {
                    let hi = self.range_bound()?;
                    return Ok(node!(self, PatRange, s, { lower: None::<NodeId>, limits: "..", upper: hi }));
                }
                return Ok(node!(self, PatRest, s, {}));
            }
            "..=" => {
                self.bump();
                let hi = self.range_bound()?;
                return Ok(node!(self, PatRange, s, { lower: None::<NodeId>, limits: "..=", upper: hi }));
            }
            "(" => {
                self.bump();
                let (mut v, mut comma) = (self.c.ast.list(), false);
                while !self.at(")") {
                    v.push(self.pattern()?);
                    comma = self.eat(",");
                    if !comma {
                        break;
                    }
                }
                self.expect(")")?;
                if v.len() == 1 && !comma && self.c.ast.kind(v[0]) != K::PatRest {
                    return Ok(node!(self, PatParen, s, { pat: v[0] }));
                }
                return Ok(node!(self, PatTuple, s, { elems: v }));
            }
            "[" => {
                self.bump();
                let v = self.list("]", Self::pattern)?;
                return Ok(node!(self, PatSlice, s, { elems: v }));
            }
            "box" => {
                self.bump();
                let p = self.pattern_no_or()?;
                return Ok(node!(self, PatBox, s, { pat: p }));
            }
            "ref" | "mut" => return self.binding(),
            _ => {}
        }
        if self.is_name() && !matches!(self.peek().0, "::" | "(" | "{" | "!" | ".." | "..=" | "...") {
            return self.binding();
        }
        let lo = self.range_bound()?;
        if self.at_any(&["..", "..=", "..."]) {
            let limits = if self.at("..") {
                ".."
            } else if self.at("..=") {
                "..="
            } else {
                "..."
            };
            self.bump();
            let hi = if self.at_range_end() { Some(self.range_bound()?) } else { None };
            return Ok(node!(self, PatRange, s, { lower: lo, limits: limits, upper: hi }));
        }
        if self.c.ast.kind(lo) != K::ExprPath {
            return Ok(match self.c.ast.kind(lo) {
                K::ExprMacro => {
                    let mac = self.c.ast.raw_node(lo, name!("mac"));
                    node!(self, PatMacro, s, { mac: mac })
                }
                K::ExprConst => node!(self, PatConst, s, { block: lo }),
                _ => node!(self, PatLit, s, { expr: lo }),
            });
        }
        let path = self.c.ast.raw_node(lo, name!("path")).unwrap();
        if self.eat("(") {
            let v = self.list(")", Self::pattern)?;
            return Ok(node!(self, PatTupleStruct, s, { path: path, elems: v }));
        }
        if self.eat("{") {
            let mut rest = false;
            let mut fields = self.c.ast.list();
            while !self.at("}") {
                let fs = self.start();
                let attrs = self.attrs()?;
                if self.eat("..") {
                    rest = true;
                    break;
                }
                let named = (self.is_name() || self.is(Tk::Num)) && self.peek().0 == ":";
                if named {
                    let t = self.bump();
                    self.bump();
                    let p = self.pattern()?;
                    fields.push(
                        node!(self, FieldPat, fs, { attrs: Opt(attrs), member: Span::new(t.start, t.end), shorthand: false, pat: p }),
                    );
                } else {
                    self.eat("box");
                    let p = self.binding()?;
                    let member = self.c.ast.raw(p, name!("name")).unwrap();
                    fields.push(node!(self, FieldPat, fs, { attrs: Opt(attrs), member: member, shorthand: true, pat: p }));
                }
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
            return Ok(node!(self, PatStruct, s, { path: path, fields: fields, rest: rest }));
        }
        Ok(node!(self, PatPath, s, { path: path }))
    }

    fn binding(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut mutable = self.eat("mut");
        let by_ref = self.eat("ref");
        mutable |= by_ref && self.eat("mut");
        let name = self.name()?;
        let sub = if self.eat("@") { Some(self.pattern_no_or()?) } else { None };
        Ok(node!(self, PatIdent, s, { byRef: by_ref, mutable: mutable, name: name, subpat: sub }))
    }

    fn at_range_end(&mut self) -> bool {
        matches!(self.c.tok.kind, Tk::Num | Tk::Char | Tk::Str)
            || self.at("-")
            || self.at_path()
            || (self.at("const") && self.peek().0 == "{")
    }

    /// A literal, path, macro or const block, as allowed in patterns.
    fn range_bound(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("-") {
            self.bump();
            let e = self.literal()?;
            return Ok(node!(self, ExprUnary, s, { op: "-", expr: e }));
        }
        if matches!(self.c.tok.kind, Tk::Num | Tk::Char | Tk::Str) || self.at_any(&["true", "false"]) {
            return self.literal();
        }
        if self.at("const") && self.peek().0 == "{" {
            self.bump();
            let b = self.block()?;
            return Ok(node!(self, ExprConst, s, { block: b }));
        }
        if !self.at_path() {
            return self.fail(format!("Expected a pattern but found {}", self.found()));
        }
        let path = self.path(true)?;
        if self.eat("!") {
            let (tokens, delim) = self.token_tree()?;
            let mac = node!(self, Macro, s, { path: path, delimiter: delim, tokens: tokens });
            return Ok(node!(self, ExprMacro, s, { mac: mac }));
        }
        Ok(node!(self, ExprPath, s, { path: path }))
    }

    // ---- statements ------------------------------------------------------------------------------------

    fn block(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        self.block_rest(s)
    }

    fn block_rest(&mut self, s: u32) -> R<NodeId> {
        let attrs = self.inner_attrs()?;
        let stmts = self.nest(|p| p.structs(true, |p| Ok(p.statements())))?;
        self.expect("}")?;
        Ok(node!(self, Block, s, { attrs: Opt(attrs), stmts: stmts }))
    }

    fn statements(&mut self) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.at("}") && !self.is(Tk::Eof) && !self.c.gave_up {
            if self.eat(";") {
                continue;
            }
            let (s, depth) = (self.start(), self.c.depth);
            match self.statement() {
                Ok(n) => v.push(n),
                Err(e) => {
                    self.c.depth = depth;
                    if self.recover(e) {
                        self.skip(s);
                    }
                    v.push(node!(self, Error, s, {}));
                }
            }
        }
        v
    }

    fn statement(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut attrs = self.attrs()?;
        let extended = self.at("super") && self.peek().0 == "let";
        if extended {
            self.bump();
        }
        if self.eat("let") {
            let pat = self.pattern()?;
            let ty = if self.eat(":") { Some(self.ty()?) } else { None };
            let init = if self.eat("=") { Some(self.expr()?) } else { None };
            let diverge = if init.is_some() && self.eat("else") { Some(self.block()?) } else { None };
            self.expect(";")?;
            return Ok(
                node!(self, Local, s, { attrs: Opt(attrs), super: Opt(extended), pat: pat, ty: ty, init: init, else: Opt(diverge) }),
            );
        }
        if self.at_item() {
            return match self.item(s, attrs)? {
                Ok(i) => Ok(i),
                Err(_) => self.unexpected(),
            };
        }
        let es = self.start();
        let mut e;
        if self.at_block_like() {
            e = self.block_like()?;
            // `match x {}.y` and `match x {}?` continue; anything else ends the statement.
            if self.at_any(&[".", "?"]) {
                e = self.postfix(es, e)?;
                e = self.binary_from(es, e, 0)?;
            } else {
                let semi = self.eat(";");
                return Ok(node!(self, StmtExpr, s, { attrs: Opt(std::mem::take(&mut attrs)), expr: e, semi: semi }));
            }
        } else {
            e = self.expr_from_statement()?;
        }
        let braced_macro = self.c.ast.kind(e) == K::ExprMacro && self.c.src.as_bytes()[self.c.prev_end as usize - 1] == b'}';
        let semi = self.eat(";");
        if !semi && !self.at("}") && !braced_macro {
            return self.fail(format!("Expected `;` or `}}` but found {}", self.found()));
        }
        Ok(node!(self, StmtExpr, s, { attrs: Opt(attrs), expr: e, semi: semi }))
    }

    /// An expression whose leading braced macro call would end the statement.
    fn expr_from_statement(&mut self) -> R<NodeId> {
        if self.at_path() && !self.at_any(&["<", "<<"]) {
            let m = self.c.mark();
            let s = self.start();
            let path = self.path(true)?;
            if self.at("!") && matches!(self.peek().0, "{") {
                self.bump();
                let (tokens, delim) = self.token_tree()?;
                let mac = node!(self, Macro, s, { path: path, delimiter: delim, tokens: tokens });
                let e = node!(self, ExprMacro, s, { mac: mac });
                if self.at_any(&[".", "?"]) {
                    let e = self.postfix(s, e)?;
                    return self.binary_from(s, e, 0);
                }
                return Ok(e);
            }
            self.c.reset(m);
        }
        self.expr()
    }

    // ---- expressions --------------------------------------------------------------------------------------

    fn expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let attrs = p.attrs()?;
            let s = p.start();
            let e = p.unary()?;
            let e = p.binary_from(s, e, 0)?;
            if !attrs.is_empty() {
                let list = attrs.into_raw(&mut p.c.ast);
                p.c.ast.add(e, name!("attrs"), list);
            }
            Ok(e)
        })
    }

    /// Precedence climbing: 1 assignment, 2 ranges, 3 and up binary operators.
    fn binary_from(&mut self, s: u32, first: NodeId, min: u8) -> R<NodeId> {
        let mut left = first;
        loop {
            if self.at("as") {
                self.bump();
                let ty = self.ty_no_bounds()?;
                left = node!(self, ExprCast, s, { expr: left, ty: ty });
                continue;
            }
            if !self.is(Tk::Punct) {
                return Ok(left);
            }
            let t = self.text();
            if let Some(prec) = binary_precedence(t) {
                if prec <= min {
                    return Ok(left);
                }
                let op = self.bump();
                let right = self.operand(prec)?;
                left = node!(self, ExprBinary, s, { left: left, op: Span::new(op.start, op.end), right: right });
                if prec == 5 && binary_precedence(self.text()) == Some(5) && self.is(Tk::Punct) {
                    return self.fail("Comparison operators cannot be chained");
                }
            } else if matches!(t, ".." | "..=" | "...") && min < 2 {
                let limits = if t == ".." { ".." } else { "..=" };
                self.bump();
                let hi = if self.starts_expr() { Some(self.operand(2)?) } else { None };
                if hi.is_none() && limits == "..=" {
                    return self.fail("Inclusive ranges need an upper bound");
                }
                left = node!(self, ExprRange, s, { lower: left, limits: limits, upper: hi });
            } else if t == "=" && min < 1 {
                self.bump();
                let right = self.operand(0)?;
                left = node!(self, ExprAssign, s, { left: left, right: right });
            } else if min < 1 && t.len() > 1 && t.ends_with('=') && !matches!(t, "==" | "!=" | "<=" | ">=" | "..=") {
                let op = self.bump();
                let right = self.operand(0)?;
                left = node!(self, ExprAssignOp, s, { left: left, op: Span::new(op.start, op.end), right: right });
            } else {
                return Ok(left);
            }
        }
    }

    fn operand(&mut self, min: u8) -> R<NodeId> {
        self.nest(|p| {
            p.attrs()?;
            let s = p.start();
            let e = p.unary()?;
            p.binary_from(s, e, min)
        })
    }

    fn starts_expr(&mut self) -> bool {
        match self.c.tok.kind {
            Tk::Eof => false,
            Tk::Punct => match self.text() {
                "{" => !self.no_struct,
                "(" | "[" | "&" | "&&" | "*" | "-" | "!" | "|" | "||" | "::" | "<" | "<<" | "#" | ".." => true,
                _ => false,
            },
            Tk::Word => {
                !self.c.tok.keyword
                    || self.at_any(&[
                        "self", "Self", "super", "crate", "true", "false", "if", "match", "loop", "while", "for", "unsafe", "async",
                        "move", "return", "break", "continue", "const", "static",
                    ])
            }
            _ => true,
        }
    }

    fn unary(&mut self) -> R<NodeId> {
        self.nest(Self::unary_inner)
    }

    fn unary_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["&", "&&"]) {
            self.at_split("&");
            self.bump();
            if self.at("raw") && matches!(self.peek().0, "const" | "mut") {
                self.bump();
                let m = self.eat("mut");
                if !m {
                    self.bump();
                }
                let e = self.unary()?;
                return Ok(node!(self, ExprRawAddr, s, { mutable: m, expr: e }));
            }
            let m = self.eat("mut");
            let e = self.unary()?;
            return Ok(node!(self, ExprReference, s, { mutable: m, expr: e }));
        }
        for op in ["*", "!", "-"] {
            if self.at(op) {
                self.bump();
                let e = self.unary()?;
                return Ok(node!(self, ExprUnary, s, { op: op, expr: e }));
            }
        }
        if self.at_any(&["..", "..="]) {
            let limits = if self.at("..") { ".." } else { "..=" };
            self.bump();
            let hi = if self.starts_expr() { Some(self.operand(2)?) } else { None };
            return Ok(node!(self, ExprRange, s, { lower: None::<NodeId>, limits: limits, upper: hi }));
        }
        let e = self.primary()?;
        if matches!(self.c.ast.kind(e), K::ExprClosure | K::ExprReturn | K::ExprBreak | K::ExprLet | K::ExprYield)
            && self.c.ast.span(e).end == self.c.prev_end
        {
            return Ok(e);
        }
        self.postfix(s, e)
    }

    fn postfix(&mut self, s: u32, first: NodeId) -> R<NodeId> {
        let mut e = first;
        while self.is(Tk::Punct) {
            match self.text() {
                "?" => {
                    self.bump();
                    e = node!(self, ExprTry, s, { expr: e });
                }
                "(" => {
                    self.bump();
                    let args = self.structs(true, |p| p.list(")", Self::expr))?;
                    e = node!(self, ExprCall, s, { func: e, args: args });
                }
                "[" => {
                    self.bump();
                    let i = self.structs(true, Self::expr)?;
                    self.expect("]")?;
                    e = node!(self, ExprIndex, s, { expr: e, index: i });
                }
                "." => {
                    self.bump();
                    if self.is(Tk::Num) {
                        // `x.0.1` lexes as the float `0.1`.
                        if let Some(dot) = self.text().find('.') {
                            self.split(dot as u32);
                        }
                        if !self.text().bytes().all(|b| b.is_ascii_digit()) {
                            return self.fail("Invalid tuple index");
                        }
                        let t = self.bump();
                        e = node!(self, ExprField, s, { base: e, member: Span::new(t.start, t.end) });
                    } else if self.eat("await") {
                        e = node!(self, ExprAwait, s, { base: e });
                    } else {
                        let name = self.name()?;
                        let turbofish = if self.at("::") {
                            self.bump();
                            Some(self.angle_args()?)
                        } else {
                            None
                        };
                        if self.eat("(") {
                            let args = self.structs(true, |p| p.list(")", Self::expr))?;
                            e = node!(self, ExprMethodCall, s, { receiver: e, method: name, turbofish: Opt(turbofish), args: args });
                        } else if turbofish.is_some() {
                            return self.expect("(").map(|_| e);
                        } else {
                            e = node!(self, ExprField, s, { base: e, member: name });
                        }
                    }
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn at_block_like(&mut self) -> bool {
        if self.is(Tk::Lifetime) {
            return self.peek().0 == ":";
        }
        match self.text() {
            "{" | "if" | "match" | "loop" | "while" | "for" => !(self.at("for") && self.peek().0 == "<"),
            "unsafe" | "const" => self.peek().0 == "{",
            "try" => self.peek().0 == "{" && self.is(Tk::Word),
            "async" => match self.peek().0 {
                "{" => true,
                "move" => {
                    let m = self.c.mark();
                    self.bump();
                    let r = self.peek().0 == "{";
                    self.c.reset(m);
                    r
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn block_expr(&mut self, s: u32) -> R<NodeId> {
        let b = self.block()?;
        Ok(node!(self, ExprBlock, s, { block: b }))
    }

    /// Expressions that end in a block and can stand as statements.
    fn block_like(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut label = None;
        if self.is(Tk::Lifetime) {
            label = Some(self.lifetime());
            self.expect(":")?;
        }
        let label = Opt(label);
        match self.text() {
            "{" => {
                let b = self.block()?;
                Ok(node!(self, ExprBlock, s, { label: label, block: b }))
            }
            "if" => self.if_expr(),
            "match" => {
                self.bump();
                let e = self.structs(false, Self::expr)?;
                self.expect("{")?;
                let attrs = self.inner_attrs()?;
                let arms = self.nest(|p| p.structs(true, Self::match_arms))?;
                Ok(node!(self, ExprMatch, s, { attrs: Opt(attrs), expr: e, arms: arms }))
            }
            "loop" => {
                self.bump();
                let b = self.block()?;
                Ok(node!(self, ExprLoop, s, { label: label, body: b }))
            }
            "while" => {
                self.bump();
                let cond = self.structs(false, Self::expr)?;
                let b = self.block()?;
                Ok(node!(self, ExprWhile, s, { label: label, cond: cond, body: b }))
            }
            "for" => {
                self.bump();
                let pat = self.pattern()?;
                self.expect("in")?;
                let e = self.structs(false, Self::expr)?;
                let b = self.block()?;
                Ok(node!(self, ExprForLoop, s, { label: label, pat: pat, expr: e, body: b }))
            }
            "unsafe" => {
                self.bump();
                let b = self.block()?;
                Ok(node!(self, ExprUnsafe, s, { block: b }))
            }
            "const" => {
                self.bump();
                let b = self.block()?;
                Ok(node!(self, ExprConst, s, { block: b }))
            }
            "try" => {
                self.bump();
                let b = self.block()?;
                Ok(node!(self, ExprTryBlock, s, { block: b }))
            }
            "async" => {
                self.bump();
                let mv = self.eat("move");
                let b = self.block()?;
                Ok(node!(self, ExprAsync, s, { move: mv, block: b }))
            }
            _ => self.fail(format!("Expected a loop or block after the label but found {}", self.found())),
        }
    }

    fn if_expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.bump();
            let cond = p.structs(false, Self::expr)?;
            let then = p.block()?;
            let alt = if p.eat("else") {
                let bs = p.start();
                Some(if p.at("if") { p.if_expr()? } else { p.block_expr(bs)? })
            } else {
                None
            };
            Ok(node!(p, ExprIf, s, { cond: cond, then: then, else: alt }))
        })
    }

    fn match_arms(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while !self.at("}") {
            let s = self.start();
            let attrs = self.attrs()?;
            let pat = self.pattern()?;
            let guard = if self.eat("if") { Some(self.expr()?) } else { None };
            self.expect("=>")?;
            let bs = self.start();
            // A block body ends the arm, unless a method call or `?` follows it.
            let (body, block) = if self.at("{") {
                let b = self.block_expr(bs)?;
                if self.at_any(&[".", "?"]) {
                    let e = self.postfix(bs, b)?;
                    (self.binary_from(bs, e, 0)?, false)
                } else {
                    (b, true)
                }
            } else {
                let like = self.at_block_like();
                let b = self.expr()?;
                (b, like)
            };
            v.push(node!(self, Arm, s, { attrs: Opt(attrs), pat: pat, guard: guard, body: body }));
            if !self.eat(",") && !self.at("}") && !block {
                return self.fail(format!("Expected `,` or `}}` but found {}", self.found()));
            }
        }
        self.bump();
        Ok(v)
    }

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_block_like() {
            return self.block_like();
        }
        match self.c.tok.kind {
            Tk::Num | Tk::Str | Tk::Char => return self.literal(),
            Tk::Punct => match self.text() {
                "(" => {
                    self.bump();
                    return self.structs(true, |p| {
                        let (mut v, mut comma) = (p.c.ast.list(), false);
                        while !p.at(")") {
                            v.push(p.expr()?);
                            comma = p.eat(",");
                            if !comma {
                                break;
                            }
                        }
                        p.expect(")")?;
                        if v.len() == 1 && !comma {
                            return Ok(node!(p, ExprParen, s, { expr: v[0] }));
                        }
                        Ok(node!(p, ExprTuple, s, { elems: v }))
                    });
                }
                "[" => {
                    self.bump();
                    return self.structs(true, |p| {
                        if p.eat("]") {
                            return Ok(node!(p, ExprArray, s, { elems: Vec::<NodeId>::new() }));
                        }
                        let first = p.expr()?;
                        if p.eat(";") {
                            let len = p.expr()?;
                            p.expect("]")?;
                            return Ok(node!(p, ExprRepeat, s, { expr: first, len: len }));
                        }
                        let mut v = p.c.ast.list_of(first);
                        if p.eat(",") {
                            v.extend(p.list("]", Self::expr)?);
                        } else {
                            p.expect("]")?;
                        }
                        Ok(node!(p, ExprArray, s, { elems: v }))
                    });
                }
                "|" | "||" => return self.closure(),
                _ => {}
            },
            Tk::Word => match self.text() {
                "true" | "false" => return self.literal(),
                "_" => {
                    self.bump();
                    return Ok(node!(self, ExprInfer, s, {}));
                }
                "move" | "static" | "async" | "for" | "const" => return self.closure(),
                "let" => {
                    self.bump();
                    let pat = self.pattern()?;
                    self.expect("=")?;
                    // The scrutinee stops before `&&` and `||`.
                    let e = self.structs(false, |p| p.operand(4))?;
                    return Ok(node!(self, ExprLet, s, { pat: pat, expr: e }));
                }
                "return" => {
                    self.bump();
                    let e = if self.starts_expr() { Some(self.expr()?) } else { None };
                    return Ok(node!(self, ExprReturn, s, { expr: e }));
                }
                "yield" => {
                    self.bump();
                    let e = if self.starts_expr() { Some(self.expr()?) } else { None };
                    return Ok(node!(self, ExprYield, s, { expr: e }));
                }
                "break" => {
                    self.bump();
                    let label = if self.is(Tk::Lifetime) && self.peek().0 != ":" { Some(self.lifetime()) } else { None };
                    let e = if self.starts_expr() { Some(self.expr()?) } else { None };
                    return Ok(node!(self, ExprBreak, s, { label: label, expr: e }));
                }
                "continue" => {
                    self.bump();
                    let label = if self.is(Tk::Lifetime) { Some(self.lifetime()) } else { None };
                    return Ok(node!(self, ExprContinue, s, { label: label }));
                }
                _ => {}
            },
            _ => {}
        }
        if !self.at_path() {
            return self.fail(format!("Expected an expression but found {}", self.found()));
        }
        let path = self.path(true)?;
        if self.at("!") && matches!(self.peek().0, "(" | "[" | "{") {
            self.bump();
            let (tokens, delim) = self.token_tree()?;
            let mac = node!(self, Macro, s, { path: path, delimiter: delim, tokens: tokens });
            return Ok(node!(self, ExprMacro, s, { mac: mac }));
        }
        if self.at("{") && !self.no_struct {
            return self.struct_expr(s, path);
        }
        Ok(node!(self, ExprPath, s, { path: path }))
    }

    fn struct_expr(&mut self, s: u32, path: NodeId) -> R<NodeId> {
        self.bump();
        let (mut fields, mut rest, mut dots) = (self.c.ast.list(), None, false);
        while !self.at("}") {
            let fs = self.start();
            let attrs = self.attrs()?;
            if self.eat("..") {
                dots = true;
                if !self.at("}") {
                    rest = Some(self.expr()?);
                }
                break;
            }
            let t = self.c.tok;
            if self.is(Tk::Num) {
                self.bump();
            } else {
                self.name()?;
            }
            let member = Span::new(t.start, t.end);
            let shorthand = !self.at(":");
            if shorthand && t.kind == Tk::Num {
                return self.expect(":").map(|_| path);
            }
            let value = if self.eat(":") {
                self.expr()?
            } else {
                // Attributes belong to the field, not to its value.
                let seg = node!(self, PathSegment, t.start, { name: member });
                let p = node!(self, Path, t.start, { segments: vec![seg] });
                node!(self, ExprPath, t.start, { path: p })
            };
            fields.push(node!(self, FieldValue, fs, { attrs: Opt(attrs), member: member, shorthand: shorthand, expr: value }));
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        Ok(node!(self, ExprStruct, s, { path: path, fields: fields, dots: Opt(dots), rest: rest }))
    }

    fn closure(&mut self) -> R<NodeId> {
        let s = self.start();
        let lifetimes = self.for_lifetimes()?;
        let is_const = self.eat("const");
        let is_static = self.eat("static");
        let is_async = self.eat("async");
        let mv = self.eat("move");
        let mut inputs = self.c.ast.list();
        if !self.eat("||") {
            self.expect("|")?;
            while !self.at("|") {
                let ps = self.start();
                let attrs = self.attrs()?;
                let pat = self.pattern_no_or()?;
                let ty = if self.eat(":") { Some(self.ty()?) } else { None };
                inputs.push(node!(self, ClosureParam, ps, { attrs: Opt(attrs), pat: pat, ty: ty }));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("|")?;
        }
        let output = if self.eat("->") { Some(self.ty_no_bounds()?) } else { None };
        let bs = self.start();
        let body = if output.is_some() { self.block_expr(bs)? } else { self.expr()? };
        Ok(node!(self, ExprClosure, s, {
            lifetimes: Opt(lifetimes), const: Opt(is_const), static: Opt(is_static), async: is_async, move: mv, inputs: inputs,
            output: output, body: body }))
    }

    fn literal(&mut self) -> R<NodeId> {
        let t = self.bump();
        let raw = Span::new(t.start, t.end);
        let text = self.c.slice(t.start, t.end);
        let bad = |message: &'static str| Err(Box::new(Diagnostic { message: message.into(), span: raw }));
        Ok(match t.kind {
            Tk::Word if matches!(text, "true" | "false") => node!(self, LitBool, t.start, { value: text == "true" }),
            Tk::Num => {
                if let Some(v) = small_int(text) {
                    return Ok(node!(self, LitInt, t.start, { value: v, suffix: String::new(), raw: raw }));
                }
                let clean = text.replace('_', "");
                let radix = match clean.get(..2) {
                    Some("0x") => 16,
                    Some("0o") => 8,
                    Some("0b") => 2,
                    _ => 10,
                };
                if radix != 10 {
                    let body = &clean[2..];
                    let n = body.find(|c: char| !c.is_digit(radix)).unwrap_or(body.len());
                    let v = body[..n].chars().fold(0.0, |a, c| a * radix as f64 + f64::from(c.to_digit(radix).unwrap()));
                    let suffix = body[n..].to_owned();
                    if !is_int_suffix(&suffix) {
                        return bad("Invalid suffix for this number");
                    }
                    return Ok(node!(self, LitInt, t.start, { value: v, suffix: suffix, raw: raw }));
                }
                let n = clean
                    .char_indices()
                    .find(|&(i, c)| {
                        let after = clean[i + c.len_utf8()..].trim_start_matches(['+', '-']);
                        let exponent = matches!(c, 'e' | 'E') && after.starts_with(|c: char| c.is_ascii_digit());
                        !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-') || exponent)
                    })
                    .map_or(clean.len(), |x| x.0);
                let (num, suffix) = clean.split_at(n);
                let Ok(v) = num.parse::<f64>() else { return bad("Invalid number literal") };
                let fraction = num.contains(['.', 'e', 'E']);
                let float = fraction || matches!(suffix, "f16" | "f32" | "f64" | "f128");
                if !(matches!(suffix, "" | "f16" | "f32" | "f64" | "f128") || (!fraction && is_int_suffix(suffix))) {
                    return bad("Invalid suffix for this number");
                }
                if !float && num.parse::<u128>().is_err() {
                    return bad("This number is too large");
                }
                let suffix = suffix.to_owned();
                if float {
                    node!(self, LitFloat, t.start, { value: v, suffix: suffix, raw: raw })
                } else {
                    node!(self, LitInt, t.start, { value: v, suffix: suffix, raw: raw })
                }
            }
            Tk::Char => {
                let byte = text.starts_with('b');
                let end = text.rfind('\'').unwrap();
                let Some(v) = unescape(&text[1 + usize::from(byte)..end], if byte { "b" } else { "" }) else {
                    return bad("Invalid escape sequence");
                };
                if end + 1 != text.len() {
                    return bad("Character literals have no suffix");
                }
                if byte && !text.is_ascii() {
                    return bad("Byte literals can only contain ASCII");
                }
                if matches!(&text[1 + usize::from(byte)..end], "\t" | "\n" | "\r" | "'") {
                    return bad("This character must be escaped");
                }
                if v.chars().count() != 1 {
                    return bad("Character literals must contain exactly one character");
                }
                if byte {
                    node!(self, LitByte, t.start, { value: v, raw: raw })
                } else {
                    node!(self, LitChar, t.start, { value: v, raw: raw })
                }
            }
            Tk::Str => {
                let q = text.find('"').unwrap();
                let (prefix, end) = (&text[..q], text.rfind('"').unwrap());
                let body = &text[q + 1..end];
                let is_raw = prefix.contains('r');
                let bytes = prefix.starts_with('b');
                let v = if is_raw { Some(body.replace("\r\n", "\n")) } else { unescape(body, prefix) };
                let Some(v) = v else { return bad("Invalid escape sequence in string") };
                if !text[end + 1..].trim_start_matches('#').is_empty() {
                    return bad("String literals have no suffix");
                }
                if bytes && !body.is_ascii() {
                    return bad("Byte strings can only contain ASCII");
                }
                if prefix.starts_with('c') && v.contains('\0') {
                    return bad("C strings cannot contain a null character");
                }
                if bytes {
                    node!(self, LitByteStr, t.start, { value: v, raw: raw })
                } else if prefix.starts_with('c') {
                    node!(self, LitCStr, t.start, { value: v, raw: raw })
                } else {
                    node!(self, LitStr, t.start, { value: v, raw: raw })
                }
            }
            _ => return Err(Box::new(Diagnostic { message: "Expected a literal".into(), span: raw })),
        })
    }
}

fn is_int_suffix(s: &str) -> bool {
    matches!(s, "" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize")
}

/// Whether the escapes of a string or character are valid, for macro arguments, which are not decoded.
fn valid_escapes(text: &str) -> bool {
    if !text.contains('\\') {
        return true;
    }
    let Some(open) = text.find(['"', '\'']) else { return true };
    let close = text.rfind(['"', '\'']).unwrap_or(open);
    let prefix = &text[..open];
    prefix.contains('r') || close == open || unescape(&text[open + 1..close], prefix).is_some()
}

/// Decodes the escapes after a literal's prefix; `None` if one is invalid. Byte escapes map to U+0000..U+00FF.
fn unescape(s: &str, prefix: &str) -> Option<String> {
    if !s.contains(['\\', '\r']) {
        return Some(s.to_owned());
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\r' && it.peek() == Some(&'\n') {
            continue;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            '0' => out.push('\0'),
            c @ ('\\' | '\'' | '"') => out.push(c),
            'x' => {
                let v = it.next()?.to_digit(16)? * 16 + it.next()?.to_digit(16)?;
                if v > 0x7f && prefix.is_empty() {
                    return None;
                }
                out.push(char::from_u32(v)?);
            }
            'u' if prefix != "b" => {
                it.next_if_eq(&'{')?;
                let mut v = 0u32;
                it.peek().filter(|c| c.is_ascii_hexdigit())?;
                loop {
                    match it.next()? {
                        '}' => break,
                        '_' => {}
                        d => v = v.checked_mul(16)?.checked_add(d.to_digit(16)?)?,
                    }
                }
                out.push(char::from_u32(v)?);
            }
            '\n' | '\r' => while it.next_if(|c| c.is_ascii_whitespace()).is_some() {},
            _ => return None,
        }
    }
    Some(out)
}
