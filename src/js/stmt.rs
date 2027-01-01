use super::early::{modifier, Parent};
use super::*;
use crate::ast::{Field, NodeId, Opt, Raw};
use crate::kind::Kind as K;

impl<'a> Js<'a> {
    pub(super) fn program(&mut self) {
        self.advance();
        self.prologue = true;
        let body = self.statements(true);
        self.c.prev_end = self.c.src.len() as u32;
        let kind = if self.module { "module" } else { "script" };
        let root = node!(self, Program, 0, { body: body, sourceType: kind });
        self.c.ast.set_root(root);
    }

    /// Statements up to `}` or the end of input, resynchronising after errors.
    fn statements(&mut self, top: bool) -> Vec<NodeId> {
        // Errors recorded here are kept even in a function that is part of a guess, so they need their text.
        self.with_quiet(false, |p| p.statement_list(top))
    }

    fn statement_list(&mut self, top: bool) -> Vec<NodeId> {
        let mut v = self.c.ast.list();
        let mut directives = std::mem::take(&mut self.prologue);
        let mut ambient_reported = false;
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
            let (scope, labels) = (self.scope, self.labels.len());
            directives &= self.is(Tk::Str);
            self.top = top;
            match self.statement() {
                Ok(n) => {
                    if self.cover.len() > cover {
                        let (at, message) = self.cover[cover];
                        self.report(Span::new(at, at + 1), message);
                    }
                    if directives {
                        self.directive(n);
                    }
                    if self.ambient && self.ts && !top && !ambient_reported && !self.declares(n) {
                        ambient_reported = true;
                        let span = self.c.ast.span(n);
                        self.report(span, "Only declarations are allowed in a `declare` block");
                    }
                    v.push(n)
                }
                Err(e) => {
                    self.c.depth = depth;
                    self.scope = scope;
                    self.labels.truncate(labels);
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

    /// Whether a statement may appear in an ambient context. A stray `;` is common, and harmless.
    fn declares(&self, n: NodeId) -> bool {
        !matches!(
            self.c.ast.kind(n),
            K::ExpressionStatement
                | K::LabeledStatement
                | K::BlockStatement
                | K::IfStatement
                | K::ForStatement
                | K::ForInStatement
                | K::ForOfStatement
                | K::WhileStatement
                | K::DoWhileStatement
                | K::ReturnStatement
                | K::BreakStatement
                | K::ContinueStatement
                | K::ThrowStatement
                | K::TryStatement
                | K::SwitchStatement
                | K::WithStatement
                | K::DebuggerStatement
        )
    }

    fn directive(&mut self, n: NodeId) {
        let Some(e) = self.c.ast.raw_node(n, name!("expression")) else { return };
        if self.c.ast.kind(n) == K::ExpressionStatement && self.c.ast.kind(e) == K::Literal {
            let sp = self.c.ast.span(e);
            if sp.start == self.c.ast.span(n).start {
                let text = Span::new(sp.start + 1, sp.end - 1);
                self.c.ast.add(n, name!("directive"), Raw::Text(text));
                if self.c.slice(text.start, text.end) == "use strict" {
                    (self.scope.strict, self.scope.directive) = (true, true);
                }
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
                        t.as_bytes(),
                        b"const"
                            | b"let"
                            | b"var"
                            | b"function"
                            | b"class"
                            | b"if"
                            | b"for"
                            | b"while"
                            | b"return"
                            | b"import"
                            | b"export"
                            | b"try"
                            | b"switch"
                            | b"throw"
                            | b"interface"
                            | b"type"
                            | b"async"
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
        self.prologue = true;
        let r = self.block();
        self.prologue = false;
        self.ambient = ambient;
        r
    }

    fn statement(&mut self) -> R<NodeId> {
        self.nest(Self::statement_inner)
    }

    /// The body of `if`, a loop, a label and so on, which cannot be a declaration.
    pub(super) fn body(&mut self, parent: Parent) -> R<NodeId> {
        self.top = false;
        if self.at("let") && self.is_ident() {
            // On its own line, `let` is a variable's name here, unless `[` follows.
            let (n, t) = self.peek();
            if t.nl && n != "[" {
                let s = self.start();
                let e = self.expr()?;
                self.semi()?;
                return Ok(node!(self, ExpressionStatement, s, { expression: e }));
            }
        }
        let n = self.statement()?;
        let bad = match self.c.ast.kind(n) {
            K::ClassDeclaration => true,
            K::VariableDeclaration => !matches!(self.c.ast.raw(n, name!("kind")), Some(Raw::Static("var"))),
            // Outside strict mode, browsers allow plain functions after `if` and labels.
            K::FunctionDeclaration => {
                matches!(parent, Parent::Loop | Parent::With)
                    || (self.scope.strict && !self.ts)
                    || matches!(self.c.ast.raw(n, name!("async")), Some(Raw::Bool(true)))
                    || matches!(self.c.ast.raw(n, name!("generator")), Some(Raw::Bool(true)))
            }
            K::LabeledStatement if parent != Parent::Label => self.labels_function(n),
            _ => false,
        };
        if bad {
            let span = self.c.ast.span(n);
            self.report(span, "A declaration needs a block here");
        }
        Ok(n)
    }

    fn labels_function(&self, mut n: NodeId) -> bool {
        while self.c.ast.kind(n) == K::LabeledStatement {
            let Some(body) = self.c.ast.raw_node(n, name!("body")) else { return false };
            n = body;
        }
        self.c.ast.kind(n) == K::FunctionDeclaration
    }

    fn statement_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        let top = std::mem::take(&mut self.top);
        if !top && !self.ts && (self.at("export") || (self.at("import") && !matches!(self.peek().0, "(" | "."))) {
            return self.fail("`import` and `export` are only allowed at the top level");
        }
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
            match self.bytes() {
                b"var" | b"const" => {
                    if self.ts && self.at("const") && self.peek().0 == "enum" {
                        self.bump();
                        return self.ts_enum(s, true, false);
                    }
                    return self.var_statement(s, false);
                }
                b"let" | b"using" => {
                    let is_let = self.at("let");
                    let (n, t) = self.peek();
                    if (is_let && matches!(n, "[" | "{"))
                        || (matches!(t.kind, Tk::Word | Tk::Special)
                            && !matches!(n, "in" | "instanceof")
                            && (is_let || (n != "of" && !t.nl)))
                    {
                        return self.var_statement(s, false);
                    }
                }
                b"await" if self.in_async && self.peek().0 == "using" => {
                    let m = self.c.mark();
                    let start = self.bump();
                    let (_, t) = self.peek();
                    if matches!(t.kind, Tk::Word) && !t.nl {
                        self.check_suspend(Span::new(start.start, start.end));
                        self.bump();
                        let list = self.declarators()?;
                        self.initialised("using", &list);
                        self.semi()?;
                        return Ok(node!(self, VariableDeclaration, s, { declarations: list, kind: "await using" }));
                    }
                    self.c.reset(m);
                }
                b"function" => return self.function(s, false, true, false),
                b"async" => {
                    let (n, t) = self.peek();
                    if n == "function" && !t.nl {
                        self.bump();
                        return self.function(s, true, true, false);
                    }
                }
                b"class" => return self.named_class(s, Vec::new(), false, false),
                b"if" => {
                    self.bump();
                    let test = self.paren_expr()?;
                    let cons = self.body(Parent::If)?;
                    if self.ts && self.c.ast.kind(cons) == K::EmptyStatement {
                        let span = self.c.ast.span(cons);
                        self.report(span, "TypeScript does not allow an empty statement after `if`");
                    }
                    let alt = if self.eat("else") { Some(self.body(Parent::If)?) } else { None };
                    return Ok(node!(self, IfStatement, s, { test: test, consequent: cons, alternate: alt }));
                }
                b"for" => return self.for_statement(),
                b"while" => {
                    self.bump();
                    let test = self.paren_expr()?;
                    let body = self.loop_body(s)?;
                    return Ok(node!(self, WhileStatement, s, { test: test, body: body }));
                }
                b"do" => {
                    self.bump();
                    let body = self.loop_body(s)?;
                    self.expect("while")?;
                    let test = self.paren_expr()?;
                    self.eat(";");
                    return Ok(node!(self, DoWhileStatement, s, { body: body, test: test }));
                }
                b"return" => {
                    let t = self.bump();
                    // Node wraps scripts in a function.
                    if !self.scope.returns && (self.module || self.ts || self.scope.no_arguments) {
                        self.report(Span::new(t.start, t.end), "`return` can only be used in a function");
                    }
                    let arg = if self.ends_statement() { None } else { Some(self.expr()?) };
                    self.semi()?;
                    return Ok(node!(self, ReturnStatement, s, { argument: arg }));
                }
                b"break" | b"continue" => {
                    let brk = self.at("break");
                    self.bump();
                    let label = if self.ends_statement() { None } else { Some(self.ident()?) };
                    self.check_jump(Span::new(s, self.c.prev_end), brk, label);
                    self.semi()?;
                    return Ok(if brk {
                        node!(self, BreakStatement, s, { label: label })
                    } else {
                        node!(self, ContinueStatement, s, { label: label })
                    });
                }
                b"throw" => {
                    self.bump();
                    if self.c.tok.nl {
                        return self.fail("A line break is not allowed after `throw`");
                    }
                    let arg = self.expr()?;
                    self.semi()?;
                    return Ok(node!(self, ThrowStatement, s, { argument: arg }));
                }
                b"try" => return self.try_statement(),
                b"switch" => return self.switch_statement(),
                b"with" => {
                    let t = self.bump();
                    if self.scope.strict {
                        self.report(Span::new(t.start, t.end), "`with` cannot be used in strict mode");
                    }
                    let object = self.paren_expr()?;
                    let body = self.body(Parent::With)?;
                    return Ok(node!(self, WithStatement, s, { object: object, body: body }));
                }
                b"debugger" => {
                    self.bump();
                    self.semi()?;
                    return Ok(node!(self, DebuggerStatement, s, {}));
                }
                b"import" if !matches!(self.peek().0, "(" | ".") => return self.import(),
                b"export" => return self.export(s, Vec::new()),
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
            if self.find_label(label).is_some() {
                let span = self.c.ast.span(label);
                self.report(span, "Another label around this statement has the same name");
            }
            self.labels.push(Label { name: label, start: s, body: self.start(), is_loop: false });
            let body = self.body(Parent::Label)?;
            self.labels.pop();
            if self.ts && matches!(self.c.ast.kind(body), K::FunctionDeclaration | K::VariableDeclaration) {
                let span = self.c.ast.span(label);
                self.report(span, "TypeScript does not allow a label on a declaration");
            }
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
        if kind != "var" {
            self.not_let()?;
        }
        let list = self.declarators()?;
        if !self.ambient && !declare {
            self.initialised(kind, &list);
        } else {
            self.check_ambient_values(kind, &list);
        }
        self.semi()?;
        Ok(node!(self, VariableDeclaration, s, { declarations: list, kind: kind, declare: Opt(declare) }))
    }

    fn not_let(&self) -> R<()> {
        if self.at("let") {
            return self.fail("`let` cannot name a `let` or `const` variable");
        }
        Ok(())
    }

    pub(super) fn is_using(&self, n: NodeId) -> bool {
        self.c.ast.kind(n) == K::VariableDeclaration
            && matches!(self.c.ast.raw(n, name!("kind")), Some(Raw::Static("using" | "await using")))
    }

    /// `const` and destructuring need a value.
    fn initialised(&mut self, kind: &str, list: &[NodeId]) {
        for &d in list {
            let pattern = self.c.ast.raw_node(d, name!("id")).is_some_and(|i| self.c.ast.kind(i) != K::Identifier);
            if (matches!(kind, "const" | "using") || pattern) && self.c.ast.raw_node(d, name!("init")).is_none() {
                let sp = self.c.ast.span(d);
                self.report(
                    sp,
                    if pattern { "Destructuring needs a value" } else { "`const` and `using` declarations must be initialised" },
                );
            }
        }
    }

    fn declarators(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        loop {
            let s = self.start();
            let id = self.pattern()?;
            let mut definite = false;
            if self.ts && self.at("!") && !self.c.tok.nl {
                self.bump();
                definite = true;
            }
            self.annotate(id)?;
            let typed = !definite || self.has(id, name!("typeAnnotation"));
            let init = if self.eat("=") { Some(self.assign()?) } else { None };
            if definite && (init.is_some() || !typed) {
                self.report(Span::new(s, self.c.prev_end), "`!` needs a type and cannot go with a value");
            }
            v.push(node!(self, VariableDeclarator, s, { id: id, init: init, definite: Opt(definite) }));
            if !self.eat(",") {
                return Ok(v);
            }
        }
    }

    /// Whether the `of` after the current `let` is the name of a variable.
    fn declares_of(&mut self) -> bool {
        matches!(self.after_next().0, "of" | "in" | "=" | ";" | "," | ":")
    }

    fn for_statement(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let is_await = self.in_async && self.eat("await");
        self.expect("(")?;
        let is = self.start();
        let cover = self.cover.len();
        let mut init = None;
        let mut next = self.peek();
        let awaits = self.in_async && self.at("await") && next.0 == "using" && {
            let m = self.c.mark();
            self.bump();
            let (n, t) = self.peek();
            let r =
                matches!(t.kind, Tk::Word | Tk::Special) && !t.nl && !matches!(n, "in" | "instanceof") && (n != "of" || self.declares_of());
            self.c.reset(m);
            r
        };
        if awaits {
            let t = self.bump();
            self.check_suspend(Span::new(t.start, t.end));
            next = self.peek();
        }
        let is_decl = awaits
            || self.at_any(&["var", "const"])
            || (self.at("let")
                && (matches!(next.0, "[" | "{")
                    || (matches!(next.1.kind, Tk::Word | Tk::Special)
                        && (!matches!(next.0, "in" | "of") || (next.0 == "of" && self.declares_of())))))
            || (self.at("using") && next.1.kind == Tk::Word && !matches!(next.0, "of" | "in"));
        if !self.at(";") {
            let saved = std::mem::replace(&mut self.no_in, true);
            let r = if is_decl {
                let kind = if awaits { "await using" } else { Self::static_text(self.text()) };
                self.bump();
                if kind != "var" {
                    self.not_let()?;
                }
                self.declarators().map(|l| node!(self, VariableDeclaration, is, { declarations: l, kind: kind }))
            } else if self.at("let") && next.0 == "of" {
                self.fail("A `for`-`of` loop cannot start with `let`")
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
            if is_await && !of {
                return self.fail("`for await` needs `of`");
            }
            if of || self.at("in") {
                if !is_decl {
                    self.cover.truncate(cover);
                    self.to_pattern(left)?;
                } else {
                    let list = self.c.ast.raw_list(left, name!("declarations"));
                    if !of && matches!(self.c.ast.raw(left, name!("kind")), Some(Raw::Static("using" | "await using"))) {
                        let span = self.c.ast.span(left);
                        self.report(span, "A `for`-`in` loop cannot declare a `using` variable");
                    }
                    if list.len() != 1 {
                        return self.fail("Only one variable can be declared in this loop");
                    }
                    // `for (var a = 1 in b)` is allowed outside strict mode, for old websites.
                    let plain = self.c.ast.raw_node(list[0], name!("id")).is_some_and(|i| self.c.ast.kind(i) == K::Identifier);
                    let old = !of && !self.module && plain && matches!(self.c.ast.raw(left, name!("kind")), Some(Raw::Static("var")));
                    if !old && self.c.ast.raw_node(list[0], name!("init")).is_some() {
                        let span = self.c.ast.span(list[0]);
                        self.report(span, "The variable of this loop cannot have an initial value");
                    }
                }
                self.bump();
                let right = if of { self.assign()? } else { self.expr()? };
                self.expect(")")?;
                let body = self.loop_body(s)?;
                return Ok(if of {
                    node!(self, ForOfStatement, s, { await: is_await, left: left, right: right, body: body })
                } else {
                    node!(self, ForInStatement, s, { left: left, right: right, body: body })
                });
            }
        }
        if is_await {
            return self.fail("`for await` needs `of`");
        }
        if let (true, Some(d)) = (is_decl, init) {
            let list = self.c.ast.raw_list(d, name!("declarations"));
            let constant = matches!(self.c.ast.raw(d, name!("kind")), Some(Raw::Static("const" | "using" | "await using")));
            self.initialised(if constant { "const" } else { "" }, &list);
        }
        self.expect(";")?;
        let test = if self.at(";") { None } else { Some(self.expr()?) };
        self.expect(";")?;
        let update = if self.at(")") { None } else { Some(self.expr()?) };
        self.expect(")")?;
        let body = self.loop_body(s)?;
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
                self.check_catch_type(p);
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

    /// The type of a caught value can only be `any`, `unknown` or a name for one of these.
    fn check_catch_type(&mut self, param: NodeId) {
        let Some(a) = self.c.ast.raw_node(param, name!("typeAnnotation")) else { return };
        let Some(ty) = self.c.ast.raw_node(a, name!("typeAnnotation")) else { return };
        let keyword = matches!(
            self.c.ast.kind(ty),
            K::TSStringKeyword
                | K::TSNumberKeyword
                | K::TSBooleanKeyword
                | K::TSBigIntKeyword
                | K::TSSymbolKeyword
                | K::TSObjectKeyword
                | K::TSVoidKeyword
                | K::TSNullKeyword
                | K::TSUndefinedKeyword
                | K::TSNeverKeyword
        );
        if keyword {
            let span = self.c.ast.span(ty);
            self.report(span, "A caught value can only have the type `any` or `unknown`");
        }
    }

    fn switch_statement(&mut self) -> R<NodeId> {
        let saved = self.scope;
        let r = self.switch_inner();
        self.scope = saved;
        r
    }

    fn switch_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let disc = self.paren_expr()?;
        self.expect("{")?;
        self.scope.breakable = true;
        let mut cases = self.c.ast.list();
        let mut default = false;
        while !self.at("}") {
            let cs = self.start();
            let test = if self.at("default") {
                if std::mem::replace(&mut default, true) {
                    let span = Span::new(cs, self.c.tok.end);
                    self.report(span, "A `switch` can only have one `default`");
                }
                self.bump();
                None
            } else {
                self.expect("case")?;
                Some(self.expr()?)
            };
            self.expect(":")?;
            let mut body = self.c.ast.list();
            while !self.at_any(&["case", "default", "}"]) {
                let n = self.statement()?;
                if self.is_using(n) {
                    let span = self.c.ast.span(n);
                    self.report(span, "A `using` declaration needs a block here");
                }
                body.push(n);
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
                if self.at("...") {
                    v.push(Some(self.rest_pattern()?));
                    break;
                }
                v.push(Some(self.pattern_default()?));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("]")?;
            return Ok(node!(self, ArrayPattern, s, { elements: v }));
        }
        if self.eat("{") {
            let mut v = self.c.ast.list();
            while !self.at("}") {
                if self.at("...") {
                    if matches!(self.peek().0, "{" | "[") {
                        return self.fail("The rest of an object can only go into a plain variable");
                    }
                    v.push(self.rest_pattern()?);
                    break;
                } else {
                    let ps = self.start();
                    let simple = self.is_ident();
                    let name = self.c.tok;
                    let (key, computed) = self.prop_key()?;
                    let (shorthand, value) = if self.eat(":") {
                        (false, self.pattern_default()?)
                    } else if !simple {
                        return self.unexpected();
                    } else if self.at("=") {
                        self.check_name(name);
                        self.check_target(key);
                        self.bump();
                        let right = self.bracketed(Self::assign)?;
                        (true, node!(self, AssignmentPattern, ps, { left: key, right: right }))
                    } else {
                        self.check_name(name);
                        self.check_target(key);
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
        let id = self.ident()?;
        self.check_target(id);
        Ok(id)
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
        let no_suspend = std::mem::replace(&mut self.scope.no_suspend, true);
        let mut v = self.c.ast.list();
        while !self.at(")") {
            let p = self.param()?;
            v.push(p);
            // `.d.ts` files may have a trailing comma here.
            if self.c.ast.kind(p) == K::RestElement && !self.ambient {
                break;
            }
            if !self.eat(",") {
                break;
            }
        }
        self.scope.no_suspend = no_suspend;
        self.expect(")")?;
        if self.ts && v.len() > 1 {
            self.check_optional(&v);
        }
        Ok(v)
    }

    fn param(&mut self) -> R<NodeId> {
        let s = self.start();
        let decorators = if self.at("@") { self.decorators()? } else { Vec::new() };
        let (mut access, mut readonly, mut over, mut seen) = (None, false, false, 0);
        while self.ts && self.at_any(&["public", "private", "protected", "readonly", "override"]) {
            let (n, t) = self.peek();
            if !(matches!(t.kind, Tk::Word | Tk::Special) || matches!(n, "{" | "[")) {
                break;
            }
            match self.text() {
                "readonly" => {
                    self.check_modifier(&mut seen, modifier::READONLY);
                    readonly = true;
                }
                "override" => {
                    self.check_modifier(&mut seen, modifier::OVERRIDE);
                    over = true;
                }
                t => {
                    self.check_modifier(&mut seen, modifier::ACCESS);
                    access = Some(Self::static_text(t));
                }
            }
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
        let optional = self.ts && self.eat("?");
        if optional {
            self.c.ast.add(id, name!("optional"), Raw::Bool(true));
            self.c.ast.set_span(id, Span::new(ps, self.c.prev_end));
        }
        self.annotate(id)?;
        let mut n = id;
        let rest = self.c.ast.kind(id) == K::RestElement;
        if optional && (rest || self.at("=")) {
            self.report(Span::new(ps, self.c.prev_end), "This parameter is already optional, so it cannot have a `?`");
        }
        if !rest && self.eat("=") {
            let right = self.bracketed(Self::assign)?;
            n = node!(self, AssignmentPattern, ps, { left: id, right: right });
        }
        if seen != 0 {
            if matches!(self.c.ast.kind(id), K::ObjectPattern | K::ArrayPattern) {
                self.report(Span::new(s, self.c.prev_end), "A parameter with a modifier needs a plain name");
            }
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
        if let Some(id) = id {
            self.check_target(id);
        }
        let tp = self.type_params()?;
        let scope = Scope { new_target: true, super_property: false, super_call: false, no_arguments: false, ..self.scope };
        let (params, ret, body) = self.fn_rest(is_async, is_gen, decl, scope, id)?;
        self.check_generator(s, is_gen && body.is_none());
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

    /// Parameters, return type and body, with `scope` saying what the function may contain.
    #[allow(clippy::type_complexity)]
    fn fn_rest(
        &mut self,
        is_async: bool,
        is_gen: bool,
        bodiless: bool,
        scope: Scope,
        name: Option<NodeId>,
    ) -> R<(Vec<NodeId>, Option<NodeId>, Option<NodeId>)> {
        self.in_function(is_async, is_gen, |p| {
            p.scope = scope.function(p.labels.len());
            let params = p.params()?;
            let ret = if p.ts && p.at(":") { Some(p.return_annotation()?) } else { None };
            if bodiless && p.ts && !p.at("{") {
                p.semi()?;
                return Ok((params, ret, None));
            }
            let body = p.fn_block()?;
            p.check_directive(name, &params, scope.strict);
            Ok((params, ret, Some(body)))
        })
    }

    /// Parameters and body of an object-literal method.
    pub(super) fn method_fn(&mut self, is_async: bool, is_gen: bool) -> R<NodeId> {
        self.method_value(is_async, is_gen, false, false)
    }

    fn method_value(&mut self, is_async: bool, is_gen: bool, bodiless: bool, super_call: bool) -> R<NodeId> {
        let s = self.start();
        let tp = self.type_params()?;
        let scope = Scope { new_target: true, super_property: true, super_call, no_arguments: false, ..self.scope };
        let (params, ret, body) = self.fn_rest(is_async, is_gen, bodiless, scope, None)?;
        self.check_generator(s, is_gen && body.is_none());
        Ok(match body {
            Some(b) => node!(self, FunctionExpression, s, {
                id: None::<NodeId>, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: b }),
            None => node!(self, TSEmptyBodyFunctionExpression, s, {
                id: None::<NodeId>, expression: false, generator: is_gen, async: is_async,
                typeParameters: Opt(tp), params: params, returnType: Opt(ret), body: None::<NodeId> }),
        })
    }

    fn check_generator(&mut self, s: u32, bodiless: bool) {
        if bodiless {
            self.report(Span::new(s, self.c.prev_end), "A generator needs a body");
        }
    }

    /// Getters take nothing and setters one value.
    pub(super) fn accessor_params(&mut self, kind: &str, function: NodeId) -> R<()> {
        let list = self.c.ast.raw_list(function, name!("params"));
        let ok = match kind {
            "get" => list.is_empty(),
            "set" => list.len() == 1 && self.c.ast.kind(list[0]) != K::RestElement,
            _ => true,
        };
        if !ok {
            let span = self.c.ast.span(function);
            self.report(span, if kind == "get" { "A getter has no parameters" } else { "A setter has exactly one parameter" });
        } else if self.ts && matches!(kind, "get" | "set" | "constructor") {
            let set = kind == "set";
            let message = if self.has(function, name!("typeParameters")) {
                "This cannot have type parameters"
            } else if kind != "get" && self.has(function, name!("returnType")) {
                "This cannot have a return type"
            } else if set && self.has(list[0], name!("optional")) {
                "The parameter of a setter cannot be optional"
            } else {
                return Ok(());
            };
            let span = self.c.ast.span(function);
            self.report(span, message);
        }
        Ok(())
    }

    // ---- classes -----------------------------------------------------------

    pub(super) fn decorators(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        while self.at("@") {
            let s = self.start();
            self.bump();
            let saved = std::mem::replace(&mut self.no_type_args, true);
            let e = self.lhs();
            self.no_type_args = saved;
            let e = e?;
            if self.c.ast.span(e).start == s + 1 && !self.is_decorator(e) {
                return Err(Box::new(Diagnostic {
                    message: "This decorator needs parentheses around its expression".into(),
                    span: self.c.ast.span(e),
                }));
            }
            v.push(node!(self, Decorator, s, { expression: e }));
        }
        Ok(v)
    }

    /// `a.b.c` or `a.b.c(...)`.
    fn is_decorator(&self, e: NodeId) -> bool {
        let child = |n: NodeId, f: Field| self.c.ast.raw_node(n, f);
        let mut n = match self.c.ast.kind(e) {
            K::CallExpression => child(e, name!("callee")),
            _ => Some(e),
        };
        while let Some(x) = n {
            n = match self.c.ast.kind(x) {
                K::Identifier => return true,
                K::MemberExpression if matches!(self.c.ast.raw(x, name!("computed")), Some(Raw::Bool(false))) => child(x, name!("object")),
                K::TSNonNullExpression | K::TSInstantiationExpression => child(x, name!("expression")),
                _ => return false,
            };
        }
        false
    }

    /// Only `export default` may leave out a class declaration's name.
    pub(super) fn named_class(&mut self, s: u32, decorators: Vec<NodeId>, is_abstract: bool, declare: bool) -> R<NodeId> {
        let c = self.class(s, decorators, true, is_abstract, declare)?;
        if self.c.ast.raw_node(c, name!("id")).is_none() {
            return Err(Box::new(Diagnostic { message: "Class declarations need a name".into(), span: self.c.ast.span(c) }));
        }
        Ok(c)
    }

    pub(super) fn class(&mut self, s: u32, decorators: Vec<NodeId>, decl: bool, is_abstract: bool, declare: bool) -> R<NodeId> {
        let saved = self.scope;
        self.scope.strict = true;
        let r = self.class_inner(s, decorators, decl, is_abstract, declare);
        self.scope = saved;
        r
    }

    fn class_inner(&mut self, s: u32, decorators: Vec<NodeId>, decl: bool, is_abstract: bool, declare: bool) -> R<NodeId> {
        self.expect("class")?;
        let id = if self.is_ident() && !(self.ts && self.at("implements")) { Some(self.ident()?) } else { None };
        if let Some(id) = id {
            self.check_target(id);
        }
        let tp = self.type_params()?;
        let (mut sup, mut sup_args) = (None, None);
        if self.eat("extends") {
            let saved = std::mem::replace(&mut self.no_type_args, false);
            let e = self.lhs();
            self.no_type_args = saved;
            let mut e = e?;
            if self.c.ast.kind(e) == K::TSInstantiationExpression {
                sup_args = self.c.ast.raw_node(e, name!("typeArguments"));
                e = self.c.ast.raw_node(e, name!("expression")).unwrap();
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
        self.scope.derived = sup.is_some();
        self.scope.abstract_class = is_abstract;
        let members = self.bracketed(|p| {
            let (scope, labels) = (p.scope, p.labels.len());
            let mut v = p.c.ast.list();
            while !p.at("}") && !p.is(Tk::Eof) {
                if p.eat(";") {
                    continue;
                }
                let ms = p.start();
                match p.with_quiet(false, Self::member) {
                    Ok(m) => v.push(m),
                    Err(e) => {
                        p.scope = scope;
                        p.labels.truncate(labels);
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
        // TypeScript's overloads have several constructors.
        if !self.ts {
            let is_constructor = |n: &&NodeId| matches!(self.c.ast.raw(**n, name!("kind")), Some(Raw::Static("constructor")));
            if let Some(&second) = members.iter().filter(is_constructor).nth(1) {
                let span = self.c.ast.span(second);
                self.report(span, "A class can only have one constructor");
            }
        }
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
        let (mut access, mut seen) = (None, 0);
        while self.is(Tk::Word) {
            let t = self.text();
            match t.as_bytes() {
                b"static" => {
                    if !is_static && self.peek().0 == "{" {
                        self.bump();
                        self.bump();
                        let body = self.in_function(true, false, |p| {
                            p.scope = Scope { no_suspend: true, ..p.scope.initializer() };
                            Ok(p.statements(false))
                        })?;
                        self.expect("}")?;
                        self.check_decorators(&decorators, true);
                        return Ok(node!(self, StaticBlock, s, { body: body }));
                    }
                    if is_static || !self.is_modifier(false) {
                        break;
                    }
                    is_static = true;
                }
                b"accessor" if self.is_modifier(true) => accessor = true,
                b"public" | b"private" | b"protected" if self.ts && self.is_modifier(true) => access = Some(Self::static_text(t)),
                b"abstract" if self.ts && self.is_modifier(true) => is_abstract = true,
                b"readonly" if self.ts && self.is_modifier(true) => readonly = true,
                b"override" if self.ts && self.is_modifier(true) => over = true,
                b"declare" if self.ts && self.is_modifier(true) => declare = true,
                _ => break,
            }
            let new = match t.as_bytes() {
                b"static" => modifier::STATIC,
                b"accessor" => modifier::ACCESSOR,
                b"abstract" => modifier::ABSTRACT,
                b"readonly" => modifier::READONLY,
                b"override" => modifier::OVERRIDE,
                b"declare" => modifier::DECLARE,
                _ => modifier::ACCESS,
            };
            self.check_modifier(&mut seen, new);
            self.bump();
        }
        if is_abstract && (!self.scope.abstract_class || access == Some("private")) {
            let message = if access == Some("private") {
                "Abstract members cannot be private"
            } else {
                "Only abstract classes can have abstract members"
            };
            self.report(Span::new(s, self.c.prev_end), message);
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
        let ctor = !is_static && matches!(self.bytes(), b"constructor" | b"\"constructor\"" | b"'constructor'");
        let reserved = self.at("#constructor") || (self.is(Tk::Special) && self.text() == "#constructor");
        if reserved || (is_static && matches!(self.bytes(), b"prototype" | b"\"prototype\"" | b"'prototype'")) {
            return self.fail(format!("A class member cannot be named {}", self.found()));
        }
        if ctor && (is_async || is_gen || kind != "method") {
            return self.fail("A constructor cannot be a getter, setter, generator or `async`");
        }
        let (key, computed) = self.prop_key()?;
        let optional = self.ts && self.eat("?");
        if self.at("(") || (self.ts && self.at("<")) {
            if ctor {
                kind = "constructor";
            }
            let value = self.method_value(is_async, is_gen, true, ctor && self.scope.derived)?;
            self.accessor_params(kind, value)?;
            self.check_decorators(&decorators, ctor);
            if readonly {
                self.report(Span::new(s, self.c.prev_end), "Methods cannot be `readonly`");
            }
            if is_abstract && self.c.ast.kind(value) == K::FunctionExpression {
                self.report(Span::new(s, self.c.prev_end), "Abstract methods have no body");
            }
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
        if ctor {
            return Err(Box::new(Diagnostic { message: "A field cannot be named `constructor`".into(), span: self.c.ast.span(key) }));
        }
        let definite = self.ts && !self.c.tok.nl && self.eat("!");
        let ty = if self.ts && self.at(":") { Some(self.type_annotation()?) } else { None };
        // Initialisers behave like methods: `await` is not allowed in them.
        let value = if self.eat("=") {
            Some(self.in_function(false, false, |p| {
                p.scope = p.scope.initializer();
                p.assign()
            })?)
        } else {
            None
        };
        if definite && (value.is_some() || ty.is_none()) {
            self.report(Span::new(s, self.c.prev_end), "`!` needs a type and cannot go with a value");
        }
        if is_abstract && value.is_some() {
            self.report(Span::new(s, self.c.prev_end), "Abstract fields have no value");
        }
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

    /// Constructors and static blocks cannot be decorated.
    fn check_decorators(&mut self, decorators: &[NodeId], forbidden: bool) {
        if let (Some(&d), true) = (decorators.first(), forbidden) {
            let span = self.c.ast.span(d);
            self.report(span, "Decorators are not allowed here");
        }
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
        let mut v = self.c.ast.list();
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

    fn check_import(&mut self, local: NodeId) {
        if !self.ts {
            self.check_target(local);
        }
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
        let phase = if kind == "value" { self.import_phase() } else { None };
        let mut specs = self.c.ast.list();
        if self.is_ident() {
            let is = self.start();
            let local = self.ident()?;
            if self.ts && self.eat("=") {
                let r = self.import_equals(s, local, kind)?;
                return Ok(r);
            }
            self.check_import(local);
            specs.push(node!(self, ImportDefaultSpecifier, is, { local: local }));
            if !self.at("from") && phase.is_none() {
                self.expect(",")?;
                if !self.at_any(&["{", "*"]) {
                    return self.fail(format!("Expected `{{` or `*` but found {}", self.found()));
                }
                if kind == "type" {
                    self.report(Span::new(s, self.c.prev_end), "`import type` takes a default import or named ones, not both");
                }
            }
        }
        let ns = self.start();
        if self.eat("*") {
            self.expect("as")?;
            let local = self.ident()?;
            self.check_import(local);
            specs.push(node!(self, ImportNamespaceSpecifier, ns, { local: local }));
        } else if self.eat("{") {
            while !self.at("}") {
                let is = self.start();
                let ty = self.type_modifier();
                let plain = self.is_ident();
                let name = self.c.tok;
                let imported = self.module_name()?;
                let local = if self.eat("as") {
                    self.ident()?
                } else if plain {
                    self.check_name(name);
                    imported
                } else {
                    return self.fail("This import needs a local name (`as name`)");
                };
                self.check_import(local);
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
            importKind: Opt(self.ts.then_some(kind)), phase: Opt(phase), specifiers: specs, source: source, attributes: attributes }))
    }

    /// Consumes the `defer` of `import defer * as a` or the `source` of `import source a`. Both can also be plain names.
    fn import_phase(&mut self) -> Option<&'static str> {
        if !self.at_any(&["defer", "source"]) {
            return None;
        }
        let (next, t) = self.peek();
        let phase = if self.at("defer") {
            (next == "*").then_some("defer")
        } else {
            // `import source from from "a"` has the phase, `import source from "a"` does not.
            let name = matches!(t.kind, Tk::Word | Tk::Special) && (next != "from" || self.after_next().0 == "from");
            name.then_some("source")
        };
        if phase.is_some() {
            self.bump();
        }
        phase
    }

    /// The second token after the current one.
    fn after_next(&mut self) -> (&'a str, Token) {
        let m = self.c.mark();
        self.bump();
        let r = self.peek();
        self.c.reset(m);
        r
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
            if !self.is_ident() {
                return self.fail(format!("Expected a name but found {}", self.found()));
            }
            self.entity_name()?
        };
        if kind == "type" && self.c.ast.kind(module) != K::TSExternalModuleReference {
            self.report(Span::new(s, self.c.prev_end), "`import type a =` needs a `require`");
        }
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
            let mut specs = self.c.ast.list();
            let mut needs_source = None;
            while !self.at("}") {
                let es = self.start();
                let ty = self.type_modifier();
                if (!self.is_ident() || (!self.ts && self.is_strict_word(self.c.tok))) && needs_source.is_none() {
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
            let (mut source, mut attributes) = (None, self.c.ast.list());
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
        let d = match self.bytes() {
            b"class" => self.named_class(ds, decorators, false, false)?,
            b"abstract" if self.ts && !decorators.is_empty() => {
                self.bump();
                self.named_class(ds, decorators, true, false)?
            }
            b"@" => {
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
        if self.is_using(d) {
            let span = self.c.ast.span(d);
            self.report(span, "`using` variables cannot be exported");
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
