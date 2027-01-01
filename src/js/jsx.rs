use super::*;
use crate::ast::{NodeId, Opt};
use crate::kind::Kind as K;

impl<'a> Js<'a> {
    pub(super) fn jsx_expr(&mut self) -> R<NodeId> {
        let e = self.bracketed(|p| p.jsx_element())?;
        self.bump();
        Ok(e)
    }

    /// Parses an element, leaving its final `>` as the current token.
    fn jsx_element(&mut self) -> R<NodeId> {
        self.nest(Self::jsx_element_inner)
    }

    fn jsx_element_inner(&mut self) -> R<NodeId> {
        let s = self.start();
        self.expect("<")?;
        if self.at_gt() {
            self.c.prev_end = self.c.tok.end;
            let open = node!(self, JSXOpeningFragment, s, {});
            let children = self.jsx_children()?;
            let cs = self.start();
            self.bump();
            self.expect("/")?;
            if !self.at_gt() {
                return self.fail("Expected a closing fragment tag `</>`");
            }
            self.c.prev_end = self.c.tok.end;
            let close = node!(self, JSXClosingFragment, cs, {});
            return Ok(node!(self, JSXFragment, s, { openingFragment: open, children: children, closingFragment: close }));
        }
        let name = self.jsx_name()?;
        let ta = if self.ts && self.at_lt() { Some(self.type_args()?) } else { None };
        let mut attrs = self.c.ast.list();
        while !self.at("/") && !self.at_gt() {
            attrs.push(self.jsx_attribute()?);
        }
        let self_closing = self.eat("/");
        if !self.at_gt() {
            return self.fail(format!("Expected `>` but found {}", self.found()));
        }
        self.c.prev_end = self.c.tok.end;
        let open = node!(self, JSXOpeningElement, s, {
            name: name, typeArguments: Opt(ta), attributes: attrs, selfClosing: self_closing });
        if self_closing {
            return Ok(
                node!(self, JSXElement, s, { openingElement: open, children: Vec::<NodeId>::new(), closingElement: None::<NodeId> }),
            );
        }
        let children = self.jsx_children()?;
        let cs = self.start();
        self.bump();
        self.expect("/")?;
        let close_name = self.jsx_name()?;
        let text = |p: &Self, id| {
            let sp = p.c.ast.span(id);
            p.c.slice(sp.start, sp.end).split_whitespace().collect::<String>()
        };
        if text(self, name) != text(self, close_name) {
            let msg = format!("Expected closing tag for `<{}>`", text(self, name));
            return Err(Box::new(Diagnostic { message: msg.into(), span: self.c.ast.span(close_name) }));
        }
        if !self.at_gt() {
            return self.fail(format!("Expected `>` but found {}", self.found()));
        }
        self.c.prev_end = self.c.tok.end;
        let close = node!(self, JSXClosingElement, cs, { name: close_name });
        Ok(node!(self, JSXElement, s, { openingElement: open, children: children, closingElement: close }))
    }

    /// Children up to (not including) the `<` of the closing tag.
    fn jsx_children(&mut self) -> R<Vec<NodeId>> {
        let mut v = self.c.ast.list();
        loop {
            self.bump_jsx_child();
            let s = self.start();
            if self.is(Tk::JsxText) {
                let span = Span::new(s, self.c.tok.end);
                self.c.prev_end = span.end;
                let text = self.text();
                v.push(if text.contains('&') {
                    node!(self, JSXText, s, { value: decode_entities(text), raw: span })
                } else {
                    node!(self, JSXText, s, { value: span, raw: span })
                });
            } else if self.at("{") {
                v.push(self.jsx_container(true)?);
            } else if self.at("<") {
                if self.peek().0 == "/" {
                    return Ok(v);
                }
                v.push(self.jsx_element()?);
            } else {
                return self.fail("Unterminated JSX contents");
            }
        }
    }

    /// `{...}`, leaving the closing brace as the current token.
    fn jsx_container(&mut self, child: bool) -> R<NodeId> {
        let s = self.start();
        self.bump();
        let spread = child && self.eat("...");
        let inner = if self.at("}") && !spread {
            if !child {
                return self.fail("JSX attributes need an expression");
            }
            let id = node!(self, JSXEmptyExpression, s + 1, {});
            self.c.ast.set_span(id, Span::new(s + 1, self.start()));
            id
        } else {
            self.expr()?
        };
        if !self.at("}") {
            return self.fail(format!("Expected `}}` but found {}", self.found()));
        }
        self.c.prev_end = self.c.tok.end;
        Ok(if spread {
            node!(self, JSXSpreadChild, s, { expression: inner })
        } else {
            node!(self, JSXExpressionContainer, s, { expression: inner })
        })
    }

    fn jsx_ident(&mut self) -> R<NodeId> {
        self.relex_jsx_name();
        if !self.is(Tk::Word) {
            return self.fail(format!("Expected a JSX name but found {}", self.found()));
        }
        let t = self.bump();
        Ok(node!(self, JSXIdentifier, t.start, { name: Span::new(t.start, t.end) }))
    }

    fn jsx_name(&mut self) -> R<NodeId> {
        let s = self.start();
        let mut n = self.jsx_ident()?;
        if self.eat(":") {
            let name = self.jsx_ident()?;
            return Ok(node!(self, JSXNamespacedName, s, { namespace: n, name: name }));
        }
        while self.eat(".") {
            let property = self.jsx_ident()?;
            n = node!(self, JSXMemberExpression, s, { object: n, property: property });
        }
        Ok(n)
    }

    fn jsx_attribute(&mut self) -> R<NodeId> {
        let s = self.start();
        if self.eat("{") {
            self.expect("...")?;
            let a = self.assign()?;
            self.expect("}")?;
            return Ok(node!(self, JSXSpreadAttribute, s, { argument: a }));
        }
        let mut name = self.jsx_ident()?;
        if self.eat(":") {
            let local = self.jsx_ident()?;
            name = node!(self, JSXNamespacedName, s, { namespace: name, name: local });
        }
        if !self.at("=") {
            return Ok(node!(self, JSXAttribute, s, { name: name, value: None::<NodeId> }));
        }
        self.bump_jsx_value();
        let vs = self.start();
        let value = if self.is(Tk::Str) {
            let t = self.bump();
            let text = self.c.slice(t.start + 1, t.end - 1);
            node!(self, Literal, vs, { value: decode_entities(text), raw: Span::new(t.start, t.end) })
        } else if self.at("{") {
            let c = self.jsx_container(false)?;
            self.bump();
            c
        } else if self.at("<") {
            self.jsx_expr()?
        } else {
            return self.unexpected();
        };
        debug_assert!(self.c.ast.kind(name) != K::Error);
        Ok(node!(self, JSXAttribute, s, { name: name, value: value }))
    }
}

/// Decodes numeric and the common named entities; unknown ones stay as written.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.bytes().take(12).position(|b| b == b';').and_then(|e| {
            let name = &rest[1..e];
            let c = if let Some(n) = name.strip_prefix("#x").or(name.strip_prefix("#X")) {
                char::from_u32(u32::from_str_radix(n, 16).ok()?)?
            } else if let Some(n) = name.strip_prefix('#') {
                char::from_u32(n.parse().ok()?)?
            } else {
                match name.as_bytes() {
                    b"amp" => '&',
                    b"lt" => '<',
                    b"gt" => '>',
                    b"quot" => '"',
                    b"apos" => '\'',
                    b"nbsp" => '\u{a0}',
                    b"copy" => '©',
                    b"reg" => '®',
                    b"trade" => '™',
                    b"hellip" => '…',
                    b"mdash" => '—',
                    b"ndash" => '–',
                    b"lsquo" => '‘',
                    b"rsquo" => '’',
                    b"ldquo" => '“',
                    b"rdquo" => '”',
                    b"laquo" => '«',
                    b"raquo" => '»',
                    b"bull" => '•',
                    b"middot" => '·',
                    b"times" => '×',
                    b"larr" => '←',
                    b"rarr" => '→',
                    b"uarr" => '↑',
                    b"darr" => '↓',
                    b"deg" => '°',
                    b"euro" => '€',
                    b"pound" => '£',
                    _ => return None,
                }
            };
            Some((c, e + 1))
        });
        let n = match decoded {
            Some((c, n)) => {
                out.push(c);
                n
            }
            None => {
                out.push('&');
                1
            }
        };
        rest = &rest[n..];
    }
    out.push_str(rest);
    out
}
