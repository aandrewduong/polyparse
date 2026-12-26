//! Rules that depend on where code is: strict mode, functions, classes, loops and labels.
//!
//! The specification calls these early errors. They are reported without disturbing the tree.
//! TypeScript allows a few things that JavaScript engines do not, and the other way round.

use super::*;
use crate::ast::NodeId;
use crate::kind::Kind as K;

/// What surrounds the current token. Saved and restored as a whole, also when rewinding.
#[derive(Clone, Copy, Default)]
pub(super) struct Scope {
    pub strict: bool,
    /// The function being parsed has its own `'use strict'`.
    pub directive: bool,
    /// In a function, so `return` is allowed.
    pub returns: bool,
    pub new_target: bool,
    /// `super.x` is allowed.
    pub super_property: bool,
    /// `super()` is allowed.
    pub super_call: bool,
    /// The class being parsed has an `extends` clause.
    pub derived: bool,
    /// In a field's value or a static block, where `arguments` means nothing.
    pub no_arguments: bool,
    /// In parameters or a static block, where `yield` and `await` are not allowed.
    pub no_suspend: bool,
    pub in_loop: bool,
    /// In a loop or `switch`.
    pub breakable: bool,
    /// How many labels belong to surrounding functions, out of reach.
    pub outer_labels: usize,
}

impl Scope {
    /// The scope of a function's body, except for what depends on the sort of function.
    pub fn function(self, outer_labels: usize) -> Self {
        Scope { directive: false, returns: true, no_suspend: false, in_loop: false, breakable: false, outer_labels, ..self }
    }

    /// The scope of a field's value or a static block.
    pub fn initializer(self) -> Self {
        Scope { returns: false, new_target: true, super_property: true, super_call: false, no_arguments: true, ..self }
    }
}

/// A label whose statement is being parsed.
pub(super) struct Label {
    pub name: NodeId,
    pub start: u32,
    /// Where the labelled statement starts.
    pub body: u32,
    pub is_loop: bool,
}

/// Which statement a nested statement belongs to.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Parent {
    If,
    Loop,
    Label,
    With,
}

fn is_strict_reserved(name: &[u8]) -> bool {
    matches!(name, b"implements" | b"interface" | b"let" | b"package" | b"private" | b"protected" | b"public" | b"static" | b"yield")
}

impl<'a> Js<'a> {
    /// Whether `t` is only a keyword in strict mode.
    pub(super) fn is_strict_word(&self, t: Token) -> bool {
        self.scope.strict && t.kind == Tk::Word && is_strict_reserved(self.c.slice(t.start, t.end).as_bytes())
    }

    /// Checks a word used as the name of something, given that it is not a keyword.
    #[inline]
    pub(super) fn check_name(&mut self, t: Token) {
        if t.kind != Tk::Word || self.ambient {
            return;
        }
        let message = match self.c.slice(t.start, t.end).as_bytes() {
            b"arguments" if self.scope.no_arguments && !self.ts => "`arguments` cannot be used in a class field or static block",
            b"await" if self.module && !self.ts => "`await` is a reserved word in modules",
            name if self.scope.strict && is_strict_reserved(name) => "This is a reserved word in strict mode",
            _ => return,
        };
        self.report(Span::new(t.start, t.end), message);
    }

    /// Checks a name that is declared or assigned to.
    pub(super) fn check_target(&mut self, id: NodeId) {
        if self.scope.strict && !self.ambient && self.c.ast.kind(id) == K::Identifier {
            let span = self.c.ast.span(id);
            // The span of a parameter includes its type.
            let name = self.c.ast.node(id).str("name");
            if matches!(name, Some("eval" | "arguments")) {
                self.report(span, "`eval` and `arguments` cannot be changed in strict mode");
            }
        }
    }

    /// Checks what comes before a body that turned out to have a `'use strict'`.
    pub(super) fn check_directive(&mut self, name: Option<NodeId>, params: &[NodeId], was_strict: bool) {
        if !self.scope.directive {
            return;
        }
        for &p in params {
            let inner = if self.c.ast.kind(p) == K::TSParameterProperty { self.c.ast.raw_node(p, name!("parameter")) } else { Some(p) };
            if inner.is_none_or(|p| self.c.ast.kind(p) != K::Identifier) {
                let span = self.c.ast.span(p);
                self.report(span, "A function with a `'use strict'` can only have plain parameters");
            }
        }
        if was_strict {
            return;
        }
        for id in name.into_iter().chain(params.iter().copied()) {
            if self.c.ast.kind(id) != K::Identifier {
                continue;
            }
            self.check_target(id);
            if self.c.ast.node(id).str("name").is_some_and(|n| is_strict_reserved(n.as_bytes())) {
                let span = self.c.ast.span(id);
                self.report(span, "This is a reserved word in strict mode");
            }
        }
    }

    /// `010`, `08`, and escapes such as `\1` in a string.
    pub(super) fn check_octal(&mut self, span: Span, text: &str) {
        if !self.scope.strict {
            return;
        }
        let digit = |i: usize| text.as_bytes().get(i).is_some_and(u8::is_ascii_digit);
        let old = if text.starts_with(|c: char| c.is_ascii_digit()) {
            text.starts_with('0') && digit(1)
        } else {
            let mut escapes = text.as_bytes().iter().enumerate().skip(1);
            let mut found = false;
            while let Some((i, c)) = escapes.next() {
                if *c == b'\\' {
                    found |= digit(i + 1) && (text.as_bytes()[i + 1] != b'0' || digit(i + 2));
                    escapes.next();
                }
            }
            found
        };
        if old {
            self.report(span, "Octal numbers need `0o`, and octal escapes `\\x`, in strict mode");
        }
    }

    /// The operand of `delete`, which starts at `start`.
    pub(super) fn check_delete(&mut self, operand: NodeId, start: u32) {
        let mut e = operand;
        while self.c.ast.kind(e) == K::ChainExpression {
            let Some(inner) = self.c.ast.raw_node(e, name!("expression")) else { break };
            e = inner;
        }
        let span = self.c.ast.span(operand);
        match self.c.ast.kind(e) {
            K::Identifier if self.scope.strict && (!self.ts || span.start == start) => {
                self.report(span, "Variables cannot be deleted in strict mode");
            }
            K::MemberExpression
                if self.c.ast.raw_node(e, name!("property")).is_some_and(|p| self.c.ast.kind(p) == K::PrivateIdentifier) =>
            {
                self.report(span, "Private names cannot be deleted");
            }
            _ => {}
        }
    }

    pub(super) fn check_suspend(&mut self, span: Span) {
        if self.scope.no_suspend {
            self.report(span, "`yield` and `await` cannot be used in parameters or static blocks");
        }
    }

    // ---- jumps ---------------------------------------------------------------

    /// The body of a loop that starts at `s`.
    pub(super) fn loop_body(&mut self, s: u32) -> R<NodeId> {
        let mut start = s;
        for l in self.labels[self.scope.outer_labels..].iter_mut().rev() {
            if l.body != start {
                break;
            }
            l.is_loop = true;
            start = l.start;
        }
        let saved = self.scope;
        (self.scope.in_loop, self.scope.breakable) = (true, true);
        let body = self.body(Parent::Loop);
        self.scope = saved;
        body
    }

    pub(super) fn find_label(&self, name: NodeId) -> Option<&Label> {
        let text = |n: NodeId| self.c.ast.node(n).str("name");
        self.labels[self.scope.outer_labels..].iter().find(|l| text(l.name) == text(name))
    }

    pub(super) fn check_jump(&mut self, span: Span, is_break: bool, label: Option<NodeId>) {
        let message = match label {
            Some(l) => match self.find_label(l) {
                None => "There is no such label around this statement",
                Some(l) if !is_break && !l.is_loop => "`continue` needs the label of a loop",
                Some(_) => return,
            },
            None if is_break && !self.scope.breakable => "`break` can only be used in a loop or `switch`",
            None if !is_break && !self.scope.in_loop => "`continue` can only be used in a loop",
            None => return,
        };
        self.report(span, message);
    }
}
