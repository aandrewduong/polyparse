use crate::ast::{Ast, Node, Span, Value};
use crate::kind::Kind;

/// ESM imports and exports of a file, gathered without a separate lexer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleRecord {
    /// The file contains `import`/`export` syntax or `import.meta`.
    pub has_module_syntax: bool,
    pub imports: Vec<ImportEntry>,
    pub exports: Vec<ExportEntry>,
    /// Spans of the specifier expressions in `import(...)` calls.
    pub dynamic_imports: Vec<Span>,
    /// Spans of `import.meta`.
    pub import_metas: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportEntry {
    pub module: String,
    /// Imported name: `"default"`, `"*"` for namespaces, `None` for bare imports.
    pub imported: Option<String>,
    pub local: Option<String>,
    pub type_only: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportEntry {
    /// Exported name: `None` for `export * from`.
    pub exported: Option<String>,
    pub local: Option<String>,
    /// Source module of a re-export.
    pub module: Option<String>,
    pub type_only: bool,
    pub span: Span,
}

fn name(n: Node) -> Option<String> {
    n.str("name").or(n.str("value")).map(str::to_owned)
}

/// Every name bound by a pattern.
fn bindings(pattern: Node, out: &mut Vec<String>) {
    match pattern.kind() {
        Kind::Identifier => out.extend(name(pattern)),
        Kind::ObjectPattern => pattern.list("properties").for_each(|p| bindings(p, out)),
        Kind::ArrayPattern => pattern.list("elements").for_each(|p| bindings(p, out)),
        Kind::Property => pattern.child("value").into_iter().for_each(|p| bindings(p, out)),
        Kind::RestElement => pattern.child("argument").into_iter().for_each(|p| bindings(p, out)),
        Kind::AssignmentPattern => pattern.child("left").into_iter().for_each(|p| bindings(p, out)),
        _ => {}
    }
}

impl ModuleRecord {
    pub(crate) fn collect(ast: &Ast<'_>, valid: bool) -> Self {
        let mut r = ModuleRecord::default();
        for n in ast.root().list("body") {
            r.statement(n);
        }
        let wanted = |k| matches!(k, Kind::ImportExpression | Kind::MetaProperty);
        let mut visit = |n: Node| {
            if n.kind() == Kind::ImportExpression {
                r.dynamic_imports.extend(n.child("source").map(|s| s.span()));
            } else if n.text().starts_with("import") {
                r.has_module_syntax = true;
                r.import_metas.push(n.span());
            }
        };
        if valid {
            ast.of_kinds(wanted).for_each(&mut visit);
        } else {
            // Statements given up on leave nodes behind that are not in the tree.
            ast.root().descendants().filter(|n| wanted(n.kind())).for_each(&mut visit);
        }
        for spans in [&mut r.dynamic_imports, &mut r.import_metas] {
            spans.sort_by_key(|s| s.start);
            spans.dedup();
        }
        r
    }

    fn statement(&mut self, n: Node) {
        let module = n.child("source").and_then(name);
        let is_type = |n: Node, f: &str| n.str(f) == Some("type");
        match n.kind() {
            Kind::ImportDeclaration => {
                self.has_module_syntax = true;
                let module = module.unwrap_or_default();
                let mut bare = true;
                for s in n.list("specifiers") {
                    bare = false;
                    let imported = match s.kind() {
                        Kind::ImportDefaultSpecifier => Some("default".into()),
                        Kind::ImportNamespaceSpecifier => Some("*".into()),
                        _ => s.child("imported").and_then(name),
                    };
                    self.imports.push(ImportEntry {
                        module: module.clone(),
                        imported,
                        local: s.child("local").and_then(name),
                        type_only: is_type(n, "importKind") || is_type(s, "importKind"),
                        span: s.span(),
                    });
                }
                if bare {
                    let type_only = is_type(n, "importKind");
                    self.imports.push(ImportEntry { module, imported: None, local: None, type_only, span: n.span() });
                }
            }
            Kind::ExportAllDeclaration => {
                self.has_module_syntax = true;
                self.exports.push(ExportEntry {
                    exported: n.child("exported").and_then(name),
                    local: Some("*".into()),
                    module,
                    type_only: is_type(n, "exportKind"),
                    span: n.span(),
                });
            }
            Kind::ExportDefaultDeclaration => {
                self.has_module_syntax = true;
                let local = n.child("declaration").and_then(|d| d.child("id").or((d.kind() == Kind::Identifier).then_some(d)));
                self.exports.push(ExportEntry {
                    exported: Some("default".into()),
                    local: local.and_then(name),
                    module: None,
                    type_only: false,
                    span: n.span(),
                });
            }
            Kind::ExportNamedDeclaration => {
                self.has_module_syntax = true;
                for s in n.list("specifiers") {
                    self.exports.push(ExportEntry {
                        exported: s.child("exported").and_then(name),
                        local: s.child("local").and_then(name),
                        module: module.clone(),
                        type_only: is_type(n, "exportKind") || is_type(s, "exportKind"),
                        span: s.span(),
                    });
                }
                let Some(d) = n.child("declaration") else { return };
                let mut names = Vec::new();
                match d.get("declarations") {
                    Some(Value::List(l)) => l.iter().flatten().filter_map(|v| v.child("id")).for_each(|p| bindings(p, &mut names)),
                    _ => names.extend(d.child("id").and_then(name)),
                }
                let type_only = matches!(d.kind(), Kind::TSInterfaceDeclaration | Kind::TSTypeAliasDeclaration);
                for n in names {
                    self.exports.push(ExportEntry { exported: Some(n.clone()), local: Some(n), module: None, type_only, span: d.span() });
                }
            }
            _ => {}
        }
    }
}
