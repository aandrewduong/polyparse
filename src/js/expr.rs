use super::lexer::{cook, number_value};
use super::*;
use crate::ast::{IntoRaw, NodeId, Opt, Raw};
use crate::kind::Kind as K;

/// Binary operator precedence; `None` when `t` is not one.
fn precedence(t: &str) -> Option<u8> {
    Some(match t.as_bytes() {
        b"??" => 1,
        b"||" => 2,
        b"&&" => 3,
        b"|" => 4,
        b"^" => 5,
        b"&" => 6,
        b"==" | b"!=" | b"===" | b"!==" => 7,
        b"<" | b">" | b"<=" | b">=" | b"instanceof" | b"in" | b"as" | b"satisfies" => 8,
        b"<<" | b">>" | b">>>" => 9,
        b"+" | b"-" => 10,
        b"*" | b"/" | b"%" => 11,
        b"**" => 12,
        _ => return None,
    })
}

fn is_assign_op(t: &str) -> bool {
    matches!(
        t.as_bytes(),
        b"=" | b"+="
            | b"-="
            | b"*="
            | b"/="
            | b"%="
            | b"**="
            | b"<<="
            | b">>="
            | b">>>="
            | b"&="
            | b"|="
            | b"^="
            | b"&&="
            | b"||="
            | b"??="
    )
}

impl<'a> Js<'a> {
    pub(super) fn static_text(t: &str) -> &'static str {
        const OPS: &[&str] = &[
            "??",
            "||",
            "&&",
            "|",
            "^",
            "&",
            "==",
            "!=",
            "===",
            "!==",
            "<",
            ">",
            "<=",
            ">=",
            "instanceof",
            "in",
            "<<",
            ">>",
            ">>>",
            "+",
            "-",
            "*",
            "/",
            "%",
            "**",
            "=",
            "+=",
            "-=",
            "*=",
            "/=",
            "%=",
            "**=",
            "<<=",
            ">>=",
            ">>>=",
            "&=",
            "|=",
            "^=",
            "&&=",
            "||=",
            "??=",
            "!",
            "~",
            "typeof",
            "void",
            "delete",
            "++",
            "--",
            "public",
            "private",
            "protected",
            "keyof",
            "unique",
            "readonly",
            "var",
            "let",
            "const",
            "using",
        ];
        OPS.iter().find(|o| **o == t).copied().unwrap_or("?")
    }

    pub(super) fn expr(&mut self) -> R<NodeId> {
        let s = self.start();
        let first = self.assign()?;
        if !self.at(",") {
            return Ok(first);
        }
        let mut list = self.c.ast.list_of(first);
        while self.eat(",") {
            list.push(self.assign()?);
        }
        Ok(node!(self, SequenceExpression, s, { expressions: list }))
    }

    pub(super) fn assign(&mut self) -> R<NodeId> {
        self.nest(Self::assign_inner)
    }

    fn assign_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at("yield") && self.in_gen {
            let t = self.bump();
            self.check_suspend(Span::new(t.start, t.end));
            let delegate = !self.c.tok.nl && self.eat("*");
            let has_arg = delegate || !(self.c.tok.nl || self.is(Tk::Eof) || self.at_any(&[")", "]", "}", ",", ";", ":", "in", "of"]));
            let argument = if has_arg { Some(self.assign()?) } else { None };
            return Ok(node!(self, YieldExpression, s, { delegate: delegate, argument: argument }));
        }
        if let Some(a) = self.arrow()? {
            return Ok(a);
        }
        let cover = self.cover.len();
        let left = self.conditional()?;
        if self.is(Tk::Punct) && is_assign_op(self.text()) {
            let op = Self::static_text(self.text());
            if op == "=" {
                self.cover.truncate(cover);
                if self.c.ast.span(left).start != s && !self.ts {
                    self.simple_target(left)?;
                }
                self.to_pattern(left)?;
            } else {
                self.simple_target(left)?;
            }
            if self.ts && self.c.ast.span(left).start == s {
                self.check_target(left);
            }
            self.bump();
            let right = self.assign()?;
            return Ok(node!(self, AssignmentExpression, s, { operator: op, left: left, right: right }));
        }
        Ok(left)
    }

    fn simple_target(&mut self, id: NodeId) -> R<()> {
        match self.c.ast.kind(id) {
            // TypeScript only checks plain assignments, not patterns.
            K::Identifier if !self.ts => {
                self.check_target(id);
                Ok(())
            }
            K::Identifier | K::MemberExpression => Ok(()),
            K::TSNonNullExpression | K::TSAsExpression | K::TSSatisfiesExpression | K::TSTypeAssertion => {
                let e = self.c.ast.raw_node(id, name!("expression")).unwrap();
                self.simple_target(e)
            }
            // Sloppy-mode web compatibility: `f() = 1` is a runtime error.
            K::CallExpression if !self.module => Ok(()),
            _ => self.bad_target(id),
        }
    }

    fn bad_target<T>(&self, id: NodeId) -> R<T> {
        Err(Box::new(Diagnostic { message: "Invalid assignment target".into(), span: self.c.ast.span(id) }))
    }

    /// Reinterprets an expression as an assignment pattern, in place.
    pub(super) fn to_pattern(&mut self, id: NodeId) -> R<()> {
        let kind = self.c.ast.kind(id);
        if matches!(kind, K::ObjectExpression | K::ArrayExpression | K::AssignmentExpression)
            && self.paren.contains(&self.c.ast.span(id).start)
        {
            return self.bad_target(id);
        }
        match kind {
            K::ObjectExpression => {
                self.c.ast.set_kind(id, K::ObjectPattern);
                let list = self.c.ast.raw_list(id, name!("properties"));
                self.rest_is_last(id, &list)?;
                for p in list {
                    if self.c.ast.kind(p) == K::SpreadElement {
                        // Unlike in arrays, this can only be a simple target.
                        let a = self.c.ast.raw_node(p, name!("argument")).unwrap();
                        self.simple_target(a)?;
                        self.to_pattern(p)?;
                    } else if matches!(self.c.ast.raw(p, name!("kind")), Some(Raw::Static("init")))
                        && matches!(self.c.ast.raw(p, name!("method")), Some(Raw::Bool(false)))
                    {
                        let v = self.c.ast.raw_node(p, name!("value")).unwrap();
                        self.to_pattern(v)?;
                    } else {
                        return self.bad_target(p);
                    }
                }
                Ok(())
            }
            K::ArrayExpression => {
                self.c.ast.set_kind(id, K::ArrayPattern);
                let list = self.c.ast.raw_list(id, name!("elements"));
                self.rest_is_last(id, &list)?;
                for p in list {
                    self.to_pattern(p)?;
                }
                Ok(())
            }
            K::SpreadElement => {
                self.c.ast.set_kind(id, K::RestElement);
                let a = self.c.ast.raw_node(id, name!("argument")).unwrap();
                self.to_pattern(a)
            }
            K::AssignmentExpression if matches!(self.c.ast.raw(id, name!("operator")), Some(Raw::Static("="))) => {
                self.c.ast.set_kind(id, K::AssignmentPattern);
                self.c.ast.set(id, name!("operator"), Raw::Skip);
                Ok(())
            }
            K::ObjectPattern | K::ArrayPattern | K::AssignmentPattern => Ok(()),
            _ => self.simple_target(id),
        }
    }

    /// `...rest` must end a pattern, without even a comma after it.
    fn rest_is_last(&self, pattern: NodeId, list: &[NodeId]) -> R<()> {
        for (i, n) in list.iter().enumerate() {
            if self.c.ast.kind(*n) != K::SpreadElement {
                continue;
            }
            let (from, to) = (self.c.ast.span(*n).end, self.c.ast.span(pattern).end);
            let comma = i + 1 == list.len() && {
                let after = from..to;
                let mut rest = self.c.slice(after.start, after.end);
                // Comments may come first.
                loop {
                    rest = rest.trim_start();
                    let skip = if rest.starts_with("//") {
                        rest.find('\n')
                    } else if rest.starts_with("/*") {
                        rest.find("*/").map(|i| i + 2)
                    } else {
                        break rest.starts_with(',');
                    };
                    rest = &rest[skip.unwrap_or(rest.len())..];
                }
            };
            if comma || i + 1 < list.len() {
                let message = "Nothing can follow the rest element of a pattern".into();
                return Err(Box::new(Diagnostic { message, span: self.c.ast.span(*n) }));
            }
        }
        Ok(())
    }

    // ---- arrow functions -------------------------------------------------

    pub(super) fn arrow(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        if self.is(Tk::Word) || self.is(Tk::Special) {
            if !self.is_ident() {
                return Ok(None);
            }
            let is_async = self.at("async");
            let (next, t) = self.peek();
            if next == "=>" && !t.nl {
                let id = self.ident()?;
                self.check_target(id);
                return self.arrow_body(s, false, None, vec![id], None).map(Some);
            }
            if !is_async || t.nl {
                return Ok(None);
            }
            if matches!(t.kind, Tk::Word | Tk::Special) && next != "function" {
                return self
                    .attempt(|p| {
                        p.bump();
                        let id = p.ident()?;
                        if !p.at("=>") || p.c.tok.nl {
                            return p.unexpected();
                        }
                        p.check_target(id);
                        Ok(id)
                    })
                    .map(|id| self.arrow_body(s, true, None, vec![id], None))
                    .transpose();
            }
            if next != "(" && !(self.ts && next.starts_with('<')) {
                return Ok(None);
            }
            return self.paren_arrow(s, true);
        }
        if self.at("(") || (self.ts && self.at("<")) {
            return self.paren_arrow(s, false);
        }
        Ok(None)
    }

    fn paren_arrow(&mut self, s: u32, is_async: bool) -> R<Option<NodeId>> {
        if self.not_arrow.contains(&s) {
            return Ok(None);
        }
        let in_cond = self.in_cond;
        let start = self.c.mark();
        let head = self.attempt(|p| {
            if is_async {
                p.bump();
            }
            let tp = p.type_params()?;
            if tp.is_some() && p.jsx && !p.c.slice(s, p.c.prev_end).contains(',') && !p.c.slice(s, p.c.prev_end).contains("extends") {
                return p.unexpected();
            }
            let params = p.in_function(p.in_async || is_async, p.in_gen, Self::params)?;
            let ret = if p.ts && p.at(":") { Some(p.bracketed(|p| p.return_annotation())?) } else { None };
            if !p.at("=>") || p.c.tok.nl {
                return p.unexpected();
            }
            Ok((tp, params, ret))
        });
        let Some((tp, params, ret)) = head else {
            self.not_arrow.insert(s);
            return Ok(None);
        };
        if ret.is_some() && in_cond {
            // `a ? (b) : c => d`: only an arrow if the conditional's `:` still follows.
            let r = self.attempt(|p| {
                let a = p.arrow_body(s, is_async, tp, params, ret)?;
                if !p.at(":") {
                    return p.unexpected();
                }
                Ok(a)
            });
            if r.is_none() {
                // Rewind past the head as well.
                self.c.reset(start);
                self.not_arrow.insert(s);
            }
            return Ok(r);
        }
        self.arrow_body(s, is_async, tp, params, ret).map(Some)
    }

    fn arrow_body(&mut self, s: u32, is_async: bool, tp: Option<NodeId>, params: Vec<NodeId>, ret: Option<NodeId>) -> R<NodeId> {
        self.expect("=>")?;
        let no_in = self.no_in;
        let in_cond = self.in_cond;
        let was_strict = self.scope.strict;
        let (expression, body) = self.in_function(is_async, false, |p| {
            if p.at("{") {
                let body = p.fn_block()?;
                p.check_directive(None, &params, was_strict);
                Ok((false, body))
            } else {
                p.no_in = no_in;
                p.in_cond = in_cond;
                Ok((true, p.assign()?))
            }
        })?;
        Ok(node!(self, ArrowFunctionExpression, s, {
            id: None::<NodeId>, expression: expression, generator: false, async: is_async,
            typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: body,
        }))
    }

    // ---- operators -------------------------------------------------------

    fn conditional(&mut self) -> R<NodeId> {
        let s = self.start();
        let test = self.binary(0)?;
        if !self.at("?") {
            return Ok(test);
        }
        self.bump();
        let saved = (self.no_in, self.in_cond);
        (self.no_in, self.in_cond) = (false, true);
        let cons = self.assign();
        (self.no_in, self.in_cond) = saved;
        let cons = cons?;
        self.expect(":")?;
        let alt = self.assign()?;
        Ok(node!(self, ConditionalExpression, s, { test: test, consequent: cons, alternate: alt }))
    }

    fn binary(&mut self, min: u8) -> R<NodeId> {
        let s = self.start();
        let mut left = if self.is(Tk::Special) && self.text().starts_with('#') {
            let id = self.private_name();
            // Only `#x in y` itself: not `1 + #x in y`.
            if !self.at("in") || min >= precedence("in").unwrap() {
                return self.unexpected();
            }
            id
        } else {
            self.unary()?
        };
        loop {
            if !matches!(self.c.tok.kind, Tk::Punct | Tk::Word) {
                break;
            }
            let t = self.text();
            let Some(prec) = precedence(t) else { break };
            if prec <= min || (t == "in" && self.no_in) {
                break;
            }
            if t == "as" || t == "satisfies" {
                if !self.ts || self.c.tok.nl {
                    break;
                }
                self.bump();
                if t == "as" && self.at("const") {
                    let cs = self.start();
                    self.bump();
                    let name = node!(self, Identifier, cs, { name: "const" });
                    let ty = node!(self, TSTypeReference, cs, { typeName: name });
                    left = node!(self, TSAsExpression, s, { expression: left, typeAnnotation: ty });
                } else {
                    let ty = self.ty()?;
                    left = if t == "as" {
                        node!(self, TSAsExpression, s, { expression: left, typeAnnotation: ty })
                    } else {
                        node!(self, TSSatisfiesExpression, s, { expression: left, typeAnnotation: ty })
                    };
                }
                continue;
            }
            let op = Self::static_text(t);
            if op == "**" && matches!(self.c.ast.kind(left), K::UnaryExpression | K::AwaitExpression) && self.c.ast.span(left).start == s {
                return self.fail("Parenthesise the unary expression to the left of `**`");
            }
            self.bump();
            let rs = self.start();
            // `**` is right associative.
            let right = self.nest(|p| p.binary(if prec == 12 { 11 } else { prec }))?;
            if op == "??" {
                // A parenthesised operand starts after its parenthesis.
                for (n, start) in [(left, s), (right, rs)] {
                    let mixed = self.c.ast.kind(n) == K::LogicalExpression
                        && !matches!(self.c.ast.raw(n, name!("operator")), Some(Raw::Static("??")));
                    if mixed && self.c.ast.span(n).start == start {
                        return self.fail("Parenthesise `||` or `&&` when mixing it with `??`");
                    }
                }
            }
            left = if prec <= 3 {
                node!(self, LogicalExpression, s, { left: left, operator: op, right: right })
            } else {
                node!(self, BinaryExpression, s, { left: left, operator: op, right: right })
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> R<NodeId> {
        let s = self.start();
        let t = self.text();
        match self.c.tok.kind {
            Tk::Punct => match t.as_bytes() {
                b"!" | b"~" | b"+" | b"-" => return self.unary_op(),
                b"++" | b"--" => {
                    let op = Self::static_text(t);
                    self.bump();
                    let arg = self.nest(Self::unary)?;
                    self.simple_target(arg)?;
                    if self.ts {
                        self.check_target(arg);
                    }
                    return Ok(node!(self, UpdateExpression, s, { operator: op, prefix: true, argument: arg }));
                }
                b"<" if self.ts && !self.jsx => {
                    self.bump();
                    let ty = if self.at("const") {
                        let cs = self.start();
                        self.bump();
                        let name = node!(self, Identifier, cs, { name: "const" });
                        node!(self, TSTypeReference, cs, { typeName: name })
                    } else {
                        self.ty()?
                    };
                    self.expect_gt()?;
                    let e = self.nest(Self::unary)?;
                    return Ok(node!(self, TSTypeAssertion, s, { typeAnnotation: ty, expression: e }));
                }
                _ => {}
            },
            Tk::Word => match t.as_bytes() {
                b"typeof" | b"void" | b"delete" => return self.unary_op(),
                b"await" if self.in_async => {
                    let t = self.bump();
                    self.check_suspend(Span::new(t.start, t.end));
                    let arg = self.nest(Self::unary)?;
                    return Ok(node!(self, AwaitExpression, s, { argument: arg }));
                }
                _ => {}
            },
            _ => {}
        }
        let e = self.lhs()?;
        if self.at_any(&["++", "--"]) && !self.c.tok.nl {
            self.simple_target(e)?;
            if self.ts {
                self.check_target(e);
            }
            let op = Self::static_text(self.text());
            self.bump();
            return Ok(node!(self, UpdateExpression, s, { operator: op, prefix: false, argument: e }));
        }
        Ok(e)
    }

    fn unary_op(&mut self) -> R<NodeId> {
        let s = self.start();
        let op = Self::static_text(self.text());
        self.bump();
        let start = self.start();
        let arg = self.nest(Self::unary)?;
        if op == "delete" {
            self.check_delete(arg, start);
        }
        Ok(node!(self, UnaryExpression, s, { operator: op, prefix: true, argument: arg }))
    }

    /// Member accesses, calls and tagged templates.
    pub(super) fn lhs(&mut self) -> R<NodeId> {
        let s = self.start();
        let base = if self.at("new") { self.new_expr()? } else { self.primary()? };
        self.tail(s, base, true)
    }

    pub(super) fn tail(&mut self, s: u32, mut e: NodeId, calls: bool) -> R<NodeId> {
        let mut chained = false;
        loop {
            if self.is(Tk::Template) {
                if chained {
                    return self.fail("Tagged templates cannot be used in an optional chain");
                }
                let quasi = self.template(true)?;
                e = node!(self, TaggedTemplateExpression, s, { tag: e, quasi: quasi });
                continue;
            }
            if !self.is(Tk::Punct) {
                break;
            }
            let optional = self.at("?.");
            // In parentheses, it would end before the last token.
            let instantiated = self.ts && self.c.ast.kind(e) == K::TSInstantiationExpression && self.c.ast.span(e).end == self.c.prev_end;
            if optional {
                if !calls {
                    return self.fail("Optional chaining is not allowed here");
                }
                self.bump();
                chained = true;
            }
            if self.at("(") && calls {
                let args = self.args()?;
                e = node!(self, CallExpression, s, { callee: e, arguments: args, optional: optional });
            } else if self.at("[") && !self.no_type_args {
                self.bump();
                let p = self.bracketed(Self::expr)?;
                self.expect("]")?;
                e = node!(self, MemberExpression, s, { object: e, property: p, computed: true, optional: optional });
            } else if optional && self.is(Tk::Template) {
                return self.fail("Tagged templates cannot be used in an optional chain");
            } else if (optional && !self.at_lt()) || self.at(".") {
                if !optional {
                    self.bump();
                }
                if instantiated {
                    let span = self.c.ast.span(e);
                    self.report(span, "Type arguments cannot be followed by a property");
                }
                let p = self.member_name()?;
                e = node!(self, MemberExpression, s, { object: e, property: p, computed: false, optional: optional });
            } else if self.ts && self.at("!") && !self.c.tok.nl {
                self.bump();
                e = node!(self, TSNonNullExpression, s, { expression: e });
            } else if self.ts && self.is(Tk::Punct) && self.at_any(&["<", "<<"]) {
                let Some(ta) = self.expr_type_args() else {
                    if optional {
                        return self.unexpected();
                    }
                    break;
                };
                if self.at("(") && calls {
                    let args = self.args()?;
                    e = node!(self, CallExpression, s, { callee: e, typeArguments: ta, arguments: args, optional: optional });
                } else if self.is(Tk::Template) {
                    let quasi = self.template(true)?;
                    e = node!(self, TaggedTemplateExpression, s, { tag: e, typeArguments: ta, quasi: quasi });
                } else {
                    e = node!(self, TSInstantiationExpression, s, { expression: e, typeArguments: ta });
                    if !calls {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        if chained {
            e = node!(self, ChainExpression, s, { expression: e });
        }
        Ok(e)
    }

    /// `<T>` after an expression, if it reads as type arguments rather than a comparison.
    fn expr_type_args(&mut self) -> Option<NodeId> {
        self.attempt(|p| {
            p.at_lt();
            let ta = p.type_args()?;
            let ok = p.at("(")
                || p.is(Tk::Template)
                || (!p.at_any(&["<", ">", "+", "-"])
                    && (p.c.tok.nl
                        || p.is(Tk::Eof)
                        || p.at("extends")
                        || p.at("implements")
                        || (p.is(Tk::Punct) && !p.at_any(&["{", "[", "!", "~", "++", "--", "@", "/", "/="]))
                        || (p.is(Tk::Word) && precedence(p.text()).is_some())
                        || (p.no_type_args && p.at("{"))));
            if ok {
                Ok(ta)
            } else {
                p.unexpected()
            }
        })
    }

    pub(super) fn member_name(&mut self) -> R<NodeId> {
        if self.is(Tk::Special) && self.text().starts_with('#') {
            Ok(self.private_name())
        } else {
            self.name()
        }
    }

    fn private_name(&mut self) -> NodeId {
        let t = self.bump();
        node!(self, PrivateIdentifier, t.start, { name: Span::new(t.start + 1, t.end) })
    }

    /// Any identifier name, keywords included.
    pub(super) fn name(&mut self) -> R<NodeId> {
        if !self.is_name() {
            return self.fail(format!("Expected an identifier but found {}", self.found()));
        }
        let t = self.bump();
        if t.kind == Tk::Special {
            let name = cook(self.c.slice(t.start, t.end), false).unwrap_or_default();
            return Ok(node!(self, Identifier, t.start, { name: name }));
        }
        Ok(node!(self, Identifier, t.start, { name: Span::new(t.start, t.end) }))
    }

    /// An identifier that is not a reserved word.
    pub(super) fn ident(&mut self) -> R<NodeId> {
        if !self.is_ident() {
            return self.fail(format!("Expected an identifier but found {}", self.found()));
        }
        self.check_name(self.c.tok);
        self.name()
    }

    pub(super) fn args(&mut self) -> R<Vec<NodeId>> {
        self.expect("(")?;
        self.bracketed(|p| {
            let mut v = p.c.ast.list();
            while !p.at(")") {
                v.push(p.spread_or_assign()?);
                if !p.eat(",") {
                    break;
                }
            }
            p.expect(")")?;
            Ok(v)
        })
    }

    fn spread_or_assign(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.eat("...") {
            let a = self.assign()?;
            return Ok(node!(self, SpreadElement, s, { argument: a }));
        }
        self.assign()
    }

    fn new_expr(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        if self.at(".") {
            let meta = node!(self, Identifier, s, { name: "new" });
            self.bump();
            if !self.at("target") {
                return self.unexpected();
            }
            let property = self.name()?;
            if !self.scope.new_target {
                self.report(Span::new(s, self.c.prev_end), "`new.target` can only be used in a function");
            }
            return Ok(node!(self, MetaProperty, s, { meta: meta, property: property }));
        }
        let cs = self.start();
        if self.at("import") && self.peek().0 != "." {
            return self.fail("Cannot use `new` with a dynamic import");
        }
        let base = if self.at("new") { self.nest(Self::new_expr)? } else { self.primary()? };
        if self.c.ast.kind(base) == K::ImportExpression && self.c.ast.span(base).start == cs {
            return self.fail("Cannot use `new` with a dynamic import");
        }
        let mut callee = self.tail(cs, base, false)?;
        let mut ta = None;
        if self.c.ast.kind(callee) == K::TSInstantiationExpression && self.c.ast.span(callee).end == self.c.prev_end {
            ta = self.c.ast.raw_node(callee, name!("typeArguments"));
            callee = self.c.ast.raw_node(callee, name!("expression")).unwrap();
        }
        let args = if self.at("(") { self.args()? } else { Vec::new() };
        Ok(node!(self, NewExpression, s, { callee: callee, typeArguments: Opt(ta), arguments: args }))
    }

    fn primary(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.c.tok.kind {
            Tk::Num => {
                let t = self.bump();
                let span = Span::new(t.start, t.end);
                let raw = self.c.slice(t.start, t.end);
                self.check_octal(span, raw);
                if let Some(d) = raw.strip_suffix('n') {
                    let big = d.replace('_', "");
                    return Ok(node!(self, Literal, s, { value: None::<bool>, raw: span, bigint: big }));
                }
                Ok(node!(self, Literal, s, { value: number_value(raw), raw: span }))
            }
            Tk::Str => self.string_lit(),
            Tk::Template => self.template(false),
            Tk::Punct => match self.bytes() {
                b"(" => {
                    self.bump();
                    let e = self.bracketed(Self::expr)?;
                    self.expect(")")?;
                    if matches!(self.c.ast.kind(e), K::ObjectExpression | K::ArrayExpression | K::AssignmentExpression) {
                        self.paren.insert(self.c.ast.span(e).start);
                    }
                    Ok(e)
                }
                b"[" => self.array(),
                b"{" => self.object(),
                b"/" | b"/=" => {
                    let end = self.relex_regex()?;
                    let flags = self.c.slice(end + 1, self.c.tok.end);
                    if flags.char_indices().any(|(i, c)| !"dgimsuvy".contains(c) || flags[..i].contains(c))
                        || (flags.contains('u') && flags.contains('v'))
                    {
                        self.report(Span::new(end + 1, self.c.tok.end), "Invalid regular expression flags");
                    } else if let Err(e) = regex::check(self.c.slice(s + 1, end), flags, self.ts) {
                        self.report(Span::new(s + 1 + e.span.start, s + 1 + e.span.end), e.message);
                    }
                    let t = self.bump();
                    let regex = node!(self, Record, s, { pattern: Span::new(s + 1, end), flags: Span::new(end + 1, t.end) });
                    Ok(node!(self, Literal, s, { value: None::<bool>, raw: Span::new(s, t.end), regex: regex }))
                }
                b"<" if self.jsx => self.jsx_expr(),
                b"@" => {
                    let d = self.decorators()?;
                    self.class(s, d, false, false, false)
                }
                _ => self.unexpected(),
            },
            Tk::Word => match self.text() {
                "function" => self.function(s, false, false, false),
                "async"
                    if {
                        let (n, t) = self.peek();
                        n == "function" && !t.nl
                    } =>
                {
                    self.bump();
                    self.function(s, true, false, false)
                }
                "class" => self.class(s, Vec::new(), false, false, false),
                "this" => {
                    self.bump();
                    Ok(node!(self, ThisExpression, s, {}))
                }
                "super" => {
                    self.bump();
                    if !self.at_any(&["(", ".", "["]) {
                        return self.fail("`super` must be called or accessed");
                    }
                    if self.at("(") && !self.scope.super_call {
                        self.report(
                            Span::new(s, self.c.prev_end),
                            "`super()` can only be called in the constructor of a class that extends another",
                        );
                    } else if !self.at("(") && !self.scope.super_property {
                        self.report(Span::new(s, self.c.prev_end), "`super` can only be used in a method");
                    }
                    Ok(node!(self, Super, s, {}))
                }
                "null" => {
                    let t = self.bump();
                    Ok(node!(self, Literal, s, { value: None::<bool>, raw: Span::new(s, t.end) }))
                }
                b @ ("true" | "false") => {
                    let t = self.bump();
                    Ok(node!(self, Literal, s, { value: b == "true", raw: Span::new(s, t.end) }))
                }
                "import" => self.import_expr(),
                _ => self.ident(),
            },
            _ if self.is_ident() => self.name(),
            _ => self.unexpected(),
        }
    }

    fn import_expr(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        if self.at(".") {
            let meta = node!(self, Identifier, s, { name: "import" });
            self.bump();
            if self.at_any(&["defer", "source"]) {
                let phase = if self.at("defer") { "defer" } else { "source" };
                self.bump();
                return self.import_call(s, Some(phase));
            }
            if !self.at("meta") {
                return self.unexpected();
            }
            let property = self.name()?;
            if !self.module && !self.ts {
                self.report(Span::new(s, self.c.prev_end), "`import.meta` can only be used in a module");
            }
            return Ok(node!(self, MetaProperty, s, { meta: meta, property: property }));
        }
        self.import_call(s, None)
    }

    /// The arguments of `import()`, `import.defer()` or `import.source()`.
    fn import_call(&mut self, s: u32, phase: Option<&'static str>) -> R<NodeId> {
        self.expect("(")?;
        self.bracketed(|p| {
            let source = p.assign()?;
            let options = if p.eat(",") && !p.at(")") { Some(p.assign()?) } else { None };
            p.eat(",");
            p.expect(")")?;
            Ok(node!(p, ImportExpression, s, { phase: Opt(phase), source: source, options: options }))
        })
    }

    pub(super) fn string_lit(&mut self) -> R<NodeId> {
        if !self.is(Tk::Str) {
            return self.fail(format!("Expected a string but found {}", self.found()));
        }
        let t = self.bump();
        let body = Span::new(t.start + 1, t.end - 1);
        let text = self.c.slice(body.start, body.end);
        let raw = Span::new(t.start, t.end);
        if !text.contains('\\') {
            return Ok(node!(self, Literal, t.start, { value: body, raw: raw }));
        }
        self.check_octal(raw, self.c.slice(raw.start, raw.end));
        let value = cook(text, false);
        if value.is_none() {
            self.report(raw, "Invalid escape sequence in string");
        }
        Ok(node!(self, Literal, t.start, { value: value, raw: raw }))
    }

    pub(super) fn template(&mut self, tagged: bool) -> R<NodeId> {
        let s = self.start();
        let (mut quasis, mut exprs) = (self.c.ast.list(), self.c.ast.list());
        loop {
            let q = self.quasi(tagged)?;
            quasis.push(q.0);
            if q.1 {
                break;
            }
            exprs.push(self.bracketed(Self::expr)?);
            if !self.at("}") {
                return self.fail(format!("Expected `}}` but found {}", self.found()));
            }
            self.relex_template();
        }
        Ok(node!(self, TemplateLiteral, s, { expressions: exprs, quasis: quasis }))
    }

    /// One template chunk; the flag tells whether it is the last.
    pub(super) fn quasi(&mut self, tagged: bool) -> R<(NodeId, bool)> {
        if !self.is(Tk::Template) {
            return self.unexpected();
        }
        let t = self.c.tok;
        let tail = self.text().ends_with('`');
        let body = Span::new(t.start + 1, t.end - if tail { 1 } else { 2 });
        let text = self.c.slice(body.start, body.end);
        let cooked = if text.contains(['\\', '\r']) {
            let c = cook(text, true);
            if c.is_none() && !tagged {
                self.report(body, "Invalid escape sequence in template");
            }
            c.into_raw(&mut self.c.ast)
        } else {
            Raw::Text(body)
        };
        let raw =
            if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n").into_raw(&mut self.c.ast) } else { Raw::Text(body) };
        self.bump();
        let value = node!(self, Record, body.start, { raw: raw, cooked: cooked });
        let id = node!(self, TemplateElement, body.start, { value: value, tail: tail });
        self.c.ast.set_span(id, body);
        Ok((id, tail))
    }

    fn array(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let list = self.bracketed(|p| {
            let mut v = Vec::new();
            while !p.at("]") {
                if p.eat(",") {
                    v.push(None);
                    continue;
                }
                v.push(Some(p.spread_or_assign()?));
                if !p.eat(",") {
                    break;
                }
            }
            p.expect("]")?;
            Ok(v)
        })?;
        Ok(node!(self, ArrayExpression, s, { elements: list }))
    }

    fn object(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let list = self.bracketed(|p| {
            let mut v = p.c.ast.list();
            let mut has_prototype = false;
            while !p.at("}") {
                let t = p.c.tok;
                let proto = matches!(p.bytes(), b"__proto__" | b"\"__proto__\"" | b"'__proto__'") && p.peek().0 == ":";
                if proto && std::mem::replace(&mut has_prototype, true) {
                    p.cover.push((t.start, "An object can only have one `__proto__`"));
                }
                v.push(if p.at("...") { p.spread_or_assign()? } else { p.property()? });
                if !p.eat(",") {
                    break;
                }
            }
            p.expect("}")?;
            Ok(v)
        })?;
        Ok(node!(self, ObjectExpression, s, { properties: list }))
    }

    fn property(&mut self) -> R<NodeId> {
        let s = self.start();
        let (mut is_async, mut is_gen, mut kind) = (false, false, "init");
        let ends = |t: &str| matches!(t.as_bytes(), b"," | b":" | b"(" | b"}" | b"=" | b"<");
        if self.at("async") && {
            let (n, t) = self.peek();
            !ends(n) && !t.nl
        } {
            self.bump();
            is_async = true;
        }
        if self.eat("*") {
            is_gen = true;
        }
        if !is_async && !is_gen && self.at_any(&["get", "set"]) && !ends(self.peek().0) {
            kind = if self.at("get") { "get" } else { "set" };
            self.bump();
        }
        let simple = self.is_ident();
        let name = self.c.tok;
        let (key, computed) = self.prop_key()?;
        if self.at("(") || (self.ts && self.at("<")) {
            let value = self.method_fn(is_async, is_gen)?;
            self.accessor_params(kind, value)?;
            return Ok(node!(self, Property, s, {
                method: kind == "init", shorthand: false, computed: computed, key: key, kind: kind, value: value }));
        }
        if is_async || is_gen || kind != "init" {
            return self.unexpected();
        }
        if self.eat(":") {
            let value = self.assign()?;
            return Ok(node!(self, Property, s, {
                method: false, shorthand: false, computed: computed, key: key, value: value, kind: "init" }));
        }
        if !simple {
            return self.unexpected();
        }
        self.check_name(name);
        let mut value = key;
        if self.at("=") {
            self.cover.push((self.start(), "Default values are only allowed in destructuring patterns"));
            if !self.ts {
                self.check_target(key);
            }
            self.bump();
            let right = self.assign()?;
            value = node!(self, AssignmentPattern, s, { left: key, right: right });
        }
        Ok(node!(self, Property, s, {
            method: false, shorthand: true, computed: false, key: key, kind: "init", value: value }))
    }

    /// Property key; the flag tells whether it was `[computed]`.
    pub(super) fn prop_key(&mut self) -> R<(NodeId, bool)> {
        match self.c.tok.kind {
            Tk::Str | Tk::Num => Ok((self.primary()?, false)),
            Tk::Punct if self.at("[") => {
                self.bump();
                let e = self.bracketed(Self::assign)?;
                self.expect("]")?;
                Ok((e, true))
            }
            _ => Ok((self.member_name()?, false)),
        }
    }
}
