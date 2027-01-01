//! The shape of trees, JSON output, comments and the module record.

use polyparse::*;

/// `(Kind child child)`, with literal text for leaves.
fn sexp(n: Node) -> String {
    let kids: Vec<_> = n.children().into_iter().map(sexp).collect();
    if kids.is_empty() {
        n.text().to_string()
    } else {
        format!("({:?} {})", n.kind(), kids.join(" "))
    }
}

#[track_caller]
fn check(l: Language, src: &str, want: &str) {
    let r = Source::from_str(src, SourceType::new(l)).parse();
    assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
    assert_eq!(sexp(r.program.root()), want);
}

#[test]
fn precedence() {
    check(
        Language::JavaScript,
        "a + b * c ** d ** e",
        "(Program (ExpressionStatement (BinaryExpression a (BinaryExpression b (BinaryExpression c (BinaryExpression d e))))))",
    );
    check(Language::Java, "class A { int x = a + b * c; }", "(CompilationUnit (ClassDeclaration (ClassBody (FieldDeclaration int (VariableDeclarator (BinaryExpression a (BinaryExpression b c)))))))");
    check(Language::Ruby, "puts [1].map do |x| x end", "(Program (MethodCall (MethodCall (Array 1)) (Block (Parameters x) x)))");
    check(Language::Ruby, "a = 1; a /2; b /2/", "(Program (Assignment a 1) (BinaryCall a 2) (MethodCall (RegularExpression 2)))");
    check(
        Language::Go,
        "package p; var x = a + b*c<<1 == -d",
        "(File p (GenDecl (ValueSpec x (BinaryExpr (BinaryExpr a (BinaryExpr (BinaryExpr b c) 1)) (UnaryExpr d)))))",
    );
    check(Language::Ruby, "not a == b && c", "(Program (Not (And (BinaryCall a b) c)))");
}

#[test]
fn conditional_return_type() {
    check(
        Language::TypeScript,
        "type A = B extends () => C extends D ? 1 : 2 ? 3 : 4",
        "(Program (TSTypeAliasDeclaration A (TSConditionalType (TSTypeReference B) (TSFunctionType (TSTypeAnnotation (TSConditionalType (TSTypeReference C) (TSTypeReference D) (TSLiteralType 1) (TSLiteralType 2)))) (TSLiteralType 3) (TSLiteralType 4))))",
    );
}

/// Attribute arguments are tokens, not the generic arguments of a path.
#[test]
fn rust_attributes() {
    let r = Source::from_str("#[cfg(feature = \"x\")] fn f() {}", SourceType::new(Language::Rust)).parse();
    assert!(r.diagnostics.is_empty());
    let attr = r.program.root().descendants().find(|n| n.kind() == Kind::Attribute).unwrap();
    assert_eq!(attr.child("path").unwrap().text(), "cfg");
    assert_eq!(attr.str("tokens"), Some("feature = \"x\""));
    let r = Source::from_str("fn f() { S { #[a] b } }", SourceType::new(Language::Rust)).parse();
    let value = r.program.root().descendants().find(|n| n.kind() == Kind::FieldValue).unwrap().child("expr").unwrap();
    assert_eq!(value.text(), "b");
}

#[test]
fn accessors() {
    let r = Source::from_str("function add(a, b) { return a + b }", SourceType::new(Language::JavaScript)).parse();
    let f = r.program.root().list("body").next().unwrap();
    assert_eq!(f.kind(), Kind::FunctionDeclaration);
    assert_eq!(f.child("id").unwrap().str("name"), Some("add"));
    assert_eq!(f.list("params").count(), 2);
    assert!(!f.flag("async"));
    assert_eq!(f.descendants().filter(|n| n.kind() == Kind::Identifier).count(), 5);
}

#[test]
fn json_offsets_can_be_utf16() {
    let src = "'é😀'; x";
    let r = Source::from_str(src, SourceType::new(Language::JavaScript)).parse();
    let json = |utf16| r.program.to_json(JsonOptions { utf16, ..Default::default() });
    assert!(json(false).contains(&format!("\"end\":{}", src.len())), "{}", json(false));
    assert!(json(true).contains(&format!("\"end\":{}", src.encode_utf16().count())));
}

#[test]
fn comments_are_collected_once() {
    let cases = [
        (Language::JavaScript, "/*a*/ (/*b*/ x /*c*/) => y // d", 4),
        (Language::Python, "# a\nx = 1 # b\n", 2),
        (Language::Java, "/** a */ class A { /* b */ } // c", 3),
        (Language::Rust, "// a\nfn f() { /* b /* c */ */ }", 2),
        (Language::Go, "// a\npackage p /* b */\nvar x = 1 // c\n", 3),
        (Language::Ruby, "# a\n*b, c = d # e\n=begin\nf\n=end\n", 3),
    ];
    for (l, src, n) in cases {
        let r = Source::from_str(src, SourceType::new(l)).parse();
        assert_eq!((r.comments.len(), r.diagnostics.len()), (n, 0), "{src}");
    }
}

#[test]
fn module_record() {
    let src = "import a, { b as c } from 'm'; export { c as d }; export * from 'n'; import('o'); import.meta.url";
    let r = Source::from_str(src, SourceType::new(Language::JavaScript)).parse();
    let debug = format!("{:?}", r.module_record);
    for part in ["\"m\"", "\"n\"", "\"c\"", "\"d\""] {
        assert!(debug.contains(part), "{part} missing from {debug}");
    }
}

#[test]
fn file_names() {
    let lang = |p: &str| SourceType::from_path(p).map(|t| t.language());
    assert_eq!(lang("a/b.tsx"), Some(Language::TypeScript));
    assert_eq!(lang("Gemfile"), Some(Language::Ruby));
    assert_eq!(lang("x.pyi"), Some(Language::Python));
    assert_eq!(lang("README.md"), None);
}

/// Values too large for the short form in which trees store them.
#[test]
fn large_values() {
    let long = "x".repeat(300_000);
    let src = format!("{long}('{long}', 262143, 262144, 1.5, '\\n{long}', [{}])", "1,".repeat(300_000));
    let ret = Source::from_str(&src, SourceType::new(Language::JavaScript)).parse();
    assert!(ret.diagnostics.is_empty());
    let call = ret.program.root().list("body").next().unwrap().child("expression").unwrap();
    assert_eq!(call.child("callee").unwrap().str("name"), Some(&long[..]));
    let args: Vec<_> = call.list("arguments").collect();
    assert_eq!(args[0].str("value"), Some(&long[..]));
    for (arg, expected) in args[1..4].iter().zip([262143.0, 262144.0, 1.5]) {
        assert!(matches!(arg.get("value"), Some(Value::Number(n)) if n == expected));
    }
    assert_eq!(args[4].str("value"), Some(&format!("\n{long}")[..]));
    assert_eq!(args[5].list("elements").count(), 300_000);
    assert!(args[5].list("elements").all(|n| n.text() == "1"));
}

#[test]
fn python_dotted_names() {
    let ret = Source::from_str("import a . b.\\\n c, d.e\n", SourceType::new(Language::Python)).parse();
    assert!(ret.diagnostics.is_empty());
    let import = ret.program.root().list("body").next().unwrap();
    let names: Vec<_> = import.list("names").map(|n| n.str("name").unwrap().to_owned()).collect();
    assert_eq!(names, ["a.b.c", "d.e"]);
}

#[test]
fn import_phases() {
    let src = "import defer * as a from 'a'; import source b from 'b'; import c from 'c'; import.defer('d');";
    let ret = Source::from_str(src, SourceType::new(Language::JavaScript)).parse();
    assert!(ret.diagnostics.is_empty());
    let body: Vec<_> = ret.program.root().list("body").collect();
    assert_eq!(body[..3].iter().map(|n| n.str("phase")).collect::<Vec<_>>(), [Some("defer"), Some("source"), None]);
    assert_eq!(body[3].child("expression").unwrap().str("phase"), Some("defer"));
    assert_eq!(ret.module_record.imports.iter().map(|i| i.local.as_deref().unwrap()).collect::<Vec<_>>(), ["a", "b", "c"]);
    assert_eq!(ret.module_record.dynamic_imports.len(), 1);
}
