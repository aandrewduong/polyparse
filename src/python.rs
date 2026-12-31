//! Python 3.15. Node and field names follow CPython's `ast` module.

use crate::ast::{IntoRaw, NodeId, Opt, Raw};
use crate::common::*;
use crate::kind::Kind as K;
use crate::{Diagnostic, Span};

struct Py<'a> {
    c: Core<'a>,
    /// The columns of the open blocks, with tabs counted up to 8 columns wide and then as one.
    indents: Vec<(u32, u32)>,
    /// Open brackets: line breaks are insignificant inside them.
    parens: u32,
    line_start: bool,
    pending_dedents: u32,
    /// How many format specifications of f-strings surround the current field.
    spec_depth: u32,
}

pub(crate) fn parse(src: &str, stack: u32, buffers: crate::ast::Buffers) -> Core<'_> {
    let mut p =
        Py { c: Core::new(src, stack, buffers), indents: vec![(0, 0)], parens: 0, line_start: true, pending_dedents: 0, spec_depth: 0 };
    if src.starts_with('\u{feff}') {
        p.c.pos = 3;
    }
    p.advance();
    let body = p.statements(true);
    p.c.prev_end = src.len() as u32;
    let root = node!(p, Module, 0, { body: body });
    p.c.ast.set_root(root);
    p.c
}

const PUNCT: [Op; 24] = operators([
    "**=", "//=", ">>=", "<<=", "...", "!=", "->", ":=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "@=", "==", "<=", ">=", "<<",
    ">>", "**", "//",
]);

static KEYWORDS: Keywords = Keywords::new(&[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
    "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try",
    "while", "with", "yield",
]);

fn is_keyword(t: &str) -> bool {
    KEYWORDS.contains(t.as_bytes())
}

/// Length of a string prefix and opening quote at the start of `b`.
fn string_start(b: &[u8]) -> Option<usize> {
    let n = b.iter().take(3).position(|c| matches!(c, b'"' | b'\''))?;
    let mut p = [0u8; 2];
    if n > 2 {
        return None;
    }
    for i in 0..n {
        p[i] = b[i] | 32;
    }
    matches!(&p[..n], b"" | b"r" | b"u" | b"b" | b"f" | b"br" | b"rb" | b"fr" | b"rf" | b"t" | b"tr" | b"rt").then_some(n)
}

// ---- lexer ---------------------------------------------------------------

impl<'a> Py<'a> {
    #[inline(always)]
    fn token(&self, kind: Tk, s: usize) -> Token {
        let keyword = kind == Tk::Word && KEYWORDS.contains(&self.c.src.as_bytes()[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl: false, keyword }
    }

    fn bad(&mut self, s: usize, msg: &'static str) -> Token {
        self.c.lex_error = msg;
        self.token(Tk::Bad, s)
    }

    fn empty(&self, kind: Tk) -> Token {
        self.token(kind, self.c.pos)
    }

    fn comment(&mut self) {
        let s = self.c.pos;
        self.c.eat_line();
        self.c.comment(s, false);
    }

    #[inline(always)]
    fn lex(&mut self) -> Token {
        if self.pending_dedents > 0 {
            self.pending_dedents -= 1;
            return self.empty(Tk::Dedent);
        }
        if self.line_start && self.parens == 0 {
            // Measure the indentation of the next non-blank line.
            // `narrow` counts a tab as one column. If the two disagree, the meaning depends on the width of a tab.
            let (mut col, mut narrow) = (0, 0);
            loop {
                match self.c.byte(0) {
                    b' ' => (col, narrow) = (col + 1, narrow + 1),
                    b'\t' => (col, narrow) = ((col / 8 + 1) * 8, narrow + 1),
                    0x0c | b'\r' | b'\n' => (col, narrow) = (0, 0),
                    b'\\' if matches!(self.c.byte(1), b'\n' | b'\r') => {
                        self.c.pos += 1 + usize::from(self.c.byte(1) == b'\r' && self.c.byte(2) == b'\n');
                    }
                    b'#' => {
                        self.comment();
                        continue;
                    }
                    _ => break,
                }
                self.c.pos += 1;
            }
            // Stay at a line start once input ends, so that `Eof` repeats.
            self.line_start = self.c.pos >= self.c.src.len();
            if self.line_start {
                (col, narrow) = (0, 0);
            }
            let (top, narrow_top) = *self.indents.last().unwrap();
            if col >= top && col.cmp(&top) != narrow.cmp(&narrow_top) {
                self.mixed_tabs();
            }
            if col > top {
                self.indents.push((col, narrow));
                return self.empty(Tk::Indent);
            }
            if col < top {
                while self.indents.last().unwrap().0 > col {
                    self.indents.pop();
                    self.pending_dedents += 1;
                }
                let (top, narrow_top) = *self.indents.last().unwrap();
                if top == col && narrow_top != narrow {
                    self.mixed_tabs();
                }
                if top != col {
                    self.indents.push((col, narrow));
                    self.pending_dedents -= 1;
                    let at = Span::new(self.c.pos as u32, self.c.pos as u32);
                    self.report(at, "Unindent does not match any outer indentation level");
                }
                return self.lex();
            }
            if self.line_start {
                return self.empty(Tk::Eof);
            }
        }
        loop {
            match self.c.byte(0) {
                b' ' | b'\t' | 0x0c => self.c.pos += 1,
                b'\r' | b'\n' if self.parens > 0 => self.c.pos += 1,
                b'\\' if matches!(self.c.byte(1), b'\n' | b'\r') => {
                    self.c.pos += 2 + usize::from(self.c.byte(1) == b'\r' && self.c.byte(2) == b'\n');
                }
                b'#' => self.comment(),
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = &self.c.src.as_bytes()[s..];
        let Some(&first) = b.first() else {
            if self.parens == 0 {
                self.line_start = true;
                return self.empty(Tk::Newline);
            }
            return self.empty(Tk::Eof);
        };
        match first {
            b'\r' | b'\n' => {
                self.c.pos += 1;
                self.line_start = true;
                self.token(Tk::Newline, s)
            }
            b'0'..=b'9' => self.number(s),
            b'.' if b.get(1).is_some_and(u8::is_ascii_digit) => self.number(s),
            b'"' | b'\'' => self.string(s, 0),
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => {
                if let Some(n) = string_start(b) {
                    return self.string(s, n);
                }
                if first >= 0x80 && !is_ident_start(self.c.rest().chars().next().unwrap()) {
                    self.c.eat_char();
                    return self.bad(s, "Unexpected character");
                }
                self.c.eat_word();
                self.token(Tk::Word, s)
            }
            b'(' | b'[' | b'{' => {
                self.parens += 1;
                self.c.pos += 1;
                self.token(Tk::Punct, s)
            }
            b')' | b']' | b'}' => {
                self.parens = self.parens.saturating_sub(1);
                self.c.pos += 1;
                self.token(Tk::Punct, s)
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'@' | b'&' | b'|' | b'^' | b'~' | b'<' | b'>' | b'=' | b'!' | b':' | b',' | b';' | b'.' => {
                self.c.pos += operator_len(b, &PUNCT);
                self.token(Tk::Punct, s)
            }
            _ => {
                self.c.eat_char();
                self.bad(s, "Unexpected character")
            }
        }
    }

    #[cold]
    fn mixed_tabs(&mut self) {
        let at = Span::new(self.c.pos as u32, self.c.pos as u32);
        self.report(at, "Tabs and spaces are mixed inconsistently in this indentation");
    }

    fn number(&mut self, s: usize) -> Token {
        let digits = |p: &mut Self| {
            while p.c.byte(0).is_ascii_digit() || (p.c.byte(0) == b'_' && p.c.byte(1).is_ascii_digit()) {
                p.c.pos += 1;
            }
        };
        if self.c.byte(0) == b'0' && matches!(self.c.byte(1) | 32, b'x' | b'o' | b'b') {
            let radix = match self.c.byte(1) | 32 {
                b'x' => 16,
                b'o' => 8,
                _ => 2,
            };
            self.c.pos += 2;
            let d = self.c.pos;
            while (self.c.byte(0) as char).is_digit(radix) || (self.c.byte(0) == b'_' && (self.c.byte(1) as char).is_digit(radix)) {
                self.c.pos += 1;
            }
            if d == self.c.pos {
                return self.bad(s, "Expected digits after the radix prefix");
            }
        } else {
            digits(self);
            let mut float = false;
            if self.c.byte(0) == b'.' {
                float = true;
                self.c.pos += 1;
                if self.c.byte(0) == b'_' {
                    self.c.eat_word();
                    return self.bad(s, "Invalid number literal");
                }
                digits(self);
            }
            let sign = usize::from(matches!(self.c.byte(1), b'+' | b'-'));
            if self.c.byte(0) | 32 == b'e' && self.c.byte(1 + sign).is_ascii_digit() {
                float = true;
                self.c.pos += 1 + sign;
                digits(self);
            }
            if self.c.byte(0) | 32 == b'j' {
                float = true;
                self.c.pos += 1;
            }
            let t = &self.c.src[s..self.c.pos];
            if !float && t.starts_with('0') && t.bytes().any(|c| !matches!(c, b'0' | b'_')) {
                return self.bad(s, "Leading zeros are not allowed; use an 0o prefix for octal");
            }
        }
        // `1if x else y` is legal, `1abc` is not.
        let e = self.c.pos;
        self.c.eat_word();
        let word = &self.c.src[e..self.c.pos];
        if !word.is_empty() && !["and", "else", "for", "if", "in", "is", "not", "or"].iter().any(|k| word.starts_with(k)) {
            return self.bad(s, "Invalid number literal");
        }
        self.c.pos = e;
        self.token(Tk::Num, s)
    }

    /// A whole plain string, or just the opening of an f-string (kind `Template`).
    fn string(&mut self, s: usize, prefix: usize) -> Token {
        let q = self.c.byte(prefix);
        let triple = self.c.byte(prefix + 1) == q && self.c.byte(prefix + 2) == q;
        let n = if triple { 3 } else { 1 };
        self.c.pos += prefix + n;
        if self.c.src[s..s + prefix].contains(['f', 'F', 't', 'T']) {
            return self.token(Tk::Template, s);
        }
        loop {
            match self.c.byte(0) {
                0 if self.c.pos >= self.c.src.len() => return self.bad(s, "Unterminated string"),
                b'\n' | b'\r' if !triple => return self.bad(s, "Unterminated string"),
                b'\\' => {
                    self.c.pos += 1;
                    if self.c.byte(0) == b'\r' && self.c.byte(1) == b'\n' {
                        self.c.pos += 1;
                    }
                    self.c.eat_char();
                }
                c if c == q && (!triple || (self.c.byte(1) == q && self.c.byte(2) == q)) => {
                    self.c.pos += n;
                    return self.token(Tk::Str, s);
                }
                _ => {
                    self.c.pos += 1;
                    self.c.eat_plain();
                }
            }
        }
    }
}

/// Decodes a string body. Bytes literals map each byte to U+0000..U+00FF.
fn cook(s: &str, bytes: bool) -> Result<String, &'static str> {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\r' {
            it.next_if_eq(&'\n');
            out.push('\n');
            continue;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = it.next() else {
            out.push('\\');
            break;
        };
        match e {
            '\n' => {}
            '\r' => {
                it.next_if_eq(&'\n');
            }
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            '\\' | '\'' | '"' => out.push(e),
            '0'..='7' => {
                let mut v = e as u32 - 48;
                for _ in 0..2 {
                    match it.next_if(|c| ('0'..='7').contains(c)) {
                        Some(c) => v = v * 8 + c as u32 - 48,
                        None => break,
                    }
                }
                out.push(char::from_u32(if bytes { v & 0xff } else { v }).unwrap_or('\u{fffd}'));
            }
            'x' | 'u' | 'U' if e == 'x' || !bytes => {
                let mut v = 0u32;
                for _ in 0..match e {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                } {
                    let d = it.next().and_then(|c| c.to_digit(16)).ok_or("Truncated escape sequence in string")?;
                    v = v.wrapping_mul(16) + d;
                    if v > 0x10ffff {
                        return Err("Character escape is out of range");
                    }
                }
                // Lone surrogates cannot be represented in UTF-8.
                out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
            }
            // Unknown escapes keep their backslash. So does `\N{...}`, which would need the Unicode name table.
            _ => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    Ok(out)
}

struct State {
    mark: Mark,
    indents: Vec<(u32, u32)>,
    parens: u32,
    line_start: bool,
    pending: u32,
    depth: u32,
}

/// f-string pieces under construction.
#[derive(Default)]
struct Pieces {
    values: Vec<NodeId>,
    text: String,
    start: Option<u32>,
    /// Building a template string (`t""`).
    template: bool,
}

impl<'a> Py<'a> {
    common_methods!();

    fn save(&self) -> State {
        State {
            mark: self.c.mark(),
            indents: self.indents.clone(),
            parens: self.parens,
            line_start: self.line_start,
            pending: self.pending_dedents,
            depth: self.c.depth,
        }
    }

    fn restore(&mut self, s: State) {
        self.c.reset(s.mark);
        self.indents = s.indents;
        self.parens = s.parens;
        self.line_start = s.line_start;
        self.pending_dedents = s.pending;
        self.c.depth = s.depth;
    }

    fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> Option<T> {
        let s = self.save();
        match f(self) {
            Ok(v) => Some(v),
            Err(_) => {
                self.restore(s);
                None
            }
        }
    }

    fn look(&mut self) -> (&'a str, Tk) {
        let (parens, line_start, pending) = (self.parens, self.line_start, self.pending_dedents);
        let (s, t) = self.peek();
        (self.parens, self.line_start, self.pending_dedents) = (parens, line_start, pending);
        (s, t.kind)
    }

    /// Consumes a layout token without extending the enclosing node.
    fn bump_layout(&mut self) {
        let e = self.c.prev_end;
        self.bump();
        self.c.prev_end = e;
    }

    fn is_name(&self) -> bool {
        self.is(Tk::Word) && !self.c.tok.keyword
    }

    // ---- statements --------------------------------------------------------

    fn statements(&mut self, top: bool) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.is(Tk::Eof) && !self.c.gave_up {
            if self.is(Tk::Dedent) {
                if !top {
                    break;
                }
                self.bump_layout();
                continue;
            }
            if self.is(Tk::Newline) {
                self.bump_layout();
                continue;
            }
            let s = self.start();
            let depth = self.c.depth;
            let r = if self.is(Tk::Indent) {
                let e = self.fail::<()>("Unexpected indent");
                self.bump_layout();
                if !self.recover(e.unwrap_err()) {
                    break;
                }
                continue;
            } else {
                self.statement(&mut v)
            };
            if let Err(e) = r {
                self.c.depth = depth;
                if self.recover(e) {
                    self.skip_line();
                }
                v.push(node!(self, Error, s, {}));
            }
        }
        v
    }

    /// Skips the rest of a broken statement and any block it introduces.
    fn skip_line(&mut self) {
        self.parens = 0;
        while !matches!(self.c.tok.kind, Tk::Newline | Tk::Eof | Tk::Indent | Tk::Dedent) {
            self.bump();
            if self.is(Tk::Bad) || self.at_any(&["(", "[", "{"]) {
                self.parens = 0;
            }
        }
        if self.is(Tk::Newline) {
            self.bump_layout();
        }
        if self.is(Tk::Indent) {
            let mut depth = 0;
            loop {
                match self.c.tok.kind {
                    Tk::Indent => depth += 1,
                    Tk::Dedent => depth -= 1,
                    Tk::Eof => return,
                    _ => {}
                }
                self.bump();
                if depth == 0 {
                    return;
                }
            }
        }
    }

    fn block(&mut self) -> R<Vec<NodeId>> {
        self.expect(":")?;
        let mut v = self.c.ast.list();
        if !self.is(Tk::Newline) {
            self.simple_line(&mut v)?;
            return Ok(v);
        }
        self.bump_layout();
        if !self.is(Tk::Indent) {
            return self.fail("Expected an indented block");
        }
        self.bump_layout();
        let v = self.nest(|p| Ok(p.statements(false)))?;
        if self.is(Tk::Dedent) {
            self.bump_layout();
        }
        Ok(v)
    }

    fn simple_line(&mut self, out: &mut Vec<NodeId>) -> R<()> {
        loop {
            out.push(self.simple()?);
            if self.eat(";") {
                if self.is(Tk::Newline) {
                    break;
                }
                continue;
            }
            if self.is(Tk::Newline) {
                break;
            }
            return self.fail(format!("Expected a new line but found {}", self.found()));
        }
        self.bump_layout();
        Ok(())
    }

    fn statement(&mut self, out: &mut Vec<NodeId>) -> R<()> {
        let s = self.start();
        let n = match self.bytes() {
            b"if" => self.if_statement()?,
            b"while" => {
                self.bump();
                let test = self.named()?;
                let body = self.block()?;
                let orelse = self.else_block()?;
                node!(self, While, s, { test: test, body: body, orelse: orelse })
            }
            b"for" => self.for_statement(s, false)?,
            b"try" => self.try_statement()?,
            b"with" => self.with_statement(s, false)?,
            b"def" => self.function(s, Vec::new(), false)?,
            b"class" => self.class(Vec::new())?,
            b"async" => self.async_statement(Vec::new())?,
            b"@" => {
                let mut d = self.c.ast.list();
                while self.eat("@") {
                    d.push(self.named()?);
                    if !self.is(Tk::Newline) {
                        return self.fail("Expected a new line after the decorator");
                    }
                    self.bump_layout();
                }
                let s = self.start();
                match self.bytes() {
                    b"def" => self.function(s, d, false)?,
                    b"class" => self.class(d)?,
                    b"async" => self.async_statement(d)?,
                    _ => return self.fail("Expected a function or class after decorators"),
                }
            }
            b"match" => match self.match_statement()? {
                Some(m) => m,
                None => return self.simple_line(out),
            },
            _ => return self.simple_line(out),
        };
        out.push(n);
        Ok(())
    }

    fn async_statement(&mut self, decorators: Vec<NodeId>) -> R<NodeId> {
        let s = self.start();
        self.bump();
        match self.bytes() {
            b"def" => self.function(s, decorators, true),
            b"for" if decorators.is_empty() => self.for_statement(s, true),
            b"with" if decorators.is_empty() => self.with_statement(s, true),
            _ => self.unexpected(),
        }
    }

    fn else_block(&mut self) -> R<Vec<NodeId>> {
        if self.eat("else") {
            self.block()
        } else {
            Ok(Vec::new())
        }
    }

    fn if_statement(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.bump();
            let test = p.named()?;
            let body = p.block()?;
            let orelse = if p.at("elif") { vec![p.if_statement()?] } else { p.else_block()? };
            Ok(node!(p, If, s, { test: test, body: body, orelse: orelse }))
        })
    }

    fn for_statement(&mut self, s: u32, is_async: bool) -> R<NodeId> {
        self.bump();
        let target = self.targets()?;
        self.expect("in")?;
        let iter = self.star_exprs()?;
        let body = self.block()?;
        let orelse = self.else_block()?;
        Ok(if is_async {
            node!(self, AsyncFor, s, { target: target, iter: iter, body: body, orelse: orelse })
        } else {
            node!(self, For, s, { target: target, iter: iter, body: body, orelse: orelse })
        })
    }

    fn with_statement(&mut self, s: u32, is_async: bool) -> R<NodeId> {
        self.bump();
        let mut items = None;
        if self.at("(") {
            items = self.attempt(|p| {
                p.bump();
                let mut v = p.c.ast.list();
                while !p.at(")") {
                    v.push(p.with_item()?);
                    if !p.eat(",") {
                        break;
                    }
                }
                p.expect(")")?;
                if p.at(":") && !v.is_empty() {
                    Ok(v)
                } else {
                    p.unexpected()
                }
            });
        }
        let items = match items {
            Some(v) => v,
            None => {
                let mut v = vec![self.with_item()?];
                while self.eat(",") {
                    v.push(self.with_item()?);
                }
                v
            }
        };
        let body = self.block()?;
        Ok(if is_async {
            node!(self, AsyncWith, s, { items: items, body: body })
        } else {
            node!(self, With, s, { items: items, body: body })
        })
    }

    fn with_item(&mut self) -> R<NodeId> {
        let s = self.start();
        let e = self.expr()?;
        let vars = if self.eat("as") {
            let t = self.star_or(Self::bit_or)?;
            self.set_ctx(t, "Store")?;
            Some(t)
        } else {
            None
        };
        Ok(node!(self, withitem, s, { context_expr: e, optional_vars: vars }))
    }

    fn try_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let body = self.block()?;
        let mut handlers = self.c.ast.list();
        let mut star = false;
        while self.at("except") {
            let hs = self.start();
            self.bump();
            let starred = self.eat("*");
            if !handlers.is_empty() && starred != star {
                return self.fail("`except` and `except*` cannot be used together");
            }
            star = starred;
            if star && self.at(":") {
                return self.fail("`except*` needs a type");
            }
            let mut ty = None;
            let mut name = None;
            if !self.at(":") {
                let ts = self.start();
                let first = self.expr()?;
                ty = Some(first);
                if self.at(",") {
                    // Since 3.14, several types need no parentheses unless `as` follows.
                    let mut elts = self.c.ast.list_of(first);
                    while self.eat(",") && !self.at(":") {
                        elts.push(self.expr()?);
                    }
                    if self.at("as") {
                        return self.fail("Several exception types need parentheses before `as`");
                    }
                    ty = Some(node!(self, Tuple, ts, { elts: elts, ctx: "Load" }));
                }
                if self.eat("as") {
                    name = Some(self.name_span()?);
                }
            }
            let body = self.block()?;
            handlers.push(node!(self, ExceptHandler, hs, { exc_type: ty, name: name, body: body }));
        }
        let orelse = if handlers.is_empty() { Vec::new() } else { self.else_block()? };
        let finalbody = if self.eat("finally") { self.block()? } else { Vec::new() };
        if handlers.is_empty() && finalbody.is_empty() {
            return self.fail("Expected an `except` or `finally` block");
        }
        Ok(if star {
            node!(self, TryStar, s, { body: body, handlers: handlers, orelse: orelse, finalbody: finalbody })
        } else {
            node!(self, Try, s, { body: body, handlers: handlers, orelse: orelse, finalbody: finalbody })
        })
    }

    fn function(&mut self, s: u32, decorators: Vec<NodeId>, is_async: bool) -> R<NodeId> {
        self.expect("def")?;
        let name = self.name_span()?;
        let tp = self.type_params()?;
        self.expect("(")?;
        let args = self.parameters(")", true)?;
        self.expect(")")?;
        let returns = if self.eat("->") { Some(self.expr()?) } else { None };
        let body = self.block()?;
        Ok(if is_async {
            node!(self, AsyncFunctionDef, s, {
                name: name, type_params: tp, args: args, returns: returns, body: body, decorator_list: decorators })
        } else {
            node!(self, FunctionDef, s, {
                name: name, type_params: tp, args: args, returns: returns, body: body, decorator_list: decorators })
        })
    }

    fn class(&mut self, decorators: Vec<NodeId>) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let name = self.name_span()?;
        let tp = self.type_params()?;
        let open = self.start();
        let (bases, keywords) = if self.at("(") { self.args()? } else { (Vec::new(), Vec::new()) };
        if let Some(&b) = bases.first() {
            let span = self.c.ast.span(b);
            if self.c.ast.kind(b) == K::GeneratorExp && span.start == open {
                self.report(span, "A base class cannot be a generator without parentheses");
            }
        }
        let body = self.block()?;
        Ok(node!(self, ClassDef, s, {
            name: name, type_params: tp, bases: bases, keywords: keywords, body: body, decorator_list: decorators }))
    }

    fn type_params(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        if !self.eat("[") {
            return Ok(v);
        }
        while !self.at("]") {
            let s = self.start();
            v.push(if self.eat("*") {
                let name = self.name_span()?;
                let default = if self.eat("=") { Some(self.star_or(Self::expr)?) } else { None };
                node!(self, TypeVarTuple, s, { name: name, default_value: Opt(default) })
            } else if self.eat("**") {
                let name = self.name_span()?;
                let default = if self.eat("=") { Some(self.expr()?) } else { None };
                node!(self, ParamSpec, s, { name: name, default_value: Opt(default) })
            } else {
                let name = self.name_span()?;
                let bound = if self.eat(":") { Some(self.expr()?) } else { None };
                let default = if self.eat("=") { Some(self.expr()?) } else { None };
                node!(self, TypeVar, s, { name: name, bound: bound, default_value: Opt(default) })
            });
            if !self.eat(",") {
                break;
            }
        }
        self.expect("]")?;
        if v.is_empty() {
            return self.fail("Type parameter list cannot be empty");
        }
        Ok(v)
    }

    /// Parameters up to `close`. Lambdas have no annotations.
    fn parameters(&mut self, close: &str, annotated: bool) -> R<NodeId> {
        let s = self.start();
        let (mut posonly, mut args, mut kwonly) = (self.c.ast.list(), self.c.ast.list(), self.c.ast.list());
        let (mut defaults, mut kw_defaults) = (self.c.ast.list(), Vec::<Option<NodeId>>::new());
        let (mut vararg, mut kwarg) = (None, None);
        let mut star = false;
        while !self.at(close) {
            if kwarg.is_some() {
                return self.fail("Parameters cannot follow `**kwargs`");
            }
            if self.at("/") {
                if star || !posonly.is_empty() || args.is_empty() {
                    return self.unexpected();
                }
                self.bump();
                posonly = std::mem::take(&mut args);
            } else if self.eat("**") {
                kwarg = Some(self.parameter(annotated, false)?);
            } else if self.at("*") {
                if star {
                    return self.fail("Only one `*` parameter is allowed");
                }
                self.bump();
                star = true;
                if !self.at(",") {
                    vararg = Some(self.parameter(annotated, true)?);
                } else if matches!(self.look().0, n if n == close || n == "**") {
                    return self.fail("Named parameters must follow a bare `*`");
                }
            } else {
                let p = self.parameter(annotated, false)?;
                let d = if self.eat("=") { Some(self.expr()?) } else { None };
                if star {
                    kwonly.push(p);
                    kw_defaults.push(d);
                } else {
                    if d.is_none() && !defaults.is_empty() {
                        let sp = self.c.ast.span(p);
                        self.report(sp, "Parameter without a default follows one with a default");
                    }
                    args.push(p);
                    defaults.extend(d);
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        let start = if self.c.prev_end < s { self.c.prev_end } else { s };
        Ok(node!(self, arguments, start, {
            posonlyargs: posonly, args: args, vararg: vararg, kwonlyargs: kwonly, kw_defaults: kw_defaults,
            kwarg: kwarg, defaults: defaults }))
    }

    fn parameter(&mut self, annotated: bool, star: bool) -> R<NodeId> {
        let s = self.start();
        let name = self.name_span()?;
        let ann = if annotated && self.eat(":") { Some(if star { self.star_or(Self::expr)? } else { self.expr()? }) } else { None };
        Ok(node!(self, arg, s, { arg: name, annotation: ann }))
    }

    fn name_span(&mut self) -> R<Span> {
        if !self.is_name() {
            return self.fail(format!("Expected a name but found {}", self.found()));
        }
        let t = self.bump();
        Ok(Span::new(t.start, t.end))
    }

    fn identifier(&mut self) -> R<NodeId> {
        let s = self.start();
        let name = self.name_span()?;
        Ok(node!(self, Identifier, s, { name: name }))
    }

    /// `a.b.c`, without any spaces around the dots.
    fn dotted(&mut self) -> R<Raw> {
        let mut sp = self.name_span()?;
        while self.eat(".") {
            sp.end = self.name_span()?.end;
        }
        let text = self.c.slice(sp.start, sp.end);
        if !text.contains(|c: char| c.is_ascii_whitespace() || c == '\\') {
            return Ok(Raw::Text(sp));
        }
        let name: String = text.split(|c: char| c.is_ascii_whitespace() || c == '\\').collect();
        Ok(name.into_raw(&mut self.c.ast))
    }

    fn simple(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is(Tk::Word) {
            match self.bytes() {
                b"pass" => {
                    self.bump();
                    return Ok(node!(self, Pass, s, {}));
                }
                b"break" => {
                    self.bump();
                    return Ok(node!(self, Break, s, {}));
                }
                b"continue" => {
                    self.bump();
                    return Ok(node!(self, Continue, s, {}));
                }
                b"return" => {
                    self.bump();
                    let v = if self.ends_expr() { None } else { Some(self.star_exprs()?) };
                    return Ok(node!(self, Return, s, { value: v }));
                }
                b"raise" => {
                    self.bump();
                    let exc = if self.ends_expr() { None } else { Some(self.expr()?) };
                    let cause = if exc.is_some() && self.eat("from") { Some(self.expr()?) } else { None };
                    return Ok(node!(self, Raise, s, { exc: exc, cause: cause }));
                }
                b"global" | b"nonlocal" => {
                    let global = self.at("global");
                    self.bump();
                    let mut names = vec![self.identifier()?];
                    while self.eat(",") {
                        names.push(self.identifier()?);
                    }
                    return Ok(if global { node!(self, Global, s, { names: names }) } else { node!(self, Nonlocal, s, { names: names }) });
                }
                b"del" => {
                    self.bump();
                    let mut targets = self.c.ast.list();
                    loop {
                        let t = self.bit_or()?;
                        self.set_ctx(t, "Del")?;
                        targets.push(t);
                        if !self.eat(",") || self.ends_expr() {
                            break;
                        }
                    }
                    return Ok(node!(self, Delete, s, { targets: targets }));
                }
                b"assert" => {
                    self.bump();
                    let test = self.expr()?;
                    let msg = if self.eat(",") { Some(self.expr()?) } else { None };
                    return Ok(node!(self, Assert, s, { test: test, msg: msg }));
                }
                b"import" => return self.import(false),
                b"from" => return self.import_from(false),
                b"lazy" if matches!(self.look(), ("import" | "from", Tk::Word)) => {
                    self.bump();
                    let n = if self.at("import") { self.import(true)? } else { self.import_from(true)? };
                    self.c.ast.set_span(n, Span::new(s, self.c.prev_end));
                    return Ok(n);
                }
                b"type"
                    if {
                        let (t, k) = self.look();
                        k == Tk::Word && !is_keyword(t)
                    } =>
                {
                    self.bump();
                    let ns = self.start();
                    let id = self.name_span()?;
                    let name = node!(self, Name, ns, { id: id, ctx: "Store" });
                    let tp = self.type_params()?;
                    self.expect("=")?;
                    let value = self.expr()?;
                    return Ok(node!(self, TypeAlias, s, { name: name, type_params: tp, value: value }));
                }
                _ => {}
            }
        }
        self.expression_statement()
    }

    fn import(&mut self, lazy: bool) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let mut names = self.c.ast.list();
        loop {
            let a = self.start();
            let name = self.dotted()?;
            let asname = if self.eat("as") { Some(self.name_span()?) } else { None };
            names.push(node!(self, alias, a, { name: name, asname: asname }));
            if !self.eat(",") {
                break;
            }
        }
        Ok(node!(self, Import, s, { names: names, is_lazy: Opt(lazy) }))
    }

    fn import_from(&mut self, lazy: bool) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let mut level = 0;
        while self.at_any(&[".", "..."]) {
            level += self.text().len();
            self.bump();
        }
        let module = if self.at("import") && level > 0 { None } else { Some(self.dotted()?) };
        self.expect("import")?;
        let mut names = self.c.ast.list();
        let a = self.start();
        if self.at("*") {
            let t = self.bump();
            names.push(node!(self, alias, a, { name: Span::new(t.start, t.end), asname: None::<Span> }));
        } else {
            let paren = self.eat("(");
            loop {
                let a = self.start();
                let name = self.name_span()?;
                let asname = if self.eat("as") { Some(self.name_span()?) } else { None };
                names.push(node!(self, alias, a, { name: name, asname: asname }));
                if !self.eat(",") || (paren && self.at(")")) {
                    break;
                }
            }
            if paren {
                self.expect(")")?;
            }
        }
        Ok(node!(self, ImportFrom, s, { module: module, names: names, level: level as f64, is_lazy: Opt(lazy) }))
    }

    fn expression_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        let paren = self.at("(");
        let first = self.star_or_yield()?;
        if self.at(":") && !self.at("yield") {
            let kind = self.c.ast.kind(first);
            if !matches!(kind, K::Name | K::Attribute | K::Subscript) {
                return self.unexpected();
            }
            self.set_ctx(first, "Store")?;
            self.bump();
            let ann = self.expr()?;
            let value = if self.eat("=") { Some(self.star_or_yield()?) } else { None };
            let simple = kind == K::Name && !paren;
            return Ok(node!(self, AnnAssign, s, {
                target: first, annotation: ann, value: value, simple: f64::from(u8::from(simple)) }));
        }
        if self.at("=") {
            let mut targets = self.c.ast.list();
            let mut value = first;
            while self.eat("=") {
                self.set_ctx(value, "Store")?;
                targets.push(value);
                value = self.star_or_yield()?;
            }
            return Ok(node!(self, Assign, s, { targets: targets, value: value }));
        }
        if self.is(Tk::Punct) && self.text().len() > 1 && self.text().ends_with('=') {
            if let Some(op) = operator(&self.text()[..self.text().len() - 1]) {
                if !matches!(self.c.ast.kind(first), K::Name | K::Attribute | K::Subscript) {
                    return self.fail("Invalid target for an augmented assignment");
                }
                self.set_ctx(first, "Store")?;
                let op = self.op(op);
                let value = self.star_or_yield()?;
                return Ok(node!(self, AugAssign, s, { target: first, op: op, value: value }));
            }
        }
        Ok(node!(self, Expr, s, { value: first }))
    }

    fn set_ctx(&mut self, id: NodeId, ctx: &'static str) -> R<()> {
        match self.c.ast.kind(id) {
            K::Name | K::Attribute | K::Subscript => {}
            K::Starred if ctx == "Store" => {
                let v = self.c.ast.raw_node(id, name!("value")).unwrap();
                self.set_ctx(v, ctx)?;
            }
            K::List | K::Tuple => {
                for e in self.c.ast.raw_list(id, name!("elts")) {
                    self.set_ctx(e, ctx)?;
                }
            }
            k => {
                let what = if ctx == "Del" { "delete" } else { "assign to" };
                let message = format!("Cannot {what} {k:?} expression").into();
                return Err(Box::new(Diagnostic { message, span: self.c.ast.span(id) }));
            }
        }
        self.c.ast.set(id, name!("ctx"), Raw::Static(ctx));
        Ok(())
    }

    // ---- pattern matching ----------------------------------------------------

    fn match_statement(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        let subject = self.attempt(|p| {
            p.bump();
            let e = p.star_named_exprs()?;
            if p.at(":") && p.look().1 == Tk::Newline {
                Ok(e)
            } else {
                p.unexpected()
            }
        });
        let Some(subject) = subject else { return Ok(None) };
        self.bump();
        self.bump_layout();
        if !self.is(Tk::Indent) {
            return self.fail("Expected an indented block of `case` clauses");
        }
        self.bump_layout();
        let mut cases = self.c.ast.list();
        while !matches!(self.c.tok.kind, Tk::Dedent | Tk::Eof) {
            let cs = self.start();
            self.expect("case")?;
            let ps = self.start();
            let mut pattern = self.star_pattern()?;
            if self.at(",") {
                let mut v = self.c.ast.list_of(pattern);
                while self.eat(",") && !self.at_any(&[":", "if"]) {
                    v.push(self.star_pattern()?);
                }
                pattern = node!(self, MatchSequence, ps, { patterns: v });
            } else if self.c.ast.kind(pattern) == K::MatchStar {
                return self.fail("A starred pattern must be part of a sequence");
            }
            let guard = if self.eat("if") { Some(self.named()?) } else { None };
            let body = self.block()?;
            cases.push(node!(self, match_case, cs, { pattern: pattern, guard: guard, body: body }));
        }
        if self.is(Tk::Dedent) {
            self.bump_layout();
        }
        Ok(Some(node!(self, Match, s, { subject: subject, cases: cases })))
    }

    fn star_pattern(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.eat("*") {
            let n = self.name_span()?;
            let name = (self.c.slice(n.start, n.end) != "_").then_some(n);
            return Ok(node!(self, MatchStar, s, { name: name }));
        }
        self.pattern()
    }

    fn pattern(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let first = p.closed_pattern()?;
            let mut n = first;
            if p.at("|") {
                let mut v = p.c.ast.list_of(first);
                while p.eat("|") {
                    v.push(p.closed_pattern()?);
                }
                n = node!(p, MatchOr, s, { patterns: v });
            }
            if p.eat("as") {
                if p.at("_") {
                    return p.fail("`_` cannot be a name here");
                }
                let name = p.name_span()?;
                n = node!(p, MatchAs, s, { pattern: n, name: name });
            }
            Ok(n)
        })
    }

    fn closed_pattern(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.c.tok.kind {
            Tk::Num | Tk::Str | Tk::Template => {
                let v = self.pattern_literal(false)?;
                Ok(node!(self, MatchValue, s, { value: v }))
            }
            Tk::Punct => match self.text() {
                "-" | "+" => {
                    let v = self.pattern_literal(false)?;
                    Ok(node!(self, MatchValue, s, { value: v }))
                }
                open @ ("(" | "[") => {
                    let close = if open == "(" { ")" } else { "]" };
                    self.bump();
                    let mut v = self.c.ast.list();
                    let mut comma = false;
                    while !self.at(close) {
                        v.push(self.star_pattern()?);
                        comma = self.eat(",");
                        if !comma {
                            break;
                        }
                    }
                    self.expect(close)?;
                    if open == "(" && v.len() == 1 && !comma && self.c.ast.kind(v[0]) != K::MatchStar {
                        return Ok(v[0]);
                    }
                    Ok(node!(self, MatchSequence, s, { patterns: v }))
                }
                "{" => {
                    self.bump();
                    let (mut keys, mut patterns, mut rest) = (self.c.ast.list(), self.c.ast.list(), None);
                    while !self.at("}") {
                        if self.eat("**") {
                            if self.at("_") {
                                return self.fail("`_` cannot be a name here");
                            }
                            rest = Some(self.name_span()?);
                            self.eat(",");
                            break;
                        } else {
                            keys.push(self.pattern_literal(true)?);
                            self.expect(":")?;
                            patterns.push(self.pattern()?);
                        }
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect("}")?;
                    Ok(node!(self, MatchMapping, s, { keys: keys, patterns: patterns, rest: rest }))
                }
                _ => self.fail(format!("Expected a pattern but found {}", self.found())),
            },
            Tk::Word => {
                let t = self.text();
                if matches!(t.as_bytes(), b"None" | b"True" | b"False") {
                    self.bump();
                    let v = match t {
                        "None" => Raw::Null,
                        t => Raw::Bool(t == "True"),
                    };
                    return Ok(node!(self, MatchSingleton, s, { value: v }));
                }
                let sp = self.name_span()?;
                if !self.at_any(&[".", "("]) {
                    if t == "_" {
                        return Ok(node!(self, MatchAs, s, { pattern: None::<NodeId>, name: None::<Span> }));
                    }
                    return Ok(node!(self, MatchAs, s, { pattern: None::<NodeId>, name: sp }));
                }
                let mut e = node!(self, Name, s, { id: sp, ctx: "Load" });
                while self.eat(".") {
                    let attr = self.name_span()?;
                    e = node!(self, Attribute, s, { value: e, attr: attr, ctx: "Load" });
                }
                if !self.eat("(") {
                    return Ok(node!(self, MatchValue, s, { value: e }));
                }
                let (mut patterns, mut names, mut kw) = (self.c.ast.list(), self.c.ast.list(), self.c.ast.list());
                while !self.at(")") {
                    if self.is(Tk::Word) && self.look().0 == "=" {
                        names.push(self.identifier()?);
                        self.bump();
                        kw.push(self.pattern()?);
                    } else if names.is_empty() {
                        patterns.push(self.pattern()?);
                    } else {
                        return self.fail("Positional patterns cannot follow keyword patterns");
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
                Ok(node!(self, MatchClass, s, { cls: e, patterns: patterns, kwd_attrs: names, kwd_patterns: kw }))
            }
            _ => self.fail(format!("Expected a pattern but found {}", self.found())),
        }
    }

    /// A string, a number with a sign and an imaginary part, or, as a key, also a dotted name.
    fn pattern_literal(&mut self, key: bool) -> R<NodeId> {
        let v = self.arith()?;
        let (kind, child) = (|n: NodeId| self.c.ast.kind(n), |n: NodeId, f| self.c.ast.raw_node(n, f));
        let imaginary = |n: NodeId| self.c.slice_of(n).ends_with(['j', 'J']);
        let number = |n: NodeId| kind(n) == K::Constant && self.c.slice_of(n).starts_with(|c: char| c == '.' || c.is_ascii_digit());
        let signed = |n: NodeId| {
            let sign = child(n, name!("op")).is_some_and(|o| matches!(kind(o), K::USub | K::UAdd));
            number(n) || (kind(n) == K::UnaryOp && sign && child(n, name!("operand")).is_some_and(number))
        };
        let valid = match kind(v) {
            K::BinOp => {
                let op = child(v, name!("op")).is_some_and(|o| matches!(kind(o), K::Add | K::Sub));
                let left = child(v, name!("left")).is_some_and(|n| signed(n) && !imaginary(n));
                op && left && child(v, name!("right")).is_some_and(|n| number(n) && imaginary(n))
            }
            K::UnaryOp => signed(v),
            K::Attribute => {
                let mut n = v;
                while let (K::Attribute, Some(inner)) = (kind(n), child(n, name!("value"))) {
                    n = inner;
                }
                key && kind(n) == K::Name
            }
            K::Constant | K::JoinedStr | K::TemplateStr => true,
            _ => false,
        };
        if !valid {
            let message = "A pattern can only contain plain literals and names".into();
            return Err(Box::new(Diagnostic { message, span: self.c.ast.span(v) }));
        }
        Ok(v)
    }

    // ---- expressions -----------------------------------------------------------

    fn ends_expr(&self) -> bool {
        match self.c.tok.kind {
            Tk::Newline | Tk::Eof | Tk::Dedent | Tk::Indent => true,
            Tk::Punct => {
                let t = self.text();
                matches!(t.as_bytes(), b")" | b"]" | b"}" | b":" | b";" | b"=" | b"!") || (t.len() > 1 && t.ends_with('='))
            }
            Tk::Word => matches!(self.bytes(), b"in" | b"from" | b"for" | b"if" | b"async"),
            _ => false,
        }
    }

    fn star_or(&mut self, f: fn(&mut Self) -> R<NodeId>) -> R<NodeId> {
        let s = self.start();
        if self.eat("*") {
            let v = self.bit_or()?;
            return Ok(node!(self, Starred, s, { value: v, ctx: "Load" }));
        }
        f(self)
    }

    /// Comma-separated items, forming a tuple if there is a comma.
    fn tuple_of(&mut self, f: fn(&mut Self) -> R<NodeId>) -> R<NodeId> {
        let s = self.start();
        let first = self.star_or(f)?;
        if !self.at(",") {
            return Ok(first);
        }
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            if self.ends_expr() {
                break;
            }
            v.push(self.star_or(f)?);
        }
        Ok(node!(self, Tuple, s, { elts: v, ctx: "Load" }))
    }

    fn star_exprs(&mut self) -> R<NodeId> {
        self.tuple_of(Self::expr)
    }

    fn star_named_exprs(&mut self) -> R<NodeId> {
        self.tuple_of(Self::named)
    }

    fn star_or_yield(&mut self) -> R<NodeId> {
        if self.at("yield") {
            self.yield_expr()
        } else {
            self.star_exprs()
        }
    }

    /// Loop targets, which stop before `in`.
    fn targets(&mut self) -> R<NodeId> {
        let t = self.tuple_of(Self::bit_or)?;
        self.set_ctx(t, "Store")?;
        Ok(t)
    }

    fn yield_expr(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        if self.eat("from") {
            let v = self.expr()?;
            return Ok(node!(self, YieldFrom, s, { value: v }));
        }
        let v = if self.ends_expr() { None } else { Some(self.star_exprs()?) };
        Ok(node!(self, Yield, s, { value: v }))
    }

    fn named(&mut self) -> R<NodeId> {
        let s = self.start();
        let e = self.expr()?;
        if self.at(":=") {
            if self.c.ast.kind(e) != K::Name {
                return self.fail("Only a name can be assigned with `:=`");
            }
            self.set_ctx(e, "Store")?;
            self.bump();
            let v = self.expr()?;
            return Ok(node!(self, NamedExpr, s, { target: e, value: v }));
        }
        Ok(e)
    }

    fn expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            if p.eat("lambda") {
                let args = p.parameters(":", false)?;
                p.expect(":")?;
                let body = p.expr()?;
                return Ok(node!(p, Lambda, s, { args: args, body: body }));
            }
            let body = p.or_test()?;
            if !p.at("if") {
                return Ok(body);
            }
            p.bump();
            let test = p.or_test()?;
            p.expect("else")?;
            let orelse = p.expr()?;
            Ok(node!(p, IfExp, s, { test: test, body: body, orelse: orelse }))
        })
    }

    fn op(&mut self, k: K) -> NodeId {
        let t = self.bump();
        self.c.ast.push(k, t.start, t.end, &[])
    }

    fn or_test(&mut self) -> R<NodeId> {
        self.bool_op("or", K::Or, |p| p.bool_op("and", K::And, Self::not_test))
    }

    fn bool_op(&mut self, word: &'static str, k: K, next: fn(&mut Self) -> R<NodeId>) -> R<NodeId> {
        let s = self.start();
        let first = next(self)?;
        if !self.at(word) {
            return Ok(first);
        }
        let op = self.op(k);
        let mut v = vec![first, next(self)?];
        while self.eat(word) {
            v.push(next(self)?);
        }
        Ok(node!(self, BoolOp, s, { op: op, values: v }))
    }

    fn not_test(&mut self) -> R<NodeId> {
        if self.at("not") {
            let s = self.start();
            let op = self.op(K::Not);
            let v = self.nest(Self::not_test)?;
            return Ok(node!(self, UnaryOp, s, { op: op, operand: v }));
        }
        let s = self.start();
        let left = self.bit_or()?;
        let (mut ops, mut rest) = (self.c.ast.list(), self.c.ast.list());
        loop {
            let os = self.start();
            let k = match self.bytes() {
                b"<" => K::Lt,
                b">" => K::Gt,
                b"==" => K::Eq,
                b">=" => K::GtE,
                b"<=" => K::LtE,
                b"!=" => K::NotEq,
                b"in" => K::In,
                b"is" => K::Is,
                b"not" if self.look().0 == "in" => {
                    self.bump();
                    K::NotIn
                }
                _ => break,
            };
            self.bump();
            let k = if k == K::Is && self.eat("not") { K::IsNot } else { k };
            ops.push(self.c.ast.push(k, os, self.c.prev_end, &[]));
            rest.push(self.bit_or()?);
        }
        if ops.is_empty() {
            return Ok(left);
        }
        Ok(node!(self, Compare, s, { left: left, ops: ops, comparators: rest }))
    }

    fn bit_or(&mut self) -> R<NodeId> {
        self.binary(1)
    }

    fn arith(&mut self) -> R<NodeId> {
        self.binary(5)
    }

    fn binary(&mut self, min: u8) -> R<NodeId> {
        let s = self.start();
        let mut left = self.factor()?;
        while self.is(Tk::Punct) {
            let prec = match self.bytes() {
                b"|" => 1,
                b"^" => 2,
                b"&" => 3,
                b"<<" | b">>" => 4,
                b"+" | b"-" => 5,
                b"*" | b"/" | b"//" | b"%" | b"@" => 6,
                _ => break,
            };
            if prec < min {
                break;
            }
            let op = self.op(operator(self.text()).unwrap());
            let right = self.binary(prec + 1)?;
            left = node!(self, BinOp, s, { left: left, op: op, right: right });
        }
        Ok(left)
    }

    fn factor(&mut self) -> R<NodeId> {
        let s = self.start();
        let k = match self.bytes() {
            b"+" => K::UAdd,
            b"-" => K::USub,
            b"~" => K::Invert,
            _ => {
                let e = self.primary()?;
                if self.at("**") {
                    let op = self.op(K::Pow);
                    let right = self.nest(Self::factor)?;
                    return Ok(node!(self, BinOp, s, { left: e, op: op, right: right }));
                }
                return Ok(e);
            }
        };
        let op = self.op(k);
        let v = self.nest(Self::factor)?;
        Ok(node!(self, UnaryOp, s, { op: op, operand: v }))
    }

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("await") {
            self.bump();
            if self.at("await") {
                return self.unexpected();
            }
            let v = self.nest(Self::primary)?;
            return Ok(node!(self, Await, s, { value: v }));
        }
        let mut e = self.atom()?;
        while self.is(Tk::Punct) {
            if self.eat(".") {
                let attr = self.name_span()?;
                e = node!(self, Attribute, s, { value: e, attr: attr, ctx: "Load" });
            } else if self.at("(") {
                let (args, keywords) = self.args()?;
                e = node!(self, Call, s, { func: e, args: args, keywords: keywords });
            } else if self.eat("[") {
                let slice = self.slices()?;
                self.expect("]")?;
                e = node!(self, Subscript, s, { value: e, slice: slice, ctx: "Load" });
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn slices(&mut self) -> R<NodeId> {
        let s = self.start();
        let first = self.star_or(Self::slice)?;
        // A lone `*x` still makes a tuple.
        if !self.at(",") && self.c.ast.kind(first) != K::Starred {
            return Ok(first);
        }
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            if self.at("]") {
                break;
            }
            v.push(self.star_or(Self::slice)?);
        }
        Ok(node!(self, Tuple, s, { elts: v, ctx: "Load" }))
    }

    fn slice(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let ends = |p: &Self| p.at_any(&[":", "]", ","]);
            let lower = if p.at(":") { None } else { Some(p.named()?) };
            if !p.at(":") {
                return match lower {
                    Some(l) => Ok(l),
                    None => p.unexpected(),
                };
            }
            if lower.is_some_and(|l| p.c.ast.kind(l) == K::NamedExpr && p.c.ast.span(l).start == s) && !p.c.slice(s, s + 1).starts_with('(')
            {
                return p.fail("`:=` needs parentheses in a slice");
            }
            p.bump();
            let upper = if ends(p) { None } else { Some(p.expr()?) };
            let step = if p.eat(":") && !ends(p) { Some(p.expr()?) } else { None };
            Ok(node!(p, Slice, s, { lower: lower, upper: upper, step: step }))
        })
    }

    fn args(&mut self) -> R<(Vec<NodeId>, Vec<NodeId>)> {
        let open = self.start();
        self.expect("(")?;
        let (mut args, mut keywords) = (self.c.ast.list(), self.c.ast.list());
        let mut unpacked = false;
        while !self.at(")") {
            let s = self.start();
            if self.eat("**") {
                let v = self.expr()?;
                unpacked = true;
                keywords.push(node!(self, keyword, s, { arg: None::<Span>, value: v }));
            } else if self.eat("*") {
                if unpacked {
                    return self.fail("Iterable unpacking cannot follow keyword unpacking");
                }
                let v = self.expr()?;
                let e = node!(self, Starred, s, { value: v, ctx: "Load" });
                if args.is_empty() && keywords.is_empty() && self.at_any(&["for", "async"]) {
                    let g = self.comprehensions()?;
                    self.expect(")")?;
                    args.push(node!(self, GeneratorExp, open, { elt: e, generators: g }));
                    return Ok((args, keywords));
                }
                args.push(e);
            } else if self.is_name() && self.look().0 == "=" {
                let name = self.name_span()?;
                self.bump();
                let v = self.expr()?;
                keywords.push(node!(self, keyword, s, { arg: name, value: v }));
            } else {
                let e = self.named()?;
                if self.at_any(&["for", "async"]) {
                    let g = self.comprehensions()?;
                    if !args.is_empty() || !keywords.is_empty() || !self.at(")") {
                        return self.fail("A generator expression must be parenthesised unless it is the only argument");
                    }
                    self.bump();
                    args.push(node!(self, GeneratorExp, open, { elt: e, generators: g }));
                    return Ok((args, keywords));
                }
                if !keywords.is_empty() {
                    let sp = self.c.ast.span(e);
                    self.report(sp, "Positional argument follows keyword argument");
                }
                args.push(e);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok((args, keywords))
    }

    fn comprehensions(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while self.at_any(&["for", "async"]) {
            let s = self.start();
            let is_async = self.eat("async");
            self.expect("for")?;
            let target = self.targets()?;
            self.expect("in")?;
            let iter = self.or_test()?;
            let mut ifs = self.c.ast.list();
            while self.eat("if") {
                let t = self.or_test()?;
                // A walrus is not allowed here without parentheses.
                ifs.push(t);
            }
            v.push(node!(self, comprehension, s, {
                target: target, iter: iter, ifs: ifs, is_async: f64::from(u8::from(is_async)) }));
        }
        Ok(v)
    }

    fn atom(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.c.tok.kind {
            Tk::Num => {
                let t = self.bump();
                let raw = Span::new(t.start, t.end);
                if let Some(v) = small_int(self.c.slice(t.start, t.end)) {
                    return Ok(node!(self, Constant, s, { value: v, literal: "int", raw: raw }));
                }
                let text = self.c.slice(t.start, t.end).replace('_', "").to_ascii_lowercase();
                let radix = match text.get(..2) {
                    Some("0x") => 16,
                    Some("0o") => 8,
                    Some("0b") => 2,
                    _ => 10,
                };
                if radix != 10 {
                    let v = text[2..].chars().fold(0.0, |a, c| a * radix as f64 + c.to_digit(radix).unwrap_or(0) as f64);
                    return Ok(node!(self, Constant, s, { value: v, literal: "int", raw: raw }));
                }
                let (num, literal) = match text.strip_suffix('j') {
                    Some(n) => (n, "complex"),
                    None if text.contains(['.', 'e']) => (&text[..], "float"),
                    None => (&text[..], "int"),
                };
                let v: f64 = num.parse().unwrap_or(f64::NAN);
                Ok(node!(self, Constant, s, { value: v, literal: literal, raw: raw }))
            }
            Tk::Str | Tk::Template => self.strings(),
            Tk::Word => {
                let t = self.text();
                match t.as_bytes() {
                    b"None" => {
                        self.bump();
                        Ok(node!(self, Constant, s, { value: None::<bool>, literal: "None" }))
                    }
                    b"True" | b"False" => {
                        self.bump();
                        Ok(node!(self, Constant, s, { value: t == "True", literal: "bool" }))
                    }
                    _ if self.c.tok.keyword => self.unexpected(),
                    _ => {
                        let id = self.name_span()?;
                        Ok(node!(self, Name, s, { id: id, ctx: "Load" }))
                    }
                }
            }
            Tk::Punct => match self.bytes() {
                b"..." => {
                    self.bump();
                    Ok(node!(self, Constant, s, { value: None::<bool>, literal: "Ellipsis" }))
                }
                b"(" => {
                    self.bump();
                    if self.eat(")") {
                        return Ok(node!(self, Tuple, s, { elts: Vec::<NodeId>::new(), ctx: "Load" }));
                    }
                    if self.at("yield") {
                        let y = self.yield_expr()?;
                        self.expect(")")?;
                        return Ok(y);
                    }
                    let first = self.star_or(Self::named)?;
                    if self.at_any(&["for", "async"]) {
                        let g = self.comprehensions()?;
                        self.expect(")")?;
                        return Ok(node!(self, GeneratorExp, s, { elt: first, generators: g }));
                    }
                    if !self.at(",") {
                        if self.c.ast.kind(first) == K::Starred {
                            return self.fail("A starred expression cannot be used here");
                        }
                        self.expect(")")?;
                        return Ok(first);
                    }
                    let v = self.elements(first, ")")?;
                    Ok(node!(self, Tuple, s, { elts: v, ctx: "Load" }))
                }
                b"[" => {
                    self.bump();
                    if self.eat("]") {
                        return Ok(node!(self, List, s, { elts: Vec::<NodeId>::new(), ctx: "Load" }));
                    }
                    let first = self.star_or(Self::named)?;
                    if self.at_any(&["for", "async"]) {
                        let g = self.comprehensions()?;
                        self.expect("]")?;
                        return Ok(node!(self, ListComp, s, { elt: first, generators: g }));
                    }
                    let v = self.elements(first, "]")?;
                    Ok(node!(self, List, s, { elts: v, ctx: "Load" }))
                }
                b"{" => self.dict_or_set(),
                _ => self.unexpected(),
            },
            _ => self.unexpected(),
        }
    }

    /// The rest of a bracketed list whose first element is parsed.
    fn elements(&mut self, first: NodeId, close: &'static str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            if self.at(close) {
                break;
            }
            v.push(self.star_or(Self::named)?);
        }
        self.expect(close)?;
        Ok(v)
    }

    fn dict_or_set(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let (mut keys, mut values) = (Vec::<Option<NodeId>>::new(), self.c.ast.list());
        if !self.at_any(&["}", "**"]) {
            let first = self.star_or(Self::named)?;
            if self.at_any(&["for", "async"]) {
                let g = self.comprehensions()?;
                self.expect("}")?;
                return Ok(node!(self, SetComp, s, { elt: first, generators: g }));
            }
            if !self.at(":") {
                let v = self.elements(first, "}")?;
                return Ok(node!(self, Set, s, { elts: v }));
            }
            self.bump();
            let value = self.expr()?;
            if self.at_any(&["for", "async"]) {
                let g = self.comprehensions()?;
                self.expect("}")?;
                return Ok(node!(self, DictComp, s, { key: first, value: value, generators: g }));
            }
            keys.push(Some(first));
            values.push(value);
            if !self.at("}") {
                self.expect(",")?;
            }
        }
        while !self.at("}") {
            if self.eat("**") {
                let map = self.bit_or()?;
                if values.is_empty() && self.at_any(&["for", "async"]) {
                    let g = self.comprehensions()?;
                    self.expect("}")?;
                    return Ok(node!(self, DictComp, s, { key: map, value: None::<NodeId>, generators: g }));
                }
                keys.push(None);
                values.push(map);
            } else {
                keys.push(Some(self.expr()?));
                self.expect(":")?;
                values.push(self.expr()?);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        Ok(node!(self, Dict, s, { keys: keys, values: values }))
    }

    // ---- strings -----------------------------------------------------------------

    /// One or more adjacent string literals.
    fn strings(&mut self) -> R<NodeId> {
        let s = self.start();
        // Nearly every string is a single plain one, whose value is just a part of the source.
        let (text, before) = (self.text(), self.c.tok);
        let quote = text.as_bytes()[0];
        if before.kind == Tk::Str && matches!(quote, b'"' | b'\'') && !text.contains(['\\', '\r']) {
            let n = if text.len() >= 6 && text.as_bytes()[1..].starts_with(&[quote; 2]) { 3 } else { 1 };
            let mark = self.c.mark();
            self.bump();
            if !matches!(self.c.tok.kind, Tk::Str | Tk::Template) {
                let value = Span::new(before.start + n, before.end - n);
                return Ok(node!(self, Constant, s, { value: value, literal: "str" }));
            }
            self.c.reset(mark);
        }
        let mut p = Pieces::default();
        let (mut formatted, mut bytes, mut template) = (false, None, None);
        while matches!(self.c.tok.kind, Tk::Str | Tk::Template) {
            let text = self.text();
            let q = text.find(['"', '\'']).unwrap();
            let prefix = text[..q].to_ascii_lowercase();
            let raw = prefix.contains('r');
            let is_bytes = prefix.contains('b');
            if bytes.is_some_and(|b| b != is_bytes) {
                return self.fail("Cannot mix bytes and text literals");
            }
            bytes = Some(is_bytes);
            let is_template = prefix.contains('t');
            if template.is_some_and(|t| t != is_template) {
                return self.fail("Cannot mix template strings with other strings");
            }
            template = Some(is_template);
            p.template = is_template;
            let n = if text.as_bytes()[q + 1..].starts_with(&[text.as_bytes()[q]; 2])
                && text.len() >= q + if self.is(Tk::Str) { 6 } else { 3 }
            {
                3
            } else {
                1
            };
            let start = self.start();
            if self.is(Tk::Template) {
                formatted = true;
                let quote = text.as_bytes()[q];
                self.fstring_body(Some((quote, n)), raw, &mut p)?;
                self.c.prev_end = self.c.pos as u32;
                self.advance();
            } else {
                let body = &text[q + n..text.len() - n];
                if is_bytes && !body.is_ascii() {
                    return self.fail("Bytes literals can only contain ASCII characters");
                }
                self.literal(body, raw, is_bytes, start, &mut p)?;
                p.start.get_or_insert(start);
                self.bump();
            }
        }
        if !formatted {
            let literal = if bytes == Some(true) { "bytes" } else { "str" };
            return Ok(node!(self, Constant, s, { value: p.text, literal: literal }));
        }
        let end = self.c.prev_end;
        self.flush(&mut p, end);
        if p.template {
            return Ok(node!(self, TemplateStr, s, { values: p.values }));
        }
        Ok(node!(self, JoinedStr, s, { values: p.values }))
    }

    fn literal(&mut self, body: &str, raw: bool, bytes: bool, start: u32, p: &mut Pieces) -> R<()> {
        if body.is_empty() {
            return Ok(());
        }
        p.start.get_or_insert(start);
        if raw {
            p.text.push_str(&body.replace("\r\n", "\n"));
            return Ok(());
        }
        if !body.contains(['\\', '\r']) {
            p.text.push_str(body);
            return Ok(());
        }
        match cook(body, bytes) {
            Ok(t) => p.text.push_str(&t),
            Err(message) => {
                let span = Span::new(start, start + body.len() as u32);
                return Err(Box::new(Diagnostic { message: message.into(), span }));
            }
        }
        Ok(())
    }

    /// Turns the text collected so far into a constant.
    fn flush(&mut self, p: &mut Pieces, end: u32) {
        let start = p.start.take();
        if !p.text.is_empty() {
            let v = std::mem::take(&mut p.text).into_raw(&mut self.c.ast);
            let props = [(name!("value"), v), (name!("literal"), Raw::Static("str"))];
            p.values.push(self.c.ast.push(K::Constant, start.unwrap_or(end), end, &props));
        }
    }

    /// Scans f-string text from `c.pos` through the closing quote, or for a
    /// format spec (`quote` is `None`) up to the closing brace.
    fn fstring_body(&mut self, quote: Option<(u8, usize)>, raw: bool, p: &mut Pieces) -> R<()> {
        let mut from = self.c.pos;
        loop {
            let b = self.c.byte(0);
            if b == 0 && self.c.pos >= self.c.src.len() {
                return self.fail("Unterminated f-string");
            }
            let done = match quote {
                Some((q, n)) => b == q && (n == 1 || (self.c.byte(1) == q && self.c.byte(2) == q)),
                None => b == b'}',
            };
            if done {
                let body = &self.c.src[from..self.c.pos];
                self.literal(body, raw, false, from as u32, p)?;
                self.c.pos += quote.map_or(0, |q| q.1);
                return Ok(());
            }
            match b {
                b'\n' if matches!(quote, Some((_, 1))) => return self.fail("Unterminated f-string"),
                b'\\' if !raw => {
                    if self.c.byte(1) == b'N' && self.c.byte(2) == b'{' {
                        self.c.pos += self.c.rest().find('}').unwrap_or(2);
                    }
                    self.c.pos += 1;
                    if !matches!(self.c.byte(0), b'{' | b'}') {
                        self.c.eat_char();
                    }
                }
                b'\\' => {
                    self.c.pos += 1;
                    if !matches!(self.c.byte(0), b'{' | b'}') {
                        self.c.eat_char();
                    }
                }
                b'{' | b'}' if self.c.byte(1) == b && quote.is_some() => {
                    self.c.pos += 1;
                    let body = &self.c.src[from..self.c.pos];
                    self.literal(body, raw, false, from as u32, p)?;
                    self.c.pos += 1;
                    from = self.c.pos;
                }
                b'}' => {
                    self.c.tok = Token { kind: Tk::Punct, start: self.c.pos as u32, end: self.c.pos as u32 + 1, nl: false, keyword: false };
                    self.c.pos += 1;
                    return self.fail("A single `}` is not allowed in an f-string");
                }
                b'{' => {
                    let body = &self.c.src[from..self.c.pos];
                    self.literal(body, raw, false, from as u32, p)?;
                    self.replacement(raw, p)?;
                    from = self.c.pos;
                }
                _ => {
                    self.c.pos += 1;
                    self.c.eat_plain();
                }
            }
        }
    }

    /// One `{expr=!r:spec}` field, from its opening brace.
    fn replacement(&mut self, raw: bool, p: &mut Pieces) -> R<()> {
        let s = self.c.pos as u32;
        self.c.pos += 1;
        let parens = self.parens;
        self.parens += 1;
        self.advance();
        if self.at("lambda") {
            return self.fail("A `lambda` in an f-string needs parentheses");
        }
        if self.spec_depth > 2 {
            return self.fail("The fields of this f-string are nested too deeply");
        }
        let spec_depth = std::mem::take(&mut self.spec_depth);
        let value = self.star_or_yield();
        self.spec_depth = spec_depth;
        let value = value?;
        let source = Span::new(s + 1, self.start());
        let mut conversion = -1.0;
        if self.at("=") {
            self.bump();
            let text = self.c.slice(s + 1, self.start());
            p.start.get_or_insert(s + 1);
            p.text.push_str(text);
            if self.at("}") {
                conversion = f64::from(b'r');
            }
        }
        self.flush(p, s);
        if self.eat("!") {
            if self.start() != self.c.prev_end {
                return self.fail("The conversion must directly follow the `!`");
            }
            conversion = match self.bytes() {
                b"r" | b"s" | b"a" => f64::from(self.text().as_bytes()[0]),
                _ => return self.fail("Expected `r`, `s` or `a` after `!` in an f-string"),
            };
            self.bump();
        }
        let mut spec = None;
        if self.at(":=") {
            self.split(1);
        }
        if self.at(":") {
            let ss = self.start();
            let mut inner = Pieces::default();
            self.spec_depth += 1;
            let r = self.nest(|q| q.fstring_body(None, raw, &mut inner));
            self.spec_depth -= 1;
            r?;
            let end = self.c.pos as u32;
            self.flush(&mut inner, end);
            let values = inner.values.into_raw(&mut self.c.ast);
            spec = Some(self.c.ast.push(K::JoinedStr, ss, end, &[(name!("values"), values)]));
            self.c.pos += 1;
        } else if !self.at("}") {
            return self.fail(format!("Expected `}}` in the f-string but found {}", self.found()));
        }
        self.parens = parens;
        self.c.prev_end = self.c.pos as u32;
        if p.template {
            let i = node!(self, Interpolation, s, { value: value, str: source, conversion: conversion, format_spec: spec });
            p.values.push(i);
            return Ok(());
        }
        let f = node!(self, FormattedValue, s, { value: value, conversion: conversion, format_spec: spec });
        p.values.push(f);
        Ok(())
    }
}

fn operator(t: &str) -> Option<K> {
    Some(match t.as_bytes() {
        b"+" => K::Add,
        b"-" => K::Sub,
        b"*" => K::Mult,
        b"@" => K::MatMult,
        b"/" => K::Div,
        b"%" => K::Mod,
        b"**" => K::Pow,
        b"<<" => K::LShift,
        b">>" => K::RShift,
        b"|" => K::BitOr,
        b"^" => K::BitXor,
        b"&" => K::BitAnd,
        b"//" => K::FloorDiv,
        _ => return None,
    })
}
