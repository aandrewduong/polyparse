use super::*;
use crate::ast::{NodeId, Opt, Raw};
use crate::kind::Kind as K;

impl<'a> Js<'a> {
    // ---- declarations --------------------------------------------------------

    /// A TypeScript-only declaration, if the current word starts one.
    pub(super) fn ts_declaration(&mut self, s: u32, declare: bool) -> R<Option<NodeId>> {
        let t = self.text();
        if !matches!(t.as_bytes(), b"interface" | b"type" | b"enum" | b"declare" | b"namespace" | b"module" | b"abstract" | b"global") {
            return Ok(None);
        }
        if t == "enum" {
            return self.ts_enum(s, false, declare).map(Some);
        }
        let (n, nt) = self.peek();
        let word = matches!(nt.kind, Tk::Word | Tk::Special);
        let ok = !nt.nl
            && match t.as_bytes() {
                b"module" => word || nt.kind == Tk::Str,
                b"global" => n == "{",
                b"type" | b"namespace" | b"interface" => word,
                _ => word,
            };
        if !ok {
            return Ok(None);
        }
        Ok(Some(match t.as_bytes() {
            b"interface" => {
                self.bump();
                let id = self.ident()?;
                let tp = self.type_param_list(true)?;
                let ext = if self.eat("extends") { self.heritage(true)? } else { Vec::new() };
                let bs = self.start();
                let members = self.type_members()?;
                let body = node!(self, TSInterfaceBody, bs, { body: members });
                node!(self, TSInterfaceDeclaration, s, {
                    declare: Opt(declare), id: id, typeParameters: Opt(tp), extends: ext, body: body })
            }
            b"type" => {
                self.bump();
                let id = self.ident()?;
                let tp = self.type_param_list(true)?;
                self.expect("=")?;
                let ty = self.ty()?;
                self.semi()?;
                node!(self, TSTypeAliasDeclaration, s, {
                    declare: Opt(declare), id: id, typeParameters: Opt(tp), typeAnnotation: ty })
            }
            b"abstract" => {
                if n != "class" {
                    return Ok(None);
                }
                self.bump();
                self.named_class(s, Vec::new(), true, declare)?
            }
            b"declare" => {
                if !matches!(
                    n,
                    "var"
                        | "let"
                        | "const"
                        | "function"
                        | "class"
                        | "interface"
                        | "type"
                        | "enum"
                        | "namespace"
                        | "module"
                        | "global"
                        | "abstract"
                        | "async"
                ) {
                    return Ok(None);
                }
                self.bump();
                // Nothing here runs, so strict mode does not matter.
                let strict = std::mem::replace(&mut self.scope.strict, false);
                let declaration = match n {
                    "const" if self.peek().0 == "enum" => {
                        self.bump();
                        self.ts_enum(s, true, true)?
                    }
                    "var" | "let" | "const" => self.var_statement(s, true)?,
                    "function" => {
                        let f = self.function(s, false, true, false)?;
                        self.c.ast.add(f, name!("declare"), Raw::Bool(true));
                        f
                    }
                    "class" => self.named_class(s, Vec::new(), false, true)?,
                    _ => match self.ts_declaration(s, true)? {
                        Some(d) => d,
                        None => return self.unexpected(),
                    },
                };
                self.scope.strict = strict;
                declaration
            }
            _ => {
                let kind = match t.as_bytes() {
                    b"module" => "module",
                    b"global" => "global",
                    _ => "namespace",
                };
                if t != "global" {
                    self.bump();
                }
                let id = if self.is(Tk::Str) {
                    self.string_lit()?
                } else {
                    let is = self.start();
                    self.check_name(self.c.tok);
                    let mut id = self.name()?;
                    while self.eat(".") {
                        let right = self.name()?;
                        id = node!(self, TSQualifiedName, is, { left: id, right: right });
                    }
                    id
                };
                if !declare && !self.ambient && self.c.ast.kind(id) == K::Literal {
                    let span = self.c.ast.span(id);
                    self.report(span, "Only a `declare module` can have a quoted name");
                }
                let body = if self.at("{") {
                    Some(self.module_block(declare)?)
                } else {
                    // Only `declare module "name";` can do without a body.
                    if self.c.ast.kind(id) != K::Literal {
                        return self.fail(format!("Expected `{{` but found {}", self.found()));
                    }
                    self.semi()?;
                    None
                };
                node!(self, TSModuleDeclaration, s, { declare: Opt(declare), kind: kind, id: id, body: Opt(body) })
            }
        }))
    }

    pub(super) fn ts_enum(&mut self, s: u32, is_const: bool, declare: bool) -> R<NodeId> {
        self.expect("enum")?;
        let id = self.ident()?;
        let bs = self.start();
        self.expect("{")?;
        let mut v = self.c.ast.list();
        while !self.at("}") {
            let ms = self.start();
            let (key, computed) = self.prop_key()?;
            if computed && !matches!(self.c.ast.kind(key), K::Literal | K::TemplateLiteral) {
                self.report(Span::new(ms, self.c.prev_end), "The names in an enum cannot be computed");
            }
            let init = if self.eat("=") { Some(self.assign()?) } else { None };
            v.push(node!(self, TSEnumMember, ms, { id: key, computed: computed, initializer: Opt(init) }));
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        let body = node!(self, TSEnumBody, bs, { members: v });
        Ok(node!(self, TSEnumDeclaration, s, { const: is_const, declare: Opt(declare), id: id, body: body }))
    }

    /// Comma-separated `Base<Args>` entries.
    pub(super) fn heritage(&mut self, interface: bool) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        loop {
            let s = self.start();
            let mut e = self.name()?;
            while self.eat(".") {
                let p = self.name()?;
                e = node!(self, MemberExpression, s, { object: e, property: p, computed: false, optional: false });
            }
            let ta = if self.at_lt() { Some(self.type_args()?) } else { None };
            v.push(if interface {
                node!(self, TSInterfaceHeritage, s, { expression: e, typeArguments: Opt(ta) })
            } else {
                node!(self, TSClassImplements, s, { expression: e, typeArguments: Opt(ta) })
            });
            if !self.eat(",") {
                return Ok(v);
            }
        }
    }

    // ---- type parameters and arguments ---------------------------------------

    pub(super) fn type_params(&mut self) -> R<Option<NodeId>> {
        self.type_param_list(false)
    }

    /// `tsc` lets interfaces and type aliases have `<>`.
    fn type_param_list(&mut self, empty: bool) -> R<Option<NodeId>> {
        if !self.ts || !self.at("<") {
            return Ok(None);
        }
        let s = self.start();
        self.bump();
        let mut v = self.c.ast.list();
        while !self.at_gt() {
            let ps = self.start();
            let (mut is_const, mut is_in, mut is_out) = (false, false, false);
            loop {
                let (n, t) = self.peek();
                let follows = matches!(t.kind, Tk::Word | Tk::Special) && n != "extends";
                if self.at("const") {
                    is_const = true;
                } else if self.at("in") {
                    is_in = true;
                } else if self.at("out") && follows {
                    is_out = true;
                } else {
                    break;
                }
                self.bump();
            }
            let name = self.ident()?;
            let constraint = if self.eat("extends") { Some(self.ty()?) } else { None };
            let default = if self.eat("=") { Some(self.ty()?) } else { None };
            v.push(node!(self, TSTypeParameter, ps, {
                name: name, constraint: Opt(constraint), default: Opt(default), const: Opt(is_const), in: Opt(is_in), out: Opt(is_out) }));
            if !self.eat(",") {
                break;
            }
        }
        if v.is_empty() && !empty {
            return self.fail("Type parameter list cannot be empty");
        }
        self.expect_gt()?;
        Ok(Some(node!(self, TSTypeParameterDeclaration, s, { params: v })))
    }

    pub(super) fn type_args(&mut self) -> R<NodeId> {
        let s = self.start();
        self.at_lt();
        self.expect("<")?;
        let mut v = self.c.ast.list();
        while !self.at_gt() {
            v.push(self.fresh_ty()?);
            let comma = self.start();
            if !self.eat(",") {
                break;
            }
            if self.at_gt() {
                self.report(Span::new(comma, comma + 1), "Type arguments cannot end with a comma");
            }
        }
        if v.is_empty() {
            return self.fail("Type argument list cannot be empty");
        }
        if !self.at_gt() {
            return self.fail(format!("Expected `>` but found {}", self.found()));
        }
        // Leave `>=`, `>>` etc. split so that callers see what really follows.
        self.bump();
        Ok(node!(self, TSTypeParameterInstantiation, s, { params: v }))
    }

    // ---- annotations ------------------------------------------------------------

    pub(super) fn type_annotation(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect(":")?;
        let ty = self.ty()?;
        Ok(node!(self, TSTypeAnnotation, s, { typeAnnotation: ty }))
    }

    pub(super) fn return_annotation(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let ty = self.return_type()?;
        Ok(node!(self, TSTypeAnnotation, s, { typeAnnotation: ty }))
    }

    /// A type or a predicate (`x is T`, `asserts x`).
    fn return_type(&mut self) -> R<NodeId> {
        let s = self.start();
        let (n, t) = self.peek();
        let asserts = self.at("asserts") && t.kind == Tk::Word && !t.nl && n != "is";
        let is_pred = !asserts && self.is_name() && n == "is" && !t.nl;
        if !asserts && !is_pred {
            return self.ty();
        }
        if asserts {
            self.bump();
        }
        let ps = self.start();
        let name = if self.eat("this") { node!(self, TSThisType, ps, {}) } else { self.name()? };
        let ty = if self.at("is") {
            self.bump();
            let ts = self.start();
            let ty = self.ty()?;
            Some(node!(self, TSTypeAnnotation, ts, { typeAnnotation: ty }))
        } else {
            None
        };
        Ok(node!(self, TSTypePredicate, s, { asserts: asserts, parameterName: name, typeAnnotation: ty }))
    }

    // ---- types ------------------------------------------------------------------

    /// A type in a bracketed position, where conditional types are allowed again.
    fn fresh_ty(&mut self) -> R<NodeId> {
        let saved = std::mem::replace(&mut self.no_cond_type, false);
        let r = self.ty();
        self.no_cond_type = saved;
        r
    }

    pub(super) fn ty(&mut self) -> R<NodeId> {
        self.nest(Self::ty_inner)
    }

    fn ty_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        if let Some(f) = self.function_type()? {
            return Ok(f);
        }
        let check = self.union()?;
        if self.no_cond_type || self.c.tok.nl || !self.at("extends") {
            return Ok(check);
        }
        self.bump();
        let saved = (self.no_cond_type, self.can_infer);
        (self.no_cond_type, self.can_infer) = (true, true);
        let ext = self.ty();
        (self.no_cond_type, self.can_infer) = saved;
        let ext = ext?;
        self.expect("?")?;
        let yes = self.fresh_ty()?;
        self.expect(":")?;
        let no = self.fresh_ty()?;
        Ok(node!(self, TSConditionalType, s, { checkType: check, extendsType: ext, trueType: yes, falseType: no }))
    }

    fn function_type(&mut self) -> R<Option<NodeId>> {
        let s = self.start();
        let is_abstract = self.at("abstract") && self.peek().0 == "new";
        if is_abstract {
            self.bump();
        }
        let ctor = self.at("new");
        if ctor {
            self.bump();
        } else if self.at("(") {
            // Only look for `=>` when the contents can be a parameter list.
            let (n, t) = self.peek();
            if !(matches!(n, ")" | "..." | "{" | "[" | "@") || matches!(t.kind, Tk::Word | Tk::Special)) || self.not_arrow.contains(&s) {
                return Ok(None);
            }
            let head = self.attempt(|p| {
                let params = p.function_type_params()?;
                if p.at("=>") {
                    Ok(params)
                } else {
                    p.unexpected()
                }
            });
            let Some(params) = head else {
                self.not_arrow.insert(s);
                return Ok(None);
            };
            return self.function_type_rest(s, None, params, false, false).map(Some);
        } else if !self.at("<") {
            return Ok(None);
        }
        let tp = self.type_params()?;
        let params = self.function_type_params()?;
        self.function_type_rest(s, tp, params, ctor, is_abstract).map(Some)
    }

    /// After `extends`, conditional types are only allowed in the return type, not here.
    fn function_type_params(&mut self) -> R<Vec<NodeId>> {
        let no_cond_type = self.no_cond_type;
        self.in_function(false, false, |p| {
            p.no_cond_type = no_cond_type;
            p.params()
        })
    }

    fn function_type_rest(&mut self, s: u32, tp: Option<NodeId>, params: Vec<NodeId>, ctor: bool, is_abstract: bool) -> R<NodeId> {
        let rs = self.start();
        self.expect("=>")?;
        // Conditional types are allowed here even in `A extends () => B extends C ? D : E ? F : G`.
        let saved = std::mem::replace(&mut self.no_cond_type, false);
        let ty = self.return_type();
        self.no_cond_type = saved;
        let ty = ty?;
        let ret = node!(self, TSTypeAnnotation, rs, { typeAnnotation: ty });
        Ok(if ctor {
            node!(self, TSConstructorType, s, { abstract: is_abstract, typeParameters: Opt(tp), params: params, returnType: ret })
        } else {
            node!(self, TSFunctionType, s, { typeParameters: Opt(tp), params: params, returnType: ret })
        })
    }

    fn union(&mut self) -> R<NodeId> {
        let s = self.start();
        let lead = self.eat("|");
        let first = self.intersection()?;
        if !self.at("|") {
            return Ok(if lead { node!(self, TSUnionType, s, { types: vec![first] }) } else { first });
        }
        let mut v = self.c.ast.list_of(first);
        while self.eat("|") {
            v.push(self.intersection()?);
        }
        Ok(node!(self, TSUnionType, s, { types: v }))
    }

    fn intersection(&mut self) -> R<NodeId> {
        let s = self.start();
        let lead = self.eat("&");
        let first = self.type_operator()?;
        if !self.at("&") {
            return Ok(if lead { node!(self, TSIntersectionType, s, { types: vec![first] }) } else { first });
        }
        let mut v = self.c.ast.list_of(first);
        while self.eat("&") {
            v.push(self.type_operator()?);
        }
        Ok(node!(self, TSIntersectionType, s, { types: v }))
    }

    fn type_operator(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["keyof", "unique", "readonly"]) {
            let op = Self::static_text(self.text());
            self.bump();
            let ty = self.nest(Self::type_operator)?;
            if op == "unique" && self.c.ast.kind(ty) != K::TSSymbolKeyword {
                let span = self.c.ast.span(ty);
                self.report(span, "`unique` can only come before `symbol`");
            }
            if op == "readonly" && !matches!(self.c.ast.kind(ty), K::TSArrayType | K::TSTupleType) {
                let span = self.c.ast.span(ty);
                // Parentheses are not in the tree, so leave those alone.
                if !self.c.slice(s, span.start).contains('(') {
                    self.report(span, "`readonly` can only come before an array or tuple type");
                }
            }
            return Ok(node!(self, TSTypeOperator, s, { operator: op, typeAnnotation: ty }));
        }
        if self.at("infer") && matches!(self.peek().1.kind, Tk::Word | Tk::Special) {
            if !self.can_infer {
                self.report(Span::new(s, self.c.tok.end), "`infer` is only allowed after the `extends` of a conditional type");
            }
            self.bump();
            let ps = self.start();
            let name = self.ident()?;
            let no_cond = self.no_cond_type;
            let at = self.start();
            let constraint = if self.at("extends") && (no_cond || !self.not_constraint.contains(&at)) {
                let constraint = self.attempt(|p| {
                    p.bump();
                    let saved = std::mem::replace(&mut p.no_cond_type, true);
                    let c = p.ty();
                    p.no_cond_type = saved;
                    let c = c?;
                    // `infer U extends X ? a : b` is a conditional, not a constraint.
                    if !no_cond && p.at("?") {
                        p.unexpected()
                    } else {
                        Ok(c)
                    }
                });
                if constraint.is_none() && !no_cond {
                    self.not_constraint.insert(at);
                }
                constraint
            } else {
                None
            };
            let tp = node!(self, TSTypeParameter, ps, { name: name, constraint: Opt(constraint) });
            return Ok(node!(self, TSInferType, s, { typeParameter: tp }));
        }
        self.postfix_type()
    }

    fn postfix_type(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut t = self.primary_type()?;
        while !self.c.tok.nl && self.eat("[") {
            if self.eat("]") {
                t = node!(self, TSArrayType, s, { elementType: t });
            } else {
                let i = self.fresh_ty()?;
                self.expect("]")?;
                t = node!(self, TSIndexedAccessType, s, { objectType: t, indexType: i });
            }
        }
        Ok(t)
    }

    pub(super) fn entity_name(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut n = self.name()?;
        while self.eat(".") {
            let right = self.name()?;
            n = node!(self, TSQualifiedName, s, { left: n, right: right });
        }
        Ok(n)
    }

    fn primary_type(&mut self) -> R<NodeId> {
        let s = self.start();
        match self.c.tok.kind {
            Tk::Str | Tk::Num => {
                let l = self.lit()?;
                Ok(node!(self, TSLiteralType, s, { literal: l }))
            }
            Tk::Template => {
                let (mut quasis, mut types) = (self.c.ast.list(), self.c.ast.list());
                loop {
                    let (q, last) = self.quasi(false)?;
                    quasis.push(q);
                    if last {
                        break;
                    }
                    types.push(self.fresh_ty()?);
                    if !self.at("}") {
                        return self.unexpected();
                    }
                    self.relex_template();
                }
                if types.is_empty() {
                    let l = node!(self, TemplateLiteral, s, { expressions: types, quasis: quasis });
                    return Ok(node!(self, TSLiteralType, s, { literal: l }));
                }
                Ok(node!(self, TSTemplateLiteralType, s, { quasis: quasis, types: types }))
            }
            Tk::Punct => match self.bytes() {
                b"-" => {
                    self.bump();
                    if !self.is(Tk::Num) {
                        return self.unexpected();
                    }
                    let n = self.lit()?;
                    let u = node!(self, UnaryExpression, s, { operator: "-", prefix: true, argument: n });
                    Ok(node!(self, TSLiteralType, s, { literal: u }))
                }
                b"(" => {
                    self.bump();
                    let t = self.fresh_ty()?;
                    self.expect(")")?;
                    Ok(t)
                }
                b"[" => self.tuple(),
                b"{" => {
                    let not_mapped = &mut self.not_arrow;
                    if !not_mapped.contains(&s) {
                        if let Some(m) = self.attempt(|p| p.mapped_head()) {
                            return self.mapped_rest(s, m);
                        }
                        self.not_arrow.insert(s);
                    }
                    let m = self.type_members()?;
                    Ok(node!(self, TSTypeLiteral, s, { members: m }))
                }
                _ => self.fail(format!("Expected a type but found {}", self.found())),
            },
            Tk::Word | Tk::Special if self.is_name() => self.named_type(),
            _ => self.fail(format!("Expected a type but found {}", self.found())),
        }
    }

    fn lit(&mut self) -> R<NodeId> {
        self.prop_key().map(|k| k.0)
    }

    fn named_type(&mut self) -> R<NodeId> {
        let s = self.start();
        let next = self.peek();
        if next.0 != "." && self.is(Tk::Word) {
            macro_rules! kw {
                ($k:ident) => {{
                    self.bump();
                    return Ok(node!(self, $k, s, {}));
                }};
            }
            match self.text() {
                "any" => kw!(TSAnyKeyword),
                "unknown" => kw!(TSUnknownKeyword),
                "never" => kw!(TSNeverKeyword),
                "void" => kw!(TSVoidKeyword),
                "null" => kw!(TSNullKeyword),
                "undefined" => kw!(TSUndefinedKeyword),
                "string" => kw!(TSStringKeyword),
                "number" => kw!(TSNumberKeyword),
                "boolean" => kw!(TSBooleanKeyword),
                "bigint" => kw!(TSBigIntKeyword),
                "symbol" => kw!(TSSymbolKeyword),
                "object" => kw!(TSObjectKeyword),
                "intrinsic" if next.0 == ";" => kw!(TSIntrinsicKeyword),
                "this" => kw!(TSThisType),
                b @ ("true" | "false") => {
                    let t = self.bump();
                    let l = node!(self, Literal, s, { value: b == "true", raw: Span::new(s, t.end) });
                    return Ok(node!(self, TSLiteralType, s, { literal: l }));
                }
                _ => {}
            }
        }
        if self.at("typeof") {
            self.bump();
            let name = if self.at("import") { self.import_type()? } else { self.entity_name_private()? };
            let ta = if !self.c.tok.nl && self.at_lt() { Some(self.type_args()?) } else { None };
            return Ok(node!(self, TSTypeQuery, s, { exprName: name, typeArguments: Opt(ta) }));
        }
        if self.at("import") {
            return self.import_type();
        }
        if self.c.tok.keyword && !self.at("this") {
            return self.fail(format!("Expected a type but found {}", self.found()));
        }
        if self.is_strict_word(self.c.tok) {
            self.check_name(self.c.tok);
        }
        let name = self.entity_name()?;
        let ta = if !self.c.tok.nl && self.at_lt() { Some(self.type_args()?) } else { None };
        Ok(node!(self, TSTypeReference, s, { typeName: name, typeArguments: Opt(ta) }))
    }

    /// Like `entity_name`, also allowing `this.#x`.
    fn entity_name_private(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut n = self.name()?;
        while self.eat(".") {
            let right = self.member_name()?;
            n = node!(self, TSQualifiedName, s, { left: n, right: right });
        }
        Ok(n)
    }

    fn import_type(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        self.expect("(")?;
        if !self.is(Tk::Str) {
            return self.fail(format!("Expected a string but found {}", self.found()));
        }
        let arg = self.fresh_ty()?;
        let options = if self.eat(",") && !self.at(")") {
            if !self.at("{") {
                return self.fail(format!("Expected `{{` but found {}", self.found()));
            }
            Some(self.assign()?)
        } else {
            None
        };
        self.eat(",");
        self.expect(")")?;
        let q = if self.eat(".") { Some(self.entity_name()?) } else { None };
        let ta = if !self.c.tok.nl && self.at_lt() { Some(self.type_args()?) } else { None };
        Ok(node!(self, TSImportType, s, { argument: arg, options: options, qualifier: q, typeArguments: Opt(ta) }))
    }

    fn tuple(&mut self) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let mut v = self.c.ast.list();
        let mut any_optional = false;
        while !self.at("]") {
            let es = self.start();
            let rest = self.eat("...");
            let is = self.start();
            let labelled = self.is_name() && {
                let m = self.c.mark();
                self.bump();
                self.eat("?");
                let r = self.at(":");
                self.c.reset(m);
                r
            };
            let mut optional = false;
            let mut t = if labelled {
                let label = self.name()?;
                optional = self.eat("?");
                self.expect(":")?;
                let ty = self.fresh_ty()?;
                node!(self, TSNamedTupleMember, is, { label: label, elementType: ty, optional: optional })
            } else {
                let t = self.fresh_ty()?;
                if self.eat("?") {
                    optional = true;
                    node!(self, TSOptionalType, is, { typeAnnotation: t })
                } else {
                    t
                }
            };
            any_optional |= optional;
            if any_optional && !optional && !rest {
                self.report(Span::new(es, self.c.prev_end), "A required element cannot follow an optional one");
            }
            if rest {
                t = node!(self, TSRestType, es, { typeAnnotation: t });
            }
            v.push(t);
            if !self.eat(",") {
                break;
            }
        }
        self.expect("]")?;
        Ok(node!(self, TSTupleType, s, { elementTypes: v }))
    }

    /// `{ readonly [K in`: returns the `readonly` modifier and the key.
    fn mapped_head(&mut self) -> R<(Option<&'static str>, NodeId)> {
        self.expect("{")?;
        let mut ro = None;
        if self.at_any(&["+", "-"]) {
            ro = Some(if self.at("+") { "+" } else { "-" });
            self.bump();
            self.expect("readonly")?;
        } else if self.at("readonly") && self.peek().0 == "[" {
            self.bump();
            ro = Some("true");
        }
        self.expect("[")?;
        let key = self.name()?;
        self.expect("in")?;
        Ok((ro, key))
    }

    fn mapped_rest(&mut self, s: u32, (ro, key): (Option<&'static str>, NodeId)) -> R<NodeId> {
        let constraint = self.fresh_ty()?;
        let name_type = if self.eat("as") { Some(self.fresh_ty()?) } else { None };
        self.expect("]")?;
        let mut opt = None;
        if self.at_any(&["+", "-"]) {
            opt = Some(if self.at("+") { "+" } else { "-" });
            self.bump();
            self.expect("?")?;
        } else if self.eat("?") {
            opt = Some("true");
        }
        let ty = if self.eat(":") { Some(self.fresh_ty()?) } else { None };
        if !self.eat(";") {
            self.eat(",");
        }
        self.expect("}")?;
        let flag = |v: Option<&'static str>| match v {
            Some("true") => Raw::Bool(true),
            Some(s) => Raw::Static(s),
            None => Raw::Skip,
        };
        Ok(node!(self, TSMappedType, s, {
            key: key, constraint: constraint, nameType: name_type, readonly: flag(ro), optional: flag(opt), typeAnnotation: Opt(ty) }))
    }

    /// `[key: string]: T` with `[` current.
    pub(super) fn index_signature(&mut self, s: u32, readonly: bool, is_static: bool) -> R<NodeId> {
        self.expect("[")?;
        let id = self.ident()?;
        if !self.at(":") {
            return self.unexpected();
        }
        self.annotate(id)?;
        self.expect("]")?;
        let ty = if self.at(":") { Some(self.type_annotation()?) } else { None };
        self.member_end()?;
        Ok(node!(self, TSIndexSignature, s, {
            static: Opt(is_static), readonly: Opt(readonly), parameters: vec![id], typeAnnotation: Opt(ty) }))
    }

    fn member_end(&mut self) -> R<()> {
        if self.eat(",") {
            Ok(())
        } else {
            self.semi()
        }
    }

    /// The braced members of an interface or object type.
    fn type_members(&mut self) -> R<Vec<NodeId>> {
        self.expect("{")?;
        let mut v = self.c.ast.list();
        let saved = std::mem::replace(&mut self.no_cond_type, false);
        while !self.at("}") {
            match self.nest(Self::type_member) {
                Ok(m) => v.push(m),
                Err(e) => {
                    self.no_cond_type = saved;
                    return Err(e);
                }
            }
        }
        self.no_cond_type = saved;
        self.bump();
        Ok(v)
    }

    fn signature(&mut self) -> R<(Option<NodeId>, Vec<NodeId>, Option<NodeId>)> {
        let tp = self.type_params()?;
        self.in_function(false, false, |p| {
            let params = p.params()?;
            let ret = if p.at(":") { Some(p.return_annotation()?) } else { None };
            p.member_end()?;
            Ok((tp, params, ret))
        })
    }

    fn type_member(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.at_any(&["(", "<"]) {
            let (tp, params, ret) = self.signature()?;
            return Ok(node!(self, TSCallSignatureDeclaration, s, { typeParameters: Opt(tp), params: params, returnType: Opt(ret) }));
        }
        if self.at("new") && matches!(self.peek().0, "(" | "<") {
            self.bump();
            let (tp, params, ret) = self.signature()?;
            return Ok(node!(self, TSConstructSignatureDeclaration, s, { typeParameters: Opt(tp), params: params, returnType: Opt(ret) }));
        }
        let ends = |t: &str| matches!(t.as_bytes(), b"(" | b"<" | b":" | b"?" | b"," | b";" | b"}");
        let readonly = self.at("readonly")
            && !{
                let (n, t) = self.peek();
                ends(n) || t.nl
            };
        if readonly {
            self.bump();
        }
        if self.at("[") {
            if let Some(i) = self.attempt(|p| p.index_signature(s, readonly, false)) {
                return Ok(i);
            }
        }
        let mut kind = "method";
        if self.at_any(&["get", "set"])
            && !{
                let (n, t) = self.peek();
                ends(n) || t.nl
            }
        {
            kind = if self.at("get") { "get" } else { "set" };
            self.bump();
        }
        let (key, computed) = self.prop_key()?;
        let optional = self.eat("?");
        if self.at_any(&["(", "<"]) {
            if readonly {
                self.report(Span::new(s, self.c.prev_end), "Methods cannot be `readonly`");
            }
            let (tp, params, ret) = self.signature()?;
            return Ok(node!(self, TSMethodSignature, s, {
                key: key, computed: computed, optional: optional, kind: kind, typeParameters: Opt(tp), params: params, returnType: Opt(ret) }));
        }
        let ty = if self.at(":") { Some(self.type_annotation()?) } else { None };
        self.member_end()?;
        debug_assert!(self.c.ast.kind(key) != K::Error);
        Ok(node!(self, TSPropertySignature, s, {
            key: key, computed: computed, optional: optional, readonly: readonly, typeAnnotation: Opt(ty) }))
    }
}
