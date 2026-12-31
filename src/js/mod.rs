//! JavaScript, TypeScript, JSX and TSX. Produces ESTree / TS-ESTree shaped nodes.

mod early;
mod expr;
mod jsx;
mod lexer;
mod regex;
mod stmt;
mod ts;

use crate::common::*;
use crate::{Diagnostic, JsOptions, Span};
use early::{Label, Scope};

pub(crate) struct Js<'a> {
    pub c: Core<'a>,
    ts: bool,
    jsx: bool,
    module: bool,
    /// Ambient (`.d.ts` or `declare`) context: bodies and initialisers optional.
    ambient: bool,
    in_async: bool,
    in_gen: bool,
    scope: Scope,
    labels: Vec<Label>,
    /// The next statements may start with directives.
    prologue: bool,
    no_in: bool,
    no_cond_type: bool,
    /// In the `extends` clause of a conditional type, where `infer` is allowed.
    can_infer: bool,
    /// Parsing the middle operand of `a ? b : c`.
    in_cond: bool,
    /// Parsing a class `extends` clause or decorator: `{`/`[` ends it.
    no_type_args: bool,
    /// Offsets of `(`/`<` already known not to start an arrow function.
    not_arrow: Offsets,
    /// Offsets of `extends` after `infer U` already known to start a conditional type.
    not_constraint: Offsets,
    /// Offsets of parenthesised expressions that would be patterns without the parentheses.
    paren: Offsets,
    /// At the top level of a module or namespace, where `import` and `export` may appear.
    top: bool,
    /// What is only allowed in patterns, such as `{a = 1}`, awaiting reinterpretation as one.
    cover: Vec<(u32, &'static str)>,
}

pub(crate) fn parse<'a>(src: &'a str, stack: u32, buffers: crate::ast::Buffers, o: JsOptions) -> Core<'a> {
    let mut p = Js {
        c: Core::new(src, stack, buffers),
        ts: o.typescript,
        jsx: o.jsx,
        module: o.module,
        ambient: o.definition,
        in_async: o.module,
        in_gen: false,
        // TypeScript code is always strict.
        scope: Scope { strict: o.module || o.typescript, ..Scope::default() },
        labels: Vec::new(),
        prologue: false,
        no_in: false,
        no_cond_type: false,
        can_infer: false,
        in_cond: false,
        no_type_args: false,
        not_arrow: Offsets::default(),
        not_constraint: Offsets::default(),
        paren: Offsets::default(),
        top: false,
        cover: Vec::new(),
    };
    p.program();
    p.c
}

impl<'a> Js<'a> {
    common_methods!();

    /// Current token is an identifier usable as a binding or reference.
    fn is_ident(&self) -> bool {
        match self.c.tok.kind {
            Tk::Special => !self.text().starts_with('#'),
            Tk::Word => {
                let t = self.text();
                !self.c.tok.keyword && !(t == "await" && self.in_async) && !(t == "yield" && self.in_gen)
            }
            _ => false,
        }
    }

    /// Any identifier name, keywords included.
    fn is_name(&self) -> bool {
        self.is(Tk::Word) || (self.is(Tk::Special) && !self.text().starts_with('#'))
    }

    /// Consumes an automatic or explicit semicolon.
    fn semi(&mut self) -> R<()> {
        if self.eat(";") || self.at("}") || self.is(Tk::Eof) || self.c.tok.nl {
            Ok(())
        } else {
            self.fail(format!("Expected a semicolon but found {}", self.found()))
        }
    }

    /// Runs `f` with function-level context replaced.
    fn in_function<T>(&mut self, is_async: bool, is_gen: bool, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = (self.in_async, self.in_gen, self.scope, self.no_in, self.in_cond, self.no_type_args, self.no_cond_type);
        let labels = self.labels.len();
        (self.in_async, self.in_gen, self.scope) = (is_async, is_gen, self.scope.function(labels));
        (self.no_in, self.in_cond, self.no_type_args, self.no_cond_type) = (false, false, false, false);
        let r = f(self);
        (self.in_async, self.in_gen, self.scope, self.no_in, self.in_cond, self.no_type_args, self.no_cond_type) = saved;
        self.labels.truncate(labels);
        r
    }

    /// Runs `f` inside brackets, where `in` and arrows are unambiguous again.
    fn bracketed<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = (self.no_in, self.in_cond, self.no_type_args);
        (self.no_in, self.in_cond, self.no_type_args) = (false, false, false);
        let r = f(self);
        (self.no_in, self.in_cond, self.no_type_args) = saved;
        r
    }

    /// Runs `f` with errors only counted, or with their text again where they are recorded.
    fn with_quiet<T>(&mut self, quiet: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = std::mem::replace(&mut self.c.quiet, quiet);
        let r = f(self);
        self.c.quiet = saved;
        r
    }

    /// Tries `f`, rewinding completely if it fails.
    fn attempt<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> Option<T> {
        let m = self.c.mark();
        let cover = self.cover.len();
        let (depth, scope, labels) = (self.c.depth, self.scope, self.labels.len());
        let r = self.with_quiet(true, f);
        match r {
            Ok(v) => Some(v),
            Err(_) => {
                self.c.reset(m);
                self.c.depth = depth;
                self.scope = scope;
                self.labels.truncate(labels);
                self.cover.truncate(cover);
                None
            }
        }
    }
}

fn is_reserved(t: &str) -> bool {
    matches!(
        t.as_bytes(),
        b"break"
            | b"case"
            | b"catch"
            | b"class"
            | b"const"
            | b"continue"
            | b"debugger"
            | b"default"
            | b"delete"
            | b"do"
            | b"else"
            | b"enum"
            | b"export"
            | b"extends"
            | b"false"
            | b"finally"
            | b"for"
            | b"function"
            | b"if"
            | b"import"
            | b"in"
            | b"instanceof"
            | b"new"
            | b"null"
            | b"return"
            | b"super"
            | b"switch"
            | b"this"
            | b"throw"
            | b"true"
            | b"try"
            | b"typeof"
            | b"var"
            | b"void"
            | b"while"
            | b"with"
    )
}
