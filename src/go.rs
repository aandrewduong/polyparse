//! Go 1.27. The tree mirrors `go/ast`, with `Type` fields named `typ`.

use crate::ast::{Field, NodeId, Opt, Raw};
use crate::common::*;
use crate::kind::Kind as K;
use crate::{Diagnostic, Span};

struct Go<'a> {
    c: Core<'a>,
    /// Negative in the header of `if`, `for` and `switch`, where `T {` starts the body.
    level: i32,
}

pub(crate) fn parse(src: &str, stack: u32, buffers: crate::ast::Buffers) -> Core<'_> {
    let mut p = Go { c: Core::new(src, stack, buffers), level: 0 };
    if src.starts_with('\u{feff}') {
        p.c.pos = 3;
    }
    p.advance();
    p.file();
    p.c
}

const PUNCT: [Op; 25] = operators([
    "<<=", ">>=", "&^=", "...", "&&", "||", "<-", "++", "--", "==", "!=", "<=", ">=", ":=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "<<", ">>", "&^",
]);

const ASSIGN: &[&str] = &["=", ":=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", "&^="];

static KEYWORDS: Keywords = Keywords::new(&[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
]);

fn precedence(t: &str) -> u8 {
    match t.as_bytes() {
        b"||" => 1,
        b"&&" => 2,
        b"==" | b"!=" | b"<" | b"<=" | b">" | b">=" => 3,
        b"+" | b"-" | b"|" | b"^" => 4,
        b"*" | b"/" | b"%" | b"<<" | b">>" | b"&" | b"&^" => 5,
        _ => 0,
    }
}

/// One entry of a parameter list, before names and types are told apart.
struct Param {
    start: u32,
    end: u32,
    name: Option<NodeId>,
    typ: Option<NodeId>,
}

impl<'a> Go<'a> {
    common_methods!();

    // ---- lexer ------------------------------------------------------------------------------------

    #[inline(always)]
    fn token(&self, kind: Tk, s: usize, nl: bool) -> Token {
        let keyword = kind == Tk::Word && KEYWORDS.contains(&self.c.src.as_bytes()[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl, keyword }
    }

    fn bad(&mut self, s: usize, nl: bool, msg: &'static str) -> Token {
        self.c.lex_error = msg;
        self.token(Tk::Bad, s, nl)
    }

    /// Whether a line break after the current token ends the statement.
    fn ends_line(&self) -> bool {
        match self.c.tok.kind {
            Tk::Num | Tk::Str | Tk::Char | Tk::Bad => true,
            Tk::Word => {
                let t = self.text();
                !self.c.tok.keyword || matches!(t.as_bytes(), b"break" | b"continue" | b"fallthrough" | b"return")
            }
            Tk::Punct => matches!(self.bytes(), b"++" | b"--" | b")" | b"]" | b"}"),
            _ => false,
        }
    }

    #[inline(always)]
    fn lex(&mut self) -> Token {
        let mut nl = false;
        loop {
            match self.c.byte(0) {
                b' ' | b'\t' => self.c.eat_spaces(),
                b'\r' => self.c.pos += 1,
                b'\n' => {
                    if self.ends_line() {
                        let s = self.c.pos;
                        return self.token(Tk::Newline, s, true);
                    }
                    nl = true;
                    self.c.pos += 1;
                }
                b'/' if self.c.byte(1) == b'/' => {
                    let s = self.c.pos;
                    self.c.eat_line();
                    self.c.comment(s, false);
                }
                b'/' if self.c.byte(1) == b'*' => {
                    let s = self.c.pos;
                    let Some(n) = self.c.block_comment(s + 2) else {
                        self.c.pos = self.c.src.len();
                        return self.bad(s, nl, "Unterminated comment");
                    };
                    self.c.pos += n;
                    self.c.comment(s, true);
                    // A comment with a line break in it acts like one.
                    if self.c.src.as_bytes()[s..self.c.pos].contains(&b'\n') {
                        if self.ends_line() {
                            return Token { kind: Tk::Newline, start: s as u32, end: s as u32, nl: true, keyword: false };
                        }
                        nl = true;
                    }
                }
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = &self.c.src.as_bytes()[s..];
        if b.is_empty() {
            let kind = if self.ends_line() { Tk::Newline } else { Tk::Eof };
            return self.token(kind, s, nl);
        }
        let kind = match b[0] {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => {
                if b[0] >= 0x80 && !self.c.rest().starts_with(char::is_alphabetic) {
                    self.c.eat_char();
                    return self.bad(s, nl, "Unexpected character");
                }
                self.c.eat_word();
                Tk::Word
            }
            b'0'..=b'9' => return self.number(s, nl),
            b'.' if b.get(1).is_some_and(u8::is_ascii_digit) => return self.number(s, nl),
            b'"' => {
                self.c.pos += 1;
                loop {
                    match self.c.byte(0) {
                        b'"' => break,
                        b'\\' => {
                            if let Err(m) = self.escape(b'"') {
                                return self.bad(s, nl, m);
                            }
                        }
                        b'\n' => return self.bad(s, nl, "Unterminated string"),
                        0 if self.c.pos >= self.c.src.len() => return self.bad(s, nl, "Unterminated string"),
                        _ => {
                            self.c.pos += 1;
                            self.c.eat_plain();
                        }
                    }
                }
                self.c.pos += 1;
                Tk::Str
            }
            b'`' => match self.c.rest()[1..].find('`') {
                Some(i) => {
                    self.c.pos += i + 2;
                    Tk::Str
                }
                None => {
                    self.c.pos = self.c.src.len();
                    return self.bad(s, nl, "Unterminated raw string");
                }
            },
            b'\'' => {
                self.c.pos += 1;
                match self.c.byte(0) {
                    b'\\' => {
                        if let Err(m) = self.escape(b'\'') {
                            return self.bad(s, nl, m);
                        }
                    }
                    b'\'' | b'\n' => return self.bad(s, nl, "A rune literal needs exactly one character"),
                    _ => self.c.eat_char(),
                }
                if self.c.byte(0) != b'\'' {
                    return self.bad(s, nl, "A rune literal needs exactly one character");
                }
                self.c.pos += 1;
                Tk::Char
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' | b'=' | b'!' | b'(' | b')' | b'[' | b']' | b'{' | b'}'
            | b',' | b';' | b'.' | b':' | b'~' => {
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

    /// Checks and skips an escape sequence.
    fn escape(&mut self, quote: u8) -> Result<(), &'static str> {
        let (len, radix, max) = match self.c.byte(1) {
            b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'\\' => (0, 0, 0),
            c if c == quote => (0, 0, 0),
            b'0'..=b'7' => (3, 8, 255),
            b'x' => (2, 16, 255),
            b'u' => (4, 16, 0x10ffff),
            b'U' => (8, 16, 0x10ffff),
            _ => {
                self.c.pos += 1;
                return Err("Unknown escape sequence");
            }
        };
        self.c.pos += if radix == 8 { 1 } else { 2 };
        let mut v = 0u32;
        for _ in 0..len {
            let Some(d) = (self.c.byte(0) as char).to_digit(radix) else { return Err("Invalid character in escape sequence") };
            v = v.saturating_mul(radix).saturating_add(d);
            self.c.pos += 1;
        }
        if v > max || (len > 3 && char::from_u32(v).is_none()) {
            return Err("Escape sequence is not a valid character");
        }
        Ok(())
    }

    fn number(&mut self, s: usize, nl: bool) -> Token {
        let radix = match (self.c.byte(0), self.c.byte(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        if radix != 10 {
            self.c.pos += 2;
        }
        let digits = |p: &mut Self| {
            let from = p.c.pos;
            while p.c.byte(0) == b'_' || p.c.byte(0).is_ascii_digit() || (radix == 16 && p.c.byte(0).is_ascii_hexdigit()) {
                p.c.pos += 1;
            }
            p.c.src[from..p.c.pos].bytes().any(|b| b != b'_')
        };
        let mut any = digits(self);
        let whole = self.c.pos;
        let mut float = false;
        if self.c.byte(0) == b'.' {
            float = true;
            self.c.pos += 1;
            any |= digits(self);
        }
        let mantissa = self.c.pos;
        let e = self.c.byte(0) | 32;
        let exponent = (radix != 16 && e == b'e') || e == b'p';
        if exponent {
            self.c.pos += 1;
            if matches!(self.c.byte(0), b'+' | b'-') {
                self.c.pos += 1;
            }
            let from = self.c.pos;
            while self.c.byte(0) == b'_' || self.c.byte(0).is_ascii_digit() {
                self.c.pos += 1;
            }
            if !self.c.src[from..self.c.pos].bytes().any(|b| b != b'_') {
                return self.bad(s, nl, "The exponent has no digits");
            }
        }
        let imaginary = self.c.byte(0) == b'i';
        let text = &self.c.src[s..self.c.pos];
        self.c.pos += usize::from(imaginary);
        let body = &self.c.src.as_bytes()[s + if radix == 10 { 0 } else { 2 }..mantissa];
        if !any {
            return self.bad(s, nl, "The number has no digits");
        }
        if (float && radix < 10) || (exponent && ((e == b'p') != (radix == 16))) || (float && radix == 16 && !exponent) {
            return self.bad(s, nl, "Invalid number literal");
        }
        let octal = radix == 8 || (radix == 10 && !float && !exponent && !imaginary && whole - s > 1 && text.starts_with('0'));
        if (octal && body.iter().any(|b| matches!(b, b'8' | b'9'))) || (radix == 2 && body.iter().any(|b| matches!(b, b'2'..=b'9'))) {
            return self.bad(s, nl, "Invalid digit in number literal");
        }
        if text.contains('_') && !separators_ok(text, radix) {
            return self.bad(s, nl, "`_` must separate digits");
        }
        self.token(Tk::Num, s, nl)
    }

    // ---- helpers ------------------------------------------------------------------------------------

    fn at_end(&self) -> bool {
        self.is(Tk::Newline) || self.at(";")
    }

    /// The end of a statement or declaration; a closing bracket may follow instead.
    fn semi(&mut self) -> R<()> {
        // An empty statement has already used up its semicolon.
        let used = self.c.prev_end > 0 && self.c.src.as_bytes()[self.c.prev_end as usize - 1] == b';';
        if used {
            return Ok(());
        }
        if self.at_end() {
            self.bump();
        } else if !self.at_any(&[")", "}"]) && !self.is(Tk::Eof) {
            return self.fail(format!("Expected a new line or `;` but found {}", self.found()));
        }
        Ok(())
    }

    fn is_name(&self) -> bool {
        self.is(Tk::Word) && !self.c.tok.keyword
    }

    fn ident(&mut self) -> R<NodeId> {
        if !self.is_name() {
            return self.fail(format!("Expected a name but found {}", self.found()));
        }
        let t = self.bump();
        Ok(node!(self, Ident, t.start, { name: Span::new(t.start, t.end) }))
    }

    fn error_at<T>(&self, n: NodeId, message: &'static str) -> R<T> {
        Err(Box::new(Diagnostic { message: message.into(), span: self.c.ast.span(n) }))
    }

    fn kind(&self, n: NodeId) -> K {
        self.c.ast.kind(n)
    }

    /// Runs `f` inside brackets, where composite literals are unambiguous again.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        self.level += 1;
        let r = f(self);
        self.level -= 1;
        r
    }

    fn header<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = std::mem::replace(&mut self.level, -1);
        let r = f(self);
        self.level = saved;
        r
    }

    /// Comma-separated items up to and including `close`.
    fn list_until(&mut self, close: &'static str, mut f: impl FnMut(&mut Self) -> R<NodeId>) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while !self.at(close) {
            v.push(f(self)?);
            if !self.eat(",") {
                break;
            }
        }
        self.close(close)?;
        Ok(v)
    }

    fn close(&mut self, close: &'static str) -> R<()> {
        if self.is(Tk::Newline) {
            return self.fail(format!("Expected `,` or `{close}` before the line break"));
        }
        self.expect(close).map(|_| ())
    }

    // ---- declarations ---------------------------------------------------------------------------------

    fn file(&mut self) {
        let name = self.package();
        let name = match name {
            Ok(n) => Some(n),
            Err(e) => {
                self.recover(e);
                self.skip_declaration();
                None
            }
        };
        let mut decls = self.c.ast.list();
        let mut imports = true;
        while !self.is(Tk::Eof) && !self.c.gave_up {
            if self.at_end() {
                self.bump();
                continue;
            }
            let (s, level, depth) = (self.start(), self.level, self.c.depth);
            let import = self.at("import");
            if import && !imports {
                self.report(Span::new(s, s + 6), "Imports must come before other declarations");
            }
            imports &= import;
            match self.top_declaration() {
                Ok(d) => decls.push(d),
                Err(e) => {
                    (self.level, self.c.depth) = (level, depth);
                    self.recover(e);
                    if self.start() == s {
                        self.bump();
                    }
                    self.skip_declaration();
                    decls.push(node!(self, Error, s, {}));
                }
            }
        }
        self.c.prev_end = self.c.src.len() as u32;
        let root = node!(self, File, 0, { name: name, decls: decls });
        self.c.ast.set_root(root);
    }

    fn package(&mut self) -> R<NodeId> {
        self.expect("package")?;
        let n = self.ident()?;
        self.semi()?;
        Ok(n)
    }

    /// Skips to a line that starts a declaration.
    fn skip_declaration(&mut self) {
        while !self.is(Tk::Eof) {
            let first = self.start() == 0 || self.c.src.as_bytes()[self.start() as usize - 1] == b'\n';
            if first && self.at_any(&["func", "type", "var", "const", "import"]) {
                return;
            }
            self.bump();
        }
    }

    fn top_declaration(&mut self) -> R<NodeId> {
        let d = match self.bytes() {
            b"func" => self.function()?,
            b"import" | b"const" | b"var" | b"type" => self.gen_decl()?,
            _ => return self.fail(format!("Expected a declaration but found {}", self.found())),
        };
        self.semi()?;
        Ok(d)
    }

    fn gen_decl(&mut self) -> R<NodeId> {
        let s = self.start();
        let t = self.bump();
        let tok = Span::new(t.start, t.end);
        let word = self.c.slice(t.start, t.end);
        let paren = self.eat("(");
        let mut specs = self.c.ast.list();
        if paren {
            while !self.at(")") {
                specs.push(self.spec(word)?);
                self.semi()?;
            }
            self.bump();
        } else {
            specs.push(self.spec(word)?);
        }
        Ok(node!(self, GenDecl, s, { tok: tok, paren: paren, specs: specs }))
    }

    fn spec(&mut self, word: &str) -> R<NodeId> {
        let s = self.start();
        match word.as_bytes() {
            b"import" => {
                let name = if self.at(".") {
                    let t = self.bump();
                    Some(node!(self, Ident, t.start, { name: "." }))
                } else if self.is_name() {
                    Some(self.ident()?)
                } else {
                    None
                };
                if !self.is(Tk::Str) {
                    return self.fail(format!("Expected an import path but found {}", self.found()));
                }
                let path = self.literal();
                Ok(node!(self, ImportSpec, s, { name: name, path: path }))
            }
            b"type" => self.type_spec(),
            _ => {
                let mut names = vec![self.ident()?];
                while self.eat(",") {
                    names.push(self.ident()?);
                }
                let ends = self.at_end() || self.at(")") || self.is(Tk::Eof);
                let typ = if self.at("=") || (word == "const" && ends) { None } else { Some(self.typ()?) };
                let values = if self.eat("=") { self.expr_list()? } else { Vec::new() };
                Ok(node!(self, ValueSpec, s, { names: names, typ: typ, values: values }))
            }
        }
    }

    fn type_spec(&mut self) -> R<NodeId> {
        let s = self.start();
        let name = self.ident()?;
        let params = if self.at("[") && self.type_params_ahead()? { Some(self.type_params()?) } else { None };
        let alias = self.eat("=");
        let typ = self.typ()?;
        Ok(node!(self, TypeSpec, s, { name: name, typeParams: params, alias: alias, typ: typ }))
    }

    /// Tells `type T[P any] ...` from `type T [N]int`.
    fn type_params_ahead(&mut self) -> R<bool> {
        let m = self.c.mark();
        self.bump();
        let mut yes = false;
        if self.is_name() {
            let (next, t) = self.peek();
            yes = match next {
                "]" => false,
                // `[P *T]` multiplies unless something makes `T` a type.
                "*" | "(" => {
                    let e = self.deeper(Self::expr);
                    e.is_ok_and(|e| {
                        let comma = self.at(",");
                        self.splits_into_param(e, comma)
                    })
                }
                _ => t.kind == Tk::Word || matches!(next, "," | "[" | "~" | "<-") || t.kind == Tk::Newline,
            };
        }
        self.c.reset(m);
        Ok(yes)
    }

    /// Whether `P * T` or `P (T)`, parsed as an expression, must be a type parameter.
    fn splits_into_param(&self, e: NodeId, force: bool) -> bool {
        let child = |n: Field| self.c.ast.raw_node(e, n);
        match self.kind(e) {
            K::BinaryExpr => {
                let (Some(x), Some(y)) = (child(name!("x")), child(name!("y"))) else { return false };
                let force = force || self.is_type_element(y);
                match self.c.ast.raw(e, name!("op")) {
                    Some(Raw::Text(op)) if self.c.slice(op.start, op.end) == "*" => force && self.kind(x) == K::Ident,
                    Some(Raw::Text(op)) if self.c.slice(op.start, op.end) == "|" => self.splits_into_param(x, force),
                    _ => false,
                }
            }
            K::CallExpr => {
                let args = self.c.ast.raw_list(e, name!("args"));
                child(name!("fun")).is_some_and(|f| self.kind(f) == K::Ident)
                    && args.len() == 1
                    && self.c.ast.raw(e, name!("ellipsis")).is_none()
                    && (force || self.is_type_element(args[0]))
            }
            _ => false,
        }
    }

    fn is_type_element(&self, e: NodeId) -> bool {
        let child = |n: Field| self.c.ast.raw_node(e, n).is_some_and(|c| self.is_type_element(c));
        match self.kind(e) {
            K::ArrayType | K::StructType | K::FuncType | K::InterfaceType | K::MapType | K::ChanType => true,
            K::BinaryExpr => child(name!("x")) || child(name!("y")),
            K::UnaryExpr => matches!(self.c.ast.raw(e, name!("op")), Some(Raw::Text(op)) if self.c.slice(op.start, op.end) == "~"),
            K::ParenExpr => child(name!("x")),
            _ => false,
        }
    }

    fn function(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let recv = if self.at("(") { Some(self.params()?) } else { None };
        let name = self.ident()?;
        let type_params = if self.at("[") { Some(self.type_params()?) } else { None };
        let params = self.params()?;
        let results = self.results()?;
        let typ = node!(self, FuncType, s, { typeParams: Opt(type_params), params: params, results: results });
        let body = if self.at("{") { Some(self.fresh_block()?) } else { None };
        Ok(node!(self, FuncDecl, s, { recv: recv, name: name, typ: typ, body: body }))
    }

    /// A function body, which is never inside a statement header.
    fn fresh_block(&mut self) -> R<NodeId> {
        let saved = std::mem::replace(&mut self.level, 0);
        let r = self.block();
        self.level = saved;
        r
    }

    // ---- parameters ------------------------------------------------------------------------------------

    fn params(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("(")?;
        let list = self.deeper(|p| p.param_list(")"))?;
        self.close(")")?;
        for (i, f) in list.iter().enumerate() {
            let variadic = self.c.ast.raw_node(*f, name!("typ")).is_some_and(|t| self.kind(t) == K::Ellipsis);
            if variadic && (i + 1 < list.len() || self.c.ast.raw_list(*f, name!("names")).len() > 1) {
                return self.error_at(*f, "Only the last parameter can use `...`");
            }
        }
        Ok(node!(self, FieldList, s, { list: list }))
    }

    fn type_params(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("[")?;
        if self.at("]") {
            return self.fail("The type parameter list is empty");
        }
        let list = self.deeper(|p| p.param_list("]"))?;
        self.close("]")?;
        Ok(node!(self, FieldList, s, { list: list }))
    }

    fn results(&mut self) -> R<Option<NodeId>> {
        if self.at("(") {
            let list = self.params()?;
            if let Some(&f) = self.c.ast.raw_list(list, name!("list")).last() {
                if self.c.ast.raw_node(f, name!("typ")).is_some_and(|t| self.kind(t) == K::Ellipsis) {
                    return self.error_at(f, "Results cannot use `...`");
                }
            }
            return Ok(Some(list));
        }
        if !self.type_ahead() {
            return Ok(None);
        }
        let s = self.start();
        let typ = self.typ()?;
        let field = node!(self, Field, s, { names: Vec::<NodeId>::new(), typ: typ });
        Ok(Some(node!(self, FieldList, s, { list: vec![field] })))
    }

    fn param_list(&mut self, close: &'static str) -> R<Vec<NodeId>> {
        let constraints = close == "]";
        let mut list: Vec<Param> = Vec::new();
        while !self.at(close) {
            let start = self.start();
            let (name, typ) = self.param(constraints)?;
            list.push(Param { start, end: self.c.prev_end, name, typ });
            if !self.eat(",") {
                break;
            }
        }
        let named = list.iter().filter(|p| p.name.is_some() && p.typ.is_some()).count();
        let mut out = self.c.ast.list();
        if named == 0 {
            if constraints && !list.is_empty() {
                return self.fail("Type parameters need a name and a constraint");
            }
            // Only types: a lone name is one too.
            for p in list {
                let typ = p.typ.or(p.name);
                self.c.prev_end = p.end;
                out.push(node!(self, Field, p.start, { names: Vec::<NodeId>::new(), typ: typ }));
            }
        } else {
            // `a, b int` shares the type.
            let mut names = self.c.ast.list();
            let mut start = 0;
            for p in list {
                let Some(name) = p.name else { return self.error_at(p.typ.unwrap(), "Parameters must be all named or all unnamed") };
                if names.is_empty() {
                    start = p.start;
                }
                names.push(name);
                if p.typ.is_some() {
                    self.c.prev_end = p.end;
                    out.push(node!(self, Field, start, { names: std::mem::take(&mut names), typ: p.typ }));
                }
            }
            if let Some(n) = names.last() {
                return self.error_at(*n, "The parameter has no type");
            }
        }
        Ok(out)
    }

    fn param(&mut self, constraints: bool) -> R<(Option<NodeId>, Option<NodeId>)> {
        let s = self.start();
        let mut name = None;
        let mut typ = None;
        if self.is_name() {
            let id = self.ident()?;
            if self.at("[") {
                (name, typ) = self.array_or_instance(id)?;
            } else if self.at(".") {
                typ = Some(self.qualified(s, id)?);
            } else {
                name = Some(id);
                if self.at("...") {
                    return Ok((name, Some(self.variadic()?)));
                }
                if constraints && self.at("~") {
                    return Ok((name, Some(self.union(None)?)));
                }
                if self.type_ahead() {
                    typ = Some(self.typ()?);
                }
            }
        } else if self.at("...") {
            return Ok((None, Some(self.variadic()?)));
        } else if constraints && self.at("~") {
            typ = Some(self.union(None)?);
        } else {
            typ = Some(self.typ()?);
        }
        if constraints && self.at("|") && typ.is_some() {
            typ = Some(self.union(typ)?);
        }
        Ok((name, typ))
    }

    fn variadic(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let elt = self.typ()?;
        Ok(node!(self, Ellipsis, s, { elt: elt }))
    }

    /// After a name and before `[`: `name []T`, `name [n]T` or the type `Name[T]`.
    fn array_or_instance(&mut self, id: NodeId) -> R<(Option<NodeId>, Option<NodeId>)> {
        let s = self.start();
        self.bump();
        let mut comma = false;
        let args = self.deeper(|p| {
            let mut v = p.c.ast.list();
            while !p.at("]") {
                v.push(p.expr()?);
                comma = p.eat(",");
                if !comma {
                    break;
                }
            }
            Ok(v)
        })?;
        self.close("]")?;
        if args.is_empty() || (args.len() == 1 && !comma && self.type_ahead()) {
            let elt = self.typ()?;
            let len = args.first().copied();
            return Ok((Some(id), Some(node!(self, ArrayType, s, { len: len, elt: elt }))));
        }
        let start = self.c.ast.span(id).start;
        Ok((None, Some(self.instance(start, id, args))))
    }

    fn instance(&mut self, s: u32, x: NodeId, args: Vec<NodeId>) -> NodeId {
        match args[..] {
            [index] => node!(self, IndexExpr, s, { x: x, index: index }),
            _ => node!(self, IndexListExpr, s, { x: x, indices: args }),
        }
    }

    // ---- types -------------------------------------------------------------------------------------------

    fn type_ahead(&self) -> bool {
        self.is_name() || self.at_any(&["*", "[", "(", "func", "struct", "interface", "map", "chan", "<-"])
    }

    fn typ(&mut self) -> R<NodeId> {
        self.nest(Self::typ_inner)
    }

    fn typ_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is_name() {
            let id = self.ident()?;
            return self.qualified(s, id);
        }
        match self.bytes() {
            b"*" => {
                self.bump();
                let x = self.typ()?;
                Ok(node!(self, StarExpr, s, { x: x }))
            }
            b"(" => {
                self.bump();
                let x = self.typ()?;
                self.expect(")")?;
                Ok(node!(self, ParenExpr, s, { x: x }))
            }
            b"[" => {
                self.bump();
                let len = self.deeper(|p| {
                    if p.at("]") {
                        return Ok(None);
                    }
                    if p.at("...") {
                        let t = p.bump();
                        return Ok(Some(node!(p, Ellipsis, t.start, { elt: None::<NodeId> })));
                    }
                    p.expr().map(Some)
                })?;
                self.expect("]")?;
                let elt = self.typ()?;
                Ok(node!(self, ArrayType, s, { len: len, elt: elt }))
            }
            b"map" => {
                self.bump();
                self.expect("[")?;
                let key = self.typ()?;
                self.expect("]")?;
                let value = self.typ()?;
                Ok(node!(self, MapType, s, { key: key, value: value }))
            }
            b"chan" => {
                self.bump();
                let dir = if self.eat("<-") { "send" } else { "both" };
                let value = self.typ()?;
                Ok(node!(self, ChanType, s, { dir: dir, value: value }))
            }
            b"<-" => {
                self.bump();
                self.expect("chan")?;
                let value = self.typ()?;
                Ok(node!(self, ChanType, s, { dir: "recv", value: value }))
            }
            b"func" => {
                self.bump();
                if self.at("[") {
                    return self.fail("Function types cannot have type parameters");
                }
                let params = self.params()?;
                let results = self.results()?;
                Ok(node!(self, FuncType, s, { params: params, results: results }))
            }
            b"struct" => self.structure(),
            b"interface" => self.interface(),
            _ => self.fail(format!("Expected a type but found {}", self.found())),
        }
    }

    /// The rest of a type name: `.Name` and type arguments.
    fn qualified(&mut self, s: u32, id: NodeId) -> R<NodeId> {
        let mut x = id;
        if self.eat(".") {
            let sel = self.ident()?;
            x = node!(self, SelectorExpr, s, { x: x, sel: sel });
        }
        if !self.at("[") {
            return Ok(x);
        }
        self.bump();
        if self.at("]") {
            return self.fail("Expected a type argument");
        }
        let args = self.deeper(|p| p.list_until("]", Self::typ))?;
        Ok(self.instance(s, x, args))
    }

    fn structure(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let fs = self.start();
        self.expect("{")?;
        let mut list = self.c.ast.list();
        while !self.at("}") {
            list.push(self.field()?);
            self.semi()?;
        }
        self.bump();
        let fields = node!(self, FieldList, fs, { list: list });
        Ok(node!(self, StructType, s, { fields: fields }))
    }

    fn field(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut names = self.c.ast.list();
        let typ = if self.at("*") {
            self.bump();
            let xs = self.start();
            let id = self.ident()?;
            let x = self.qualified(xs, id)?;
            node!(self, StarExpr, s, { x: x })
        } else if self.at("(") {
            return self.fail("Embedded types cannot be in parentheses");
        } else {
            let id = self.ident()?;
            if self.at_end() || self.at_any(&[".", "}"]) || self.is(Tk::Str) {
                self.qualified(s, id)?
            } else if self.at("[") {
                let (name, typ) = self.array_or_instance(id)?;
                names.extend(name);
                typ.unwrap()
            } else {
                names.push(id);
                while self.eat(",") {
                    names.push(self.ident()?);
                }
                self.typ()?
            }
        };
        let tag = if self.is(Tk::Str) { Some(self.literal()) } else { None };
        Ok(node!(self, Field, s, { names: names, typ: typ, tag: Opt(tag) }))
    }

    fn interface(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let fs = self.start();
        self.expect("{")?;
        let mut list = self.c.ast.list();
        while !self.at("}") {
            list.push(self.interface_element()?);
            self.semi()?;
        }
        self.bump();
        let methods = node!(self, FieldList, fs, { list: list });
        Ok(node!(self, InterfaceType, s, { methods: methods }))
    }

    fn interface_element(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is_name() && self.peek().0 == "(" {
            let name = self.ident()?;
            let ps = self.start();
            let params = self.params()?;
            let results = self.results()?;
            let typ = node!(self, FuncType, ps, { params: params, results: results });
            return Ok(node!(self, Field, s, { names: vec![name], typ: typ }));
        }
        let typ = self.union(None)?;
        Ok(node!(self, Field, s, { names: Vec::<NodeId>::new(), typ: typ }))
    }

    /// `~A | B`, continuing from `first` if it is already parsed.
    fn union(&mut self, first: Option<NodeId>) -> R<NodeId> {
        let term = |p: &mut Self| {
            let s = p.start();
            if !p.at("~") {
                return p.typ();
            }
            let t = p.bump();
            let x = p.typ()?;
            Ok(node!(p, UnaryExpr, s, { op: Span::new(t.start, t.end), x: x }))
        };
        let mut x = match first {
            Some(x) => x,
            None => term(self)?,
        };
        let s = self.c.ast.span(x).start;
        while self.at("|") {
            let t = self.bump();
            let y = term(self)?;
            x = node!(self, BinaryExpr, s, { x: x, op: Span::new(t.start, t.end), y: y });
        }
        Ok(x)
    }

    // ---- statements ----------------------------------------------------------------------------------------

    fn block(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.expect("{")?;
            let list = p.statements();
            p.expect("}")?;
            Ok(node!(p, BlockStmt, s, { list: list }))
        })
    }

    fn statements(&mut self) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.is(Tk::Eof) && !self.at_any(&["}", "case", "default"]) && !self.c.gave_up {
            let (s, level, depth) = (self.start(), self.level, self.c.depth);
            match self.statement().and_then(|n| self.semi().map(|_| n)) {
                Ok(n) => v.push(n),
                Err(e) => {
                    (self.level, self.c.depth) = (level, depth);
                    self.recover(e);
                    self.skip_statement(s);
                    v.push(node!(self, Error, s, {}));
                }
            }
        }
        v
    }

    /// Skips to the end of the line or enclosing block.
    fn skip_statement(&mut self, from: u32) {
        let mut depth = 0;
        if self.start() == from {
            depth += i32::from(self.at("{"));
            self.bump();
        }
        while !self.is(Tk::Eof) {
            if depth == 0 {
                if self.at("}") {
                    return;
                }
                if self.at_end() {
                    self.bump();
                    return;
                }
            }
            depth += i32::from(self.at("{")) - i32::from(self.at("}"));
            self.bump();
        }
    }

    /// A statement without its terminator.
    fn statement(&mut self) -> R<NodeId> {
        self.nest(Self::statement_inner)
    }

    fn statement_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.c.tok.keyword {
            match self.bytes() {
                b"const" | b"type" | b"var" => {
                    let d = self.gen_decl()?;
                    return Ok(node!(self, DeclStmt, s, { decl: d }));
                }
                b"if" => return self.if_statement(),
                b"for" => return self.for_statement(),
                b"switch" => return self.switch_statement(),
                b"select" => return self.select_statement(),
                b"return" => {
                    self.bump();
                    let v = if self.at_end() || self.at("}") { Vec::new() } else { self.expr_list()? };
                    return Ok(node!(self, ReturnStmt, s, { results: v }));
                }
                b"break" | b"continue" | b"goto" | b"fallthrough" => {
                    let t = self.bump();
                    let label = if self.is_name() && self.c.slice(t.start, t.end) != "fallthrough" { Some(self.ident()?) } else { None };
                    if label.is_none() && self.c.slice(t.start, t.end) == "goto" {
                        return self.fail(format!("Expected a label but found {}", self.found()));
                    }
                    return Ok(node!(self, BranchStmt, s, { tok: Span::new(t.start, t.end), label: label }));
                }
                b"go" | b"defer" => {
                    let go = self.at("go");
                    self.bump();
                    let call = self.expr()?;
                    if self.kind(call) != K::CallExpr {
                        return self.error_at(call, "Expected a function call");
                    }
                    return Ok(if go { node!(self, GoStmt, s, { call: call }) } else { node!(self, DeferStmt, s, { call: call }) });
                }
                _ => {}
            }
        }
        match self.bytes() {
            b"{" => return self.block(),
            b"~" => return self.unexpected(),
            b";" => {
                self.bump();
                return Ok(node!(self, EmptyStmt, s, { implicit: false }));
            }
            _ => {}
        }
        if self.is_name() && self.peek().0 == ":" {
            let label = self.ident()?;
            self.bump();
            let stmt = if self.at("}") {
                self.c.prev_end = self.start();
                node!(self, EmptyStmt, self.start(), { implicit: true })
            } else {
                self.statement()?
            };
            return Ok(node!(self, LabeledStmt, s, { label: label, stmt: stmt }));
        }
        self.simple()
    }

    /// An expression, assignment, send, `++` or `--`.
    fn simple(&mut self) -> R<NodeId> {
        let s = self.start();
        let lhs = self.expr_list()?;
        self.simple_rest(s, lhs)
    }

    fn simple_rest(&mut self, s: u32, lhs: Vec<NodeId>) -> R<NodeId> {
        if self.is(Tk::Punct) && self.at_any(ASSIGN) {
            let t = self.bump();
            let rhs = self.expr_list()?;
            return Ok(node!(self, AssignStmt, s, { lhs: lhs, tok: Span::new(t.start, t.end), rhs: rhs }));
        }
        let [x] = lhs[..] else {
            return self.fail(format!("Expected `:=`, `=` or `,` but found {}", self.found()));
        };
        if self.eat("<-") {
            let v = self.expr()?;
            return Ok(node!(self, SendStmt, s, { chan: x, value: v }));
        }
        if self.at_any(&["++", "--"]) {
            let t = self.bump();
            return Ok(node!(self, IncDecStmt, s, { x: x, tok: Span::new(t.start, t.end) }));
        }
        Ok(node!(self, ExprStmt, s, { x: x }))
    }

    /// The expression of a statement used as a condition.
    fn condition(&mut self, stmt: NodeId) -> R<NodeId> {
        match self.kind(stmt) {
            K::ExprStmt => Ok(self.c.ast.raw_node(stmt, name!("x")).unwrap()),
            _ => self.error_at(stmt, "Expected a condition, not a statement"),
        }
    }

    fn if_statement(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.bump();
            let (init, cond) = p.header(|p| {
                let mut init = if p.at(";") { None } else { Some(p.simple()?) };
                let cond = if p.at_end() {
                    p.bump();
                    p.simple()?
                } else {
                    match init.take() {
                        Some(c) => c,
                        None => return p.unexpected(),
                    }
                };
                Ok((init, p.condition(cond)?))
            })?;
            let body = p.block()?;
            let alt = if p.eat("else") {
                Some(match p.bytes() {
                    b"if" => p.if_statement()?,
                    b"{" => p.block()?,
                    _ => return p.fail(format!("Expected `if` or `{{` but found {}", p.found())),
                })
            } else {
                None
            };
            Ok(node!(p, IfStmt, s, { init: init, cond: cond, body: body, else: alt }))
        })
    }

    fn for_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let (mut init, mut cond, mut post) = (None, None, None);
        let range = self.header(|p| {
            if p.at("{") {
                return Ok(None);
            }
            if p.at("range") {
                p.bump();
                return Ok(Some((Vec::new(), None, p.expr()?)));
            }
            if !p.at(";") {
                let ss = p.start();
                let lhs = p.expr_list()?;
                if p.at_any(&["=", ":="]) && p.peek().0 == "range" {
                    let t = p.bump();
                    p.bump();
                    if lhs.len() > 2 {
                        return p.error_at(lhs[2], "`range` gives at most two values");
                    }
                    return Ok(Some((lhs, Some(Span::new(t.start, t.end)), p.expr()?)));
                }
                init = Some(p.simple_rest(ss, lhs)?);
            }
            if !p.at_end() {
                if let Some(c) = init.take() {
                    cond = Some(p.condition(c)?);
                }
                return Ok(None);
            }
            p.bump();
            if !p.at(";") {
                if p.at("{") {
                    return p.fail("Expected the loop condition");
                }
                let c = p.simple()?;
                cond = Some(p.condition(c)?);
            }
            if !p.at_end() {
                return p.fail(format!("Expected `;` but found {}", p.found()));
            }
            p.bump();
            if !p.at("{") {
                post = Some(p.simple()?);
            }
            Ok(None)
        })?;
        let body = self.block()?;
        Ok(match range {
            Some((vars, tok, x)) => {
                let (key, value) = (vars.first().copied(), vars.get(1).copied());
                node!(self, RangeStmt, s, { key: key, value: value, tok: tok, x: x, body: body })
            }
            None => node!(self, ForStmt, s, { init: init, cond: cond, post: post, body: body }),
        })
    }

    fn switch_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let (init, tag) = self.header(|p| {
            let (mut init, mut tag) = (None, None);
            if !p.at("{") {
                if !p.at(";") {
                    tag = Some(p.simple()?);
                }
                if p.at_end() {
                    p.bump();
                    init = tag.take();
                    if !p.at("{") {
                        tag = Some(p.simple()?);
                    }
                }
            }
            Ok((init, tag))
        })?;
        let types = match tag {
            Some(t) => self.is_type_switch(t)?,
            None => false,
        };
        let bs = self.start();
        self.expect("{")?;
        let mut list = self.c.ast.list();
        while !self.at("}") {
            let cs = self.start();
            let values = if self.eat("case") {
                self.expr_list()?
            } else if self.eat("default") {
                Vec::new()
            } else {
                return self.fail(format!("Expected `case` or `default` but found {}", self.found()));
            };
            let colon = self.expect(":")?.end;
            let body = self.statements();
            let end = body.last().map_or(colon, |n| self.c.ast.span(*n).end);
            let c = node!(self, CaseClause, cs, { list: values, body: body });
            self.c.ast.set_span(c, Span::new(cs, end));
            list.push(c);
        }
        self.bump();
        let body = node!(self, BlockStmt, bs, { list: list });
        if types {
            return Ok(node!(self, TypeSwitchStmt, s, { init: init, assign: tag, body: body }));
        }
        let tag = match tag {
            Some(t) => Some(self.condition(t)?),
            None => None,
        };
        Ok(node!(self, SwitchStmt, s, { init: init, tag: tag, body: body }))
    }

    /// `x.(type)` or `v := x.(type)`.
    fn is_type_switch(&self, stmt: NodeId) -> R<bool> {
        let guard = |e: NodeId| self.kind(e) == K::TypeAssertExpr && self.c.ast.raw_node(e, name!("typ")).is_none();
        Ok(match self.kind(stmt) {
            K::ExprStmt => self.c.ast.raw_node(stmt, name!("x")).is_some_and(guard),
            K::AssignStmt => {
                let (l, r) = (self.c.ast.raw_list(stmt, name!("lhs")), self.c.ast.raw_list(stmt, name!("rhs")));
                let yes = l.len() == 1 && r.len() == 1 && guard(r[0]);
                if yes && !matches!(self.c.ast.raw(stmt, name!("tok")), Some(Raw::Text(t)) if self.c.slice(t.start, t.end) == ":=") {
                    return self.error_at(stmt, "Expected `:=` in the type switch");
                }
                yes
            }
            _ => false,
        })
    }

    fn select_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let bs = self.start();
        self.expect("{")?;
        let mut list = self.c.ast.list();
        while !self.at("}") {
            let cs = self.start();
            let comm = if self.eat("case") {
                let c = self.simple()?;
                let one = match self.kind(c) {
                    K::SendStmt | K::ExprStmt => true,
                    K::AssignStmt => {
                        let define = matches!(self.c.ast.raw(c, name!("tok")), Some(Raw::Text(t)) if matches!(self.c.slice(t.start, t.end), "=" | ":="));
                        let len = |f| self.c.ast.raw_list(c, f).len();
                        define && len(name!("rhs")) == 1 && len(name!("lhs")) <= 2
                    }
                    _ => false,
                };
                if !one {
                    return self.error_at(c, "Expected a send or receive");
                }
                Some(c)
            } else if self.eat("default") {
                None
            } else {
                return self.fail(format!("Expected `case` or `default` but found {}", self.found()));
            };
            let colon = self.expect(":")?.end;
            let body = self.statements();
            let end = body.last().map_or(colon, |n| self.c.ast.span(*n).end);
            let c = node!(self, CommClause, cs, { comm: comm, body: body });
            self.c.ast.set_span(c, Span::new(cs, end));
            list.push(c);
        }
        self.bump();
        let body = node!(self, BlockStmt, bs, { list: list });
        Ok(node!(self, SelectStmt, s, { body: body }))
    }

    // ---- expressions -----------------------------------------------------------------------------------------

    fn expr_list(&mut self) -> R<Vec<NodeId>> {
        let first = self.expr()?;
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            v.push(self.expr()?);
        }
        Ok(v)
    }

    /// An expression or, where a type may stand for one, a type.
    fn expr(&mut self) -> R<NodeId> {
        self.binary(0)
    }

    fn binary(&mut self, min: u8) -> R<NodeId> {
        let s = self.start();
        let mut x = self.unary()?;
        while self.is(Tk::Punct) {
            let prec = precedence(self.text());
            if prec <= min {
                break;
            }
            let t = self.bump();
            let y = self.binary(prec)?;
            x = node!(self, BinaryExpr, s, { x: x, op: Span::new(t.start, t.end), y: y });
        }
        Ok(x)
    }

    fn unary(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            if !p.is(Tk::Punct) {
                return p.primary();
            }
            match p.bytes() {
                b"+" | b"-" | b"!" | b"^" | b"&" | b"~" => {}
                b"<-" => {
                    if p.peek().0 == "chan" {
                        // `<-chan T` is a type, but `<-chan T(x)` receives from a conversion.
                        let m = p.c.mark();
                        let t = p.typ()?;
                        if !p.at("(") {
                            return Ok(t);
                        }
                        p.c.reset(m);
                    }
                }
                b"*" => {
                    p.bump();
                    let x = p.unary()?;
                    return Ok(node!(p, StarExpr, s, { x: x }));
                }
                _ => return p.primary(),
            }
            let t = p.bump();
            let x = p.unary()?;
            Ok(node!(p, UnaryExpr, s, { op: Span::new(t.start, t.end), x: x }))
        })
    }

    fn literal(&mut self) -> NodeId {
        let t = self.bump();
        let text = Span::new(t.start, t.end);
        let raw = self.c.slice(t.start, t.end);
        let hex = raw.starts_with("0x") || raw.starts_with("0X");
        let kind = match t.kind {
            Tk::Str => "STRING",
            Tk::Char => "CHAR",
            _ if raw.ends_with('i') => "IMAG",
            _ if raw.contains(['.', 'p', 'P']) || (!hex && raw.contains(['e', 'E'])) => "FLOAT",
            _ => "INT",
        };
        node!(self, BasicLit, t.start, { kind: kind, value: text })
    }

    fn operand(&mut self) -> R<NodeId> {
        let s = self.start();
        if matches!(self.c.tok.kind, Tk::Num | Tk::Str | Tk::Char) {
            return Ok(self.literal());
        }
        if self.is_name() {
            return self.ident();
        }
        match self.bytes() {
            b"(" => {
                self.bump();
                let x = self.deeper(Self::expr)?;
                self.expect(")")?;
                Ok(node!(self, ParenExpr, s, { x: x }))
            }
            b"func" => {
                let typ = self.typ()?;
                if !self.at("{") {
                    return Ok(typ);
                }
                let body = self.fresh_block()?;
                Ok(node!(self, FuncLit, s, { typ: typ, body: body }))
            }
            b"[" | b"struct" | b"map" | b"chan" | b"interface" => self.typ(),
            _ => self.fail(format!("Expected an expression but found {}", self.found())),
        }
    }

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut x = self.operand()?;
        while self.is(Tk::Punct) {
            x = match self.bytes() {
                b"." => {
                    self.bump();
                    if self.eat("(") {
                        let typ = if self.eat("type") { None } else { Some(self.typ()?) };
                        self.expect(")")?;
                        node!(self, TypeAssertExpr, s, { x: x, typ: typ })
                    } else {
                        let sel = self.ident()?;
                        node!(self, SelectorExpr, s, { x: x, sel: sel })
                    }
                }
                b"[" => self.index(s, x)?,
                b"(" => {
                    self.bump();
                    let mut spread = false;
                    let args = self.deeper(|p| {
                        let mut v = p.c.ast.list();
                        while !p.at(")") && !spread {
                            v.push(p.expr()?);
                            spread = p.eat("...");
                            if !p.eat(",") {
                                break;
                            }
                        }
                        p.close(")")?;
                        Ok(v)
                    })?;
                    node!(self, CallExpr, s, { fun: x, args: args, ellipsis: Opt(spread) })
                }
                b"{" => {
                    match self.kind(x) {
                        K::Ident | K::SelectorExpr | K::IndexExpr | K::IndexListExpr if self.level >= 0 => {}
                        K::ArrayType | K::StructType | K::MapType => {}
                        _ => return Ok(x),
                    }
                    self.composite(s, Some(x))?
                }
                _ => return Ok(x),
            };
        }
        Ok(x)
    }

    fn index(&mut self, s: u32, x: NodeId) -> R<NodeId> {
        self.bump();
        let mut parts = [None; 3];
        let mut colons = 0;
        let mut args = self.c.ast.list();
        self.deeper(|p| {
            if !p.at(":") {
                parts[0] = Some(p.expr()?);
            }
            while p.at(":") && colons < 2 {
                p.bump();
                colons += 1;
                if !p.at_any(&[":", "]"]) {
                    parts[colons] = Some(p.expr()?);
                }
            }
            if colons == 0 && p.at(",") {
                args.extend(parts[0]);
                while p.eat(",") {
                    if p.at("]") {
                        break;
                    }
                    args.push(p.typ()?);
                }
            }
            Ok(())
        })?;
        if colons == 2 && (parts[1].is_none() || parts[2].is_none()) {
            return self.fail("A slice with two colons needs its second and third index");
        }
        self.close("]")?;
        if colons > 0 {
            let [low, high, max] = parts;
            return Ok(node!(self, SliceExpr, s, { x: x, low: low, high: high, max: max, slice3: colons == 2 }));
        }
        if args.is_empty() {
            args.extend(parts[0]);
        }
        Ok(self.instance(s, x, args))
    }

    fn composite(&mut self, s: u32, typ: Option<NodeId>) -> R<NodeId> {
        self.nest(|p| {
            p.bump();
            let elts = p.deeper(|p| {
                p.list_until("}", |p| {
                    let ks = p.start();
                    let key = p.element()?;
                    if !p.eat(":") {
                        return Ok(key);
                    }
                    let value = p.element()?;
                    Ok(node!(p, KeyValueExpr, ks, { key: key, value: value }))
                })
            })?;
            Ok(node!(p, CompositeLit, s, { typ: typ, elts: elts }))
        })
    }

    fn element(&mut self) -> R<NodeId> {
        if self.at("{") {
            let s = self.start();
            return self.composite(s, None);
        }
        self.expr()
    }
}

/// `_` may only stand between digits, or between a base prefix and a digit.
fn separators_ok(text: &str, radix: u32) -> bool {
    let b = text.as_bytes();
    let digit = |b: u8| b.is_ascii_digit() || (radix == 16 && b.is_ascii_hexdigit());
    b.iter().enumerate().all(|(i, c)| {
        *c != b'_'
            || (i > 0 && i + 1 < b.len() && b[i + 1].is_ascii_hexdigit() && digit(b[i + 1]) && (digit(b[i - 1]) || (i == 2 && radix != 10)))
    })
}
