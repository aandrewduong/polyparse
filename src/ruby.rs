//! Ruby 3.x. Ruby cannot be tokenised without parsing: whether `foo /x/` divides
//! or passes a regex depends on spacing and on whether `foo` is a local variable.
//! So the lexer only splits the obvious tokens, and the parser re-reads `/`, `%`,
//! `<<`, `?`, `:` and quotes as literals when a value is expected.

use crate::ast::{IntoRaw, NodeId, Opt, Raw};
use crate::common::*;
use crate::kind::Kind as K;
use crate::{Diagnostic, Span};
use std::collections::HashSet;

struct Rb<'a> {
    c: Core<'a>,
    /// Local variables per scope; the flag marks blocks, which see outer scopes.
    scopes: Vec<(Vec<&'a str>, bool)>,
    /// End of the last heredoc body: the next line break jumps here.
    heredoc_end: usize,
    /// `do` belongs to an enclosing loop or command call.
    no_do: bool,
    /// `|` closes block parameters.
    no_pipe: bool,
    /// Between `?` and `:` of a conditional.
    in_ternary: bool,
    /// `a = 1, 2` may build an array here.
    multi_ok: bool,
    /// What the next operand may be.
    command_ok: Command,
    /// In a method body, where constants, classes and `BEGIN` are not allowed.
    in_def: bool,
    /// Where the current statement starts. Only there can `alias`, `undef` and `BEGIN` be used.
    statement_start: u32,
    /// Where the last call without parentheses ended.
    command_end: u32,
    /// Where the last one that took a `do` block ended. It cannot be an operand.
    do_end: u32,
    /// A string parsed while looking for a key: its start, node and what follows it.
    ready: Option<(u32, NodeId, Place)>,
    /// Failed speculation by position, so nested code is not retried exponentially.
    failed: HashSet<(u32, Guess)>,
}

/// Where a call may leave out its parentheses: `foo 1` is a statement but no operand.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Command {
    No,
    /// In an index: `f[foo 1]`, but not `f[foo 1 do end]`.
    Paren,
    /// The first argument of a call.
    Argument,
    /// What an assignment stores, as in `x = foo 1`.
    Value,
    /// A statement, which may also start with `!`.
    Statement,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Guess {
    /// `(a, b), c = ...`
    Targets,
    /// The parentheses in the above.
    Group,
    /// `"key": value`
    Label,
}

pub(crate) fn parse(src: &str, stack: u32, buffers: crate::ast::Buffers) -> Core<'_> {
    let mut p = Rb {
        c: Core::new(src, stack, buffers),
        scopes: vec![(Vec::new(), false)],
        heredoc_end: 0,
        no_do: false,
        no_pipe: false,
        in_ternary: false,
        multi_ok: false,
        command_ok: Command::No,
        in_def: false,
        statement_start: u32::MAX,
        command_end: u32::MAX,
        do_end: u32::MAX,
        ready: None,
        failed: HashSet::new(),
    };
    if src.starts_with('\u{feff}') {
        p.c.pos = 3;
    }
    p.advance();
    let body = p.program();
    p.c.prev_end = src.len() as u32;
    let root = node!(p, Program, 0, { body: body });
    p.c.ast.set_root(root);
    p.c
}

const PUNCT: [Op; 32] = operators([
    "**=", "<=>", "===", "...", "<<=", ">>=", "&&=", "||=", "**", "==", "!=", ">=", "<=", "&&", "||", "=~", "!~", "..", "::", "<<", ">>",
    "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "=>", "->", "&.",
]);

/// Operators that can name a method, longest first.
const OP_NAMES: &[&str] = &[
    "[]=", "[]", "<=>", "===", "==", "=~", "!~", "!=", "**", "+@", "-@", "~@", "!@", "<<", ">>", "<=", ">=", "+", "-", "*", "/", "%", "&",
    "|", "^", "<", ">", "!", "~", "`",
];

static KEYWORDS: Keywords = Keywords::new(&[
    "alias",
    "and",
    "begin",
    "BEGIN",
    "break",
    "case",
    "class",
    "def",
    "defined?",
    "do",
    "else",
    "elsif",
    "end",
    "END",
    "ensure",
    "false",
    "for",
    "if",
    "in",
    "module",
    "next",
    "nil",
    "not",
    "or",
    "redo",
    "rescue",
    "retry",
    "return",
    "self",
    "super",
    "then",
    "true",
    "undef",
    "unless",
    "until",
    "when",
    "while",
    "yield",
    "__FILE__",
    "__LINE__",
    "__ENCODING__",
]);

fn is_keyword(t: &str) -> bool {
    KEYWORDS.contains(t.as_bytes())
}

/// Keywords that end or continue an expression rather than starting one.
fn is_continuation(t: &str) -> bool {
    matches!(
        t.as_bytes(),
        b"and"
            | b"do"
            | b"else"
            | b"elsif"
            | b"end"
            | b"ensure"
            | b"if"
            | b"in"
            | b"or"
            | b"rescue"
            | b"then"
            | b"unless"
            | b"until"
            | b"when"
            | b"while"
    )
}

fn binary_precedence(t: &str) -> Option<u8> {
    Some(match t.as_bytes() {
        b".." | b"..." => 2,
        b"||" => 3,
        b"&&" => 4,
        b"<=>" | b"==" | b"===" | b"!=" | b"=~" | b"!~" => 6,
        b"<" | b"<=" | b">" | b">=" => 7,
        b"|" | b"^" => 8,
        b"&" => 9,
        b"<<" | b">>" => 10,
        b"+" | b"-" => 11,
        b"*" | b"/" | b"%" => 12,
        b"**" => 14,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Only `\\` and the escaped delimiter are special.
    Single,
    Double,
    /// Escapes are left for the regex engine.
    Regex,
}

/// How to read the body of a string-like literal.
#[derive(Clone, Copy)]
struct Body {
    open: u8,
    /// Zero for heredocs, which stop at `end` instead.
    close: u8,
    end: usize,
    interpolate: bool,
    mode: Mode,
    dedent: usize,
}

/// A position in the token stream.
#[derive(Clone, Copy)]
struct Place {
    pos: usize,
    tok: Token,
    prev_end: u32,
    heredoc_end: usize,
}

struct State {
    mark: Mark,
    heredoc_end: usize,
    depth: u32,
    locals: Vec<usize>,
}

impl<'a> Rb<'a> {
    common_methods!();

    // ---- lexer --------------------------------------------------------------------

    #[inline(always)]
    fn token(&self, kind: Tk, s: usize, nl: bool) -> Token {
        let keyword = kind == Tk::Word && KEYWORDS.contains(&self.c.src.as_bytes()[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl, keyword }
    }

    fn bad(&mut self, s: usize, nl: bool, msg: &'static str) -> Token {
        self.c.lex_error = msg;
        self.token(Tk::Bad, s, nl)
    }

    #[inline(always)]
    fn lex(&mut self) -> Token {
        let mut nl = false;
        loop {
            let line_start = |p: &Self| p.c.pos == 0 || p.c.src.as_bytes()[p.c.pos - 1] == b'\n';
            match self.c.byte(0) {
                b' ' | b'\t' => self.c.eat_spaces(),
                b'\r' | 0x0b | 0x0c => self.c.pos += 1,
                b'\n' => {
                    nl = true;
                    self.c.pos = if self.heredoc_end > self.c.pos { self.heredoc_end } else { self.c.pos + 1 };
                }
                b'\\' if self.c.byte(1) == b'\n' => self.c.pos += 2,
                b'\\' if self.c.byte(1) == b'\r' && self.c.byte(2) == b'\n' => self.c.pos += 3,
                b'#' => {
                    let s = self.c.pos;
                    self.c.eat_line();
                    self.c.comment(s, false);
                }
                b'=' if line_start(self) && self.c.rest().starts_with("=begin") => {
                    let s = self.c.pos;
                    match self.c.rest().find("\n=end") {
                        Some(i) => self.c.pos += i + 5,
                        None => {
                            self.c.pos = self.c.src.len();
                            return self.bad(s, nl, "Unterminated `=begin` comment");
                        }
                    }
                    self.c.eat_line();
                    self.c.comment(s, true);
                    nl = true;
                }
                b'_' if line_start(self) && self.c.rest().starts_with("__END__") && matches!(self.c.byte(7), 0 | b'\n' | b'\r') => {
                    self.c.pos = self.c.src.len();
                }
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = &self.c.src.as_bytes()[s..];
        let kind = match self.c.byte(0) {
            0 | 4 | 26 if b.is_empty() || b[0] != 0 || self.c.pos >= self.c.src.len() => {
                self.c.pos = self.c.src.len();
                return Token { kind: Tk::Eof, start: s as u32, end: s as u32, nl, keyword: false };
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => {
                self.c.eat_word();
                if self.c.pos == s {
                    self.c.eat_char();
                    return self.bad(s, nl, "Unexpected character");
                }
                // `foo?` and `foo!`, but not `foo!=x`; `a ?b` never gets here.
                if matches!(self.c.byte(0), b'?' | b'!') {
                    let next = (self.c.byte(1), self.c.byte(2));

                    if next.0 != b'=' || matches!(next.1, b'=' | b'~' | b'>') {
                        self.c.pos += 1;
                    }
                }
                Tk::Word
            }
            b'@' | b'$' => {
                self.c.pos += 1;
                if b[0] == b'@' && self.c.byte(0) == b'@' {
                    self.c.pos += 1;
                }
                let n = self.c.pos;
                if b[0] == b'$' && self.c.byte(0).is_ascii_digit() {
                    while self.c.byte(0).is_ascii_digit() {
                        self.c.pos += 1;
                    }
                } else if !self.c.byte(0).is_ascii_digit() {
                    self.c.eat_word();
                }
                if self.c.pos == n {
                    if b[0] == b'@' || self.c.pos >= self.c.src.len() {
                        return self.bad(s, nl, "Expected a variable name");
                    }
                    // Special globals such as `$!` and `$-w`.
                    if self.c.byte(0) == b'-' {
                        self.c.pos += 1;
                    }
                    if !self.c.byte(0).is_ascii_graphic() {
                        return self.bad(s, nl, "Expected a variable name");
                    }
                    self.c.eat_char();
                }
                Tk::Special
            }
            b'0'..=b'9' => {
                self.number();
                Tk::Num
            }
            b'"' | b'\'' | b'`' => {
                self.c.pos += 1;
                Tk::Str
            }
            b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.' | b':' | b'?' | b'~' | b'=' | b'!' | b'<' | b'>' | b'+' | b'-'
            | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' => {
                self.c.pos += operator_len(b, &PUNCT);
                Tk::Punct
            }
            _ => {
                self.c.pos += 1;
                return self.bad(s, nl, "Unexpected character");
            }
        };
        self.token(kind, s, nl)
    }

    fn number(&mut self) {
        let digits = |p: &mut Self, radix: u32| {
            while (p.c.byte(0) as char).is_digit(radix) || (p.c.byte(0) == b'_' && (p.c.byte(1) as char).is_digit(radix)) {
                p.c.pos += 1;
            }
        };
        let radix = match (self.c.byte(0), self.c.byte(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'b') => 2,
            (b'0', b'o') => 8,
            _ => 10,
        };
        if radix != 10 || self.c.rest().starts_with("0d") {
            self.c.pos += 2;
            digits(self, radix);
        } else {
            digits(self, 10);
            if self.c.byte(0) == b'.' && self.c.byte(1).is_ascii_digit() {
                self.c.pos += 1;
                digits(self, 10);
            }
            let sign = usize::from(matches!(self.c.byte(1), b'+' | b'-'));
            if self.c.byte(0) | 32 == b'e' && self.c.byte(1 + sign).is_ascii_digit() {
                self.c.pos += 1 + sign;
                digits(self, 10);
            }
        }
        for suffix in *b"ri" {
            let after = self.c.byte(1);
            if self.c.byte(0) == suffix && (!(after.is_ascii_alphanumeric() || after == b'_') || (suffix == b'r' && after == b'i')) {
                self.c.pos += 1;
            }
        }
    }

    // ---- helpers ----------------------------------------------------------------------

    fn save(&self) -> State {
        State {
            mark: self.c.mark(),
            heredoc_end: self.heredoc_end,
            depth: self.c.depth,
            locals: self.scopes.iter().map(|s| s.0.len()).collect(),
        }
    }

    fn place(&self) -> Place {
        Place { pos: self.c.pos, tok: self.c.tok, prev_end: self.c.prev_end, heredoc_end: self.heredoc_end }
    }

    fn go_to(&mut self, p: Place) {
        (self.c.pos, self.c.tok, self.c.prev_end, self.heredoc_end) = (p.pos, p.tok, p.prev_end, p.heredoc_end);
    }

    fn restore(&mut self, s: State) {
        self.ready = None;
        self.c.reset(s.mark);
        self.heredoc_end = s.heredoc_end;
        self.c.depth = s.depth;
        self.scopes.truncate(s.locals.len());
        for (scope, n) in self.scopes.iter_mut().zip(s.locals) {
            scope.0.truncate(n);
        }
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

    /// Like `attempt`, but never retries a guess that failed at this position.
    fn guess<T>(&mut self, kind: Guess, f: impl FnOnce(&mut Self) -> R<T>) -> Option<T> {
        let key = (self.start(), kind);
        if self.failed.contains(&key) {
            return None;
        }
        let r = self.attempt(f);
        // Running out of depth says nothing about the code itself.
        if r.is_none() && !self.c.too_deep {
            self.failed.insert(key);
        }
        r
    }

    /// Runs `f` inside brackets or a body, where outer restrictions are lifted.
    fn fresh<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = (self.no_do, self.no_pipe, self.in_ternary, self.multi_ok, self.command_ok);
        (self.no_do, self.no_pipe, self.in_ternary, self.multi_ok, self.command_ok) = (false, false, false, false, Command::No);
        let r = f(self);
        (self.no_do, self.no_pipe, self.in_ternary, self.multi_ok, self.command_ok) = saved;
        r
    }

    fn scoped<T>(&mut self, block: bool, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        self.scopes.push((Vec::new(), block));
        let n = self.scopes.len();
        let r = self.fresh(f);
        self.scopes.truncate(n - 1);
        r
    }

    fn declare(&mut self, name: &'a str) {
        if !self.is_local(name) {
            self.scopes.last_mut().unwrap().0.push(name);
        }
    }

    fn is_local(&self, name: &str) -> bool {
        for (names, block) in self.scopes.iter().rev() {
            if names.contains(&name) {
                return true;
            }
            if !block {
                break;
            }
        }
        false
    }

    /// Whitespace directly precedes the current token.
    fn spaced(&self) -> bool {
        self.start() > 0 && self.c.src.as_bytes()[self.start() as usize - 1].is_ascii_whitespace()
    }

    /// The byte directly after the current token.
    fn after(&self) -> u8 {
        self.c.src.as_bytes().get(self.c.tok.end as usize).copied().unwrap_or(0)
    }

    fn is_name(&self) -> bool {
        self.is(Tk::Word) && !self.c.tok.keyword
    }

    /// `name:` as in keyword arguments, but not `A::B`.
    fn at_label(&self) -> bool {
        let e = self.c.tok.end as usize;
        self.is(Tk::Word) && self.after() == b':' && self.c.src.as_bytes().get(e + 1) != Some(&b':')
    }

    /// At an operator token on the same line.
    fn op(&self, s: &str) -> bool {
        !self.c.tok.nl && self.at(s)
    }

    // ---- statements ---------------------------------------------------------------------

    fn program(&mut self) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        loop {
            v.extend(self.statements());
            if self.is(Tk::Eof) || self.c.gave_up {
                return v;
            }
            // A stray `end`, `}` and so on.
            let e = self.unexpected::<()>().unwrap_err();
            self.recover(e);
            self.bump();
        }
    }

    fn ends_body(&self) -> bool {
        self.is(Tk::Eof)
            || self.at_any(&["}", ")", "]"])
            || (self.is(Tk::Word)
                && matches!(self.bytes(), b"end" | b"else" | b"elsif" | b"when" | b"in" | b"rescue" | b"ensure")
                && !self.at_label())
    }

    fn statements(&mut self) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.c.gave_up {
            if self.eat(";") {
                continue;
            }
            if self.ends_body() {
                break;
            }
            let (s, depth) = (self.start(), self.c.depth);
            let r = self.statement().and_then(|n| {
                if self.c.tok.nl || self.at(";") || self.ends_body() {
                    Ok(n)
                } else {
                    self.fail(format!("Expected a new line but found {}", self.found()))
                }
            });
            match r {
                Ok(n) => v.push(n),
                Err(e) => {
                    self.c.depth = depth;
                    if self.recover(e) {
                        // Resume on the next line.
                        if self.start() == s {
                            self.bump();
                        }
                        while !self.c.tok.nl && !self.is(Tk::Eof) {
                            self.bump();
                        }
                    }
                    v.push(node!(self, Error, s, {}));
                }
            }
        }
        v
    }

    /// A statement with any trailing modifiers.
    fn statement(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.statement_start = s;
            let mut n = p.expr_statement()?;
            while !p.c.tok.nl && p.is(Tk::Word) {
                n = match p.bytes() {
                    b"if" => {
                        p.bump();
                        let c = p.expr()?;
                        node!(p, If, s, { test: c, body: vec![n], modifier: true })
                    }
                    b"unless" => {
                        p.bump();
                        let c = p.expr()?;
                        node!(p, Unless, s, { test: c, body: vec![n], modifier: true })
                    }
                    b"while" => {
                        p.bump();
                        let c = p.expr()?;
                        node!(p, While, s, { test: c, body: vec![n], modifier: true })
                    }
                    b"until" => {
                        p.bump();
                        let c = p.expr()?;
                        node!(p, Until, s, { test: c, body: vec![n], modifier: true })
                    }
                    b"rescue" => {
                        p.bump();
                        let c = p.expr_statement()?;
                        node!(p, RescueModifier, s, { expression: n, rescue: c })
                    }
                    _ => break,
                };
            }
            Ok(n)
        })
    }

    fn expr_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("*") || self.at("(") {
            // `*a, b = x` and `(a, b), c = x`.
            let targets = self.guess(Guess::Targets, |p| {
                let first = p.target_item()?;
                p.target_list(first)
            });
            if let Some(t) = targets {
                return self.multi_assign(s, t);
            }
        }
        self.multi_ok = true;
        let e = self.expr();
        self.multi_ok = false;
        let e = e?;
        if self.op(",") && self.is_target(e) {
            let first = self.to_target(e)?;
            let targets = self.target_list(first)?;
            return self.multi_assign(s, targets);
        }
        Ok(e)
    }

    /// `and`, `or` and `not`, the loosest operators.
    fn expr(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut left = self.not_expr()?;
        // Ruby 4 lets these lead a continuation line.
        while self.at_any(&["and", "or"]) {
            if matches!(self.c.ast.kind(left), K::Assignment | K::OperatorAssignment) && self.command_end == self.c.prev_end {
                return self.fail(format!("The assignment needs parentheses before {}", self.found()));
            }
            let and = self.at("and");
            self.bump();
            let right = self.not_expr()?;
            left = if and { node!(self, And, s, { left: left, right: right }) } else { node!(self, Or, s, { left: left, right: right }) };
        }
        Ok(left)
    }

    fn not_expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            if p.at("not") && !p.at_label() {
                p.bump();
                if p.at("(") && !p.spaced() {
                    // `not(a).b` calls `b` on the result.
                    let ps = p.start();
                    p.bump();
                    let body = p.fresh(|p| Ok(p.statements()))?;
                    p.expect(")")?;
                    let e = node!(p, Parentheses, ps, { body: body });
                    return Ok(node!(p, Not, s, { expression: e }));
                }
                let e = p.not_expr()?;
                return Ok(node!(p, Not, s, { expression: e }));
            }
            let e = p.command_arg()?;
            // `case foo 1 in 2 then` matches the call; a command is no operand.
            if p.command_end == p.c.prev_end {
                return Ok(e);
            }
            if p.op("=>") {
                p.bump();
                let pat = p.top_pattern()?;
                return Ok(node!(p, MatchRequired, s, { value: e, pattern: pat }));
            }
            if p.op("in") {
                p.bump();
                let pat = p.top_pattern()?;
                return Ok(node!(p, MatchPredicate, s, { value: e, pattern: pat }));
            }
            Ok(e)
        })
    }

    // ---- assignment -------------------------------------------------------------------------

    fn is_target(&self, id: NodeId) -> bool {
        let ast = &self.c.ast;
        match ast.kind(id) {
            // `$1` and friends are read-only.
            K::GlobalVariable => !self.c.slice_of(id)[1..].starts_with(|c: char| ('1'..='9').contains(&c)),
            K::LocalVariable | K::InstanceVariable | K::ClassVariable | K::Constant | K::ConstantPath | K::Index => true,
            // Only `foo` and `a.foo`, without arguments or a block.
            K::MethodCall => {
                ast.raw(id, name!("arguments")).is_none()
                    && ast.raw(id, name!("block")).is_none()
                    && matches!(ast.raw(id, name!("name")), Some(Raw::Text(n)) if !self.c.slice(n.start, n.end).ends_with(['?', '!']))
            }
            _ => false,
        }
    }

    /// Turns a parsed expression into an assignment target, declaring new locals.
    fn to_target(&mut self, id: NodeId) -> R<NodeId> {
        if self.in_def && matches!(self.c.ast.kind(id), K::Constant | K::ConstantPath) {
            return Err(Box::new(Diagnostic { message: "Constants cannot be set in a method".into(), span: self.c.ast.span(id) }));
        }
        if !self.is_target(id) {
            return Err(Box::new(Diagnostic { message: "Cannot assign to this expression".into(), span: self.c.ast.span(id) }));
        }
        if self.c.ast.kind(id) == K::MethodCall && self.c.ast.raw_node(id, name!("receiver")).is_none() {
            if let Some(Raw::Text(n)) = self.c.ast.raw(id, name!("name")) {
                self.declare(self.c.slice(n.start, n.end));
                return Ok(self.c.ast.push(K::LocalVariable, n.start, n.end, &[(name!("name"), Raw::Text(n))]));
            }
        }
        Ok(id)
    }

    fn target_item(&mut self) -> R<NodeId> {
        self.nest(Self::target_item_inner)
    }

    fn target_item_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("*") {
            self.bump();
            let t = if self.at_any(&[",", "=", ")", "in", "|"]) { None } else { Some(self.target_item()?) };
            return Ok(node!(self, Splat, s, { expression: t }));
        }
        if self.at("(") {
            let group = self.guess(Guess::Group, |p| {
                p.bump();
                let first = p.target_item()?;
                let v = p.targets_after(first, ")")?;
                p.expect(")")?;
                if p.at_any(&[".", "&.", "["]) {
                    p.unexpected()
                } else {
                    Ok(node!(p, MultiTarget, s, { targets: v }))
                }
            });
            if let Some(g) = group {
                return Ok(g);
            }
        }
        let e = self.fresh(|p| {
            let s = p.start();
            let e = p.primary()?;
            p.postfix(s, e, Command::No)
        })?;
        self.to_target(e)
    }

    fn targets_after(&mut self, first: NodeId, close: &str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            let splat = v.iter().any(|t| self.c.ast.kind(*t) == K::Splat);
            if splat && (self.at(close) || self.at("*")) {
                return self.fail("Only one target can take the rest of the values");
            }
            if self.at(close) {
                break;
            }
            v.push(self.target_item()?);
        }
        Ok(v)
    }

    /// The targets of a multiple assignment, with `=` next.
    fn target_list(&mut self, first: NodeId) -> R<Vec<NodeId>> {
        let single = !self.at(",");
        let v = self.targets_after(first, "=")?;
        if !self.at("=") || (single && self.c.ast.kind(v[0]) != K::Splat && self.c.ast.kind(v[0]) != K::MultiTarget) {
            return self.fail(format!("Expected `=` but found {}", self.found()));
        }
        Ok(v)
    }

    fn multi_assign(&mut self, s: u32, mut targets: Vec<NodeId>) -> R<NodeId> {
        // `(a, b) = c` is `a, b = c`, unless a comma follows the parentheses.
        if let [only] = targets[..] {
            if self.c.ast.kind(only) == K::MultiTarget && self.c.ast.span(only).end == self.c.prev_end {
                targets = self.c.ast.raw_list(only, name!("targets"));
            }
        }
        for t in &targets {
            if matches!(self.c.ast.raw(*t, name!("safe")), Some(Raw::Bool(true))) {
                return Err(Box::new(Diagnostic { message: "`&.` cannot be used here".into(), span: self.c.ast.span(*t) }));
            }
        }
        self.bump();
        let value = self.assigned_value(true, Command::Value, true)?;
        Ok(node!(self, MultiAssignment, s, { targets: targets, value: value }))
    }

    /// The right-hand side of `=`. `multi` allows `a = 1, *b`.
    fn assigned_value(&mut self, multi: bool, command: Command, targets: bool) -> R<NodeId> {
        let s = self.start();
        self.command_ok = command;
        let mut v = if multi && self.at("*") { self.splat()? } else { self.arg()? };
        let list = multi && self.do_end != self.c.prev_end && (self.op(",") || self.c.ast.kind(v) == K::Splat);
        if list {
            let mut items = vec![v];
            while self.op(",") {
                self.bump();
                items.push(if self.at("*") { self.splat()? } else { self.arg()? });
            }
            v = node!(self, Array, s, { elements: items });
        }
        // `a = 1, 2 rescue 3` and `a, b = foo 1 rescue 2` rescue the whole statement instead.
        let command = self.command_end == self.c.prev_end;
        if self.op("rescue") && !(if targets { command } else { list }) {
            self.bump();
            let r = if targets || command { self.expr_statement()? } else { self.arg()? };
            v = node!(self, RescueModifier, s, { expression: v, rescue: r });
        }
        Ok(v)
    }

    fn splat(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let e = if self.at_any(&[",", ")", "]"]) { None } else { Some(self.arg()?) };
        Ok(node!(self, Splat, s, { expression: e }))
    }

    // ---- operators -------------------------------------------------------------------------------

    /// An `arg` that may also be a call without parentheses.
    fn command_arg(&mut self) -> R<NodeId> {
        self.command_ok = Command::Statement;
        let r = self.arg();
        self.command_ok = Command::No;
        r
    }

    /// An expression without `and`/`or`/`not` or modifiers.
    fn arg(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let test = p.binary(0)?;
            if !p.op("?") || p.do_end == p.c.prev_end {
                return Ok(test);
            }
            p.bump();
            let saved = std::mem::replace(&mut p.in_ternary, true);
            let a = p.arg();
            p.in_ternary = saved;
            let a = a?;
            // `x ? a :b` leaves the colon attached to `b`.
            p.expect(":")?;
            let b = p.arg()?;
            Ok(node!(p, Ternary, s, { test: test, consequent: a, alternate: b }))
        })
    }

    fn binary(&mut self, min: u8) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["..", "..."]) {
            let op = self.bump();
            let hi = self.binary(2)?;
            return Ok(node!(self, Range, s, { left: None::<NodeId>, operator: Span::new(op.start, op.end), right: hi }));
        }
        if self.at("defined?") && self.after() != b'(' {
            // `defined? a && b` covers the whole expression; `defined?(a) && b` does not.
            self.bump();
            self.command_ok = Command::No;
            let e = self.arg()?;
            return Ok(node!(self, Defined, s, { expression: e }));
        }
        let mut left = self.unary()?;
        while self.is(Tk::Punct) && self.do_end != self.c.prev_end && (!self.c.tok.nl || self.at_any(&["&&", "||"])) {
            let t = self.text();
            let Some(prec) = binary_precedence(t) else { break };
            if prec <= min || (t == "|" && self.no_pipe) {
                break;
            }
            let op = self.bump();
            let op = Span::new(op.start, op.end);
            if prec == 2 {
                let hi = if self.ends_range() { None } else { Some(self.binary(2)?) };
                left = node!(self, Range, s, { left: left, operator: op, right: hi });
                continue;
            }
            let right = self.nest(|p| p.binary(if t == "**" { prec - 1 } else { prec }))?;
            if t == "=~" && self.c.ast.kind(left) == K::RegularExpression {
                self.declare_captures(left);
            }
            let equality = ["==", "!=", "===", "=~", "!~", "<=>"];
            if equality.contains(&t) && !self.c.tok.nl && self.at_any(&equality) {
                return self.fail(format!("Parentheses are needed before {}", self.found()));
            }
            left = match t.as_bytes() {
                b"&&" => node!(self, And, s, { left: left, right: right }),
                b"||" => node!(self, Or, s, { left: left, right: right }),
                _ => node!(self, BinaryCall, s, { receiver: left, operator: op, argument: right }),
            };
        }
        Ok(left)
    }

    /// `/(?<year>\d+)/ =~ x` assigns `year`.
    fn declare_captures(&mut self, regex: NodeId) {
        let span = self.c.ast.span(regex);
        let text = self.c.slice(span.start, span.end);
        // Interpolation turns this off.
        if text.contains("#{") {
            return;
        }
        for (i, _) in text.match_indices("(?<") {
            let name = text[i + 3..].split('>').next().unwrap_or("");
            if name.starts_with(|c: char| c == '_' || c.is_lowercase()) && name.chars().all(is_ident_char) && !is_keyword(name) {
                self.declare(name);
            }
        }
    }

    /// Whether a range has no end. A line break does not end it: `1..` takes the next line's value.
    fn ends_range(&self) -> bool {
        self.is(Tk::Eof)
            || self.at_any(&[")", "]", "}", ",", ";", "=>", "&.", ".", "|", "=", "&&", "||", "==", "?", ":"]) && !self.starts_literal()
            || self.at_any(&["<", ">", "<=", ">=", "<=>", "!=", ">>", "===", "=~"])
            || (self.at("<<") && self.after().is_ascii_whitespace())
            || (self.is(Tk::Word)
                && is_continuation(self.text())
                && !matches!(self.bytes(), b"if" | b"unless" | b"while" | b"until")
                && !self.at_label())
    }

    /// At `:symbol` or `?c`.
    fn starts_literal(&self) -> bool {
        (self.at(":") && !self.after().is_ascii_whitespace()) || (self.at("?") && self.char_literal().is_some())
    }

    /// Whether no value can start at the current token.
    fn ends_value(&self) -> bool {
        self.c.tok.nl
            || self.is(Tk::Eof)
            || self.at_any(&[")", "]", "}", ",", ";", "=>", "&.", ".", "|", "=", "&&", "||", "=="])
            || (self.at("?") && self.char_literal().is_none())
            || (self.at(":") && matches!(self.after(), b' ' | b'\n' | b'\r' | b'\t'))
            || (self.is(Tk::Word) && is_continuation(self.text()) && !self.at_label())
    }

    fn unary(&mut self) -> R<NodeId> {
        self.nest(Self::unary_inner)
    }

    fn unary_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        let multi = std::mem::take(&mut self.multi_ok);
        let command = std::mem::replace(&mut self.command_ok, Command::No);
        if self.at_any(&["!", "~", "+", "-", "!~"]) {
            self.split(1);
            let t = self.bump();
            let op = Span::new(t.start, t.end);
            let sign = self.c.slice(t.start, t.end);
            if matches!(sign, "-" | "+") && self.is(Tk::Num) && !self.spaced() {
                // `-2.abs` negates first, `-2 ** 2` afterwards.
                let ns = self.start();
                let n = self.primary()?;
                if sign == "+" || !self.op("**") {
                    if let Some(Raw::Num(v)) = self.c.ast.raw(n, name!("value")) {
                        self.c.ast.set(n, name!("value"), Raw::Num(if sign == "-" { -v } else { v }));
                    }
                    self.c.ast.set(n, name!("raw"), Raw::Text(Span::new(s, self.c.prev_end)));
                    self.c.ast.set_span(n, Span::new(s, self.c.prev_end));
                    return self.postfix(s, n, command);
                }
                self.bump();
                let r = self.nest(|p| p.binary(13))?;
                let e = node!(self, BinaryCall, ns, { receiver: n, operator: "**", argument: r });
                return Ok(node!(self, UnaryCall, s, { operator: op, receiver: e }));
            }
            // Unary minus binds looser than `**`; the others bind tighter.
            let e = if self.c.slice(t.start, t.end) == "-" {
                self.binary(13)?
            } else {
                // `!foo 1` is a statement, never a value.
                self.command_ok = if sign == "!" && command == Command::Statement { command } else { Command::No };
                self.unary()?
            };
            return Ok(node!(self, UnaryCall, s, { operator: op, receiver: e }));
        }
        self.command_ok = command;
        let e = self.primary()?;
        self.command_ok = Command::No;
        if matches!(self.c.ast.kind(e), K::Alias | K::Undef) {
            return Ok(e);
        }
        let e = self.postfix(s, e, command)?;
        // A target directly before `=` is assigned to, whatever surrounds it: `a && b = 1`.
        if self.c.tok.nl || !self.is(Tk::Punct) || !self.text().ends_with('=') || !self.is_target(e) {
            return Ok(e);
        }
        // `foo x = bar 1` is not allowed, unlike `y = x = bar 1`.
        let command = if command >= Command::Value { Command::Value } else { Command::No };
        let t = self.text();
        if t == "=" {
            let target = self.to_target(e)?;
            self.bump();
            let v = self.assigned_value(multi, command, false)?;
            return Ok(node!(self, Assignment, s, { target: target, value: v }));
        }
        if matches!(
            t.as_bytes(),
            b"+=" | b"-=" | b"*=" | b"/=" | b"%=" | b"**=" | b"&=" | b"|=" | b"^=" | b"<<=" | b">>=" | b"&&=" | b"||="
        ) {
            let target = self.to_target(e)?;
            let op = self.bump();
            let v = self.assigned_value(false, command, false)?;
            return Ok(node!(self, OperatorAssignment, s, { target: target, operator: Span::new(op.start, op.end - 1), value: v }));
        }
        Ok(e)
    }

    // ---- calls ----------------------------------------------------------------------------------------

    /// Whether the current token starts the first argument of a call without parentheses.
    fn command_arg_ahead(&mut self) -> bool {
        if self.c.tok.nl || !self.spaced() {
            // `puts"x"` and `puts:x` are legal, if unusual.
            return !self.c.tok.nl
                && (matches!(self.c.tok.kind, Tk::Str | Tk::Special | Tk::Num)
                    || (self.is(Tk::Word) && !is_continuation(self.text()))
                    || self.at_any(&["->", "!", "~"])
                    || (self.at(":") && !self.in_ternary && !self.after().is_ascii_whitespace()));
        }
        let next = self.after();
        let tight = !next.is_ascii_whitespace() && next != 0;
        match self.c.tok.kind {
            Tk::Num | Tk::Str | Tk::Special => true,
            Tk::Word => self.at_label() && !self.in_ternary || !is_continuation(self.text()),
            Tk::Punct => match self.bytes() {
                b"(" | b"->" | b"!" | b"~" => true,
                b"[" => true,
                b"::" => tight,
                b":" => tight && !self.in_ternary && next != b':',
                b"-" | b"+" | b"*" | b"&" | b"**" => tight && next != b'=',
                b"/" => tight && next != b'=',
                b"<<" => self.heredoc_tag().is_some(),
                b"%" | b"%=" => self.percent_literal().is_some(),
                b"?" => self.char_literal().is_some(),
                b".." | b"..." => false,
                _ => false,
            },
            _ => false,
        }
    }

    /// `?x`: the length of the character part.
    fn char_literal(&self) -> Option<usize> {
        let r = &self.c.src[self.c.tok.end as usize..];
        let first = r.chars().next()?;
        if first.is_whitespace() {
            return None;
        }
        let n = if first == '\\' {
            let e = r[1..].chars().next()?;
            1 + match e {
                'u' if r[2..].starts_with('{') => r[1..].find('}')? + 1,
                'u' => 5,
                'x' => 1 + r[2..].bytes().take(2).filter(u8::is_ascii_hexdigit).count(),
                'C' | 'M' => 3,
                'c' => 2,
                _ => e.len_utf8(),
            }
        } else {
            first.len_utf8()
        };
        (n <= r.len() && !r[n..].starts_with(is_ident_char)).then_some(n)
    }

    /// `%w[`: the type letter (or `Q`) and the offset of the opening delimiter.
    fn percent_literal(&self) -> Option<(u8, usize)> {
        let i = self.start() as usize + 1;
        let b = self.c.src.as_bytes();
        let (c, d) = (*b.get(i)?, b.get(i + 1).copied().unwrap_or(0));
        let delim = |d: u8| d.is_ascii_punctuation();
        if matches!(c, b'w' | b'W' | b'i' | b'I' | b'q' | b'Q' | b'r' | b's' | b'x') && delim(d) {
            return Some((c, i + 1));
        }
        (delim(c) && c != b'=').then_some((b'Q', i))
    }

    /// The arguments of a call without parentheses.
    fn command_args(&mut self) -> R<Vec<NodeId>> {
        let saved = std::mem::replace(&mut self.no_do, true);
        let multi = std::mem::take(&mut self.multi_ok);
        self.command_ok = Command::No;
        let r = self.nest(|p| p.arg_list(None, true));
        self.no_do = saved;
        self.multi_ok = multi;
        r
    }

    fn paren_args(&mut self) -> R<Vec<NodeId>> {
        self.bump();
        let v = self.fresh(|p| p.arg_list(Some(")"), true))?;
        self.expect(")")?;
        Ok(v)
    }

    /// Call arguments. Bare `k: v` pairs are gathered into a brace-less hash.
    fn arg_list(&mut self, close: Option<&str>, commands: bool) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        let mut pairs = self.c.ast.list();
        let mut pairs_start = 0;
        loop {
            if close.is_some_and(|c| self.at(c)) {
                break;
            }
            let s = self.start();
            if self.at("*") {
                if !pairs.is_empty() {
                    return self.fail("`*` cannot follow keyword arguments");
                }
                v.push(self.splat()?);
            } else if self.at("&") {
                self.bump();
                let e = if self.at(")") { None } else { Some(self.arg()?) };
                v.push(node!(self, BlockArgument, s, { expression: e }));
                if self.at(",") && !self.c.tok.nl {
                    return self.fail("Nothing can follow a block argument");
                }
            } else if self.at("...") && matches!(self.peek().0, ")" | ",") {
                self.bump();
                v.push(node!(self, ForwardingArguments, s, {}));
            } else if let Some(p) = self.pair()? {
                if pairs.is_empty() {
                    pairs_start = s;
                }
                pairs.push(p);
            } else {
                // `foo bar 1` and `foo(bar 1)`, but not `foo 1, bar 2` or `[bar 1]`.
                self.command_ok = match close {
                    _ if !commands || !v.is_empty() || !pairs.is_empty() => Command::No,
                    Some("]") => Command::Paren,
                    _ => Command::Argument,
                };
                let e = self.arg()?;
                if self.op("=>") {
                    self.bump();
                    let value = self.arg()?;
                    if pairs.is_empty() {
                        pairs_start = s;
                    }
                    pairs.push(node!(self, Pair, s, { key: e, value: value }));
                } else if pairs.is_empty() {
                    v.push(e);
                } else {
                    return self.fail(format!("Expected `=>` but found {}", self.found()));
                }
            }
            if !(if close.is_some() { self.at(",") } else { self.op(",") }) {
                break;
            }
            self.bump();
        }
        if !pairs.is_empty() {
            let end = self.c.ast.span(pairs[pairs.len() - 1]).end;
            let h = node!(self, Hash, pairs_start, { braces: false, elements: pairs });
            self.c.ast.set_span(h, Span::new(pairs_start, end));
            // A block argument always comes last.
            let at = v.iter().position(|a| self.c.ast.kind(*a) == K::BlockArgument).unwrap_or(v.len());
            v.insert(at, h);
        }
        Ok(v)
    }

    /// `key: value`, `"key": value`, `key:` or `**hash`, if one starts here.
    fn pair(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        if self.at("**") {
            self.bump();
            let e = if self.at_any(&[")", "}", ",", "]"]) { None } else { Some(self.arg()?) };
            return Ok(Some(node!(self, DoubleSplat, s, { expression: e })));
        }
        let key;
        if self.at_label() {
            let t = self.bump();
            key = node!(self, Symbol, s, { value: Span::new(t.start, t.end) });
            self.bump();
        } else if self.is(Tk::Str) && !self.at("`") {
            // `"quoted key": value`
            let (start, before) = (self.start(), self.place());
            let e = self.string_literal()?;
            if !self.at(":") || self.spaced() || self.after() == b':' {
                // Not a key: go back, and let the expression pick up the parsed string.
                self.ready = Some((start, e, self.place()));
                self.go_to(before);
                return Ok(None);
            }
            self.bump();
            self.string_to_symbol(e);
            key = e;
        } else {
            return Ok(None);
        }
        // After a label `if` starts a value; it is never a modifier.
        let ends = self.at_any(&[",", ";", ")", "}", "]"])
            || self.is(Tk::Eof)
            || (self.is(Tk::Word)
                && is_continuation(self.text())
                && !matches!(self.bytes(), b"if" | b"unless" | b"while" | b"until")
                && !self.at_label());
        let value = if ends { None } else { Some(self.arg()?) };
        Ok(Some(node!(self, Pair, s, { key: key, value: value })))
    }

    /// A `{}` or `do` block, if one follows and may attach here.
    fn block(&mut self) -> R<Option<NodeId>> {
        if self.op("{") || (self.op("do") && !self.no_do) {
            return self.block_here().map(Some);
        }
        Ok(None)
    }

    fn block_here(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let close = if p.at("{") { "}" } else { "end" };
            p.bump();
            p.scoped(true, |p| {
                let mut params = None;
                if p.at("||") {
                    p.bump();
                } else if p.at("|") {
                    params = Some(p.block_params()?);
                }
                if close == "}" {
                    let body = p.statements();
                    p.expect("}")?;
                    return Ok(node!(p, Block, s, { parameters: params, body: body }));
                }
                let (body, rescues, orelse, ensure) = p.rescue_body()?;
                p.expect("end")?;
                Ok(node!(p, Block, s, { parameters: params, body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) }))
            })
        })
    }

    fn block_params(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let saved = std::mem::replace(&mut self.no_pipe, true);
        let list = self.params("|");
        self.no_pipe = saved;
        let list = list?;
        let mut locals = self.c.ast.list();
        if self.eat(";") {
            while !self.at("|") {
                let ls = self.start();
                let n = self.parameter_name()?;
                locals.push(node!(self, LocalVariable, ls, { name: n }));
                if !self.eat(",") {
                    break;
                }
            }
        }
        self.expect("|")?;
        self.unique_names(&list, &locals);
        Ok(node!(self, Parameters, s, { parameters: list, locals: Opt(locals) }))
    }

    fn local_name(&mut self) -> R<Span> {
        if !self.is_name() {
            return self.fail(format!("Expected a name but found {}", self.found()));
        }
        self.declare(self.text());
        let t = self.bump();
        Ok(Span::new(t.start, t.end))
    }

    /// The name of a parameter, which cannot be a constant.
    fn parameter_name(&mut self) -> R<Span> {
        if self.text().starts_with(char::is_uppercase) {
            return self.fail("A parameter cannot be a constant");
        }
        self.local_name()
    }

    /// Formal parameters up to `close` (not consumed).
    fn params(&mut self, close: &str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        let mut last = 0;
        loop {
            if self.at(close) || self.at(";") || (close.is_empty() && self.c.tok.nl && v.is_empty()) {
                break;
            }
            let s = self.start();
            let optional_name = |p: &mut Self| if p.is_name() { p.parameter_name().map(Some) } else { Ok(None) };
            v.push(if self.eat("*") {
                let name = optional_name(self)?;
                node!(self, RestParameter, s, { name: name })
            } else if self.eat("**") {
                if self.eat("nil") {
                    node!(self, NoKeywordsParameter, s, {})
                } else {
                    let name = optional_name(self)?;
                    node!(self, KeywordRestParameter, s, { name: name })
                }
            } else if self.eat("&") {
                let name = optional_name(self)?;
                node!(self, BlockParameter, s, { name: name })
            } else if self.eat("...") {
                node!(self, ForwardingParameter, s, {})
            } else if self.at("(") {
                self.destructured()?
            } else if self.at_label() {
                if self.text().starts_with(char::is_uppercase) {
                    return self.fail("A parameter cannot be a constant");
                }
                // Unlike other parameters, these may be named after a keyword: `do:`.
                self.declare(self.text());
                let t = self.bump();
                let name = Span::new(t.start, t.end);
                self.bump();
                let none = self.c.tok.nl || self.at(",") || self.at(close) || self.at(";");
                let default = if none { None } else { Some(self.arg()?) };
                node!(self, KeywordParameter, s, { name: name, default: default })
            } else {
                let name = self.parameter_name()?;
                if self.eat("=") {
                    let default = self.arg()?;
                    node!(self, OptionalParameter, s, { name: name, default: default })
                } else {
                    node!(self, RequiredParameter, s, { name: name })
                }
            });
            // Required, optional, rest, required again, keywords, keyword rest and block, in this order.
            let rank = match self.c.ast.kind(v[v.len() - 1]) {
                K::RequiredParameter | K::DestructuredParameter if last == 0 => 0,
                K::RequiredParameter | K::DestructuredParameter => 3,
                K::OptionalParameter => 1,
                K::RestParameter => 2,
                K::KeywordParameter => 4,
                K::BlockParameter => 6,
                _ => 5,
            };
            if rank < last || (rank == last && !matches!(rank, 0 | 1 | 3 | 4)) {
                let span = Span::new(s, self.c.prev_end);
                return Err(Box::new(Diagnostic { message: "This parameter cannot follow the ones before it".into(), span }));
            }
            last = rank;
            if !self.eat(",") {
                break;
            }
            // Brackets allow a trailing comma.
            if !matches!(close, "|" | ")") && (self.at(close) || self.at(";")) {
                return self.fail(format!("Expected a parameter but found {}", self.found()));
            }
        }
        Ok(v)
    }

    /// Reports names used twice, except those starting with `_`.
    fn unique_names(&mut self, parameters: &[NodeId], locals: &[NodeId]) {
        let mut seen: Vec<&str> = Vec::new();
        let mut todo: Vec<NodeId> = locals.iter().chain(parameters.iter().rev()).copied().collect();
        while let Some(n) = todo.pop() {
            todo.extend(self.c.ast.raw_list(n, name!("parameters")).into_iter().rev());
            let Some(Raw::Text(t)) = self.c.ast.raw(n, name!("name")) else { continue };
            let name = self.c.slice(t.start, t.end);
            if name.starts_with('_') {
                continue;
            }
            if seen.contains(&name) {
                self.report(t, "This parameter name is already used");
            }
            seen.push(name);
        }
    }

    fn destructured(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.expect("(")?;
            let mut v = p.c.ast.list();
            while !p.at(")") {
                let ps = p.start();
                v.push(if p.at("(") {
                    p.destructured()?
                } else if p.eat("*") {
                    let name = if p.is_name() { Some(p.parameter_name()?) } else { None };
                    node!(p, RestParameter, ps, { name: name })
                } else {
                    let name = p.parameter_name()?;
                    node!(p, RequiredParameter, ps, { name: name })
                });
                if !p.eat(",") {
                    break;
                }
            }
            p.expect(")")?;
            Ok(node!(p, DestructuredParameter, s, { parameters: v }))
        })
    }

    /// Arguments and block after a method name.
    fn call_rest(&mut self, commands: Command) -> R<(Option<Vec<NodeId>>, Option<NodeId>)> {
        let mut args = None;
        let mut command = false;
        if self.at("(") && !self.spaced() {
            args = Some(self.paren_args()?);
        } else if commands != Command::No && self.command_arg_ahead() {
            args = Some(self.command_args()?);
            command = true;
        } else if commands == Command::No {
            self.no_argument()?;
        }
        // Braces belong to the last argument, except in `foo (1) { }`.
        let parenthesised = self.c.src[..self.c.prev_end as usize].ends_with(')');
        let block = if command && ((self.at("{") && !parenthesised) || (self.at("do") && commands == Command::Paren)) {
            None
        } else {
            self.block()?
        };
        if command {
            self.command_end = self.c.prev_end;
            if block.is_some() {
                self.do_end = self.c.prev_end;
            }
        }
        Ok((args, block))
    }

    /// Fails for `[foo -1]`: Ruby reads `-1` as an argument here, although one is not allowed.
    fn no_argument(&mut self) -> R<()> {
        if self.c.tok.nl || !self.spaced() || !self.is(Tk::Punct) || self.at("(") {
            return Ok(());
        }
        let ternary = std::mem::replace(&mut self.in_ternary, false);
        let ahead = self.command_arg_ahead();
        self.in_ternary = ternary;
        if ahead {
            return self.fail(format!("A call needs parentheses here before {}", self.found()));
        }
        Ok(())
    }

    fn postfix(&mut self, s: u32, first: NodeId, commands: Command) -> R<NodeId> {
        let mut e = first;
        loop {
            // A leading dot continues the previous line.
            if self.at_any(&[".", "&."]) {
                let safe = self.at("&.");
                self.bump();
                if self.at("(") {
                    let args = self.paren_args()?;
                    let block = self.block()?;
                    e = node!(self, MethodCall, s, { receiver: e, safe: Opt(safe), name: "call", arguments: args, block: Opt(block) });
                    continue;
                }
                let name = self.method_name(false)?;
                e = self.finish_call(s, e, safe, name, commands)?;
                continue;
            }
            if self.c.tok.nl {
                return Ok(e);
            }
            if self.at("::") {
                self.bump();
                if self.at("(") {
                    let args = self.paren_args()?;
                    let block = self.block()?;
                    e = node!(self, MethodCall, s, { receiver: e, name: "call", arguments: args, block: Opt(block) });
                    continue;
                }
                if self.is(Tk::Word) && self.text().starts_with(char::is_uppercase) && !(self.after() == b'(') {
                    let t = self.bump();
                    let name = Span::new(t.start, t.end);
                    // `Foo::Bar "x"` is a call.
                    e = if commands != Command::No && self.command_arg_ahead() {
                        self.finish_call(s, e, false, name, commands)?
                    } else {
                        if commands == Command::No {
                            self.no_argument()?;
                        }
                        node!(self, ConstantPath, s, { parent: e, name: name })
                    };
                    continue;
                }
                let name = self.method_name(false)?;
                e = self.finish_call(s, e, false, name, commands)?;
                continue;
            }
            if self.at("[") {
                self.bump();
                let args = self.fresh(|p| p.arg_list(Some("]"), true))?;
                self.expect("]")?;
                let block = self.block()?;
                e = node!(self, Index, s, { receiver: e, arguments: args, block: Opt(block) });
                continue;
            }
            return Ok(e);
        }
    }

    fn finish_call(&mut self, s: u32, receiver: NodeId, safe: bool, name: Span, commands: Command) -> R<NodeId> {
        let (args, block) = self.call_rest(commands)?;
        Ok(
            node!(self, MethodCall, s, { receiver: receiver, safe: Opt(safe), name: name, arguments: args_raw(args, &mut self.c.ast), block: Opt(block) }),
        )
    }

    /// A method name, which may be a keyword or operator. `def` also allows `name=`.
    fn method_name(&mut self, def: bool) -> R<Span> {
        let s = self.start() as usize;
        if self.is(Tk::Word) {
            let e = self.c.tok.end as usize;
            let b = self.c.src.as_bytes();
            let next = b.get(e + 1).copied().unwrap_or(0);
            if def
                && self.after() == b'='
                && !matches!(next, b'=' | b'~')
                && (next != b'>' || b.get(e + 2) == Some(&b'='))
                && !self.text().ends_with(['?', '!'])
            {
                self.c.pos = e + 1;
                self.c.tok.end += 1;
            }
            let t = self.bump();
            return Ok(Span::new(t.start, t.end));
        }
        if matches!(self.c.tok.kind, Tk::Punct | Tk::Str) {
            // The whole operator has to be a name: not `&&` or `+=`.
            let whole = (self.c.tok.end - self.c.tok.start) as usize;
            if let Some(op) = OP_NAMES.iter().find(|o| self.c.src[s..].starts_with(**o) && o.len() >= whole) {
                self.c.pos = s + op.len();
                self.c.tok.end = self.c.pos as u32;
                let t = self.bump();
                return Ok(Span::new(t.start, t.end));
            }
        }
        self.fail(format!("Expected a method name but found {}", self.found()))
    }

    // ---- primaries -------------------------------------------------------------------------------------

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.c.tok.kind {
            Tk::Num => self.number_literal(),
            Tk::Str => self.strings(),
            Tk::Special => {
                let t = self.bump();
                let name = Span::new(t.start, t.end);
                let text = self.c.slice(t.start, t.end);
                Ok(if text.starts_with("@@") {
                    node!(self, ClassVariable, s, { name: name })
                } else if text.starts_with('@') {
                    node!(self, InstanceVariable, s, { name: name })
                } else {
                    node!(self, GlobalVariable, s, { name: name })
                })
            }
            Tk::Punct => self.punct_primary(),
            Tk::Word if self.c.tok.keyword => self.keyword(),
            Tk::Word => self.identifier(),
            _ => self.fail(format!("Expected an expression but found {}", self.found())),
        }
    }

    fn identifier(&mut self) -> R<NodeId> {
        let s = self.start();
        let command = self.command_ok;
        let text = self.text();
        let t = self.bump();
        let name = Span::new(t.start, t.end);
        let constant = text.starts_with(char::is_uppercase) && !text.ends_with(['?', '!']);
        // `a { }` and `A { }` are calls whatever `a` and `A` are.
        let block = self.op("{") || (self.op("do") && !self.no_do);
        // So is `a b`, but `a -1` and `a [1]` are operators if `a` is a variable.
        let argument = command != Command::No
            && !self.c.tok.nl
            && (matches!(self.c.tok.kind, Tk::Num | Tk::Str | Tk::Special)
                || self.at_any(&["->", "!", "~", "("])
                || (self.is(Tk::Word) && (!is_continuation(self.text()) || self.at_label())));
        if self.is_local(text) && !block && !argument && !(self.at("(") && !self.spaced()) {
            return Ok(node!(self, LocalVariable, s, { name: name }));
        }
        if constant && !block && !(self.at("(") && !self.spaced()) && !(command != Command::No && self.command_arg_ahead()) {
            if command == Command::No {
                self.no_argument()?;
            }
            return Ok(node!(self, Constant, s, { name: name }));
        }
        let (args, block) = self.call_rest(command)?;
        Ok(
            node!(self, MethodCall, s, { receiver: None::<NodeId>, name: name, arguments: args_raw(args, &mut self.c.ast), block: Opt(block) }),
        )
    }

    fn punct_primary(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.bytes() {
            b"(" => {
                self.bump();
                let body = self.fresh(|p| Ok(p.statements()))?;
                self.expect(")")?;
                Ok(node!(self, Parentheses, s, { body: body }))
            }
            b"[" => {
                self.bump();
                let v = self.fresh(|p| p.arg_list(Some("]"), false))?;
                self.expect("]")?;
                Ok(node!(self, Array, s, { elements: v }))
            }
            b"{" => {
                self.bump();
                let v = self.fresh(|p| {
                    let mut v = p.c.ast.list();
                    while !p.at("}") {
                        let ps = p.start();
                        v.push(match p.pair()? {
                            Some(x) => x,
                            None => {
                                let k = p.arg()?;
                                p.expect("=>")?;
                                let value = p.arg()?;
                                node!(p, Pair, ps, { key: k, value: value })
                            }
                        });
                        if !p.eat(",") {
                            break;
                        }
                    }
                    Ok(v)
                })?;
                self.expect("}")?;
                Ok(node!(self, Hash, s, { braces: true, elements: v }))
            }
            b"->" => self.lambda(),
            b"::" => {
                self.bump();
                if !self.is(Tk::Word) || !self.text().starts_with(char::is_uppercase) || self.text().ends_with(['?', '!']) {
                    return self.fail(format!("Expected a constant name but found {}", self.found()));
                }
                let name = self.method_name(false)?;
                Ok(node!(self, ConstantPath, s, { parent: None::<NodeId>, name: name }))
            }
            b":" => self.symbol(),
            b"::=" => self.unexpected(),
            b"/" | b"/=" => {
                let start = s as usize + 1;
                self.regex(s, start, b'/', b'/')
            }
            b"%" | b"%=" => match self.percent_literal() {
                Some((kind, open)) => self.percent(s, kind, open),
                None => self.unexpected(),
            },
            b"<<" => match self.heredoc_tag() {
                Some(_) => self.heredoc(),
                None => self.unexpected(),
            },
            b"?" => match self.char_literal() {
                Some(n) => {
                    let from = self.c.tok.end as usize;
                    let v = unescape(&self.c.src[from..from + n], Mode::Double, 0, false, 0, 0);
                    self.c.pos = from + n;
                    self.c.tok.end = self.c.pos as u32;
                    self.bump();
                    Ok(node!(self, String, s, { value: v }))
                }
                None => self.unexpected(),
            },
            b".." | b"..." => self.binary(0),
            _ => self.unexpected(),
        }
    }

    fn lambda(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        self.nest(|p| {
            p.scoped(true, |p| {
                let ps = p.start();
                let mut params = None;
                if p.eat("(") {
                    let list = p.params(")")?;
                    let mut locals = p.c.ast.list();
                    if p.eat(";") {
                        while !p.at(")") {
                            let ls = p.start();
                            let n = p.local_name()?;
                            locals.push(node!(p, LocalVariable, ls, { name: n }));
                            if !p.eat(",") {
                                break;
                            }
                        }
                    }
                    p.expect(")")?;
                    p.unique_names(&list, &locals);
                    params = Some(node!(p, Parameters, ps, { parameters: list, locals: Opt(locals) }));
                } else if !p.at_any(&["{", "do"]) {
                    p.no_do = true;
                    let list = p.params("{")?;
                    p.no_do = false;
                    params = Some(node!(p, Parameters, ps, { parameters: list }));
                }
                if p.eat("{") {
                    let body = p.statements();
                    p.expect("}")?;
                    return Ok(node!(p, Lambda, s, { parameters: params, body: body }));
                }
                p.expect("do")?;
                let (body, rescues, orelse, ensure) = p.rescue_body()?;
                p.expect("end")?;
                Ok(node!(p, Lambda, s, { parameters: params, body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) }))
            })
        })
    }

    fn number_literal(&mut self) -> R<NodeId> {
        let t = self.bump();
        let raw = Span::new(t.start, t.end);
        if let Some(v) = small_int(self.c.slice(t.start, t.end)) {
            return Ok(node!(self, Integer, t.start, { value: v, raw: raw }));
        }
        let text = self.c.slice(t.start, t.end).replace('_', "").to_ascii_lowercase();
        let (radix, skip) = match text.get(..2) {
            Some("0x") => (16, 2),
            Some("0b") => (2, 2),
            Some("0o") => (8, 2),
            Some("0d") => (10, 2),
            _ => (10, 0),
        };
        let mut body = &text[skip..];
        let imaginary = body.ends_with('i') && skip != 2 || (radix != 16 && body.ends_with('i'));
        body = body.trim_end_matches('i');
        let rational = body.ends_with('r');
        body = body.trim_end_matches('r');
        let float = radix == 10 && body.contains(['.', 'e']);
        let radix = if radix == 10 && skip == 0 && !float && body.len() > 1 && body.starts_with('0') { 8 } else { radix };
        let value = if float || radix == 10 {
            body.parse::<f64>().ok()
        } else {
            body.chars().try_fold(0.0, |a, c| Some(a * f64::from(radix) + f64::from(c.to_digit(radix)?)))
        };
        let Some(value) = value.filter(|_| !body.is_empty()) else {
            return Err(Box::new(Diagnostic { message: "Invalid number literal".into(), span: raw }));
        };
        Ok(if imaginary {
            node!(self, Imaginary, t.start, { value: value, raw: raw })
        } else if rational {
            node!(self, Rational, t.start, { value: value, raw: raw })
        } else if float {
            node!(self, Float, t.start, { value: value, raw: raw })
        } else {
            node!(self, Integer, t.start, { value: value, raw: raw })
        })
    }

    // ---- string-like literals ---------------------------------------------------------------------------

    /// Reads text and interpolations from `c.pos` through the closing delimiter.
    fn scan(&mut self, b: Body) -> R<Vec<NodeId>> {
        let mut parts = self.c.ast.list();
        let mut from = self.c.pos;
        let mut depth = 0;
        let mut line_start = b.close == 0;
        loop {
            let c = self.c.byte(0);
            let done = if self.c.pos >= b.end {
                if b.close != 0 {
                    self.c.lex_error = "Unterminated string";
                    self.c.tok = self.token(Tk::Bad, from.min(self.c.pos), false);
                    return self.unexpected();
                }
                true
            } else {
                b.close != 0 && c == b.close && depth == 0
            };
            let embedded = !done && b.interpolate && c == b'#' && {
                let n = self.c.byte(1);
                let (m, k) = (self.c.byte(2), self.c.byte(3));
                match n {
                    b'{' => true,
                    b'@' => is_name_byte(m) || (m == b'@' && is_name_byte(k)),
                    b'$' if m == b'-' => is_name_byte(k) || k.is_ascii_digit(),
                    b'$' => is_name_byte(m) || m.is_ascii_digit() || (m != b.close && b"~*$?!@/\\;,.=:<>\"&`'+".contains(&m)),
                    _ => false,
                }
            };
            // The body of a heredoc that started on this line is not part of this literal.
            let hole = !done && c == b'\n' && self.heredoc_end > self.c.pos + 1;
            self.c.pos += usize::from(hole);
            if done || embedded || hole {
                if self.c.pos > from {
                    let text = &self.c.src[from..self.c.pos];
                    self.c.prev_end = self.c.pos as u32;
                    if b.dedent == 0 && !text.contains('\\') {
                        let value = Span::new(from as u32, self.c.prev_end);
                        parts.push(node!(self, String, from as u32, { value: value }));
                    } else {
                        let text = unescape(text, b.mode, b.dedent, line_start, b.open, b.close);
                        if !text.is_empty() {
                            parts.push(node!(self, String, from as u32, { value: text }));
                        }
                    }
                }
                if done {
                    self.c.pos += usize::from(b.close != 0);
                    return Ok(parts);
                }
                line_start = hole;
            }
            if hole {
                self.c.pos = self.heredoc_end;
                from = self.c.pos;
                continue;
            }
            if embedded {
                let s = self.c.pos as u32;
                self.c.pos += 1;
                if self.c.byte(0) == b'{' {
                    self.c.pos += 1;
                    self.advance();
                    let body = self.nest(|p| p.fresh(|p| Ok(p.statements())))?;
                    if !self.at("}") {
                        return self.fail(format!("Expected `}}` but found {}", self.found()));
                    }
                    self.c.prev_end = self.c.pos as u32;
                    parts.push(node!(self, Interpolation, s, { body: body }));
                } else {
                    self.advance();
                    let t = self.c.tok;
                    self.c.pos = t.end as usize;
                    self.c.prev_end = t.end;
                    let name = Span::new(t.start, t.end);
                    let v = if self.text().starts_with("@@") {
                        node!(self, ClassVariable, t.start, { name: name })
                    } else if self.text().starts_with('@') {
                        node!(self, InstanceVariable, t.start, { name: name })
                    } else {
                        node!(self, GlobalVariable, t.start, { name: name })
                    };
                    parts.push(node!(self, Interpolation, s, { body: vec![v] }));
                }
                from = self.c.pos;
                continue;
            }
            if c == b'\\' {
                self.c.pos += 1;
                if self.c.pos < b.end {
                    self.c.eat_char();
                }
                continue;
            }
            if b.open != b.close && b.close != 0 {
                if c == b.open {
                    depth += 1;
                } else if c == b.close {
                    depth -= 1;
                }
            }
            self.c.pos += 1;
        }
    }

    /// Ends a literal whose body was scanned: refreshes the current token.
    fn resume(&mut self) {
        self.c.prev_end = self.c.pos as u32;
        self.advance();
    }

    fn body(&self, open: u8, close: u8, interpolate: bool) -> Body {
        let mode = if interpolate { Mode::Double } else { Mode::Single };
        Body { open, close, end: self.c.src.len(), interpolate, mode, dedent: 0 }
    }

    /// The text of a literal without interpolation.
    fn plain(&self, parts: &[NodeId]) -> Option<Raw> {
        match parts {
            [] => Some(Raw::Static("")),
            [p] if self.c.ast.kind(*p) == K::String => self.c.ast.raw(*p, name!("value")),
            _ => None,
        }
    }

    fn string_node(&mut self, s: u32, parts: Vec<NodeId>) -> NodeId {
        match self.plain(&parts) {
            Some(v) => node!(self, String, s, { value: v }),
            None => node!(self, InterpolatedString, s, { parts: parts }),
        }
    }

    /// One quoted string.
    fn string_literal(&mut self) -> R<NodeId> {
        if let Some((start, e, after)) = self.ready.take() {
            if start == self.start() {
                self.go_to(after);
                return Ok(e);
            }
        }
        let s = self.start();
        let q = self.text().as_bytes()[0];
        let parts = self.scan(self.body(q, q, q != b'\''))?;
        self.resume();
        if q == b'`' {
            return Ok(node!(self, ShellCommand, s, { parts: parts }));
        }
        Ok(self.string_node(s, parts))
    }

    /// Adjacent string literals are joined.
    fn strings(&mut self) -> R<NodeId> {
        let s = self.start();
        let first = self.string_literal()?;
        if self.c.ast.kind(first) == K::ShellCommand || !self.is(Tk::Str) || self.c.tok.nl || self.at("`") {
            return Ok(first);
        }
        let mut v = self.c.ast.list_of(first);
        while self.is(Tk::Str) && !self.c.tok.nl && !self.at("`") {
            v.push(self.string_literal()?);
        }
        Ok(node!(self, InterpolatedString, s, { parts: v }))
    }

    fn symbol(&mut self) -> R<NodeId> {
        let s = self.start();
        let q = self.after();
        self.c.pos = self.c.tok.end as usize;
        if q == b'"' || q == b'\'' {
            self.c.pos += 1;
            let parts = self.scan(self.body(q, q, q == b'"'))?;
            self.resume();
            return Ok(self.symbol_node(s, parts));
        }
        if q.is_ascii_whitespace() || self.c.pos >= self.c.src.len() {
            return self.unexpected();
        }
        self.bump();
        if self.is(Tk::Special) {
            let t = self.bump();
            return Ok(node!(self, Symbol, s, { value: Span::new(t.start, t.end) }));
        }
        let name = self.method_name(true)?;
        Ok(node!(self, Symbol, s, { value: name }))
    }

    /// `"a": 1` has a symbol key.
    fn string_to_symbol(&mut self, id: NodeId) {
        let kind = if self.c.ast.kind(id) == K::String { K::Symbol } else { K::InterpolatedSymbol };
        self.c.ast.set_kind(id, kind);
    }

    fn symbol_node(&mut self, s: u32, parts: Vec<NodeId>) -> NodeId {
        match self.plain(&parts) {
            Some(v) => node!(self, Symbol, s, { value: v }),
            None => node!(self, InterpolatedSymbol, s, { parts: parts }),
        }
    }

    fn regex(&mut self, s: u32, start: usize, open: u8, close: u8) -> R<NodeId> {
        self.c.pos = start;
        let parts = self.scan(Body { mode: Mode::Regex, ..self.body(open, close, true) })?;
        let f = self.c.pos as u32;
        while self.c.byte(0).is_ascii_lowercase() {
            self.c.pos += 1;
        }
        let flags = Span::new(f, self.c.pos as u32);
        if self.c.slice(flags.start, flags.end).contains(|c| !"imxounse".contains(c)) {
            return Err(Box::new(Diagnostic { message: "Unknown regular expression flag".into(), span: flags }));
        }
        self.resume();
        Ok(node!(self, RegularExpression, s, { parts: parts, flags: flags }))
    }

    fn percent(&mut self, s: u32, kind: u8, open_at: usize) -> R<NodeId> {
        let open = self.c.src.as_bytes()[open_at];
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            c => c,
        };
        self.c.pos = open_at + 1;
        match kind {
            b'r' => return self.regex(s, open_at + 1, open, close),
            b'w' | b'W' | b'i' | b'I' => return self.words(s, kind, open, close),
            _ => {}
        }
        let parts = self.scan(self.body(open, close, !matches!(kind, b'q' | b's')))?;
        self.resume();
        Ok(match kind {
            b's' => self.symbol_node(s, parts),
            b'x' => node!(self, ShellCommand, s, { parts: parts }),
            _ => self.string_node(s, parts),
        })
    }

    /// `%w[a b]` and friends: finds each word, then scans it like a string.
    fn words(&mut self, s: u32, kind: u8, open: u8, close: u8) -> R<NodeId> {
        let interpolate = kind.is_ascii_uppercase();
        let mut v = self.c.ast.list();
        let mut depth = 0;
        loop {
            while self.c.byte(0).is_ascii_whitespace() {
                self.c.pos += 1;
            }
            let ws = self.c.pos;
            let mut braces = 0;
            loop {
                let c = self.c.byte(0);
                if self.c.pos >= self.c.src.len() {
                    self.c.lex_error = "Unterminated word list";
                    self.c.tok = self.token(Tk::Bad, s as usize, false);
                    return self.unexpected();
                }
                if interpolate && c == b'#' && self.c.byte(1) == b'{' {
                    braces += 1;
                    self.c.pos += 2;
                    continue;
                }
                if braces > 0 {
                    braces += i32::from(c == b'{') - i32::from(c == b'}');
                } else if c == b'\\' {
                    self.c.pos += 1;
                    self.c.eat_char();
                    continue;
                } else if c.is_ascii_whitespace() || (c == close && depth == 0) {
                    break;
                } else if open != close {
                    depth += i32::from(c == open) - i32::from(c == close);
                }
                self.c.pos += 1;
            }
            let end = self.c.pos;
            if end == ws {
                break;
            }
            self.c.pos = ws;
            let parts = self.scan(Body {
                open,
                close: 0,
                end,
                interpolate,
                mode: if interpolate { Mode::Double } else { Mode::Single },
                dedent: 0,
            })?;
            self.c.pos = end;
            self.c.prev_end = end as u32;
            v.push(if matches!(kind, b'i' | b'I') { self.symbol_node(ws as u32, parts) } else { self.string_node(ws as u32, parts) });
        }
        self.c.pos += 1;
        self.resume();
        Ok(node!(self, Array, s, { elements: v }))
    }

    /// `<<~TAG`: (tag, quote, squiggly, indented terminator, length after `<<`).
    #[allow(clippy::type_complexity)]
    fn heredoc_tag(&self) -> Option<(&'a str, u8, bool, bool, usize)> {
        let r = &self.c.src[self.c.tok.end as usize..];
        let sign = usize::from(r.starts_with(['~', '-']));
        let b = r.as_bytes();
        let q = *b.get(sign)?;
        if matches!(q, b'"' | b'\'' | b'`') {
            let n = r[sign + 1..].find(q as char)?;
            let tag = &r[sign + 1..sign + 1 + n];
            return (!tag.contains('\n')).then_some((tag, q, b[0] == b'~', sign > 0, sign + n + 2));
        }
        let n = r[sign..].find(|c| !is_ident_char(c)).unwrap_or(r.len() - sign);
        let tag = &r[sign..sign + n];
        let ok = tag.starts_with(|c: char| c == '_' || c.is_alphabetic());
        ok.then_some((tag, b'"', b[0] == b'~', sign > 0, sign + n))
    }

    fn heredoc(&mut self) -> R<NodeId> {
        let s = self.start();
        let (tag, quote, squiggly, indented, len) = self.heredoc_tag().unwrap();
        let after = self.c.tok.end as usize + len;
        let src = self.c.src;
        // Bodies of several heredocs on one line follow each other.
        let start = if self.heredoc_end > after { self.heredoc_end } else { src[after..].find('\n').map_or(src.len(), |i| after + i + 1) };
        let mut at = start;
        let (end, next) = loop {
            if at >= src.len() {
                self.c.tok.end = after as u32;
                return self.fail(format!("Heredoc `{tag}` is never closed"));
            }
            let e = src[at..].find('\n').map_or(src.len(), |i| at + i + 1);
            let line = src[at..e].trim_end_matches(['\n', '\r']);
            if (if indented { line.trim_start() } else { line }) == tag {
                // Leave the terminator's own line break to end the statement.
                break (at, e);
            }
            at = e;
        };
        let dedent = if squiggly { common_indent(&src[start..end]) } else { 0 };
        let interpolate = quote != b'\'';
        let mode = if interpolate { Mode::Double } else { Mode::Single };
        self.c.pos = start;
        self.heredoc_end = 0;
        let parts = if interpolate {
            self.scan(Body { open: 0, close: 0, end, interpolate, mode, dedent })?
        } else {
            // Nothing is special in a raw heredoc, backslashes included.
            let text = dedent_lines(&src[start..end], dedent);
            self.c.prev_end = end as u32;
            vec![node!(self, String, start as u32, { value: text })]
        };
        self.heredoc_end = next;
        self.c.pos = after;
        self.c.prev_end = after as u32;
        let n = if quote == b'`' { node!(self, ShellCommand, s, { parts: parts }) } else { self.string_node(s, parts) };
        self.c.ast.add(n, name!("heredoc"), Raw::Text(Span::new(start as u32, end as u32)));
        self.advance();
        Ok(n)
    }

    // ---- keywords -----------------------------------------------------------------------------------------

    fn keyword(&mut self) -> R<NodeId> {
        let s = self.start();
        let word = self.text();
        let command = self.command_ok;
        match word.as_bytes() {
            b"nil" | b"true" | b"false" | b"self" | b"redo" | b"retry" | b"__FILE__" | b"__LINE__" | b"__ENCODING__" => {
                self.bump();
                Ok(match word.as_bytes() {
                    b"nil" => node!(self, Nil, s, {}),
                    b"true" => node!(self, True, s, {}),
                    b"false" => node!(self, False, s, {}),
                    b"self" => node!(self, SelfNode, s, {}),
                    b"redo" => node!(self, Redo, s, {}),
                    b"retry" => node!(self, Retry, s, {}),
                    b"__FILE__" => node!(self, SourceFile, s, {}),
                    b"__LINE__" => node!(self, SourceLine, s, {}),
                    _ => node!(self, SourceEncoding, s, {}),
                })
            }
            b"if" | b"unless" => self.fresh(Self::if_expr),
            b"while" | b"until" => {
                self.bump();
                let test = self.loop_header(Self::expr)?;
                let body = self.fresh(|p| Ok(p.statements()))?;
                self.expect("end")?;
                Ok(if word == "while" {
                    node!(self, While, s, { test: test, body: body })
                } else {
                    node!(self, Until, s, { test: test, body: body })
                })
            }
            b"for" => {
                self.bump();
                let first = self.target_item()?;
                let targets = self.targets_after(first, "in")?;
                self.expect("in")?;
                let iter = self.loop_header(|p| {
                    p.multi_ok = false;
                    p.expr()
                })?;
                let body = self.fresh(|p| Ok(p.statements()))?;
                self.expect("end")?;
                Ok(node!(self, For, s, { targets: targets, collection: iter, body: body }))
            }
            b"case" => self.fresh(Self::case),
            b"begin" => {
                self.bump();
                let (body, rescues, orelse, ensure) = self.fresh(Self::rescue_body)?;
                if rescues.is_empty() && orelse.is_some() {
                    return self.fail("`else` needs a `rescue` before it");
                }
                self.expect("end")?;
                Ok(node!(self, Begin, s, { body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) }))
            }
            b"def" => self.def(),
            b"class" | b"module" => self.class_or_module(),
            b"return" | b"break" | b"next" => {
                self.bump();
                if self.at_label() && !self.in_ternary {
                    return self.fail("A hash without braces cannot follow this keyword");
                }
                // Unlike other commands, these leave a `do` block to their argument.
                let args = if self.ends_value() {
                    Vec::new()
                } else if command == Command::No {
                    return self.fail(format!("`{word}` with a value needs parentheses here"));
                } else {
                    let v = self.nest(|p| p.arg_list(None, true))?;
                    self.command_end = self.c.prev_end;
                    v
                };
                Ok(match word.as_bytes() {
                    b"return" => node!(self, Return, s, { arguments: args }),
                    b"break" => node!(self, Break, s, { arguments: args }),
                    _ => node!(self, Next, s, { arguments: args }),
                })
            }
            b"yield" => {
                self.bump();
                let args = if self.at("(") && !self.spaced() {
                    self.paren_args()?
                } else if command != Command::No && self.command_arg_ahead() {
                    let v = self.command_args()?;
                    self.command_end = self.c.prev_end;
                    v
                } else {
                    Vec::new()
                };
                Ok(node!(self, Yield, s, { arguments: args }))
            }
            b"super" => {
                self.bump();
                let (args, block) = self.call_rest(command)?;
                Ok(node!(self, Super, s, { arguments: args, block: Opt(block) }))
            }
            b"alias" | b"undef" | b"BEGIN" if self.statement_start != s => {
                self.fail(format!("{} can only be used as a statement", self.found()))
            }
            b"alias" => {
                self.bump();
                let new = self.alias_name()?;
                let old = self.alias_name()?;
                let global = |n: NodeId| self.c.ast.kind(n) == K::GlobalVariable;
                if global(new) != global(old) || (global(old) && !(self.is_target(new) && self.is_target(old))) {
                    return Err(Box::new(Diagnostic { message: "This name cannot be aliased".into(), span: self.c.ast.span(old) }));
                }
                Ok(node!(self, Alias, s, { name: new, original: old }))
            }
            b"undef" => {
                self.bump();
                let mut v = vec![self.alias_name()?];
                while self.op(",") {
                    self.bump();
                    v.push(self.alias_name()?);
                }
                Ok(node!(self, Undef, s, { names: v }))
            }
            b"BEGIN" | b"END" => {
                if word == "BEGIN" && self.scopes.len() > 1 {
                    return self.fail("`BEGIN` is only allowed at the top level");
                }
                self.bump();
                self.expect("{")?;
                let body = self.fresh(|p| Ok(p.statements()))?;
                self.expect("}")?;
                Ok(if word == "BEGIN" {
                    node!(self, PreExecution, s, { body: body })
                } else {
                    node!(self, PostExecution, s, { body: body })
                })
            }
            b"defined?" => {
                self.bump();
                if !self.at("(") {
                    let e = self.unary()?;
                    return Ok(node!(self, Defined, s, { expression: e }));
                }
                self.bump();
                let e = self.fresh(Self::expr)?;
                self.expect(")")?;
                Ok(node!(self, Defined, s, { expression: e }))
            }
            b"not" if self.after() == b'(' => self.not_expr(),
            _ => self.unexpected(),
        }
    }

    fn alias_name(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at(":") {
            return self.symbol();
        }
        if self.is(Tk::Special) {
            if self.text().starts_with('@') {
                return self.fail(format!("Expected a method name but found {}", self.found()));
            }
            return self.primary();
        }
        let name = self.method_name(true)?;
        Ok(node!(self, Symbol, s, { value: name }))
    }

    /// The condition of a loop, whose `do` is not a block.
    fn loop_header(&mut self, f: impl FnOnce(&mut Self) -> R<NodeId>) -> R<NodeId> {
        let e = self.fresh(|p| {
            p.no_do = true;
            f(p)
        })?;
        if !self.eat("do") && !self.c.tok.nl && !self.at(";") {
            return self.fail(format!("Expected `do` or a new line but found {}", self.found()));
        }
        Ok(e)
    }

    fn then(&mut self) -> R<()> {
        let sep = self.eat(";") || self.c.tok.nl;
        if self.eat("then") || sep {
            return Ok(());
        }
        self.fail(format!("Expected `then` or a new line but found {}", self.found()))
    }

    fn if_expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let unless = p.at("unless");
            p.bump();
            let test = p.expr()?;
            p.then()?;
            let body = p.statements();
            let alt = if p.at("elsif") && !unless {
                Some(vec![p.if_expr()?])
            } else if p.eat("else") {
                let v = p.statements();
                p.expect("end")?;
                Some(v)
            } else {
                p.expect("end")?;
                None
            };
            Ok(if unless {
                node!(p, Unless, s, { test: test, body: body, else: alt })
            } else {
                node!(p, If, s, { test: test, body: body, else: alt })
            })
        })
    }

    fn case(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let subject = if self.c.tok.nl || self.at_any(&[";", "when"]) { None } else { Some(self.expr()?) };
        while self.eat(";") {}
        let mut clauses = self.c.ast.list();
        let matching = self.at("in");
        while self.at_any(&["when", "in"]) {
            let ws = self.start();
            if self.eat("when") {
                let mut v = self.c.ast.list();
                loop {
                    v.push(if self.at("*") { self.splat()? } else { self.arg()? });
                    if !self.eat(",") {
                        break;
                    }
                }
                self.then()?;
                let body = self.statements();
                clauses.push(node!(self, When, ws, { conditions: v, body: body }));
            } else {
                self.bump();
                let pat = self.top_pattern()?;
                let gs = self.start();
                let guard = if self.op("if") {
                    self.bump();
                    let e = self.expr()?;
                    Some(node!(self, Guard, gs, { unless: false, test: e }))
                } else if self.op("unless") {
                    self.bump();
                    let e = self.expr()?;
                    Some(node!(self, Guard, gs, { unless: true, test: e }))
                } else {
                    None
                };
                self.then()?;
                let body = self.statements();
                clauses.push(node!(self, In, ws, { pattern: pat, guard: guard, body: body }));
            }
        }
        if clauses.is_empty() {
            return self.fail(format!("Expected `when` or `in` but found {}", self.found()));
        }
        let orelse = if self.eat("else") { Some(self.statements()) } else { None };
        self.expect("end")?;
        Ok(if matching {
            node!(self, CaseMatch, s, { subject: subject, clauses: clauses, else: orelse })
        } else {
            node!(self, Case, s, { subject: subject, clauses: clauses, else: orelse })
        })
    }

    /// Statements with `rescue`, `else` and `ensure` clauses, up to `end`.
    #[allow(clippy::type_complexity)]
    fn rescue_body(&mut self) -> R<(Vec<NodeId>, Vec<NodeId>, Option<Vec<NodeId>>, Option<Vec<NodeId>>)> {
        let body = self.statements();
        let mut rescues = self.c.ast.list();
        while self.at("rescue") {
            let s = self.start();
            self.bump();
            let mut exceptions = self.c.ast.list();
            let mut reference = None;
            if !self.c.tok.nl && !self.at_any(&["=>", "then", ";"]) {
                loop {
                    exceptions.push(if self.at("*") { self.splat()? } else { self.arg()? });
                    if !self.eat(",") {
                        break;
                    }
                }
            }
            if self.op("=>") {
                self.bump();
                reference = Some(self.target_item()?);
            }
            self.then()?;
            let b = self.statements();
            rescues.push(node!(self, Rescue, s, { exceptions: exceptions, reference: reference, body: b }));
        }
        let orelse = if self.eat("else") { Some(self.statements()) } else { None };
        let ensure = if self.eat("ensure") { Some(self.statements()) } else { None };
        Ok((body, rescues, orelse, ensure))
    }

    fn def(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let mut receiver = None;
        // `def self.x`, `def Foo.x`, `def (expr).x`.
        if self.at("(") {
            let ps = self.start();
            self.bump();
            let e = self.fresh(Self::expr)?;
            self.expect(")")?;
            receiver = Some(node!(self, Parentheses, ps, { body: vec![e] }));
            if !self.eat("::") {
                self.expect(".")?;
            }
        } else if matches!(self.c.tok.kind, Tk::Word | Tk::Special) && matches!(self.peek(), (n, t) if n == "." || (n == "::" && !t.nl)) {
            let rs = self.start();
            let text = self.text();
            if self.c.tok.keyword && !matches!(text.as_bytes(), b"self" | b"nil" | b"true" | b"false") {
                return self.fail(format!("Methods cannot be defined on {}", self.found()));
            }
            let t = self.bump();
            let name = Span::new(t.start, t.end);
            receiver = Some(if text == "self" {
                node!(self, SelfNode, rs, {})
            } else if text.starts_with(char::is_uppercase) {
                node!(self, Constant, rs, { name: name })
            } else if text.starts_with("@@") {
                node!(self, ClassVariable, rs, { name: name })
            } else if text.starts_with('@') {
                node!(self, InstanceVariable, rs, { name: name })
            } else if text.starts_with('$') {
                node!(self, GlobalVariable, rs, { name: name })
            } else if self.is_local(text) {
                node!(self, LocalVariable, rs, { name: name })
            } else {
                node!(self, MethodCall, rs, { receiver: None::<NodeId>, name: name })
            });
            self.bump();
        }
        let name = self.method_name(true)?;
        let outer = std::mem::replace(&mut self.in_def, true);
        let r = self.def_rest(s, receiver, name);
        self.in_def = outer;
        r
    }

    fn def_rest(&mut self, s: u32, receiver: Option<NodeId>, name: Span) -> R<NodeId> {
        self.nest(|p| {
            p.scoped(false, |p| {
                let ps = p.start();
                let mut params = None;
                if p.at("(") && !p.c.tok.nl {
                    p.bump();
                    let v = p.params(")")?;
                    p.expect(")")?;
                    p.unique_names(&v, &[]);
                    params = Some(node!(p, Parameters, ps, { parameters: v }));
                } else if !p.c.tok.nl && !p.at_any(&["=", ";"]) {
                    let v = p.params("")?;
                    if !p.c.tok.nl && !p.at(";") {
                        return p.fail(format!("Expected a new line but found {}", p.found()));
                    }
                    p.unique_names(&v, &[]);
                    params = Some(node!(p, Parameters, ps, { parameters: v }));
                }
                if p.op("=") {
                    p.bump();
                    let bs = p.start();
                    let mut e = if p.at("not") {
                        p.not_expr()?
                    } else {
                        p.command_ok = Command::Paren;
                        let e = p.arg();
                        p.command_ok = Command::No;
                        e?
                    };
                    if p.op("rescue") {
                        p.bump();
                        let r = p.arg()?;
                        e = node!(p, RescueModifier, bs, { expression: e, rescue: r });
                    }
                    return Ok(node!(p, Def, s, { receiver: receiver, name: name, parameters: params, endless: true, body: vec![e] }));
                }
                let (body, rescues, orelse, ensure) = p.rescue_body()?;
                p.expect("end")?;
                Ok(node!(p, Def, s, {
                receiver: receiver, name: name, parameters: params, body: body,
                rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) }))
            })
        })
    }

    fn constant_path(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut parent = None;
        if self.at("::") {
            self.bump();
        }
        loop {
            if !self.is(Tk::Word) || !self.text().starts_with(char::is_uppercase) {
                return self.fail(format!("Expected a constant name but found {}", self.found()));
            }
            let t = self.bump();
            let name = Span::new(t.start, t.end);
            let n = if parent.is_none() && t.start == s {
                node!(self, Constant, s, { name: name })
            } else {
                node!(self, ConstantPath, s, { parent: parent, name: name })
            };
            if !self.op("::") {
                return Ok(n);
            }
            self.bump();
            parent = Some(n);
        }
    }

    fn class_or_module(&mut self) -> R<NodeId> {
        if self.in_def && !(self.at("class") && self.peek().0 == "<<") {
            return self.fail("Classes and modules cannot be defined in a method");
        }
        let outer = std::mem::replace(&mut self.in_def, false);
        let r = self.class_rest();
        self.in_def = outer;
        r
    }

    fn class_rest(&mut self) -> R<NodeId> {
        let s = self.start();
        let module = self.at("module");
        self.bump();
        if !module && self.eat("<<") {
            let e = self.expr()?;
            if !self.c.tok.nl && !self.at(";") {
                return self.fail(format!("Expected a new line but found {}", self.found()));
            }
            return self.nest(|p| p.scoped(false, |p| {
                let (body, rescues, orelse, ensure) = p.rescue_body()?;
                p.expect("end")?;
                Ok(node!(p, SingletonClass, s, { expression: e, body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) }))
            }));
        }
        let ns = self.start();
        let simple = self.at("::") || (self.is(Tk::Word) && self.text().starts_with(char::is_uppercase));
        let mut name = if simple { self.constant_path()? } else { self.fresh(Self::primary)? };
        if !simple || self.op(".") || self.op("&.") {
            // `class foo::Bar` and `class A.b::Bar`.
            let n = self.fresh(|p| p.postfix(ns, name, Command::No))?;
            name = self.to_target(n)?;
            if self.c.ast.kind(name) != K::ConstantPath {
                let span = self.c.ast.span(name);
                return Err(Box::new(Diagnostic { message: "Expected a constant name".into(), span }));
            }
        }
        let sup = if !module && self.op("<") {
            self.bump();
            let e = self.expr()?;
            if !self.c.tok.nl && !self.at(";") {
                return self.fail(format!("Expected a new line but found {}", self.found()));
            }
            Some(e)
        } else {
            None
        };
        self.nest(|p| p.scoped(false, |p| {
            let (body, rescues, orelse, ensure) = p.rescue_body()?;
            p.expect("end")?;
            Ok(if module {
                node!(p, Module, s, { name: name, body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) })
            } else {
                node!(p, Class, s, { name: name, superclass: sup, body: body, rescues: Opt(rescues), else: Opt(orelse), ensure: Opt(ensure) })
            })
        }))
    }

    // ---- pattern matching ---------------------------------------------------------------------------------------

    /// A pattern where the brackets of an array or hash may be left out.
    fn top_pattern(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_label() || self.at("**") || self.quoted_label() {
            let v = self.hash_pattern_items("")?;
            return Ok(node!(self, HashPattern, s, { constant: None::<NodeId>, elements: v }));
        }
        let first = self.pattern_item()?;
        if !self.op(",") && self.c.ast.kind(first) != K::Splat {
            return Ok(first);
        }
        let mut v = self.c.ast.list_of(first);
        while self.op(",") {
            self.bump();
            if self.c.tok.nl || self.at_any(&["then", "if", "unless", ";"]) {
                break;
            }
            v.push(self.pattern_item()?);
        }
        Ok(node!(self, ArrayPattern, s, { constant: None::<NodeId>, elements: v }))
    }

    fn quoted_label(&mut self) -> bool {
        if !self.is(Tk::Str) {
            return false;
        }
        if self.failed.contains(&(self.start(), Guess::Label)) {
            return false;
        }
        let (s, key) = (self.save(), (self.start(), Guess::Label));
        let r = self.string_literal().is_ok() && self.at(":") && !self.spaced() && self.after() != b':';
        self.restore(s);
        if !r && !self.c.too_deep {
            self.failed.insert(key);
        }
        r
    }

    fn pattern_item(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("*") {
            self.bump();
            let name = if self.is_name() {
                let ns = self.start();
                let n = self.local_name()?;
                Some(node!(self, LocalVariable, ns, { name: n }))
            } else {
                None
            };
            return Ok(node!(self, Splat, s, { expression: name }));
        }
        self.pattern()
    }

    fn pattern(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let mut left = p.pattern_primary()?;
            while p.op("|") {
                p.bump();
                let right = p.pattern_primary()?;
                left = node!(p, AlternationPattern, s, { left: left, right: right });
            }
            while p.op("=>") {
                p.bump();
                let ns = p.start();
                let n = p.local_name()?;
                let target = node!(p, LocalVariable, ns, { name: n });
                left = node!(p, CapturePattern, s, { pattern: left, target: target });
            }
            Ok(left)
        })
    }

    fn pattern_list(&mut self, close: &'static str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while !self.at(close) {
            v.push(self.pattern_item()?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(close)?;
        Ok(v)
    }

    fn hash_pattern_items(&mut self, close: &'static str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        loop {
            if !close.is_empty() && self.at(close) {
                break;
            }
            let s = self.start();
            if self.eat("**") {
                if self.eat("nil") {
                    v.push(node!(self, NoKeywordsParameter, s, {}));
                } else {
                    let ns = self.start();
                    let n = self.local_name()?;
                    let l = node!(self, LocalVariable, ns, { name: n });
                    v.push(node!(self, DoubleSplat, s, { expression: l }));
                }
            } else {
                let (key, bind) = if self.is(Tk::Str) {
                    let k = self.string_literal()?;
                    if !self.at(":") {
                        return self.unexpected();
                    }
                    self.string_to_symbol(k);
                    (k, None)
                } else if self.at_label() {
                    let text = self.text();
                    let t = self.bump();
                    (node!(self, Symbol, s, { value: Span::new(t.start, t.end) }), Some(text))
                } else {
                    return self.fail(format!("Expected a key but found {}", self.found()));
                };
                self.bump();
                let none = self.c.tok.nl && close.is_empty()
                    || self.is(Tk::Eof)
                    || self.at_any(&[",", ")", "}", "]", "then", "if", "unless", "and", "or", ";", "&&", "||", "?"]);
                let value = if none { None } else { Some(self.pattern()?) };
                if let (Some(b), None) = (bind, value) {
                    self.declare(b);
                }
                v.push(node!(self, Pair, s, { key: key, value: value }));
            }
            if !(if close.is_empty() { self.op(",") } else { self.at(",") }) {
                break;
            }
            self.bump();
        }
        if !close.is_empty() {
            self.expect(close)?;
        }
        Ok(v)
    }

    fn pattern_primary(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.bytes() {
            b"[" => {
                self.bump();
                let v = self.fresh(|p| p.pattern_list("]"))?;
                return Ok(node!(self, ArrayPattern, s, { constant: None::<NodeId>, elements: v }));
            }
            b"{" => {
                self.bump();
                let v = self.fresh(|p| p.hash_pattern_items("}"))?;
                return Ok(node!(self, HashPattern, s, { constant: None::<NodeId>, elements: v }));
            }
            b"(" => {
                self.bump();
                let e = self.fresh(Self::pattern)?;
                self.expect(")")?;
                return Ok(node!(self, Parentheses, s, { body: vec![e] }));
            }
            b"^" => {
                self.bump();
                let e = if self.eat("(") {
                    let e = self.fresh(Self::expr)?;
                    self.expect(")")?;
                    e
                } else {
                    let es = self.start();
                    if self.is(Tk::Special) {
                        self.primary()?
                    } else {
                        let n = self.local_name()?;
                        node!(self, LocalVariable, es, { name: n })
                    }
                };
                return Ok(node!(self, PinnedExpression, s, { expression: e }));
            }
            _ => {}
        }
        if self.is_name() && !self.text().starts_with(char::is_uppercase) {
            let n = self.local_name()?;
            return Ok(node!(self, LocalVariable, s, { name: n }));
        }
        if self.at("::") || (self.is_name() && self.text().starts_with(char::is_uppercase)) {
            let c = self.constant_path()?;
            if self.at("(") && !self.spaced() || self.at("[") && !self.spaced() {
                let close = if self.at("(") { ")" } else { "]" };
                self.bump();
                if self.at_label() || self.at("**") || self.quoted_label() {
                    let v = self.fresh(|p| p.hash_pattern_items(close))?;
                    return Ok(node!(self, HashPattern, s, { constant: c, elements: v }));
                }
                let v = self.fresh(|p| p.pattern_list(close))?;
                return Ok(node!(self, ArrayPattern, s, { constant: c, elements: v }));
            }
            return self.pattern_range(s, Some(c));
        }
        if self.at_any(&["..", "..."]) {
            return self.pattern_range(s, None);
        }
        let v = self.pattern_value()?;
        self.pattern_range(s, Some(v))
    }

    fn pattern_value(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["-", "+"]) {
            return self.unary();
        }
        if self.at("->")
            || matches!(self.c.tok.kind, Tk::Num | Tk::Str)
            || self.at_any(&[":", "/", "/=", "%", "%=", "<<", "?", "nil", "true", "false", "self", "__FILE__", "__LINE__", "__ENCODING__"])
        {
            let e = self.primary()?;
            debug_assert!(self.c.ast.span(e).start == s);
            return Ok(e);
        }
        if self.at("::") || (self.is_name() && self.text().starts_with(char::is_uppercase)) {
            return self.constant_path();
        }
        self.fail(format!("Expected a pattern but found {}", self.found()))
    }

    fn pattern_range(&mut self, s: u32, left: Option<NodeId>) -> R<NodeId> {
        if !self.at_any(&["..", "..."]) || self.c.tok.nl {
            return left.map_or_else(|| self.unexpected(), Ok);
        }
        let t = self.bump();
        let right = if self.ends_value() { None } else { Some(self.pattern_value()?) };
        Ok(node!(self, Range, s, { left: left, operator: Span::new(t.start, t.end), right: right }))
    }
}

/// `foo` and `foo()` differ: only the latter has an argument list.
fn args_raw(args: Option<Vec<NodeId>>, ast: &mut crate::ast::Ast<'_>) -> Raw {
    args.map_or(Raw::Skip, |a| a.into_raw(ast))
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn indent_of(line: &str) -> usize {
    line.bytes().take_while(|b| matches!(b, b' ' | b'\t')).fold(0, |w, b| if b == b'\t' { (w / 8 + 1) * 8 } else { w + 1 })
}

/// The indentation shared by all non-blank lines.
fn common_indent(s: &str) -> usize {
    s.split_inclusive('\n').filter(|l| !l.trim().is_empty()).map(indent_of).min().unwrap_or(0)
}

fn strip_indent(line: &str, n: usize) -> &str {
    let (mut w, mut i) = (0, 0);
    for b in line.bytes() {
        let next = match b {
            b' ' => w + 1,
            b'\t' => (w / 8 + 1) * 8,
            _ => break,
        };
        if next > n {
            break;
        }
        w = next;
        i += 1;
    }
    &line[i..]
}

fn dedent_lines(s: &str, n: usize) -> String {
    s.split_inclusive('\n').map(|l| strip_indent(l, n)).collect()
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Reads up to `max` digits, continuing from `value`.
fn digits(it: &mut Chars<'_>, radix: u32, max: usize, mut value: u32) -> u32 {
    for _ in 0..max {
        match it.next_if(|c| c.is_digit(radix)) {
            Some(c) => value = value.wrapping_mul(radix).wrapping_add(c.to_digit(radix).unwrap()),
            None => break,
        }
    }
    value
}

/// The byte of an escape such as `\x41`, `\101`, `\C-a`, `\ca` or `\M-a`, after its first letter.
fn escaped_byte(e: char, it: &mut Chars<'_>) -> Option<u8> {
    // What `\C-` and `\M-` modify, which may be an escape itself.
    let operand = |it: &mut Chars<'_>| {
        let c = it.next().unwrap_or('\0');
        if c != '\\' {
            return c as u8;
        }
        let e = it.next().unwrap_or('\\');
        escaped_byte(e, it).unwrap_or(match e {
            'n' => b'\n',
            't' => b'\t',
            'r' => b'\r',
            'e' => 0x1b,
            's' => b' ',
            c => c as u8,
        })
    };
    let control = |b: u8| if b == b'?' { 0x7f } else { b & 0x9f };
    Some(match e {
        '0'..='7' => digits(it, 8, 2, e as u32 - 48) as u8,
        'x' => digits(it, 16, 2, 0) as u8,
        'c' => control(operand(it)),
        'C' => {
            it.next_if_eq(&'-');
            control(operand(it))
        }
        'M' => {
            it.next_if_eq(&'-');
            operand(it) | 0x80
        }
        _ => return None,
    })
}

/// Adds bytes written as escapes. Those that are not UTF-8 become U+0080..U+00FF.
fn flush(out: &mut String, bytes: &mut Vec<u8>) {
    let mut rest = &bytes[..];
    while !rest.is_empty() {
        let n = std::str::from_utf8(rest).map_or_else(|e| e.valid_up_to(), str::len);
        out.push_str(std::str::from_utf8(&rest[..n]).unwrap());
        rest = &rest[n..];
        if let [bad, tail @ ..] = rest {
            out.push(*bad as char);
            rest = tail;
        }
    }
    bytes.clear();
}

/// Decodes escapes.
fn unescape(s: &str, mode: Mode, dedent: usize, line_start: bool, open: u8, close: u8) -> String {
    let mut out = String::with_capacity(s.len());
    let mut bytes = Vec::new();
    let mut first = true;
    for line in s.split_inclusive('\n') {
        // Joined lines (`\` at the end) still lose their indentation.
        let line = if dedent > 0 && (line_start || !first) { strip_indent(line, dedent) } else { line };
        first = false;
        if !line.contains('\\') {
            out.push_str(line);
            continue;
        }
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\\' {
                flush(&mut out, &mut bytes);
                out.push(c);
                continue;
            }
            let Some(e) = it.next() else {
                flush(&mut out, &mut bytes);
                out.push('\\');
                break;
            };
            if mode == Mode::Regex {
                if e != close as char || close != b'/' {
                    out.push('\\');
                }
                out.push(e);
                continue;
            }
            if mode == Mode::Single {
                let delim = e == '\\' || (e.is_ascii() && (e as u8 == open || e as u8 == close)) || (close == 0 && e.is_whitespace());
                if !delim {
                    out.push('\\');
                }
                out.push(e);
                continue;
            }
            if let Some(b) = escaped_byte(e, &mut it) {
                bytes.push(b);
                continue;
            }
            flush(&mut out, &mut bytes);
            match e {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                's' => out.push(' '),
                'r' => out.push('\r'),
                'e' => out.push('\u{1b}'),
                'a' => out.push('\u{7}'),
                'b' => out.push('\u{8}'),
                'v' => out.push('\u{b}'),
                'f' => out.push('\u{c}'),
                'u' if it.peek() == Some(&'{') => {
                    it.next();
                    let body: String = it.by_ref().take_while(|c| *c != '}').collect();
                    for cp in body.split_whitespace() {
                        out.push(u32::from_str_radix(cp, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
                    }
                }
                'u' => out.push(char::from_u32(digits(&mut it, 16, 4, 0)).unwrap_or('\u{fffd}')),
                '\n' => {}
                '\r' if it.peek() == Some(&'\n') => {
                    it.next();
                }
                c => out.push(c),
            }
        }
        flush(&mut out, &mut bytes);
    }
    out
}
