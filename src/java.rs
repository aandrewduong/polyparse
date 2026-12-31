//! Java 27.

use crate::ast::{NodeId, Opt, Raw};
use crate::common::*;
use crate::kind::Kind as K;
use crate::{Diagnostic, Span};

struct Java<'a> {
    c: Core<'a>,
    /// In a `case` label, where `x ->` is not a lambda.
    no_lambda: bool,
    /// The declaration whose members are being parsed.
    body: Body,
}

#[derive(Clone, Copy, PartialEq)]
enum Body {
    Class,
    Interface,
    Record,
}

pub(crate) fn parse(src: &str, stack: u32, buffers: crate::ast::Buffers) -> Core<'_> {
    let mut p = Java { c: Core::new(src, stack, buffers), no_lambda: false, body: Body::Class };
    if src.starts_with('\u{feff}') {
        p.c.pos = 3;
    }
    p.advance();
    p.unit();
    p.c
}

const PUNCT: [Op; 25] = operators([
    ">>>=", "...", "<<=", ">>=", ">>>", "->", "::", "++", "--", "&&", "||", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "&=", "|=",
    "^=", "%=", "<<", ">>",
]);

static KEYWORDS: Keywords = Keywords::new(&[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "void",
    "volatile",
    "while",
    "true",
    "false",
    "null",
]);

fn is_keyword(t: &str) -> bool {
    KEYWORDS.contains(t.as_bytes())
}

fn is_primitive(t: &str) -> bool {
    matches!(t.as_bytes(), b"int" | b"long" | b"boolean" | b"byte" | b"char" | b"short" | b"float" | b"double")
}

const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "final",
    "native",
    "synchronized",
    "transient",
    "volatile",
    "strictfp",
    "default",
    "sealed",
    "non-sealed",
];

fn binary_precedence(t: &str) -> Option<u8> {
    Some(match t.as_bytes() {
        b"||" => 1,
        b"&&" => 2,
        b"|" => 3,
        b"^" => 4,
        b"&" => 5,
        b"==" | b"!=" => 6,
        b"<" | b">" | b"<=" | b">=" | b"instanceof" => 7,
        b"<<" | b">>" | b">>>" => 8,
        b"+" | b"-" => 9,
        b"*" | b"/" | b"%" => 10,
        _ => return None,
    })
}

impl<'a> Java<'a> {
    common_methods!();

    #[inline(always)]
    fn token(&self, kind: Tk, s: usize, nl: bool) -> Token {
        let keyword = kind == Tk::Word && KEYWORDS.contains(&self.c.src.as_bytes()[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl, keyword }
    }

    #[inline(always)]
    fn lex(&mut self) -> Token {
        let mut nl = false;
        loop {
            match self.c.byte(0) {
                b' ' | b'\t' => self.c.eat_spaces(),
                b'\r' | 0x0c => self.c.pos += 1,
                b'\n' => {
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
                    match self.c.block_comment(s + 2) {
                        Some(n) => self.c.pos += n,
                        None => {
                            self.c.pos = self.c.src.len();
                            self.c.lex_error = "Unterminated comment";
                            return self.token(Tk::Bad, s, nl);
                        }
                    }
                    self.c.comment(s, true);
                }
                0x1a if self.c.pos + 1 == self.c.src.len() => self.c.pos += 1,
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = &self.c.src.as_bytes()[s..];
        let kind = match self.c.byte(0) {
            0 if b.is_empty() => Tk::Eof,
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'\\' | 0x80.. => {
                let mut kind = Tk::Word;
                loop {
                    self.c.eat_word();
                    match self.c.byte(0) {
                        b'$' => self.c.pos += 1,
                        b'\\' if self.c.byte(1) == b'u' => {
                            kind = Tk::Special;
                            self.c.pos += 2;
                        }
                        0x80.. if matches!(self.c.rest().chars().next(), Some('\u{a2}'..='\u{a5}' | '\u{20a0}'..='\u{20c0}')) => {
                            self.c.eat_char()
                        }
                        _ => break,
                    }
                }
                if self.c.pos == s {
                    self.c.eat_char();
                    self.c.lex_error = "Unexpected character";
                    kind = Tk::Bad;
                }
                kind
            }
            b'0'..=b'9' => self.number(),
            b'.' if self.c.byte(1).is_ascii_digit() => self.number(),
            b'"' if b.starts_with(b"\"\"\"") => {
                self.c.pos += 3;
                let line = self.c.rest().split('\n').next().unwrap_or("");
                if !line.trim().is_empty() {
                    self.c.lex_error = "A text block starts on the line after `\"\"\"`";
                    return self.token(Tk::Bad, s, nl);
                }
                loop {
                    let r = &self.c.src.as_bytes()[self.c.pos..];
                    if r.is_empty() {
                        self.c.lex_error = "Unterminated text block";
                        break Tk::Bad;
                    }
                    if r.starts_with(b"\"\"\"") {
                        self.c.pos += 3;
                        break Tk::Str;
                    }
                    self.c.pos += 1;
                    if r[0] == b'\\' && !self.escape(true) {
                        break Tk::Bad;
                    }
                }
            }
            q @ (b'"' | b'\'') => {
                self.c.pos += 1;
                loop {
                    match self.c.byte(0) {
                        0 | b'\n' | b'\r' if self.c.byte(0) != 0 || self.c.pos >= self.c.src.len() => {
                            self.c.lex_error = "Unterminated literal";
                            break Tk::Bad;
                        }
                        b'\\' => {
                            // `\u005c` is itself a backslash.
                            self.c.pos += if self.c.rest().starts_with("\\u005c") || self.c.rest().starts_with("\\u005C") { 6 } else { 1 };
                            if !self.escape(false) {
                                break Tk::Bad;
                            }
                        }
                        c => {
                            self.c.pos += 1;
                            if c == q {
                                break if q == b'"' { Tk::Str } else { Tk::Char };
                            }
                        }
                    }
                }
            }
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b';' | b',' | b'.' | b'@' | b'=' | b'<' | b'>' | b'!' | b'~' | b'?' | b':' | b'+'
            | b'-' | b'*' | b'/' | b'&' | b'|' | b'^' | b'%' => {
                self.c.pos += operator_len(b, &PUNCT);
                Tk::Punct
            }
            _ => {
                self.c.pos += 1;
                self.c.lex_error = "Unexpected character";
                Tk::Bad
            }
        };
        self.token(kind, s, nl)
    }

    /// Checks and skips what follows a backslash.
    fn escape(&mut self, text_block: bool) -> bool {
        let c = self.c.byte(0);
        let ok = match c {
            b'b' | b't' | b'n' | b'f' | b'r' | b's' | b'"' | b'\'' | b'\\' | b'0'..=b'7' => true,
            b'\n' | b'\r' => text_block,
            b'u' => self.c.rest().trim_start_matches('u').bytes().take(4).filter(u8::is_ascii_hexdigit).count() == 4,
            _ => false,
        };
        if ok {
            self.c.pos += 1;
        } else {
            self.c.lex_error = "Invalid escape sequence";
        }
        ok
    }

    fn number(&mut self) -> Tk {
        let hex = self.c.byte(0) == b'0' && self.c.byte(1) | 32 == b'x';
        if hex {
            self.c.pos += 2;
        }
        loop {
            let c = self.c.byte(0);
            if (c == b'+' || c == b'-') && self.c.byte(1).is_ascii_digit() {
                let e = self.c.src.as_bytes()[self.c.pos - 1] | 32;
                if e != if hex { b'p' } else { b'e' } {
                    break;
                }
            } else if !(c.is_ascii_alphanumeric() || c == b'_' || (c == b'.' && self.c.byte(1) != b'.')) {
                break;
            }
            self.c.pos += 1;
        }
        Tk::Num
    }

    // ---- helpers -------------------------------------------------------------

    fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> Option<T> {
        let m = self.c.mark();
        let depth = self.c.depth;
        match f(self) {
            Ok(v) => Some(v),
            Err(_) => {
                self.c.reset(m);
                self.c.depth = depth;
                None
            }
        }
    }

    /// Runs `f` as pure lookahead.
    fn looks_like(&mut self, f: impl FnOnce(&mut Self) -> R<bool>) -> bool {
        let m = self.c.mark();
        let depth = self.c.depth;
        let quiet = std::mem::replace(&mut self.c.quiet, true);
        let r = f(self).unwrap_or(false);
        self.c.quiet = quiet;
        self.c.reset(m);
        self.c.depth = depth;
        r
    }

    fn is_name(&self) -> bool {
        self.is(Tk::Special) || (self.is(Tk::Word) && !self.c.tok.keyword)
    }

    /// The name of something new, which may be `_` for "unnamed".
    fn binding(&mut self) -> R<Span> {
        if self.at("_") {
            let t = self.bump();
            return Ok(Span::new(t.start, t.end));
        }
        self.name()
    }

    /// The name of a class or type parameter.
    fn type_name(&mut self) -> R<Span> {
        if self.at_any(&["var", "yield", "record", "sealed", "permits"]) {
            return self.fail(format!("{} cannot name a type", self.found()));
        }
        self.name()
    }

    fn name(&mut self) -> R<Span> {
        if self.at("_") {
            return self.fail("`_` is not a name; it can only stand for an unused variable");
        }
        if !self.is_name() {
            return self.fail(format!("Expected an identifier but found {}", self.found()));
        }
        let t = self.bump();
        Ok(Span::new(t.start, t.end))
    }

    fn ident(&mut self) -> R<NodeId> {
        let s = self.start();
        let name = self.name()?;
        Ok(node!(self, Identifier, s, { name: name }))
    }

    fn qualified(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut n = self.ident()?;
        while self.at(".") && self.peek().0 != "*" {
            self.bump();
            let name = self.name()?;
            n = node!(self, FieldAccess, s, { object: n, name: name });
        }
        Ok(n)
    }

    fn comma(&mut self, mut f: impl FnMut(&mut Self) -> R<NodeId>) -> R<Vec<NodeId>> {
        let first = f(self)?;
        let mut v = self.c.ast.list_of(first);
        while self.eat(",") {
            v.push(f(self)?);
        }
        Ok(v)
    }

    fn at_gt(&mut self) -> bool {
        if self.is(Tk::Punct) && self.text().starts_with('>') {
            self.split(1);
            return true;
        }
        false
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
            let open = self.at("{");
            let close = self.at("}");
            self.bump();
            depth += i32::from(open) - i32::from(close);
            if close && depth == 0 {
                return;
            }
        }
    }

    // ---- declarations ----------------------------------------------------------

    fn unit(&mut self) {
        let (mut package, mut module) = (None, None);
        let (mut imports, mut types) = (self.c.ast.list(), self.c.ast.list());
        let mut stray = false;
        while !self.is(Tk::Eof) && !self.c.gave_up {
            let s = self.start();
            let r = if self.eat(";") {
                stray = true;
                Ok(())
            } else if self.at("import") {
                if stray || !types.is_empty() || module.is_some() {
                    self.report(Span::new(s, self.c.tok.end), "Imports must come before everything but the package");
                }
                self.import().map(|i| imports.push(i))
            } else {
                self.modifiers().and_then(|m| {
                    if module.is_some() {
                        return self.fail("Nothing can follow a module declaration");
                    }
                    if self.at("package") {
                        if stray || package.is_some() || !imports.is_empty() || !types.is_empty() {
                            return self.fail("The package must come first");
                        }
                        if m.iter().any(|m| self.c.ast.kind(*m) == K::Modifier) {
                            return self.fail("A package cannot have modifiers");
                        }
                        self.bump();
                        let name = self.qualified()?;
                        self.expect(";")?;
                        package = Some(node!(self, PackageDeclaration, s, { annotations: m, name: name }));
                    } else if self.at_any(&["open", "module"]) && matches!(self.peek().1.kind, Tk::Word) && self.module_follows() {
                        module = Some(self.module(s, m)?);
                    } else {
                        if self.at("{") || (self.at("static") && self.peek().0 == "{") {
                            return self.fail("Initializers are not allowed here");
                        }
                        let t = self.member(s, m, "")?;
                        if package.is_some() && matches!(self.c.ast.kind(t), K::MethodDeclaration | K::FieldDeclaration) {
                            self.report(
                                Span::new(s, self.c.prev_end),
                                "Only a file without a package can have methods and fields outside a class",
                            );
                        }
                        types.push(t);
                    }
                    Ok(())
                })
            };
            if let Err(e) = r {
                self.c.depth = 0;
                if self.recover(e) {
                    self.skip(s);
                    if self.at("}") {
                        self.bump();
                    }
                }
                types.push(node!(self, Error, s, {}));
            }
        }
        self.c.prev_end = self.c.src.len() as u32;
        let root = node!(self, CompilationUnit, 0, { package: package, imports: imports, module: Opt(module), types: types });
        self.c.ast.set_root(root);
    }

    fn import(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let is_static = self.eat("static");
        let is_module = self.at("module") && self.peek().1.kind == Tk::Word;
        if is_module {
            self.bump();
        }
        let name = self.qualified()?;
        let wildcard = !is_module && self.eat(".") && self.expect("*").is_ok();
        if !is_module && !wildcard && self.c.ast.kind(name) != K::FieldAccess {
            return self.fail(format!("Expected `.` but found {}", self.found()));
        }
        self.expect(";")?;
        Ok(node!(self, ImportDeclaration, s, { static: is_static, module: Opt(is_module), name: name, wildcard: wildcard }))
    }

    fn module_follows(&mut self) -> bool {
        self.looks_like(|p| {
            p.eat("open");
            p.expect("module")?;
            p.qualified()?;
            Ok(p.at("{"))
        })
    }

    fn module(&mut self, s: u32, annotations: Vec<NodeId>) -> R<NodeId> {
        let open = self.eat("open");
        self.expect("module")?;
        let name = self.qualified()?;
        self.expect("{")?;
        let mut v = self.c.ast.list();
        while !self.at("}") {
            let ds = self.start();
            let word = self.text();
            self.name()?;
            v.push(match word.as_bytes() {
                b"requires" => {
                    let is_static = self.eat("static");
                    let mut transitive = self.at("transitive") && self.peek().0 != ";" && self.peek().0 != ".";
                    if transitive {
                        self.bump();
                    }
                    let is_static = is_static || self.eat("static");
                    transitive |= is_static && self.at("transitive") && self.peek().0 != ";" && self.eat("transitive");
                    let name = self.qualified()?;
                    node!(self, RequiresDirective, ds, { static: is_static, transitive: transitive, name: name })
                }
                b"exports" | b"opens" => {
                    let name = self.qualified()?;
                    let to = if self.eat("to") { self.comma(Self::qualified)? } else { Vec::new() };
                    if word == "exports" {
                        node!(self, ExportsDirective, ds, { name: name, to: to })
                    } else {
                        node!(self, OpensDirective, ds, { name: name, to: to })
                    }
                }
                b"uses" => {
                    let name = self.qualified()?;
                    node!(self, UsesDirective, ds, { name: name })
                }
                b"provides" => {
                    let name = self.qualified()?;
                    self.expect("with")?;
                    let with = self.comma(Self::qualified)?;
                    node!(self, ProvidesDirective, ds, { name: name, with: with })
                }
                _ => return self.fail("Unknown module directive"),
            });
            self.expect(";")?;
        }
        self.bump();
        Ok(node!(self, ModuleDeclaration, s, { annotations: annotations, open: open, name: name, directives: v }))
    }

    /// Modifiers and annotations, in source order.
    fn modifiers(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        let mut seen = 0u32;
        loop {
            let s = self.start();
            if self.at("@") && self.peek().0 != "interface" {
                v.push(self.annotation()?);
                continue;
            }
            if !self.is(Tk::Word) {
                return Ok(v);
            }
            if self.at("non") && self.c.rest().starts_with("-sealed") {
                self.bump();
                self.bump();
                self.bump();
                v.push(node!(self, Modifier, s, { keyword: "non-sealed" }));
                continue;
            }
            let Some(index) = MODIFIERS.iter().position(|m| self.at(m)) else { return Ok(v) };
            let k = &MODIFIERS[index];
            if *k == "sealed" && !matches!(self.peek().1.kind, Tk::Word) {
                return Ok(v);
            }
            if (*k == "default" && matches!(self.peek().0, ":" | "->")) || (*k == "synchronized" && self.peek().0 == "(") {
                return Ok(v);
            }
            if *k == "static" && self.peek().0 == "{" {
                return Ok(v);
            }
            if seen & 1 << index != 0 {
                self.report(Span::new(s, self.c.tok.end), "Repeated modifier");
            }
            seen |= 1 << index;
            self.bump();
            v.push(node!(self, Modifier, s, { keyword: *k }));
        }
    }

    /// Whether a list of modifiers holds one of these keywords.
    fn has(&self, modifiers: &[NodeId], words: &[&str]) -> bool {
        modifiers.iter().any(|m| matches!(self.c.ast.raw(*m, name!("keyword")), Some(Raw::Static(k)) if words.contains(&k)))
    }

    fn annotations(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while self.at("@") && self.peek().0 != "interface" {
            v.push(self.annotation()?);
        }
        Ok(v)
    }

    fn annotation(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.expect("@")?;
            let name = p.qualified()?;
            let mut args = None;
            if p.eat("(") {
                let mut v = p.c.ast.list();
                while !p.at(")") {
                    let es = p.start();
                    v.push(if p.is_name() && p.peek().0 == "=" {
                        let name = p.name()?;
                        p.bump();
                        let value = p.element_value()?;
                        node!(p, ElementValuePair, es, { name: name, value: value })
                    } else {
                        p.element_value()?
                    });
                    if !p.eat(",") {
                        break;
                    }
                    if p.at(")") {
                        return p.unexpected();
                    }
                }
                p.expect(")")?;
                args = Some(v);
            }
            Ok(node!(p, Annotation, s, { name: name, arguments: args }))
        })
    }

    fn element_value(&mut self) -> R<NodeId> {
        if self.at("@") {
            return self.annotation();
        }
        if self.at("{") {
            return self.array_init(Self::element_value);
        }
        self.ternary()
    }

    fn array_init(&mut self, f: fn(&mut Self) -> R<NodeId>) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            p.expect("{")?;
            let mut v = p.c.ast.list();
            while !p.at("}") && !p.at(",") {
                v.push(f(p)?);
                if !p.eat(",") {
                    break;
                }
            }
            if v.is_empty() {
                p.eat(",");
            }
            p.expect("}")?;
            Ok(node!(p, ArrayInitializer, s, { elements: v }))
        })
    }

    /// Whether a class-like declaration starts here (after any modifiers).
    fn at_type_decl(&mut self) -> bool {
        if self.at_any(&["class", "interface", "enum"]) || (self.at("@") && self.peek().0 == "interface") {
            return true;
        }
        self.at("record")
            && self.looks_like(|p| {
                p.bump();
                p.name()?;
                Ok(p.at_any(&["(", "<"]))
            })
    }

    fn type_decl(&mut self, s: u32, m: Vec<NodeId>) -> R<NodeId> {
        self.nest(|p| p.type_decl_inner(s, m))
    }

    fn type_decl_inner(&mut self, s: u32, m: Vec<NodeId>) -> R<NodeId> {
        if self.eat("@") {
            self.bump();
            let name = self.type_name()?;
            let body = self.class_body("", Body::Interface)?;
            return Ok(node!(self, AnnotationTypeDeclaration, s, { modifiers: m, name: name, body: body }));
        }
        let word = self.text();
        self.bump();
        let ns = self.start();
        let name = self.type_name()?;
        let class_name = self.c.slice(ns, self.c.prev_end);
        if word == "enum" && self.at("<") {
            return self.fail("Enums cannot have type parameters");
        }
        let tp = self.type_params()?;
        let sealed = self.has(&m, &["sealed"]);
        Ok(match word.as_bytes() {
            b"class" => {
                let sup = if self.eat("extends") { Some(self.ty()?) } else { None };
                let ifs = if self.eat("implements") { self.comma(Self::ty)? } else { Vec::new() };
                let permits = self.permits(sealed)?;
                let body = self.class_body(class_name, Body::Class)?;
                node!(self, ClassDeclaration, s, {
                    modifiers: m, name: name, typeParameters: tp, superclass: sup, interfaces: ifs, permits: permits, body: body })
            }
            b"interface" => {
                let ext = if self.eat("extends") { self.comma(Self::ty)? } else { Vec::new() };
                let permits = self.permits(sealed)?;
                let body = self.class_body("", Body::Interface)?;
                node!(self, InterfaceDeclaration, s, {
                    modifiers: m, name: name, typeParameters: tp, extends: ext, permits: permits, body: body })
            }
            b"record" => {
                if self.has(&m, &["sealed", "non-sealed"]) {
                    return self.fail("Only classes and interfaces can be `sealed` or `non-sealed`");
                }
                self.expect("(")?;
                let params = self.params(false)?;
                for p in &params {
                    let modified = self.c.ast.raw_list(*p, name!("modifiers")).iter().any(|m| self.c.ast.kind(*m) == K::Modifier);
                    if modified || self.c.ast.raw(*p, name!("dimensions")).is_some() || self.c.ast.kind(*p) != K::Parameter {
                        let span = self.c.ast.span(*p);
                        self.report(span, "Record components are only a type and a name");
                    }
                }
                let ifs = if self.eat("implements") { self.comma(Self::ty)? } else { Vec::new() };
                let body = self.class_body(class_name, Body::Record)?;
                node!(self, RecordDeclaration, s, {
                    modifiers: m, name: name, typeParameters: tp, parameters: params, interfaces: ifs, body: body })
            }
            _ => {
                let ifs = if self.eat("implements") { self.comma(Self::ty)? } else { Vec::new() };
                let bs = self.start();
                self.expect("{")?;
                let mut constants = self.c.ast.list();
                while self.is_name() || self.at("@") {
                    let cs = self.start();
                    let annotations = self.annotations()?;
                    let name = self.name()?;
                    let args = if self.at("(") { self.args()? } else { Vec::new() };
                    let body = if self.at("{") { Some(self.class_body("", Body::Class)?) } else { None };
                    constants.push(node!(self, EnumConstant, cs, { annotations: annotations, name: name, arguments: args, body: body }));
                    if !self.eat(",") {
                        break;
                    }
                }
                // `enum E { , }` is legal.
                if constants.is_empty() {
                    self.eat(",");
                }
                let saved = std::mem::replace(&mut self.body, Body::Class);
                let members = if self.eat(";") { self.members(class_name) } else { Ok(Vec::new()) };
                self.body = saved;
                let members = members?;
                self.expect("}")?;
                let body = node!(self, ClassBody, bs, { members: members });
                node!(self, EnumDeclaration, s, { modifiers: m, name: name, interfaces: ifs, constants: constants, body: body })
            }
        })
    }

    fn permits(&mut self, sealed: bool) -> R<Vec<NodeId>> {
        if !self.at("permits") {
            return Ok(Vec::new());
        }
        if !sealed {
            return self.fail("Only a `sealed` type can have a `permits` clause");
        }
        self.bump();
        self.comma(Self::ty)
    }

    fn class_body(&mut self, name: &str, body: Body) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        let saved = (self.no_lambda, self.body);
        (self.no_lambda, self.body) = (false, body);
        let m = self.nest(|p| p.members(name));
        (self.no_lambda, self.body) = saved;
        let m = m?;
        self.expect("}")?;
        Ok(node!(self, ClassBody, s, { members: m }))
    }

    fn members(&mut self, class: &str) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while !self.at("}") && !self.is(Tk::Eof) && !self.c.gave_up {
            if self.eat(";") {
                continue;
            }
            let s = self.start();
            let depth = self.c.depth;
            match self.modifiers().and_then(|m| self.member(s, m, class)) {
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
        Ok(v)
    }

    fn member(&mut self, s: u32, m: Vec<NodeId>, class: &str) -> R<NodeId> {
        if self.at_type_decl() {
            return self.type_decl(s, m);
        }
        if self.at("{") || (self.at("static") && self.peek().0 == "{") {
            if !m.is_empty() {
                return self.fail("Initializers cannot have modifiers");
            }
            let is_static = self.eat("static");
            if self.body == Body::Interface || (self.body == Body::Record && !is_static) {
                return self.fail("Initializers are not allowed here");
            }
            let body = self.block()?;
            return Ok(node!(self, Initializer, s, { static: is_static, body: body }));
        }
        if self.has(&m, &["sealed", "non-sealed"]) {
            return self.fail("Only classes and interfaces can be `sealed` or `non-sealed`");
        }
        let mut m = m;
        let tp = self.type_params()?;
        if self.at("@") {
            m.extend(self.annotations()?);
        }
        let ctor = self.is_name() && self.text() == class;
        if ctor && self.peek().0 == "{" {
            let name = self.name()?;
            let body = self.block()?;
            return Ok(node!(self, CompactConstructorDeclaration, s, { modifiers: m, name: name, body: body }));
        }
        if ctor && self.peek().0 == "(" {
            let name = self.name()?;
            self.bump();
            let params = self.params(false)?;
            let throws = self.throws()?;
            let body = self.block()?;
            return Ok(node!(self, ConstructorDeclaration, s, {
                modifiers: m, typeParameters: tp, name: name, parameters: params, throws: throws, body: body }));
        }
        let void = self.at("void");
        if self.at("var") {
            return self.fail("`var` is only allowed for local variables");
        }
        let ty = if void {
            let vs = self.start();
            self.bump();
            node!(self, PrimitiveType, vs, { name: "void" })
        } else {
            self.ty()?
        };
        if self.peek().0 != "(" {
            if void {
                return self.fail("A field cannot be `void`");
            }
            if !tp.is_empty() {
                return self.fail("Only methods can have type parameters");
            }
            let d = self.declarators(false)?;
            for d in &d {
                if self.body == Body::Interface && self.c.ast.raw_node(*d, name!("init")).is_none() {
                    let span = self.c.ast.span(*d);
                    self.report(span, "Interface constants need a value");
                }
            }
            if self.body == Body::Record && !self.has(&m, &["static"]) {
                return self.fail("Fields of a record must be `static`");
            }
            self.expect(";")?;
            return Ok(node!(self, FieldDeclaration, s, { modifiers: m, varType: ty, declarators: d }));
        }
        let name = self.name()?;
        self.bump();
        let params = self.params(false)?;
        let dims = if void { None } else { self.dims()? };
        let throws = self.throws()?;
        let default = if self.eat("default") { Some(self.element_value()?) } else { None };
        let body = if self.at("{") && default.is_none() {
            Some(self.block()?)
        } else {
            self.expect(";")?;
            None
        };
        Ok(node!(self, MethodDeclaration, s, {
            modifiers: m, typeParameters: tp, returnType: ty, name: name, parameters: params, dimensions: Opt(dims),
            throws: throws, defaultValue: Opt(default), body: body }))
    }

    fn throws(&mut self) -> R<Vec<NodeId>> {
        if !self.eat("throws") {
            return Ok(Vec::new());
        }
        self.comma(|p| {
            let t = p.ty()?;
            // Exceptions are plain class names.
            let mut c = Some(t);
            while let Some(x) = c {
                if p.c.ast.kind(x) != K::ClassType || p.c.ast.raw(x, name!("typeArguments")).is_some() {
                    return Err(Box::new(Diagnostic { message: "Expected an exception class".into(), span: p.c.ast.span(t) }));
                }
                c = p.c.ast.raw_node(x, name!("scope"));
            }
            Ok(t)
        })
    }

    /// Trailing `[]` pairs; returns how many, or `None` for zero.
    fn dims(&mut self) -> R<Option<f64>> {
        let mut n = 0;
        while self.at("[") && self.peek().0 == "]" {
            self.bump();
            self.bump();
            n += 1;
        }
        Ok((n > 0).then_some(f64::from(n)))
    }

    fn declarators(&mut self, local: bool) -> R<Vec<NodeId>> {
        self.comma(|p| {
            let s = p.start();
            let name = if local && p.peek().0 == "=" { p.binding()? } else { p.name()? };
            let dims = p.dims()?;
            let init = if p.eat("=") { Some(p.var_init()?) } else { None };
            Ok(node!(p, VariableDeclarator, s, { name: name, dimensions: Opt(dims), init: init }))
        })
    }

    fn var_init(&mut self) -> R<NodeId> {
        if self.at("{") {
            self.array_init(Self::var_init)
        } else {
            self.expr()
        }
    }

    /// Formal parameters after `(`, through `)`.
    fn params(&mut self, lambda: bool) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        let mut inferred = 0;
        while !self.at(")") || !v.is_empty() {
            let s = self.start();
            let m = self.modifiers()?;
            if m.iter().any(|m| self.c.ast.kind(*m) == K::Modifier) && !self.has(&m, &["final"]) {
                return self.fail("Parameters can only be `final`");
            }
            let var = self.at("var");
            if var {
                if !lambda {
                    return self.fail("`var` is only allowed for local variables");
                }
                inferred += 1;
            }
            let ty = self.ty()?;
            let varargs_annotations = self.annotations()?;
            let varargs = self.eat("...");
            // Receiver parameter: `Outer Outer.this`.
            let receiver = self.looks_like(|p| {
                while p.is_name() {
                    p.bump();
                    p.expect(".")?;
                }
                Ok(p.at("this"))
            });
            if receiver {
                if !v.is_empty() || lambda {
                    return self.fail("`this` can only be the first parameter of a method");
                }
                let ns = self.start();
                while !self.eat("this") {
                    self.bump();
                }
                v.push(node!(self, ReceiverParameter, s, { modifiers: m, varType: ty, name: Span::new(ns, self.c.prev_end) }));
            } else {
                let name = if lambda { self.binding()? } else { self.name()? };
                let dims = self.dims()?;
                if var && (varargs || dims.is_some()) {
                    return self.fail("`var` cannot be an array");
                }
                if varargs && (dims.is_some() || self.at(",")) {
                    return self.fail("A `...` parameter must come last, without `[]`");
                }
                v.push(node!(self, Parameter, s, {
                    modifiers: m, varType: ty, varargsAnnotations: Opt(varargs_annotations), varargs: varargs, name: name, dimensions: Opt(dims) }));
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        if inferred > 0 && inferred < v.len() {
            return self.fail("Lambda parameters must all use `var`, or none");
        }
        Ok(v)
    }

    // ---- types --------------------------------------------------------------------

    fn type_params(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        if !self.eat("<") {
            return Ok(v);
        }
        loop {
            let s = self.start();
            let annotations = self.annotations()?;
            let name = self.type_name()?;
            let mut bounds = self.c.ast.list();
            if self.eat("extends") {
                bounds.push(self.ty()?);
                while self.eat("&") {
                    bounds.push(self.ty()?);
                }
            }
            v.push(node!(self, TypeParameter, s, { annotations: Opt(annotations), name: name, bounds: bounds }));
            if !self.eat(",") {
                break;
            }
        }
        self.at_gt();
        self.expect(">")?;
        Ok(v)
    }

    fn type_args(&mut self) -> R<Vec<NodeId>> {
        self.expect("<")?;
        let mut v = self.c.ast.list();
        while !self.at_gt() {
            v.push(self.nest(|p| {
                let s = p.start();
                let annotations = p.annotations()?;
                if p.eat("?") {
                    let kind = if p.at("extends") {
                        "extends"
                    } else if p.at("super") {
                        "super"
                    } else {
                        ""
                    };
                    if kind.is_empty() {
                        return Ok(node!(p, WildcardType, s, { annotations: Opt(annotations) }));
                    }
                    p.bump();
                    let bound = p.ty()?;
                    return Ok(node!(p, WildcardType, s, { annotations: Opt(annotations), kind: kind, bound: bound }));
                }
                p.ty_with(s, annotations)
            })?);
            if !self.eat(",") {
                break;
            }
            if self.at_gt() {
                return self.fail("Expected a type argument");
            }
        }
        if !self.at_gt() {
            return self.fail(format!("Expected `>` but found {}", self.found()));
        }
        self.bump();
        Ok(v)
    }

    fn ty(&mut self) -> R<NodeId> {
        let s = self.start();
        let annotations = self.annotations()?;
        self.nest(|p| p.ty_with(s, annotations))
    }

    fn ty_with(&mut self, s: u32, annotations: Vec<NodeId>) -> R<NodeId> {
        let mut t = self.scalar_type(s, annotations, false)?;
        loop {
            let m = self.c.mark();
            let a = if self.at("@") { self.annotations()? } else { Vec::new() };
            if !(self.at("[") && self.peek().0 == "]") {
                self.c.reset(m);
                return Ok(t);
            }
            self.bump();
            self.bump();
            t = node!(self, ArrayType, s, { elementType: t, annotations: Opt(a) });
        }
    }

    /// A primitive or class type without dimensions.
    fn scalar_type(&mut self, s: u32, annotations: Vec<NodeId>, diamond: bool) -> R<NodeId> {
        if self.is(Tk::Word) && is_primitive(self.text()) {
            let t = self.bump();
            return Ok(node!(self, PrimitiveType, s, { annotations: Opt(annotations), name: Span::new(t.start, t.end) }));
        }
        let mut annotations = annotations;
        let mut scope = None;
        loop {
            if !self.is_name() {
                return self.fail(format!("Expected a type but found {}", self.found()));
            }
            let name = self.name()?;
            let args = if self.at("<") { Some(self.type_args()?) } else { None };
            if !diamond && args.as_ref().is_some_and(Vec::is_empty) {
                return self.fail("Expected a type argument");
            }
            let t = node!(self, ClassType, s, {
                scope: Opt(scope), annotations: Opt(annotations), name: name,
                typeArguments: match args { Some(a) => crate::ast::IntoRaw::into_raw(a, &mut self.c.ast), None => Raw::Skip } });
            let diamond =
                diamond && self.c.slice(s, self.c.prev_end).ends_with('>') && self.c.ast.raw_list(t, name!("typeArguments")).is_empty();
            if !self.at(".")
                || !matches!(self.peek().1.kind, Tk::Word | Tk::Special) && self.peek().0 != "@"
                || matches!(self.peek().0, "class" | "this" | "super" | "new")
            {
                return Ok(t);
            }
            if diamond {
                return self.fail("Only the last name can have a `<>`");
            }
            self.bump();
            annotations = self.annotations()?;
            scope = Some(t);
        }
    }

    // ---- statements ------------------------------------------------------------------

    fn block(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        let saved = std::mem::replace(&mut self.no_lambda, false);
        let body = self.nest(|p| Ok(p.block_items()));
        self.no_lambda = saved;
        let body = body?;
        self.expect("}")?;
        Ok(node!(self, Block, s, { body: body }))
    }

    fn block_items(&mut self) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        while !self.at_any(&["}", "case"]) && !self.is(Tk::Eof) && !self.c.gave_up {
            if self.at("default") && matches!(self.peek().0, ":" | "->") {
                break;
            }
            let s = self.start();
            let depth = self.c.depth;
            match self.block_item() {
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

    fn block_item(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["final", "abstract", "static", "strictfp", "@", "class", "interface", "enum", "record", "sealed", "non"]) {
            let mark = self.c.mark();
            let m = self.modifiers()?;
            if self.at_type_decl() {
                if self.has(&m, &["static", "sealed", "non-sealed"]) {
                    return self.fail("Local types cannot be `static` or `sealed`");
                }
                return self.type_decl(s, m);
            }
            if !m.is_empty() {
                if m.iter().any(|m| self.c.ast.kind(*m) == K::Modifier) && !self.has(&m, &["final"])
                    || self.has(&m, &["static", "abstract"])
                {
                    return self.fail("Local variables can only be `final`");
                }
                let d = self.local_var(s, m)?;
                self.expect(";")?;
                return Ok(d);
            }
            self.c.reset(mark);
        }
        if self.is_local_var() {
            let d = self.local_var(s, Vec::new())?;
            self.expect(";")?;
            return Ok(d);
        }
        self.statement()
    }

    /// Whether `Type name` starts here, as opposed to an expression.
    fn is_local_var(&mut self) -> bool {
        if self.is(Tk::Word) && is_primitive(self.text()) {
            return !matches!(self.peek().0, "." | "::")
                && self.looks_like(|p| {
                    p.ty()?;
                    Ok(!p.at_any(&[".", "::"]))
                });
        }
        if !self.is_name() || self.at("yield") {
            return false;
        }
        let (n, t) = self.peek();
        match n {
            "." | "<" | "[" | "@" => {}
            _ => return matches!(t.kind, Tk::Word | Tk::Special) && !is_keyword(n),
        }
        self.looks_like(|p| {
            p.ty()?;
            Ok(p.is_name())
        })
    }

    fn local_var(&mut self, s: u32, m: Vec<NodeId>) -> R<NodeId> {
        let var = self.at("var");
        let ty = self.ty()?;
        let d = self.declarators(true)?;
        if var && (d.len() > 1 || self.c.ast.kind(ty) == K::ArrayType || self.c.ast.raw(d[0], name!("dimensions")).is_some()) {
            return Err(Box::new(Diagnostic { message: "`var` declares one variable, without `[]`".into(), span: self.c.ast.span(ty) }));
        }
        Ok(node!(self, LocalVariableDeclaration, s, { modifiers: m, varType: ty, declarators: d }))
    }

    fn paren_expr(&mut self) -> R<NodeId> {
        self.expect("(")?;
        let e = self.expr()?;
        self.expect(")")?;
        Ok(e)
    }

    fn statement(&mut self) -> R<NodeId> {
        self.nest(Self::statement_inner)
    }

    fn statement_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.bytes() {
            b"{" => return self.block(),
            b";" => {
                self.bump();
                return Ok(node!(self, EmptyStatement, s, {}));
            }
            b"if" => {
                self.bump();
                let test = self.paren_expr()?;
                let cons = self.statement()?;
                let alt = if self.eat("else") { Some(self.statement()?) } else { None };
                return Ok(node!(self, IfStatement, s, { test: test, consequent: cons, alternate: alt }));
            }
            b"while" => {
                self.bump();
                let test = self.paren_expr()?;
                let body = self.statement()?;
                return Ok(node!(self, WhileStatement, s, { test: test, body: body }));
            }
            b"do" => {
                self.bump();
                let body = self.statement()?;
                self.expect("while")?;
                let test = self.paren_expr()?;
                self.expect(";")?;
                return Ok(node!(self, DoWhileStatement, s, { body: body, test: test }));
            }
            b"for" => return self.for_statement(),
            b"return" => {
                self.bump();
                let v = if self.at(";") { None } else { Some(self.expr()?) };
                self.expect(";")?;
                return Ok(node!(self, ReturnStatement, s, { argument: v }));
            }
            b"throw" => {
                self.bump();
                let v = self.expr()?;
                self.expect(";")?;
                return Ok(node!(self, ThrowStatement, s, { argument: v }));
            }
            b"break" | b"continue" => {
                let brk = self.at("break");
                self.bump();
                let label = if self.at(";") { None } else { Some(self.name()?) };
                self.expect(";")?;
                return Ok(if brk {
                    node!(self, BreakStatement, s, { label: label })
                } else {
                    node!(self, ContinueStatement, s, { label: label })
                });
            }
            b"yield" if !matches!(self.peek().0, "=" | "." | "[" | "+=" | "-=" | "::" | ":" | "->") => {
                self.bump();
                let v = self.expr()?;
                self.expect(";")?;
                return Ok(node!(self, YieldStatement, s, { argument: v }));
            }
            b"assert" => {
                self.bump();
                let test = self.expr()?;
                let msg = if self.eat(":") { Some(self.expr()?) } else { None };
                self.expect(";")?;
                return Ok(node!(self, AssertStatement, s, { test: test, message: msg }));
            }
            b"synchronized" => {
                self.bump();
                let lock = self.paren_expr()?;
                let body = self.block()?;
                return Ok(node!(self, SynchronizedStatement, s, { lock: lock, body: body }));
            }
            b"try" => return self.try_statement(),
            b"switch" => {
                let e = self.switch(true)?;
                // `switch (x) {...}.foo()` cannot start a statement, so this is complete.
                return Ok(e);
            }
            b"else" | b"case" | b"catch" | b"finally" => return self.unexpected(),
            _ => {}
        }
        if self.is_name() && self.peek().0 == ":" {
            let label = self.name()?;
            self.bump();
            let body = self.statement()?;
            return Ok(node!(self, LabeledStatement, s, { label: label, body: body }));
        }
        let e = self.expr()?;
        self.is_statement(e)?;
        self.expect(";")?;
        Ok(node!(self, ExpressionStatement, s, { expression: e }))
    }

    /// Only expressions with an effect can stand alone.
    fn is_statement(&self, e: NodeId) -> R<()> {
        if matches!(self.c.ast.kind(e), K::AssignmentExpression | K::UpdateExpression | K::MethodInvocation | K::ClassInstanceCreation) {
            return Ok(());
        }
        Err(Box::new(Diagnostic { message: "Not a statement".into(), span: self.c.ast.span(e) }))
    }

    fn effects(&mut self) -> R<Vec<NodeId>> {
        self.comma(|p| {
            let e = p.expr()?;
            p.is_statement(e).map(|_| e)
        })
    }

    fn for_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        self.expect("(")?;
        let is = self.start();
        let mut init = self.c.ast.list();
        if !self.at(";") {
            let m = self.modifiers()?;
            if !m.is_empty() || self.is_local_var() {
                let each = self.looks_like(|p| {
                    p.ty()?;
                    p.binding()?;
                    p.dims()?;
                    Ok(p.at(":"))
                });
                if each {
                    let ty = self.ty()?;
                    let name = self.binding()?;
                    let dims = self.dims()?;
                    let var = node!(self, Parameter, is, { modifiers: m, varType: ty, varargs: false, name: name, dimensions: Opt(dims) });
                    self.bump();
                    let iter = self.expr()?;
                    self.expect(")")?;
                    let body = self.statement()?;
                    return Ok(node!(self, ForEachStatement, s, { variable: var, iterable: iter, body: body }));
                }
                init.push(self.local_var(is, m)?);
            } else {
                init = self.effects()?;
            }
        }
        self.expect(";")?;
        let test = if self.at(";") { None } else { Some(self.expr()?) };
        self.expect(";")?;
        let update = if self.at(")") { Vec::new() } else { self.effects()? };
        self.expect(")")?;
        let body = self.statement()?;
        Ok(node!(self, ForStatement, s, { init: init, test: test, update: update, body: body }))
    }

    fn try_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let mut resources = self.c.ast.list();
        if self.eat("(") {
            while !self.at(")") {
                let rs = self.start();
                let m = self.modifiers()?;
                resources.push(if !m.is_empty() || self.is_local_var() {
                    let d = self.local_var(rs, m)?;
                    let list = self.c.ast.raw_list(d, name!("declarators"));
                    if list.len() != 1 || self.c.ast.raw_node(list[0], name!("init")).is_none() {
                        return Err(Box::new(Diagnostic {
                            message: "A resource is one variable with a value".into(),
                            span: self.c.ast.span(d),
                        }));
                    }
                    d
                } else {
                    let e = self.expr()?;
                    if !matches!(self.c.ast.kind(e), K::Identifier | K::FieldAccess | K::ThisExpression) {
                        return Err(Box::new(Diagnostic {
                            message: "Expected a variable or a declaration".into(),
                            span: self.c.ast.span(e),
                        }));
                    }
                    e
                });
                if !self.eat(";") {
                    break;
                }
            }
            self.expect(")")?;
        }
        let block = self.block()?;
        let mut handlers = self.c.ast.list();
        while self.at("catch") {
            let cs = self.start();
            self.bump();
            self.expect("(")?;
            let ps = self.start();
            let m = self.modifiers()?;
            if self.at("var") {
                return self.fail("`var` cannot be the type of an exception");
            }
            let ts = self.start();
            let mut ty = self.ty()?;
            if self.at("|") {
                let mut v = self.c.ast.list_of(ty);
                while self.eat("|") {
                    v.push(self.ty()?);
                }
                ty = node!(self, UnionType, ts, { types: v });
            }
            let name = self.binding()?;
            let param = node!(self, Parameter, ps, { modifiers: m, varType: ty, varargs: false, name: name });
            self.expect(")")?;
            let body = self.block()?;
            handlers.push(node!(self, CatchClause, cs, { param: param, body: body }));
        }
        let finalizer = if self.eat("finally") { Some(self.block()?) } else { None };
        if handlers.is_empty() && finalizer.is_none() && resources.is_empty() {
            return self.fail("Expected `catch` or `finally`");
        }
        Ok(node!(self, TryStatement, s, { resources: resources, block: block, handlers: handlers, finalizer: finalizer }))
    }

    fn switch(&mut self, statement: bool) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let saved = std::mem::replace(&mut self.no_lambda, false);
        let r = self.switch_rest(statement);
        self.no_lambda = saved;
        let (subject, cases) = r?;
        Ok(if statement {
            node!(self, SwitchStatement, s, { discriminant: subject, cases: cases })
        } else {
            node!(self, SwitchExpression, s, { discriminant: subject, cases: cases })
        })
    }

    fn switch_rest(&mut self, statement: bool) -> R<(NodeId, Vec<NodeId>)> {
        let subject = self.paren_expr()?;
        self.expect("{")?;
        let mut cases = self.c.ast.list();
        while !self.at("}") {
            let s = self.start();
            let mut labels = self.c.ast.list();
            let mut guard = None;
            let is_default = self.eat("default");
            if !is_default {
                self.expect("case")?;
                self.no_lambda = true;
                labels = self.comma(Self::case_label)?;
                let default = labels.iter().position(|l| self.c.ast.kind(*l) == K::DefaultLabel);
                if default.is_some_and(|i| i != 1 || labels.len() != 2 || self.c.slice_of(labels[0]) != "null") {
                    return self.fail("`default` can only follow `case null`");
                }
                if self.at("when") {
                    if !matches!(self.c.ast.kind(labels[labels.len() - 1]), K::TypePattern | K::RecordPattern) {
                        return self.fail("Only a pattern can have a guard");
                    }
                    self.bump();
                    guard = Some(self.expr()?);
                }
                self.no_lambda = false;
            }
            let arrow = self.eat("->");
            let body = if !arrow {
                self.expect(":")?;
                self.nest(|p| Ok(p.block_items()))?
            } else if self.at_any(&["{", "throw"]) {
                vec![self.statement()?]
            } else {
                let es = self.start();
                let e = self.expr()?;
                if statement {
                    self.is_statement(e)?;
                }
                self.expect(";")?;
                vec![node!(self, ExpressionStatement, es, { expression: e })]
            };
            cases.push(node!(self, SwitchCase, s, { default: is_default, labels: labels, guard: guard, arrow: arrow, body: body }));
        }
        self.bump();
        Ok((subject, cases))
    }

    fn case_label(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.eat("default") {
            return Ok(node!(self, DefaultLabel, s, {}));
        }
        if self.at_any(&["final", "@"]) || self.is_pattern() {
            self.whole_pattern()
        } else {
            self.ternary()
        }
    }

    /// Whether `Type name` or `Type(` starts here.
    fn is_pattern(&mut self) -> bool {
        if !self.is_name() && !is_primitive(self.text()) {
            return false;
        }
        self.looks_like(|p| {
            p.ty()?;
            Ok(p.at("(") || (p.is_name() && !(p.at("when") && !matches!(p.peek().0, "->" | ":" | "," | ")" | "&&" | "when"))))
        })
    }

    /// A pattern that is not part of another one, so its type cannot be left to `var`.
    fn whole_pattern(&mut self) -> R<NodeId> {
        let s = self.start();
        let p = self.pattern()?;
        if let Some(ty) = self.c.ast.raw_node(p, name!("varType")) {
            if self.c.slice_of(ty) == "var" {
                self.report(Span::new(s, self.c.prev_end), "`var` is only allowed inside a record pattern");
            }
        }
        Ok(p)
    }

    fn pattern(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            if p.at("_") && matches!(p.peek().0, "," | ")" | "->" | ":") {
                p.bump();
                return Ok(node!(p, MatchAllPattern, s, {}));
            }
            let m = p.modifiers()?;
            let ty = p.ty()?;
            if p.eat("(") {
                let sub = if p.at(")") { Vec::new() } else { p.comma(Self::pattern)? };
                p.expect(")")?;
                return Ok(node!(p, RecordPattern, s, { varType: ty, patterns: sub }));
            }
            let name = p.binding()?;
            Ok(node!(p, TypePattern, s, { modifiers: m, varType: ty, name: name }))
        })
    }

    // ---- expressions ------------------------------------------------------------------

    fn expr(&mut self) -> R<NodeId> {
        self.nest(|p| {
            let s = p.start();
            let left = p.ternary()?;
            if p.is(Tk::Punct) {
                // Checked first, as most expressions end here.
                if p.bytes().last() != Some(&b'=') {
                    return Ok(left);
                }
                let ops = ["=", "+=", "-=", "*=", "/=", "&=", "|=", "^=", "%=", "<<=", ">>=", ">>>="];
                if let Some(op) = ops.iter().find(|o| p.at(o)) {
                    if !matches!(p.c.ast.kind(left), K::Identifier | K::FieldAccess | K::ArrayAccess) {
                        return p.fail("Invalid assignment target");
                    }
                    p.bump();
                    let right = p.expr()?;
                    return Ok(node!(p, AssignmentExpression, s, { left: left, operator: *op, right: right }));
                }
            }
            Ok(left)
        })
    }

    /// A lambda, if one starts here.
    fn lambda(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        if self.no_lambda {
            return Ok(None);
        }
        let mut params = self.c.ast.list();
        if self.is_name() {
            if self.peek().0 != "->" {
                return Ok(None);
            }
            let name = self.binding()?;
            params.push(node!(self, Parameter, s, { name: name }));
        } else {
            let (n, t) = self.peek();
            if !self.at("(") || !(matches!(n, ")" | "@") || matches!(t.kind, Tk::Word | Tk::Special)) {
                return Ok(None);
            }
            let is = self.looks_like(|p| {
                let mut depth = 0;
                loop {
                    match p.bytes() {
                        b"(" => depth += 1,
                        b")" => depth -= 1,
                        // Parameter lists never contain these outside annotations.
                        b";" | b"{" | b"->" | b"::" | b"\"" => return Ok(false),
                        _ if p.is(Tk::Eof) => return Ok(false),
                        _ => {}
                    }
                    p.bump();
                    if depth == 0 {
                        return Ok(p.at("->"));
                    }
                }
            });
            if !is {
                return Ok(None);
            }
            self.bump();
            if self.is_name() && matches!(self.peek().0, "," | ")") {
                params = self.comma(|p| {
                    let ps = p.start();
                    let name = p.binding()?;
                    Ok(node!(p, Parameter, ps, { name: name }))
                })?;
                self.expect(")")?;
            } else {
                params = self.params(true)?;
            }
        }
        self.expect("->")?;
        let body = if self.at("{") { self.block()? } else { self.expr()? };
        Ok(Some(node!(self, LambdaExpression, s, { parameters: params, body: body })))
    }

    fn ternary(&mut self) -> R<NodeId> {
        if let Some(l) = self.lambda()? {
            return Ok(l);
        }
        let s = self.start();
        let test = self.binary(0)?;
        if !self.eat("?") {
            return Ok(test);
        }
        let saved = std::mem::replace(&mut self.no_lambda, false);
        let cons = self.expr();
        self.no_lambda = saved;
        let cons = cons?;
        self.expect(":")?;
        let alt = self.nest(Self::ternary)?;
        Ok(node!(self, ConditionalExpression, s, { test: test, consequent: cons, alternate: alt }))
    }

    fn binary(&mut self, min: u8) -> R<NodeId> {
        let s = self.start();
        let mut left = self.unary()?;
        while matches!(self.c.tok.kind, Tk::Punct | Tk::Word) {
            let Some(prec) = binary_precedence(self.text()) else { break };
            if prec <= min {
                break;
            }
            if self.eat("instanceof") {
                let right = if self.at_any(&["final", "@"]) || self.is_pattern() { self.whole_pattern()? } else { self.ty()? };
                left = node!(self, InstanceOfExpression, s, { expression: left, pattern: right });
                continue;
            }
            let t = self.bump();
            let right = self.binary(prec)?;
            left = node!(self, BinaryExpression, s, { left: left, operator: Span::new(t.start, t.end), right: right });
        }
        Ok(left)
    }

    fn unary(&mut self) -> R<NodeId> {
        self.nest(Self::unary_inner)
    }

    fn unary_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is(Tk::Punct) {
            match self.bytes() {
                b"+" | b"-" | b"!" | b"~" => {
                    let t = self.bump();
                    let e = self.unary()?;
                    return Ok(node!(self, UnaryExpression, s, { operator: Span::new(t.start, t.end), argument: e }));
                }
                b"++" | b"--" => {
                    let t = self.bump();
                    let e = self.unary()?;
                    return Ok(node!(self, UpdateExpression, s, { operator: Span::new(t.start, t.end), prefix: true, argument: e }));
                }
                b"(" => {
                    if let Some(c) = self.cast()? {
                        return Ok(c);
                    }
                }
                _ => {}
            }
        }
        let mut e = self.postfix()?;
        while self.at_any(&["++", "--"]) {
            let t = self.bump();
            e = node!(self, UpdateExpression, s, { operator: Span::new(t.start, t.end), prefix: false, argument: e });
        }
        Ok(e)
    }

    fn cast(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        let (n, t) = self.peek();
        if !(matches!(t.kind, Tk::Word | Tk::Special) && (!is_keyword(n) || is_primitive(n)) || n == "@") {
            return Ok(None);
        }
        let ty = self.attempt(|p| {
            p.bump();
            let ts = p.start();
            let mut ty = p.ty()?;
            let primitive = p.c.ast.kind(ty) == K::PrimitiveType;
            if p.at("&") {
                let mut v = p.c.ast.list_of(ty);
                while p.eat("&") {
                    v.push(p.ty()?);
                }
                ty = node!(p, IntersectionType, ts, { types: v });
            }
            p.expect(")")?;
            let ok = primitive
                || matches!(p.c.tok.kind, Tk::Num | Tk::Str | Tk::Char | Tk::Special)
                || (p.is(Tk::Word)
                    && (!is_keyword(p.text())
                        || is_primitive(p.text())
                        || p.at_any(&["this", "super", "new", "switch", "true", "false", "null", "void"])))
                || p.at_any(&["(", "!", "~"]);
            if ok {
                Ok(ty)
            } else {
                p.unexpected()
            }
        });
        let Some(ty) = ty else { return Ok(None) };
        let e = match self.lambda()? {
            Some(l) => l,
            None => self.unary()?,
        };
        Ok(Some(node!(self, CastExpression, s, { targetType: ty, expression: e })))
    }

    fn args(&mut self) -> R<Vec<NodeId>> {
        self.expect("(")?;
        let saved = std::mem::replace(&mut self.no_lambda, false);
        let v = if self.at(")") { Ok(Vec::new()) } else { self.comma(Self::expr) };
        self.no_lambda = saved;
        let v = v?;
        self.expect(")")?;
        Ok(v)
    }

    /// Whether type arguments or `[]` here belong to a type before `::` or `.class`.
    fn is_type_suffix(&mut self) -> bool {
        self.looks_like(|p| loop {
            if p.at("<") {
                p.type_args()?;
            } else if p.at("@") {
                p.annotations()?;
            } else if p.at("[") {
                p.bump();
                p.expect("]")?;
            } else if p.at(".") && matches!(p.peek().1.kind, Tk::Word) && p.peek().0 != "class" {
                p.bump();
                p.name()?;
            } else {
                return Ok(p.at("::") || (p.at(".") && p.peek().0 == "class"));
            }
        })
    }

    fn postfix(&mut self) -> R<NodeId> {
        let s = self.start();
        let base = self.c.mark();
        let mut e = self.primary()?;
        loop {
            if !self.is(Tk::Punct) {
                return Ok(e);
            }
            if self.at("<") || (self.at("[") && self.peek().0 == "]") || self.at("@") {
                if !matches!(self.c.ast.kind(e), K::Identifier | K::FieldAccess) || !self.is_type_suffix() {
                    return Ok(e);
                }
                // Really a type: start over.
                self.c.reset(base);
                e = self.ty()?;
                if self.eat(".") {
                    if self.c.slice_of(e).contains('<') {
                        return self.fail("A class literal cannot have type arguments");
                    }
                    self.expect("class")?;
                    e = node!(self, ClassLiteral, s, { target: e });
                }
                continue;
            }
            if self.eat("[") {
                let saved = std::mem::replace(&mut self.no_lambda, false);
                let i = self.expr();
                self.no_lambda = saved;
                let i = i?;
                self.expect("]")?;
                e = node!(self, ArrayAccess, s, { object: e, index: i });
            } else if self.eat("::") {
                let ta = if self.at("<") { self.type_args()? } else { Vec::new() };
                let t = self.c.tok;
                if !self.eat("new") {
                    self.name()?;
                }
                e = node!(self, MethodReference, s, { object: e, typeArguments: Opt(ta), name: Span::new(t.start, t.end) });
            } else if self.eat(".") {
                if self.at("new") {
                    e = self.creation(s, Some(e))?;
                } else if self.at("class") {
                    if !matches!(self.c.ast.kind(e), K::Identifier | K::FieldAccess) {
                        return self.unexpected();
                    }
                    self.bump();
                    e = node!(self, ClassLiteral, s, { target: e });
                } else if self.eat("this") {
                    e = node!(self, ThisExpression, s, { qualifier: e });
                } else if self.at("super") {
                    self.bump();
                    if self.at("(") {
                        let args = self.args()?;
                        e = node!(self, MethodInvocation, s, { object: e, name: "super", arguments: args });
                    } else {
                        if !self.at_any(&[".", "::"]) {
                            return self.fail(format!("Expected `.` but found {}", self.found()));
                        }
                        e = node!(self, SuperExpression, s, { qualifier: e });
                    }
                } else {
                    let ta = if self.at("<") { self.type_args()? } else { Vec::new() };
                    if self.eat("super") {
                        let args = self.args()?;
                        e = node!(self, MethodInvocation, s, { object: e, typeArguments: Opt(ta), name: "super", arguments: args });
                        continue;
                    }
                    let name = self.name()?;
                    if !ta.is_empty() && !self.at("(") {
                        return self.fail(format!("Expected `(` but found {}", self.found()));
                    }
                    e = if self.at("(") {
                        let args = self.args()?;
                        node!(self, MethodInvocation, s, { object: e, typeArguments: Opt(ta), name: name, arguments: args })
                    } else {
                        node!(self, FieldAccess, s, { object: e, name: name })
                    };
                }
            } else {
                return Ok(e);
            }
        }
    }

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        let span = Span::new(s, self.c.tok.end);
        match self.c.tok.kind {
            Tk::Num => return self.number_lit(),
            Tk::Str => {
                let t = self.text();
                self.bump();
                if t.starts_with("\"\"\"") {
                    return Ok(node!(self, Literal, s, { kind: "textBlock", value: text_block(t), raw: span }));
                }
                let body = &t[1..t.len() - 1];
                return Ok(if body.contains('\\') {
                    node!(self, Literal, s, { kind: "string", value: unescape(body), raw: span })
                } else {
                    node!(self, Literal, s, { kind: "string", value: Span::new(s + 1, span.end - 1), raw: span })
                });
            }
            Tk::Char => {
                let t = self.text();
                self.bump();
                let v = unescape(&t[1..t.len() - 1]);
                if v.encode_utf16().count() != 1 {
                    self.report(span, "Character literals must contain exactly one character");
                }
                return Ok(node!(self, Literal, s, { kind: "char", value: v, raw: span }));
            }
            Tk::Punct if self.at("(") => {
                self.bump();
                let saved = std::mem::replace(&mut self.no_lambda, false);
                let e = self.expr();
                self.no_lambda = saved;
                let e = e?;
                self.expect(")")?;
                return Ok(node!(self, ParenthesizedExpression, s, { expression: e }));
            }
            Tk::Punct if self.at("<") => {
                // `<A>this(b)`
                let ta = self.type_args()?;
                let name = if self.at("this") { "this" } else { "super" };
                self.expect(name)?;
                let args = self.args()?;
                return Ok(
                    node!(self, MethodInvocation, s, { object: None::<NodeId>, typeArguments: Opt(ta), name: name, arguments: args }),
                );
            }
            Tk::Punct if self.at("@") => {
                // `@A Type::new` or `@A Type[]::new`.
                let t = self.ty()?;
                if !self.at("::") {
                    return self.fail(format!("Expected `::` but found {}", self.found()));
                }
                return Ok(t);
            }
            Tk::Word | Tk::Special => {}
            _ => return self.unexpected(),
        }
        match self.text() {
            "true" | "false" => {
                let v = self.at("true");
                self.bump();
                return Ok(node!(self, Literal, s, { kind: "boolean", value: v, raw: span }));
            }
            "null" => {
                self.bump();
                return Ok(node!(self, Literal, s, { kind: "null", value: None::<bool>, raw: span }));
            }
            w @ ("this" | "super") => {
                self.bump();
                if self.at("(") {
                    let args = self.args()?;
                    let name = if w == "this" { "this" } else { "super" };
                    return Ok(node!(self, MethodInvocation, s, { object: None::<NodeId>, name: name, arguments: args }));
                }
                if w == "super" && !self.at_any(&[".", "::"]) {
                    return self.fail(format!("Expected `.` but found {}", self.found()));
                }
                return Ok(if w == "this" { node!(self, ThisExpression, s, {}) } else { node!(self, SuperExpression, s, {}) });
            }
            "new" => return self.creation(s, None),
            "switch" => return self.switch(false),
            "void" => {
                self.bump();
                let t = node!(self, PrimitiveType, s, { name: "void" });
                self.expect(".")?;
                self.expect("class")?;
                return Ok(node!(self, ClassLiteral, s, { target: t }));
            }
            t if is_primitive(t) => {
                let ty = self.ty()?;
                if self.at("::") {
                    return Ok(ty);
                }
                self.expect(".")?;
                self.expect("class")?;
                return Ok(node!(self, ClassLiteral, s, { target: ty }));
            }
            _ => {}
        }
        let name = match self.name() {
            Ok(n) => n,
            Err(_) => return self.unexpected(),
        };
        if self.at("(") {
            let args = self.args()?;
            return Ok(node!(self, MethodInvocation, s, { object: None::<NodeId>, name: name, arguments: args }));
        }
        Ok(node!(self, Identifier, s, { name: name }))
    }

    /// `new ...`, optionally qualified by an outer instance.
    fn creation(&mut self, s: u32, outer: Option<NodeId>) -> R<NodeId> {
        self.expect("new")?;
        let ctor_args = if self.at("<") { self.type_args()? } else { Vec::new() };
        let ts = self.start();
        let annotations = self.annotations()?;
        let ty = self.scalar_type(ts, annotations, true)?;
        if outer.is_some() && self.c.ast.raw(ty, name!("scope")).is_some() {
            return self.fail("An inner class is created by its simple name");
        }
        if self.at("[") || self.at("@") {
            let diamond = matches!(self.c.ast.raw(ty, name!("typeArguments")), Some(Raw::List(_, 0)));
            if diamond || outer.is_some() {
                return self.fail("This cannot be the type of an array's elements");
            }
            let (mut dims, mut extra) = (self.c.ast.list(), 0);
            loop {
                let m = self.c.mark();
                self.annotations()?;
                if !self.at("[") || (extra > 0 && self.peek().0 != "]") {
                    self.c.reset(m);
                    break;
                }
                self.bump();
                if self.eat("]") {
                    extra += 1;
                } else {
                    dims.push(self.expr()?);
                    self.expect("]")?;
                }
            }
            let init = if dims.is_empty() && self.at("{") { Some(self.array_init(Self::var_init)?) } else { None };
            if dims.is_empty() && init.is_none() {
                return self.fail("Array creation needs a size or an initialiser");
            }
            return Ok(node!(self, ArrayCreation, s, {
                elementType: ty, dimensions: dims, extraDimensions: f64::from(extra), initializer: init }));
        }
        if self.c.ast.kind(ty) == K::PrimitiveType {
            return self.fail(format!("Expected `[` but found {}", self.found()));
        }
        let args = self.args()?;
        let body = if self.at("{") { Some(self.class_body("", Body::Class)?) } else { None };
        Ok(node!(self, ClassInstanceCreation, s, {
            outer: Opt(outer), typeArguments: Opt(ctor_args), classType: ty, arguments: args, body: body }))
    }

    fn number_lit(&mut self) -> R<NodeId> {
        let t = self.bump();
        let raw = Span::new(t.start, t.end);
        if let Some(v) = small_int(self.c.slice(t.start, t.end)) {
            return Ok(node!(self, Literal, t.start, { kind: "int", value: v, raw: raw }));
        }
        let text = self.c.slice(t.start, t.end).replace('_', "").to_ascii_lowercase();
        let hex = text.starts_with("0x");
        let float = text.contains('.')
            || (hex && text.contains('p'))
            || (!hex && !text.starts_with("0b") && text.ends_with(['f', 'd']) || !hex && text.contains('e'));
        let bad = |p: &Self| {
            let _ = p;
            Err(Box::new(Diagnostic { message: "Invalid number literal".into(), span: raw }))
        };
        if float {
            let is_f = text.ends_with('f');
            let body = text.trim_end_matches(['f', 'd']);
            let v = if hex { hex_float(&text[2..]) } else { body.parse::<f64>().ok() };
            let Some(v) = v else { return bad(self) };
            let digit = |c: Option<&u8>| c.is_some_and(|c| *c == b'_' || if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() });
            let source = self.c.slice(t.start, t.end).as_bytes();
            if (1..source.len()).any(|i| source[i] == b'_' && !(digit(source.get(i - 1)) && digit(source.get(i + 1)))) {
                return bad(self);
            }
            let zero = !body.split('e').next().unwrap_or("").bytes().any(|c| matches!(c, b'1'..=b'9'));
            let stored = if is_f { body.parse::<f32>().map_or(v, f64::from) } else { v };
            if !hex && (stored.is_infinite() || (stored == 0.0 && !zero)) {
                return Err(Box::new(Diagnostic { message: "The number is too large or too small".into(), span: raw }));
            }
            let kind = if is_f { "float" } else { "double" };
            return Ok(node!(self, Literal, t.start, { kind: kind, value: v, raw: raw }));
        }
        let (body, kind) = match text.strip_suffix('l') {
            Some(b) => (b, "long"),
            None => (&text[..], "int"),
        };
        let (digits, radix) = if hex {
            (&body[2..], 16)
        } else if let Some(b) = body.strip_prefix("0b") {
            (b, 2)
        } else if body.len() > 1 && body.starts_with('0') {
            (&body[1..], 8)
        } else {
            (body, 10)
        };
        let source = self.c.slice(t.start, t.end);
        if source.contains("_")
            && (source.ends_with('_') || source.trim_end_matches(['l', 'L']).ends_with('_') || source[1..].starts_with("x_"))
        {
            return bad(self);
        }
        // `-2147483648` fits only because of its sign.
        let negative = self.c.src[..t.start as usize].trim_end().ends_with('-');
        let max = match (radix, kind) {
            (10, "int") => (1 << 31) - 1 + u64::from(negative),
            (10, _) => (1 << 63) - 1 + u64::from(negative),
            (_, "int") => u64::from(u32::MAX),
            _ => u64::MAX,
        };
        match u64::from_str_radix(digits, radix) {
            Ok(v) if v > max => Err(Box::new(Diagnostic { message: "The number is too large".into(), span: raw })),
            Ok(v) => Ok(node!(self, Literal, t.start, { kind: kind, value: v as f64, raw: raw })),
            Err(_) => bad(self),
        }
    }
}

fn hex_float(t: &str) -> Option<f64> {
    let (m, e) = t.trim_end_matches(['f', 'd']).split_once('p').or_else(|| t.split_once('p'))?;
    let (i, f) = m.split_once('.').unwrap_or((m, ""));
    let mut v = 0.0;
    for c in i.chars().chain(f.chars()) {
        v = v * 16.0 + f64::from(c.to_digit(16)?);
    }
    let e: i32 = e.trim_end_matches(['f', 'd']).parse().ok()?;
    // In two steps, as the power itself can be too small for a number that is not.
    let e = e.saturating_sub(4 * f.len() as i32);
    Some(v * 2f64.powi(e / 2) * 2f64.powi(e - e / 2))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut units: Vec<u16> = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && it.peek() == Some(&'u') {
            while it.next_if_eq(&'u').is_some() {}
            let v = (0..4).filter_map(|_| it.next_if(char::is_ascii_hexdigit)).fold(0, |a, c| a * 16 + c.to_digit(16).unwrap());
            units.push(v as u16);
            continue;
        }
        if !units.is_empty() {
            out.push_str(&String::from_utf16_lossy(&units));
            units.clear();
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('s') => out.push(' '),
            Some('\n') => {}
            Some(d @ '0'..='7') => {
                let mut v = d as u32 - 48;
                for _ in 0..if d <= '3' { 2 } else { 1 } {
                    match it.next_if(|c| ('0'..='7').contains(c)) {
                        Some(c) => v = v * 8 + c as u32 - 48,
                        None => break,
                    }
                }
                out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out.push_str(&String::from_utf16_lossy(&units));
    out
}

/// Strips the incidental indentation of a text block, then its escapes.
fn text_block(t: &str) -> String {
    let body = t[3..t.len() - 3].replace("\r\n", "\n");
    let body = body.split_once('\n').map_or("", |b| b.1);
    let lines: Vec<&str> = body.split('\n').collect();
    let last = lines.len() - 1;
    let indent = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| *i == last || !l.trim().is_empty())
        .map(|(_, l)| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let stripped: Vec<&str> = lines.iter().map(|l| l.get(indent..).unwrap_or("").trim_end()).collect();
    unescape(&stripped.join("\n"))
}
