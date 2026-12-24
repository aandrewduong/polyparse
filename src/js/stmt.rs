use super::*;
use crate::ast::{NodeId, Opt, Raw};
use crate::kind::Kind as K;

impl<'a> Js<'a> {
    pub(super) fn program(&mut self) {
        self.c.tok = self.lex();
        let body = self.statements(true);
        self.c.prev_end = self.c.src.len() as u32;
        let kind = if self.module { "module" } else { "script" };
        let root = node!(self, Program, 0, { body: body, sourceType: kind });
        self.c.ast.set_root(root);
    }

    /// Statements up to `}` or the end of input, resynchronising after errors.
    fn statements(&mut self, top: bool) -> Vec<NodeId> {
        let mut v = Vec::new();
        let mut directives = true;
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
            let (s, depth, cover) = (self.start(), self.c.depth, self.cover.len());
            directives &= self.is(Tk::Str);
            match self.statement() {
                Ok(n) => {
                    if self.cover.len() > cover {
                        let at = self.cover[cover];
                        self.report(Span::new(at, at + 1), "Default values are only allowed in destructuring patterns");
                    }
                    if directives {
                        self.directive(n);
                    }
                    v.push(n)
                }
                Err(e) => {
                    self.c.depth = depth;
                    if self.recover(e) {
                        self.skip_statement(s);
                    }
                    v.push(node!(self, Error, s, {}));
                }
            }
            self.cover.truncate(cover);
        }
        v
    }

    fn directive(&mut self, n: NodeId) {
        let Some(e) = self.c.ast.raw_node(n, "expression") else { return };
        if self.c.ast.kind(n) == K::ExpressionStatement && self.c.ast.kind(e) == K::Literal {
            let sp = self.c.ast.span(e);
            if sp.start == self.c.ast.span(n).start {
                self.c.ast.add(n, name!("directive"), Raw::Text(Span::new(sp.start + 1, sp.end - 1)));
            }
        }
    }

    /// Skips to a plausible statement boundary, always making progress.
    fn skip_statement(&mut self, from: u32) {
        let mut depth = 0;
        if self.start() == from {
            depth += i32::from(self.at("{"));
            self.bump();
        }
        while !self.is(Tk::Eof) {
            if depth == 0 {
                if self.eat(";") || self.at("}") {
                    return;
                }
                if self.c.tok.nl && self.is(Tk::Word) {
                    let t = self.text();
                    if matches!(
                        t,
                        "const"
                            | "let"
                            | "var"
                            | "function"
                            | "class"
                            | "if"
                            | "for"
                            | "while"
                            | "return"
                            | "import"
                            | "export"
                            | "try"
                            | "switch"
                            | "throw"
                            | "interface"
                            | "type"
                            | "async"
                    ) {
                        return;
                    }
                }
            }
            if self.at("{") {
                depth += 1;
            } else if self.at("}") {
                depth -= 1;
            }
            self.bump();
        }
    }

    pub(super) fn block(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        let body = self.nest(|p| Ok(p.statements(false)))?;
        self.expect("}")?;
        Ok(node!(self, BlockStatement, s, { body: body }))
    }

    pub(super) fn fn_block(&mut self) -> R<NodeId> {
        let ambient = std::mem::replace(&mut self.ambient, false);
        let r = self.block();
        self.ambient = ambient;
        r
    }

    fn statement(&mut self) -> R<NodeId> {
        self.nest(Self::statement_inner)
    }

    fn statement_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.is(Tk::Punct) {
            if self.at("{") {
                return self.block();
            }
            if self.eat(";") {
                return Ok(node!(self, EmptyStatement, s, {}));
            }
            if self.at("@") {
                let d = self.decorators()?;
                if self.at("export") {
                    return self.export(s, d);
                }
                let is_abstract = self.ts && self.eat("abstract");
                return self.named_class(s, d, is_abstract, false);
            }
        }
        if self.is(Tk::Word) {
            match self.text() {
                "var" | "const" => {
                    if self.ts && self.at("const") && self.peek().0 == "enum" {
                        self.bump();
                        return self.ts_enum(s, true, false);
                    }
                    return self.var_statement(s, false);
                }
                "let" | "using" => {
                    let is_let = self.at("let");
                    let (n, t) = self.peek();
                    if (is_let && matches!(n, "[" | "{"))
                        || (matches!(t.kind, Tk::Word | Tk::Special) && !matches!(n, "in" | "instanceof" | "of") && (is_let || !t.nl))
                    {
                        return self.var_statement(s, false);
                    }
                }
                "await" if self.in_async && self.peek().0 == "using" => {
                    let m = self.c.mark();
                    self.bump();
                    let (_, t) = self.peek();
                    if matches!(t.kind, Tk::Word) && !t.nl {
                        self.bump();
                        let list = self.declarators()?;
                        self.semi()?;
                        return Ok(node!(self, VariableDeclaration, s, { declarations: list, kind: "await using" }));
                    }
                    self.c.reset(m);
                }
                "function" => return self.function(s, false, true, false),
                "async" => {
                    let (n, t) = self.peek();
                    if n == "function" && !t.nl {
                        self.bump();
                        return self.function(s, true, true, false);
                    }
                }
                "class" => return self.named_class(s, Vec::new(), false, false),
                "if" => {
                    self.bump();
                    let test = self.paren_expr()?;
                    let cons = self.statement()?;
                    let alt = if self.eat("else") { Some(self.statement()?) } else { None };
                    return Ok(node!(self, IfStatement, s, { test: test, consequent: cons, alternate: alt }));
                }
                "for" => return self.for_statement(),
                "while" => {
                    self.bump();
                    let test = self.paren_expr()?;
                    let body = self.statement()?;
                    return Ok(node!(self, WhileStatement, s, { test: test, body: body }));
                }
                "do" => {
                    self.bump();
                    let body = self.statement()?;
                    self.expect("while")?;
                    let test = self.paren_expr()?;
                    self.eat(";");
                    return Ok(node!(self, DoWhileStatement, s, { body: body, test: test }));
                }
                "return" => {
                    self.bump();
                    let arg = if self.ends_statement() { None } else { Some(self.expr()?) };
                    self.semi()?;
                    return Ok(node!(self, ReturnStatement, s, { argument: arg }));
                }
                "break" | "continue" => {
                    let brk = self.at("break");
                    self.bump();
                    let label = if self.ends_statement() { None } else { Some(self.ident()?) };
                    self.semi()?;
                    return Ok(if brk {
                        node!(self, BreakStatement, s, { label: label })
                    } else {
                        node!(self, ContinueStatement, s, { label: label })
                    });
                }
                "throw" => {
                    self.bump();
                    if self.c.tok.nl {
                        return self.fail("A line break is not allowed after `throw`");
                    }
                    let arg = self.expr()?;
                    self.semi()?;
                    return Ok(node!(self, ThrowStatement, s, { argument: arg }));
                }
                "try" => return self.try_statement(),
                "switch" => return self.switch_statement(),
                "with" => {
                    self.bump();
                    let object = self.paren_expr()?;
                    let body = self.statement()?;
                    return Ok(node!(self, WithStatement, s, { object: object, body: body }));
                }
                "debugger" => {
                    self.bump();
                    self.semi()?;
                    return Ok(node!(self, DebuggerStatement, s, {}));
                }
                "import" if !matches!(self.peek().0, "(" | ".") => return self.import(),
                "export" => return self.export(s, Vec::new()),
                _ if self.ts => {
                    if let Some(d) = self.ts_declaration(s, false)? {
                        return Ok(d);
                    }
                }
                _ => {}
            }
        }
        if self.is_ident() && self.peek().0 == ":" {
            let label = self.ident()?;
            self.bump();
            let body = self.statement()?;
            return Ok(node!(self, LabeledStatement, s, { label: label, body: body }));
        }
        let e = self.expr()?;
        self.semi()?;
        Ok(node!(self, ExpressionStatement, s, { expression: e }))
    }

    fn ends_statement(&self) -> bool {
        self.at_any(&[";", "}"]) || self.is(Tk::Eof) || self.c.tok.nl
    }

    fn paren_expr(&mut self) -> R<NodeId> {
        self.expect("(")?;
        let e = self.bracketed(Self::expr)?;
        self.expect(")")?;
        Ok(e)
    }

    pub(super) fn var_statement(&mut self, s: u32, declare: bool) -> R<NodeId> {
        let kind = Self::static_text(self.text());
        self.bump();
        let list = self.declarators()?;
        if kind == "const" && !self.ambient && !declare {
            for &d in &list {
                if self.c.ast.raw_node(d, "init").is_none() {
                    let sp = self.c.ast.span(d);
                    self.report(sp, "`const` declarations must be initialised");
                }
            }
        }
        self.semi()?;
        Ok(node!(self, VariableDeclaration, s, { declarations: list, kind: kind, declare: Opt(declare) }))
    }

    fn declarators(&mut self) -> R<Vec<NodeId>> {
        let mut v = Vec::new();
        loop {
            let s = self.start();
            let id = self.pattern()?;
            let mut definite = false;
            if self.ts && self.at("!") && !self.c.tok.nl {
                self.bump();
                definite = true;
            }
            self.annotate(id)?;
            let init = if self.eat("=") { Some(self.assign()?) } else { None };
            v.push(node!(self, VariableDeclarator, s, { id: id, init: init, definite: Opt(definite) }));
            if !self.eat(",") {
                return Ok(v);
            }
        }
    }

    fn for_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let is_await = self.in_async && self.eat("await");
        self.expect("(")?;
        let is = self.start();
        let cover = self.cover.len();
        let mut init = None;
        let next = self.peek();
        let is_decl = self.at_any(&["var", "const"])
            || (self.at("let")
                && (matches!(next.0, "[" | "{") || (matches!(next.1.kind, Tk::Word | Tk::Special) && !matches!(next.0, "in" | "of"))))
            || (self.at("using") && next.1.kind == Tk::Word && !matches!(next.0, "of" | "in"));
        if !self.at(";") {
            let saved = std::mem::replace(&mut self.no_in, true);
            let r = if is_decl {
                let kind = Self::static_text(self.text());
                self.bump();
                self.declarators().map(|l| node!(self, VariableDeclaration, is, { declarations: l, kind: kind }))
            } else if self.at("async") && next.0 == "of" && !is_await {
                self.arrow().and_then(|a| match a {
                    Some(a) => Ok(a),
                    None => self.fail("A `for` loop cannot start with `async of`"),
                })
            } else {
                self.expr()
            };
            self.no_in = saved;
            init = Some(r?);
        }
        if let Some(left) = init {
            let of = self.at("of");
            if of || self.at("in") {
                if !is_decl {
                    self.cover.truncate(cover);
                    self.to_pattern(left)?;
                } else if self.c.ast.raw_list(left, "declarations").len() != 1 {
                    return self.fail("Only one variable can be declared in this loop");
                }
                self.bump();
                let right = if of { self.assign()? } else { self.expr()? };
                self.expect(")")?;
                let body = self.statement()?;
                return Ok(if of {
                    node!(self, ForOfStatement, s, { await: is_await, left: left, right: right, body: body })
                } else {
                    node!(self, ForInStatement, s, { left: left, right: right, body: body })
                });
            }
        }
        self.expect(";")?;
        let test = if self.at(";") { None } else { Some(self.expr()?) };
        self.expect(";")?;
        let update = if self.at(")") { None } else { Some(self.expr()?) };
        self.expect(")")?;
        let body = self.statement()?;
        Ok(node!(self, ForStatement, s, { init: init, test: test, update: update, body: body }))
    }

    fn try_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let block = self.block()?;
        let hs = self.start();
        let mut handler = None;
        if self.eat("catch") {
            let mut param = None;
            if self.eat("(") {
                let p = self.pattern()?;
                self.annotate(p)?;
                param = Some(p);
                self.expect(")")?;
            }
            let body = self.block()?;
            handler = Some(node!(self, CatchClause, hs, { param: param, body: body }));
        }
        let finalizer = if self.eat("finally") { Some(self.block()?) } else { None };
        if handler.is_none() && finalizer.is_none() {
            return self.fail("Expected `catch` or `finally`");
        }
        Ok(node!(self, TryStatement, s, { block: block, handler: handler, finalizer: finalizer }))
    }

    fn switch_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let disc = self.paren_expr()?;
        self.expect("{")?;
        let mut cases = Vec::new();
        while !self.at("}") {
            let cs = self.start();
            let test = if self.eat("default") {
                None
            } else {
                self.expect("case")?;
                Some(self.expr()?)
            };
            self.expect(":")?;
            let mut body = Vec::new();
            while !self.at_any(&["case", "default", "}"]) {
                body.push(self.statement()?);
            }
            cases.push(node!(self, SwitchCase, cs, { test: test, consequent: body }));
        }
        self.bump();
        Ok(node!(self, SwitchStatement, s, { discriminant: disc, cases: cases }))
    }

    // ---- patterns and functions -------------------------------------------

    /// A binding pattern, without default or annotation.
    pub(super) fn pattern(&mut self) -> R<NodeId> {
        self.nest(Self::pattern_inner)
    }

    fn pattern_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.eat("[") {
            let mut v = Vec::new();
            while !self.at("]") {
                if self.eat(",") {
                    v.push(None);
                    continue;
                }
                v.push(Some(if self.at("...") { self.rest_pattern()? } else { self.pattern_default()? }));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("]")?;
            return Ok(node!(self, ArrayPattern, s, { elements: v }));
        }
        if self.eat("{") {
            let mut v = Vec::new();
            while !self.at("}") {
                if self.at("...") {
                    v.push(self.rest_pattern()?);
                } else {
                    let ps = self.start();
                    let simple = self.is_ident();
                    let (key, computed) = self.prop_key()?;
                    let (shorthand, value) = if self.eat(":") {
                        (false, self.pattern_default()?)
                    } else if !simple {
                        return self.unexpected();
                    } else if self.eat("=") {
                        let right = self.bracketed(Self::assign)?;
                        (true, node!(self, AssignmentPattern, ps, { left: key, right: right }))
                    } else {
                        (true, key)
                    };
                    v.push(node!(self, Property, ps, {
                        method: false, shorthand: shorthand, computed: computed, key: key, value: value, kind: "init" }));
                }
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
            return Ok(node!(self, ObjectPattern, s, { properties: v }));
        }
        self.ident()
    }

    fn rest_pattern(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let a = self.pattern()?;
        Ok(node!(self, RestElement, s, { argument: a }))
    }

    fn pattern_default(&mut self) -> R<NodeId> {
        let s = self.start();
        let left = self.pattern()?;
        if self.eat("=") {
            let right = self.bracketed(Self::assign)?;
            return Ok(node!(self, AssignmentPattern, s, { left: left, right: right }));
        }
        Ok(left)
    }

    /// Attaches `?` and `: T` to a binding.
    pub(super) fn annotate(&mut self, id: NodeId) -> R<()> {
        if !self.ts || !self.at(":") {
            return Ok(());
        }
        let a = self.type_annotation()?;
        self.c.ast.add(id, name!("typeAnnotation"), Raw::Node(a));
        let start = self.c.ast.span(id).start;
        self.c.ast.set_span(id, Span::new(start, self.c.prev_end));
        Ok(())
    }

    /// A parenthesised formal parameter list.
    pub(super) fn params(&mut self) -> R<Vec<NodeId>> {
        self.expect("(")?;
        let mut v = Vec::new();
        while !self.at(")") {
            v.push(self.param()?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok(v)
    }

    fn param(&mut self) -> R<NodeId> {
        let s = self.start();
        let decorators = if self.at("@") { self.decorators()? } else { Vec::new() };
        let (mut access, mut readonly, mut over, mut is_prop) = (None, false, false, false);
        while self.ts && self.at_any(&["public", "private", "protected", "readonly", "override"]) {
            let (n, t) = self.peek();
            if !(matches!(t.kind, Tk::Word | Tk::Special) || matches!(n, "{" | "[")) {
                break;
            }
            match self.text() {
                "readonly" => readonly = true,
                "override" => over = true,
                t => access = Some(Self::static_text(t)),
            }
            is_prop = true;
            self.bump();
        }
        let ps = self.start();
        let id = if self.at("...") {
            self.rest_pattern()?
        } else if self.ts && self.at("this") {
            self.name()?
        } else {
            self.pattern()?
        };
        if self.ts && self.eat("?") {
            self.c.ast.add(id, name!("optional"), Raw::Bool(true));
            self.c.ast.set_span(id, Span::new(ps, self.c.prev_end));
        }
        self.annotate(id)?;
        let mut n = id;
        if self.c.ast.kind(id) != K::RestElement && self.eat("=") {
            let right = self.bracketed(Self::assign)?;
            n = node!(self, AssignmentPattern, ps, { left: id, right: right });
        }
        if is_prop {
            return Ok(node!(self, TSParameterProperty, s, {
                accessibility: Opt(access), readonly: Opt(readonly), override: Opt(over), decorators: Opt(decorators), parameter: n }));
        }
        if !decorators.is_empty() {
            let list = crate::ast::IntoRaw::into_raw(decorators, &mut self.c.ast);
            self.c.ast.add(n, name!("decorators"), list);
        }
        Ok(n)
    }

    /// A function whose `function` keyword is current.
    pub(super) fn function(&mut self, s: u32, is_async: bool, decl: bool, no_name: bool) -> R<NodeId> {
        self.expect("function")?;
        let is_gen = self.eat("*");
        let id = if self.at("(") || (self.ts && self.at("<")) {
            if decl && !no_name {
                return self.fail("Function declarations need a name");
            }
            None
        } else if decl {
            Some(self.ident()?)
        } else {
            self.in_function(is_async, is_gen, |p| p.ident().map(Some))?
        };
        let tp = self.type_params()?;
        let (params, ret, body) = self.fn_rest(is_async, is_gen, decl)?;
        Ok(match body {
            None => node!(self, TSDeclareFunction, s, {
                id: id, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret) }),
            Some(b) if decl => node!(self, FunctionDeclaration, s, {
                id: id, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: b }),
            Some(b) => node!(self, FunctionExpression, s, {
                id: id, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: b }),
        })
    }

    #[allow(clippy::type_complexity)]
    fn fn_rest(&mut self, is_async: bool, is_gen: bool, bodiless: bool) -> R<(Vec<NodeId>, Option<NodeId>, Option<NodeId>)> {
        self.in_function(is_async, is_gen, |p| {
            let params = p.params()?;
            let ret = if p.ts && p.at(":") { Some(p.return_annotation()?) } else { None };
            if bodiless && p.ts && !p.at("{") {
                p.semi()?;
                return Ok((params, ret, None));
            }
            let body = p.fn_block()?;
            Ok((params, ret, Some(body)))
        })
    }

    /// Parameters and body of an object-literal method.
    pub(super) fn method_fn(&mut self, is_async: bool, is_gen: bool) -> R<NodeId> {
        self.method_value(is_async, is_gen, false)
    }

    fn method_value(&mut self, is_async: bool, is_gen: bool, bodiless: bool) -> R<NodeId> {
        let s = self.start();
        let tp = self.type_params()?;
        let (params, ret, body) = self.fn_rest(is_async, is_gen, bodiless)?;
        Ok(match body {
            Some(b) => node!(self, FunctionExpression, s, {
                id: None::<NodeId>, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: b }),
            None => node!(self, TSEmptyBodyFunctionExpression, s, {
                id: None::<NodeId>, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: None::<NodeId> }),
        })
    }

    // ---- classes -----------------------------------------------------------

    pub(super) fn decorators(&mut self) -> R<Vec<NodeId>> {
        let mut v = Vec::new();
        while self.at("@") {
            let s = self.start();
            self.bump();
            let saved = std::mem::replace(&mut self.no_type_args, true);
            let e = self.lhs();
            self.no_type_args = saved;
            v.push(node!(self, Decorator, s, { expression: e? }));
        }
        Ok(v)
    }

    /// Only `export default` may leave out a class declaration's name.
    pub(super) fn named_class(&mut self, s: u32, decorators: Vec<NodeId>, is_abstract: bool, declare: bool) -> R<NodeId> {
        let c = self.class(s, decorators, true, is_abstract, declare)?;
        if self.c.ast.raw_node(c, "id").is_none() {
            return Err(Box::new(Diagnostic { message: "Class declarations need a name".into(), span: self.c.ast.span(c) }));
        }
        Ok(c)
    }

    pub(super) fn class(&mut self, s: u32, decorators: Vec<NodeId>, decl: bool, is_abstract: bool, declare: bool) -> R<NodeId> {
        self.expect("class")?;
        let id = if self.is_ident() && !(self.ts && self.at("implements")) { Some(self.ident()?) } else { None };
        let tp = self.type_params()?;
        let (mut sup, mut sup_args) = (None, None);
        if self.eat("extends") {
            let saved = std::mem::replace(&mut self.no_type_args, false);
            let e = self.lhs();
            self.no_type_args = saved;
            let mut e = e?;
            if self.c.ast.kind(e) == K::TSInstantiationExpression {
                sup_args = self.c.ast.raw_node(e, "typeArguments");
                e = self.c.ast.raw_node(e, "expression").unwrap();
            } else if self.ts && self.at_lt() {
                sup_args = Some(self.type_args()?);
            }
            sup = Some(e);
        }
        let implements = if self.ts && self.eat("implements") { self.heritage(false)? } else { Vec::new() };
        let bs = self.start();
        self.expect("{")?;
        let ambient = self.ambient || declare;
        let saved = std::mem::replace(&mut self.ambient, ambient);
        let members = self.bracketed(|p| {
            let mut v = Vec::new();
            while !p.at("}") && !p.is(Tk::Eof) {
                if p.eat(";") {
                    continue;
                }
                let ms = p.start();
                match p.member() {
                    Ok(m) => v.push(m),
                    Err(e) => {
                        if !p.recover(e) {
                            break;
                        }
                        p.skip_statement(ms);
                    }
                }
            }
            Ok(v)
        })?;
        self.ambient = saved;
        self.expect("}")?;
        let body = node!(self, ClassBody, bs, { body: members });
        Ok(if decl {
            node!(self, ClassDeclaration, s, {
                decorators: Opt(decorators), abstract: Opt(is_abstract), declare: Opt(declare), id: id, typeParameters: Opt(tp),
                superClass: sup, superTypeArguments: Opt(sup_args), implements: Opt(implements), body: body })
        } else {
            node!(self, ClassExpression, s, {
                decorators: Opt(decorators), abstract: Opt(is_abstract), id: id, typeParameters: Opt(tp),
                superClass: sup, superTypeArguments: Opt(sup_args), implements: Opt(implements), body: body })
        })
    }

    /// Whether the current word is a modifier, i.e. another member name follows it.
    fn is_modifier(&mut self, same_line: bool) -> bool {
        let (n, t) = self.peek();
        !(matches!(n, "(" | "=" | ";" | "}" | ":" | "?" | "!" | "<" | ",") && t.kind == Tk::Punct)
            && t.kind != Tk::Eof
            && !(same_line && t.nl)
    }

    fn member(&mut self) -> R<NodeId> {
        let s = self.start();
        let decorators = self.decorators()?;
        let (mut is_static, mut is_abstract, mut readonly, mut over, mut declare, mut accessor) =
            (false, false, false, false, false, false);
        let mut access = None;
        while self.is(Tk::Word) {
            let t = self.text();
            match t {
                "static" => {
                    if !is_static && self.peek().0 == "{" {
                        self.bump();
                        self.bump();
                        let body = self.in_function(true, false, |p| Ok(p.statements(false)))?;
                        self.expect("}")?;
                        return Ok(node!(self, StaticBlock, s, { body: body }));
                    }
                    if is_static || !self.is_modifier(false) {
                        break;
                    }
                    is_static = true;
                }
                "accessor" if self.is_modifier(true) => accessor = true,
                "public" | "private" | "protected" if self.ts && self.is_modifier(true) => access = Some(Self::static_text(t)),
                "abstract" if self.ts && self.is_modifier(true) => is_abstract = true,
                "readonly" if self.ts && self.is_modifier(true) => readonly = true,
                "override" if self.ts && self.is_modifier(true) => over = true,
                "declare" if self.ts && self.is_modifier(true) => declare = true,
                _ => break,
            }
            self.bump();
        }
        if self.ts && self.at("[") {
            if let Some(i) = self.attempt(|p| p.index_signature(s, readonly, is_static)) {
                return Ok(i);
            }
        }
        let (mut is_async, mut is_gen, mut kind) = (false, false, "method");
        if self.at("async") && self.is_modifier(true) {
            self.bump();
            is_async = true;
        }
        if self.eat("*") {
            is_gen = true;
        }
        // Unlike `async`, accessors may be separated from their name by a line break.
        if !is_async && !is_gen && self.at_any(&["get", "set"]) && self.is_modifier(false) && self.peek().0 != "*" {
            kind = if self.at("get") { "get" } else { "set" };
            self.bump();
        }
        let ctor = !is_static
            && !is_async
            && !is_gen
            && kind == "method"
            && matches!(self.text(), "constructor" | "\"constructor\"" | "'constructor'");
        let (key, computed) = self.prop_key()?;
        let optional = self.ts && self.eat("?");
        if self.at("(") || (self.ts && self.at("<")) {
            if ctor {
                kind = "constructor";
            }
            let value = self.method_value(is_async, is_gen, true)?;
            return Ok(if is_abstract {
                node!(self, TSAbstractMethodDefinition, s, {
                    decorators: Opt(decorators), static: is_static, computed: computed, key: key, kind: kind, value: value,
                    accessibility: Opt(access), override: Opt(over), optional: Opt(optional) })
            } else {
                node!(self, MethodDefinition, s, {
                    decorators: Opt(decorators), static: is_static, computed: computed, key: key, kind: kind, value: value,
                    accessibility: Opt(access), override: Opt(over), optional: Opt(optional) })
            });
        }
        if is_async || is_gen || kind != "method" {
            return self.unexpected();
        }
        let definite = self.ts && !self.c.tok.nl && self.eat("!");
        let ty = if self.ts && self.at(":") { Some(self.type_annotation()?) } else { None };
        // Initialisers behave like methods: `await` is not allowed in them.
        let value = if self.eat("=") { Some(self.in_function(false, false, Self::assign)?) } else { None };
        self.semi()?;
        macro_rules! field {
            ($k:ident) => {
                node!(self, $k, s, {
                    decorators: Opt(decorators), static: is_static, computed: computed, key: key, typeAnnotation: Opt(ty), value: value,
                    accessibility: Opt(access), readonly: Opt(readonly), override: Opt(over), declare: Opt(declare),
                    optional: Opt(optional), definite: Opt(definite) })
            };
        }
        Ok(match (accessor, is_abstract) {
            (true, true) => field!(TSAbstractAccessorProperty),
            (true, false) => field!(AccessorProperty),
            (false, true) => field!(TSAbstractPropertyDefinition),
            (false, false) => field!(PropertyDefinition),
        })
    }

    // ---- modules -----------------------------------------------------------

    fn require_module(&mut self, s: u32) {
        if !self.module && !self.ts {
            self.report(Span::new(s, s + 6), "`import` and `export` are only allowed in modules");
        }
    }

    /// `a`, `default` or `"string name"`.
    fn module_name(&mut self) -> R<NodeId> {
        if self.is(Tk::Str) {
            self.string_lit()
        } else {
            self.name()
        }
    }

    fn attributes(&mut self) -> R<Vec<NodeId>> {
        let mut v = Vec::new();
        if self.at("with") || (self.at("assert") && !self.c.tok.nl) {
            self.bump();
            self.expect("{")?;
            while !self.at("}") {
                let s = self.start();
                let key = self.module_name()?;
                self.expect(":")?;
                let value = self.string_lit()?;
                v.push(node!(self, ImportAttribute, s, { key: key, value: value }));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
        }
        Ok(v)
    }

    /// Consumes a `type` modifier if it is one, given what may follow a plain name.
    fn type_modifier(&mut self) -> bool {
        if !self.ts || !self.at("type") {
            return false;
        }
        let m = self.c.mark();
        self.bump();
        let is_mod = if self.at("as") {
            // `type as` / `type as as` / `type as x` / `type as as x`
            let (n, t) = self.peek();
            if n == "as" {
                self.bump();
                self.peek().1.kind == Tk::Word
            } else {
                t.kind != Tk::Word
            }
        } else {
            self.is_name() || self.is(Tk::Str)
        };
        self.c.reset(m);
        if is_mod {
            self.bump();
        }
        is_mod
    }

    fn import(&mut self) -> R<NodeId> {
        let s = self.start();
        self.require_module(s);
        self.bump();
        let mut kind = "value";
        if self.is(Tk::Str) {
            let source = self.string_lit()?;
            let attributes = self.attributes()?;
            self.semi()?;
            return Ok(node!(self, ImportDeclaration, s, {
                specifiers: Vec::<NodeId>::new(), source: source, attributes: attributes }));
        }
        if self.ts && self.at("type") {
            let (n, t) = self.peek();
            let from_name = n == "from" && {
                let m = self.c.mark();
                self.bump();
                let r = self.peek().1.kind != Tk::Str;
                self.c.reset(m);
                r
            };
            if (t.kind == Tk::Word && n != "from") || matches!(n, "{" | "*") || from_name {
                self.bump();
                kind = "type";
            }
        }
        let mut specs = Vec::new();
        if self.is_ident() {
            let is = self.start();
            let local = self.ident()?;
            if self.ts && self.eat("=") {
                let r = self.import_equals(s, local, kind)?;
                return Ok(r);
            }
            specs.push(node!(self, ImportDefaultSpecifier, is, { local: local }));
            if !self.at("from") {
                self.expect(",")?;
            }
        }
        let ns = self.start();
        if self.eat("*") {
            self.expect("as")?;
            let local = self.ident()?;
            specs.push(node!(self, ImportNamespaceSpecifier, ns, { local: local }));
        } else if self.eat("{") {
            while !self.at("}") {
                let is = self.start();
                let ty = self.type_modifier();
                let plain = self.is_ident();
                let imported = self.module_name()?;
                let local = if self.eat("as") {
                    self.ident()?
                } else if plain {
                    imported
                } else {
                    return self.fail("This import needs a local name (`as name`)");
                };
                specs.push(node!(self, ImportSpecifier, is, {
                    imported: imported, local: local, importKind: Opt(ty.then_some("type")) }));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
        }
        self.expect("from")?;
        let source = self.string_lit()?;
        let attributes = self.attributes()?;
        self.semi()?;
        Ok(node!(self, ImportDeclaration, s, {
            importKind: Opt(self.ts.then_some(kind)), specifiers: specs, source: source, attributes: attributes }))
    }

    pub(super) fn import_equals(&mut self, s: u32, id: NodeId, kind: &'static str) -> R<NodeId> {
        let rs = self.start();
        let module = if self.at("require") && self.peek().0 == "(" {
            self.bump();
            self.bump();
            let e = self.string_lit()?;
            self.expect(")")?;
            node!(self, TSExternalModuleReference, rs, { expression: e })
        } else {
            self.entity_name()?
        };
        self.semi()?;
        Ok(node!(self, TSImportEqualsDeclaration, s, { importKind: kind, id: id, moduleReference: module }))
    }

    fn export(&mut self, s: u32, mut decorators: Vec<NodeId>) -> R<NodeId> {
        self.require_module(s);
        self.bump();
        if self.ts {
            if self.eat("=") {
                let e = self.expr()?;
                self.semi()?;
                return Ok(node!(self, TSExportAssignment, s, { expression: e }));
            }
            if self.at("as") && self.peek().0 == "namespace" {
                self.bump();
                self.bump();
                let id = self.ident()?;
                self.semi()?;
                return Ok(node!(self, TSNamespaceExportDeclaration, s, { id: id }));
            }
            if self.at("import") {
                self.bump();
                let kind = if self.at("type") && self.peek().0 != "=" {
                    self.bump();
                    "type"
                } else {
                    "value"
                };
                let id = self.ident()?;
                self.expect("=")?;
                let d = self.import_equals(s, id, kind)?;
                return Ok(node!(self, ExportNamedDeclaration, s, {
                    declaration: d, specifiers: Vec::<NodeId>::new(), source: None::<NodeId>, attributes: Vec::<NodeId>::new() }));
            }
        }
        if self.eat("default") {
            let ds = self.start();
            if self.at("@") {
                decorators = self.decorators()?;
            }
            let d = if self.at("function") {
                self.function(ds, false, true, true)?
            } else if self.at("async") && {
                let (n, t) = self.peek();
                n == "function" && !t.nl
            } {
                self.bump();
                self.function(ds, true, true, true)?
            } else if self.at("class") {
                self.class(ds, decorators, true, false, false)?
            } else if self.ts && self.at("abstract") && self.peek().0 == "class" {
                self.bump();
                self.class(ds, decorators, true, true, false)?
            } else if self.ts && self.at("interface") && self.peek().1.kind == Tk::Word {
                self.ts_declaration(ds, false)?.unwrap()
            } else {
                let e = self.assign()?;
                self.semi()?;
                e
            };
            return Ok(node!(self, ExportDefaultDeclaration, s, { declaration: d }));
        }
        let mut kind = "value";
        if self.ts && self.at("type") && matches!(self.peek().0, "{" | "*") {
            self.bump();
            kind = "type";
        }
        let kind = Opt(self.ts.then_some(kind));
        if self.eat("*") {
            let exported = if self.eat("as") { Some(self.module_name()?) } else { None };
            self.expect("from")?;
            let source = self.string_lit()?;
            let attributes = self.attributes()?;
            self.semi()?;
            return Ok(node!(self, ExportAllDeclaration, s, {
                exportKind: kind, exported: exported, source: source, attributes: attributes }));
        }
        if self.eat("{") {
            let mut specs = Vec::new();
            let mut needs_source = None;
            while !self.at("}") {
                let es = self.start();
                let ty = self.type_modifier();
                if !self.is_ident() && needs_source.is_none() {
                    needs_source = Some(Span::new(es, self.c.tok.end));
                }
                let local = self.module_name()?;
                let exported = if self.eat("as") { self.module_name()? } else { local };
                specs.push(node!(self, ExportSpecifier, es, {
                    local: local, exported: exported, exportKind: Opt(ty.then_some("type")) }));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
            let (mut source, mut attributes) = (None, Vec::new());
            if self.eat("from") {
                source = Some(self.string_lit()?);
                attributes = self.attributes()?;
            } else if let Some(sp) = needs_source {
                self.report(sp, "Only identifiers can be exported without `from`");
            }
            self.semi()?;
            return Ok(node!(self, ExportNamedDeclaration, s, {
                exportKind: kind, declaration: None::<NodeId>, specifiers: specs, source: source, attributes: attributes }));
        }
        let ds = self.start();
        let d = match self.text() {
            "class" => self.named_class(ds, decorators, false, false)?,
            "abstract" if self.ts && !decorators.is_empty() => {
                self.bump();
                self.named_class(ds, decorators, true, false)?
            }
            "@" => {
                let d = self.decorators()?;
                let is_abstract = self.ts && self.eat("abstract");
                self.named_class(ds, d, is_abstract, false)?
            }
            _ => self.statement()?,
        };
        if !matches!(
            self.c.ast.kind(d),
            K::ClassDeclaration
                | K::FunctionDeclaration
                | K::VariableDeclaration
                | K::TSDeclareFunction
                | K::TSInterfaceDeclaration
                | K::TSTypeAliasDeclaration
                | K::TSEnumDeclaration
                | K::TSModuleDeclaration
        ) {
            return Err(Box::new(Diagnostic { message: "Expected a declaration to export".into(), span: self.c.ast.span(d) }));
        }
        Ok(node!(self, ExportNamedDeclaration, s, {
            exportKind: kind, declaration: d, specifiers: Vec::<NodeId>::new(), source: None::<NodeId>, attributes: Vec::<NodeId>::new() }))
    }

    /// Statements of a TypeScript namespace body.
    pub(super) fn module_block(&mut self, declare: bool) -> R<NodeId> {
        let s = self.start();
        self.expect("{")?;
        let ambient = self.ambient || declare;
        let saved = std::mem::replace(&mut self.ambient, ambient);
        let body = self.nest(|p| Ok(p.statements(false)));
        self.ambient = saved;
        let body = body?;
        self.expect("}")?;
        Ok(node!(self, TSModuleBlock, s, { body: body }))
    }
}
