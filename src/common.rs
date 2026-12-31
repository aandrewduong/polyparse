//! Plumbing shared by the hand-written parsers.

use crate::ast::{Ast, AstMark, Buffers, Span};
use std::borrow::Cow;

/// A syntax error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: Cow<'static, str>,
    pub span: Span,
}

impl Diagnostic {
    /// Formats as `path:line:column: message` followed by the source line.
    pub fn render(&self, path: &str, source: &str) -> String {
        let at = (self.span.start as usize).min(source.len());
        let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = source[at..].find('\n').map_or(source.len(), |i| at + i);
        let line = source[..at].matches('\n').count() + 1;
        let col = source[start..at].chars().count();
        let shown = source[start..end].trim_end();
        let width = source[at..end.min((self.span.end as usize).max(at))].chars().count().max(1);
        // Keep very long (minified) lines readable.
        let skip = col.saturating_sub(60);
        let text: String = shown.chars().skip(skip).take(120).map(|c| if c == '\t' { ' ' } else { c }).collect();
        format!("{path}:{line}:{}: {}\n  | {text}\n  | {}{}", col + 1, self.message, " ".repeat(col - skip), "^".repeat(width.min(60)))
    }
}

/// A comment, with `span` covering its delimiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comment {
    pub span: Span,
    pub block: bool,
}

pub(crate) type R<T> = Result<T, Box<Diagnostic>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tk {
    Eof,
    /// Identifier or keyword.
    Word,
    /// Identifier that can never be a keyword (escaped, raw, `#private`).
    Special,
    Punct,
    Num,
    Str,
    Char,
    Template,
    Lifetime,
    Newline,
    Indent,
    Dedent,
    JsxText,
    Bad,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token {
    pub kind: Tk,
    pub start: u32,
    pub end: u32,
    /// A line break precedes this token.
    pub nl: bool,
    /// A `Word` that is one of the language's reserved words.
    pub keyword: bool,
}

/// State common to all parsers.
pub(crate) struct Core<'a> {
    pub src: &'a str,
    pub ast: Ast<'a>,
    pub pos: usize,
    pub tok: Token,
    pub prev_end: u32,
    pub diags: Vec<Diagnostic>,
    pub comments: Vec<Comment>,
    pub lex_error: &'static str,
    pub depth: u32,
    /// Stack address when parsing began.
    stack_base: usize,
    /// How many bytes of stack this run may use.
    stack: u32,
    pub too_deep: bool,
    pub gave_up: bool,
    /// Looking ahead: errors are only counted, so they need no text.
    pub quiet: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Mark {
    pos: usize,
    tok: Token,
    prev_end: u32,
    diags: usize,
    comments: usize,
    ast: AstMark,
}

/// A set of source offsets. They are looked up far more often than added, so hashing must be cheap.
pub(crate) type Offsets = std::collections::HashSet<u32, std::hash::BuildHasherDefault<OffsetHasher>>;

#[derive(Default)]
pub(crate) struct OffsetHasher(u64);

impl std::hash::Hasher for OffsetHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32(u32::from(*b)));
    }
    fn write_u32(&mut self, n: u32) {
        // The table uses both the lowest and the highest bits.
        self.0 = (self.0 ^ u64::from(n)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(26);
    }
}

/// Deeper nesting is reported as an error.
const MAX_DEPTH: u32 = 3000;

/// Roughly where the stack ends now. Only ever compared, never dereferenced.
#[inline(always)]
fn stack_address() -> usize {
    let here = 0u8;
    std::hint::black_box(&here) as *const u8 as usize
}

pub(crate) const MAX_DIAGNOSTICS: usize = 100;

impl<'a> Core<'a> {
    pub fn new(src: &'a str, stack: u32, buffers: Buffers) -> Self {
        Core {
            src,
            ast: Ast::new(src, buffers),
            pos: 0,
            tok: Token { kind: Tk::Eof, start: 0, end: 0, nl: false, keyword: false },
            prev_end: 0,
            diags: Vec::new(),
            comments: Vec::new(),
            lex_error: "",
            depth: 0,
            stack_base: stack_address(),
            stack,
            too_deep: false,
            gave_up: false,
            quiet: false,
        }
    }
    #[inline]
    pub fn out_of_stack(&self) -> bool {
        self.depth >= MAX_DEPTH || self.stack_base.abs_diff(stack_address()) > self.stack as usize
    }
    #[inline]
    pub fn byte(&self, off: usize) -> u8 {
        self.src.as_bytes().get(self.pos + off).copied().unwrap_or(0)
    }
    pub fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }
    pub fn slice(&self, a: u32, b: u32) -> &'a str {
        &self.src[a as usize..b as usize]
    }
    pub fn slice_of(&self, n: crate::ast::NodeId) -> &'a str {
        let s = self.ast.span(n);
        self.slice(s.start, s.end)
    }
    pub fn mark(&self) -> Mark {
        Mark {
            pos: self.pos,
            tok: self.tok,
            prev_end: self.prev_end,
            diags: self.diags.len(),
            comments: self.comments.len(),
            ast: self.ast.mark(),
        }
    }
    pub fn reset(&mut self, m: Mark) {
        self.pos = m.pos;
        self.tok = m.tok;
        self.prev_end = m.prev_end;
        self.diags.truncate(m.diags);
        self.comments.truncate(m.comments);
        self.ast.reset(m.ast);
    }
    /// Advances over identifier characters.
    #[inline]
    pub fn eat_word(&mut self) {
        let b = self.src.as_bytes();
        loop {
            while b.get(self.pos).is_some_and(|c| WORD[*c as usize]) {
                self.pos += 1;
            }
            if b.get(self.pos).is_none_or(|c| *c < 0x80) {
                return;
            }
            let ch = self.rest().chars().next().unwrap();
            if !is_ident_char(ch) {
                return;
            }
            self.pos += ch.len_utf8();
        }
    }
    /// Advances over spaces and tabs.
    #[inline]
    pub fn eat_spaces(&mut self) {
        let b = self.src.as_bytes();
        while matches!(b.get(self.pos), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }
    /// Advances over characters that mean nothing special in any string.
    #[inline]
    pub fn eat_plain(&mut self) {
        let b = self.src.as_bytes();
        while b.get(self.pos).is_some_and(|c| WORD[*c as usize]) {
            self.pos += 1;
        }
    }
    /// The length of the text up to and including `*/`.
    pub fn block_comment(&self, from: usize) -> Option<usize> {
        const STEP: usize = 32;
        let b = self.src.as_bytes();
        let mut at = from;
        // Doc comments are full of `/` and `*`, so look for the pair, a block at a time.
        while let Some(block) = b.get(at..at + STEP + 1) {
            let (first, second) = (&block[..STEP], &block[1..]);
            if first.iter().zip(second).fold(false, |hit, (x, y)| hit | ((*x == b'*') & (*y == b'/'))) {
                break;
            }
            at += STEP;
        }
        let end = b.get(at..)?.windows(2).position(|w| w == b"*/")?;
        Some(at + end + 2 - self.pos)
    }
    /// Skips to the end of the current line, not consuming the break.
    pub fn eat_line(&mut self) {
        let b = self.src.as_bytes();
        self.pos = self.src[self.pos..].find('\n').map_or(b.len(), |i| self.pos + i);
        if self.pos > 0 && self.pos < b.len() && b[self.pos - 1] == b'\r' {
            self.pos -= 1;
        }
    }
    /// Moves past one character of any width.
    pub fn eat_char(&mut self) {
        self.pos += self.rest().chars().next().map_or(0, |c| c.len_utf8());
    }
    pub fn comment(&mut self, start: usize, block: bool) {
        self.comments.push(Comment { span: Span::new(start as u32, self.pos as u32), block });
    }
}

/// ASCII characters of names.
const WORD: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 128 {
        t[i] = (i as u8).is_ascii_alphanumeric() || i as u8 == b'_';
        i += 1;
    }
    t
};

/// A language's reserved words, in a table without collisions that is made while compiling.
pub(crate) struct Keywords {
    slots: [(u32, &'static str); 256],
    factor: u32,
}

impl Keywords {
    pub const fn new(words: &[&'static str]) -> Self {
        let mut factor = 0x9e37_79b1u32;
        'search: loop {
            let mut slots = [(0, ""); 256];
            let mut i = 0;
            while i < words.len() {
                let key = Self::key(words[i].as_bytes());
                let slot = (key.wrapping_mul(factor) >> 24) as usize;
                if slots[slot].0 != 0 {
                    factor = factor.wrapping_mul(0x0101_6b55) | 1;
                    continue 'search;
                }
                slots[slot] = (key, words[i]);
                i += 1;
            }
            return Keywords { slots, factor };
        }
    }
    /// The length and three characters, which differ between any two reserved words of a language.
    #[inline(always)]
    const fn key(b: &[u8]) -> u32 {
        let n = b.len();
        if n == 0 {
            return 0;
        }
        (n as u32 & 0xff) | (b[0] as u32) << 8 | (b[n / 2] as u32) << 16 | (b[n - 1] as u32) << 24
    }
    #[inline(always)]
    pub fn contains(&self, b: &[u8]) -> bool {
        let key = Self::key(b);
        let slot = &self.slots[(key.wrapping_mul(self.factor) >> 24) as usize];
        slot.0 == key && slot.1.as_bytes() == b
    }
}

/// The value of a short decimal integer, which is what nearly all number literals are.
#[inline]
pub(crate) fn small_int(t: &str) -> Option<f64> {
    let b = t.as_bytes();
    if b.len() > 9 || b.is_empty() || (b[0] == b'0' && b.len() > 1) || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(f64::from(b.iter().fold(0, |a, c| a * 10 + u32::from(c - b'0'))))
}

/// An operator of two to four characters, ready to compare in one step.
pub(crate) struct Op {
    key: u32,
    mask: u32,
    len: usize,
}

pub(crate) const fn operators<const N: usize>(list: [&str; N]) -> [Op; N] {
    let mut out = [const { Op { key: 0, mask: 0, len: 0 } }; N];
    let mut i = 0;
    while i < N {
        let b = list[i].as_bytes();
        let mut j = 0;
        while j < b.len() {
            out[i].key |= (b[j] as u32) << (8 * j);
            out[i].mask |= 0xff << (8 * j);
            j += 1;
        }
        out[i].len = b.len();
        i += 1;
    }
    out
}

/// The length of the operator at the start of `b`, given the longer ones, longest first.
#[inline]
pub(crate) fn operator_len(b: &[u8], long: &[Op]) -> usize {
    let Some(second) = b.get(1) else { return 1 };
    // Most operators and brackets are followed by a space or a name.
    if WORD[*second as usize] || matches!(second, b' ' | b'\n' | b'\r' | b'(' | b')' | b'"' | b'\'' | b';' | b',') {
        return 1;
    }
    let at = |i: usize| b.get(i).map_or(0, |c| u32::from(*c) << (8 * i));
    let word = at(0) | at(1) | at(2) | at(3);
    long.iter().find(|o| word & o.mask == o.key).map_or(1, |o| o.len)
}

pub(crate) fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || (c as u32 >= 0x80 && is_ident_char(c) && !c.is_numeric())
}

pub(crate) fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric()
        || c == '_'
        || matches!(c as u32,
            0xb7 | 0x200c | 0x200d | 0x203f | 0x2040 | 0x2118 | 0x212e | 0x309b | 0x309c
            // Combining marks, which `is_alphanumeric` only partly covers.
            | 0x300..=0x36f | 0x483..=0x487 | 0x591..=0x5bd | 0x610..=0x61a | 0x64b..=0x669
            | 0x900..=0x903 | 0x93a..=0x94f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20f0
            | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xe0100..=0xe01ef)
}

/// Builds a node ending at the last consumed token.
macro_rules! node {
    ($p:expr, $k:ident, $s:expr, { $($n:ident : $v:expr),* $(,)? }) => {{
        let start: u32 = $s;
        let props = [$( (const { $crate::ast::Field::new(stringify!($n)) }, $crate::ast::IntoRaw::into_raw($v, &mut $p.c.ast)) ),*];
        let end = $p.c.prev_end;
        $p.c.ast.push($crate::kind::Kind::$k, start, end, &props)
    }};
}
pub(crate) use node;

/// A field name for `Ast::push` and `Ast::add`.
macro_rules! name {
    ($n:literal) => {
        const { $crate::ast::Field::new($n) }
    };
}
pub(crate) use name;

/// Token helpers for a parser with a `c: Core` field and a `lex(&mut self) -> Token`.
macro_rules! common_methods {
    () => {
        #[inline]
        fn bump(&mut self) -> Token {
            let t = self.c.tok;
            self.c.prev_end = t.end;
            self.advance();
            t
        }
        /// Lexes the next token in place. Returning it to many callers instead would mean copying it right after writing
        /// it in parts, which stalls the processor.
        #[inline(never)]
        fn advance(&mut self) {
            let t = self.lex();
            let tok = &mut self.c.tok;
            tok.start = t.start;
            tok.end = t.end;
            tok.kind = t.kind;
            tok.nl = t.nl;
            tok.keyword = t.keyword;
        }
        // Always inline, so that comparing with a literal takes an instruction or two.
        #[inline(always)]
        fn at(&self, s: &str) -> bool {
            let t = self.c.tok;
            (t.end - t.start) as usize == s.len()
                && self.c.src.as_bytes()[t.start as usize..t.end as usize] == *s.as_bytes()
                && t.kind != Tk::Special
        }
        #[inline(always)]
        fn at_any(&self, s: &[&str]) -> bool {
            s.iter().any(|s| self.at(s))
        }
        #[inline(always)]
        fn eat(&mut self, s: &str) -> bool {
            let hit = self.at(s);
            if hit {
                self.bump();
            }
            hit
        }
        #[inline(always)]
        fn expect(&mut self, s: &'static str) -> R<Token> {
            if self.at(s) {
                Ok(self.bump())
            } else {
                self.expected(s)
            }
        }
        #[cold]
        fn expected(&self, s: &'static str) -> R<Token> {
            if self.c.quiet {
                return self.fail("");
            }
            self.fail(format!("Expected `{s}` but found {}", self.found()))
        }
        /// The text of the current token, as bytes. Matching on these compiles to a decision tree, but matching on a `str`
        /// compares it with one literal after another.
        #[inline(always)]
        fn bytes(&self) -> &'a [u8] {
            &self.c.src.as_bytes()[self.c.tok.start as usize..self.c.tok.end as usize]
        }
        #[inline]
        fn text(&self) -> &'a str {
            self.c.slice(self.c.tok.start, self.c.tok.end)
        }
        #[inline]
        fn start(&self) -> u32 {
            self.c.tok.start
        }
        #[inline]
        fn is(&self, k: Tk) -> bool {
            self.c.tok.kind == k
        }
        fn found(&self) -> String {
            match self.c.tok.kind {
                Tk::Eof => "end of file".into(),
                Tk::Newline => "end of line".into(),
                Tk::Indent => "indent".into(),
                Tk::Dedent => "dedent".into(),
                _ => {
                    let t = self.text();
                    if t.chars().count() > 30 {
                        format!("`{}...`", t.chars().take(30).collect::<String>().escape_debug())
                    } else {
                        format!("`{}`", t.escape_debug())
                    }
                }
            }
        }
        fn fail<T>(&self, msg: impl Into<std::borrow::Cow<'static, str>>) -> R<T> {
            let t = self.c.tok;
            let message = if t.kind == Tk::Bad { self.c.lex_error.into() } else { msg.into() };
            Err(Box::new(Diagnostic { message, span: Span::new(t.start, t.end) }))
        }
        fn unexpected<T>(&self) -> R<T> {
            if self.c.quiet {
                return self.fail("");
            }
            self.fail(format!("Unexpected {}", self.found()))
        }
        #[allow(dead_code)]
        fn report(&mut self, span: Span, msg: &'static str) {
            self.c.diags.push(Diagnostic { message: msg.into(), span });
        }
        /// Runs `f` one nesting level deeper, guarding the stack.
        fn nest<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
            if self.c.too_deep || self.c.out_of_stack() {
                self.c.too_deep = true;
                return self.fail("Code is nested too deeply");
            }
            self.c.depth += 1;
            let r = f(self);
            self.c.depth -= 1;
            r
        }
        /// Records an error; returns false once parsing should stop.
        fn recover(&mut self, e: Box<Diagnostic>) -> bool {
            if self.c.diags.last().map_or(true, |d| d.span != e.span) {
                self.c.diags.push(*e);
            }
            if self.c.too_deep || self.c.diags.len() >= MAX_DIAGNOSTICS {
                self.c.gave_up = true;
            }
            !self.c.gave_up
        }
        /// Shortens the current token to its first `n` bytes.
        #[allow(dead_code)]
        fn split(&mut self, n: u32) {
            self.c.tok.end = self.c.tok.start + n;
            self.c.pos = self.c.tok.end as usize;
        }
        /// Text of the token after the current one, and whether a line break precedes it.
        #[allow(dead_code)]
        fn peek(&mut self) -> (&'a str, Token) {
            let m = self.c.mark();
            self.advance();
            let t = self.c.tok;
            let s = self.c.slice(t.start, t.end);
            self.c.reset(m);
            (s, t)
        }
    };
}
pub(crate) use common_methods;
