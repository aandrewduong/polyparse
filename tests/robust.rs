//! Broken input must give diagnostics and a tree: no panics, no hangs.

use polyparse::*;
use std::time::{Duration, Instant};

const SAMPLES: [(Language, &str); 7] = [
    (Language::JavaScript, "import a from 'b';\nclass A extends B { #x = /r[/]e/g; get y() { return `t${this.#x ?? 1}`; } }\nconst f = async ({ a, b = 2 }, ...c) => { for (const x of c) await x?.y[0](...z); };\nlet j = <a b={c}>d {e}<f/></a>;\n"),
    (Language::TypeScript, "enum E { A = 1 }\ntype T<K extends string> = { readonly [P in K]?: T<P>[] } | (K extends infer U extends 1 ? 2 : 3);\nabstract class C<T> { constructor(private x: Map<string, T[]>) {} m<U>(a?: U): asserts a is U { return <any>a!; } }\nconst f = <T,>(x: T): x is T => x as T;\n"),
    (Language::Python, "lazy from a import b\n@d\nasync def f(a, /, *b, c: int = 1, **e) -> x:\n    match a:\n        case {'k': [1, *r]} | P(q=2) if z:\n            return t'{a!r:>{w}} {b}'\n    try:\n        x[1:2] = (yield)\n    except* E, F:\n        pass\n"),
    (Language::Java, "package a;\n@A(b = 1) public sealed class C<T extends D & E> permits F {\n  int[] x = {1, 2};\n  <U> U f(List<Map<U, ?>>... a) { return switch (a) { case P(var b, int c) when c > 1 -> (d) -> e::new; default -> { yield \"\"\"\n x\"\"\"; } }; }\n}\n"),
    (Language::Rust, "#[a(b)]\nimpl<'a, T: for<'b> Fn(&'b u8) -> u8> A<T> for B { fn f(&mut self) -> Vec<Vec<u8>> { let Some(x) = y else { return r#\"z\"# }; match x { A { b, .. } if c => |d| d.0.1?, 1..=2 => m![a, (b)], _ => {} } } }\n"),
    (Language::Ruby, "class A < B\n  def f(a, *b, c: 1, &d) = a\n  x = <<~T + %w[a b].map { |i| \"#{i}\" }.to_s\n    h #{y ? :z : ?q}\n  T\n  case x\n  in {a: [Integer => b, *]} if c then /r#{1}/i\n  end\n  foo a, b: 1 do |(m, n), o| m / n end rescue nil\nend\n"),
    (
        Language::Go,
        "package p\n\nimport f \"fmt\"\n\ntype T[K comparable, V ~int | []K] struct {\n\t*K `t`\n\tm map[K]<-chan V\n}\n\nfunc (t *T[K, V]) F(a, b int, c ...func() (x K)) (err error) {\nL:\n\tfor i, v := range t.m {\n\t\tif x, ok := <-v; ok && i != (T[int, int]{}) {\n\t\t\tcontinue L\n\t\t}\n\t}\n\tswitch y := any(a).(type) {\n\tcase nil, *int:\n\t\tgo func() { t.m[1:2:3] <- 'é' }()\n\tdefault:\n\t\tselect {\n\t\tcase z := <-c:\n\t\t\ty.x, _ = 0x1p-2, []T{{1, 2}, 3: {a: b}}\n\t\t}\n\t}\n\treturn\n}\n",
    ),
];

fn parse(l: Language, src: &str) -> ParserReturn<'_> {
    let t = SourceType::new(l).with_jsx(l != Language::TypeScript);
    let r = Source::from_str(src, t).parse();
    r.program.to_json(JsonOptions::default());
    for n in r.program.root().descendants() {
        n.text(); // panics if a span is out of range or splits a character
    }
    r
}

#[test]
fn samples_are_valid() {
    for (l, src) in SAMPLES {
        assert!(parse(l, src).diagnostics.is_empty(), "{l:?}: {:?}", parse(l, src).diagnostics);
    }
}

/// Memory left over from another source, valid or not, must not show.
#[test]
fn reused_memory_changes_nothing() {
    // Too deep, which parses twice.
    let deep = "(".repeat(5000);
    let mut parser = Parser::new();
    let mut check = |l, src| {
        let ret = parser.parse(Source::from_str(src, SourceType::new(l)));
        let fresh = Source::from_str(src, SourceType::new(l)).parse();
        assert_eq!(ret.program.to_json(JsonOptions::default()), fresh.program.to_json(JsonOptions::default()));
        assert_eq!(ret.diagnostics, fresh.diagnostics);
        assert_eq!(ret.comments, fresh.comments);
        assert_eq!(ret.module_record, fresh.module_record);
        parser.recycle(ret);
    };
    for (_, src) in SAMPLES {
        for (l, _) in SAMPLES {
            check(l, src);
        }
    }
    check(Language::Python, &deep);
    check(Language::Python, "a = 1");
}

#[test]
fn truncated_everywhere() {
    for (l, src) in SAMPLES {
        for i in (0..src.len()).filter(|i| src.is_char_boundary(*i)) {
            parse(l, &src[..i]);
            parse(l, &src[i..]);
        }
    }
}

#[test]
fn mutated() {
    let junk = [
        "", "(", ")", "{", "}", "[", "]", "<", ">", "\"", "'", "`", "/", "\\", "#", "@", "$", "\n", "\0", "é", "😀", "=", ":", "|", "?",
        "end ", "<<~A", "%", "0x", "1e", "\u{feff}", "/*", "#{", "${", "r#",
    ];
    // `POLYPARSE_FUZZ=<seed>` runs a longer search from another starting point.
    let extra: Option<u64> = std::env::var("POLYPARSE_FUZZ").ok().and_then(|s| s.parse().ok());
    let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ extra.unwrap_or(0);
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for round in 0..if extra.is_some() { 60_000 } else { 3000 } {
        // Every sample through every parser.
        let (_, src) = SAMPLES[round % SAMPLES.len()];
        let mut s = src.to_string();
        for _ in 0..1 + next(3) {
            let (a, b) = (next(s.len()), next(6));
            let b = (a + b).min(s.len());
            if s.is_char_boundary(a) && s.is_char_boundary(b) {
                s.replace_range(a..b, junk[next(junk.len())]);
            }
        }
        for (l, _) in SAMPLES {
            let t = Instant::now();
            parse(l, &s);
            assert!(t.elapsed() < Duration::from_secs(2), "{l:?} is slow on {s:?}");
        }
    }
}

#[test]
fn deep_nesting() {
    for (l, open, close) in [
        (Language::JavaScript, "[", "]"),
        (Language::JavaScript, "(", ")"),
        (Language::JavaScript, "(a = ", ") => 1"),
        (Language::JavaScript, "`${", "}`"),
        (Language::TypeScript, "a ? (b) : ", ""),
        (Language::TypeScript, "f<T>(", ")"),
        (Language::Python, "(", ")"),
        (Language::Python, "not ", ""),
        (Language::Java, "class A {", "}"),
        (Language::Rust, "mod a {", "}"),
        (Language::Ruby, "(", ")"),
        (Language::Ruby, "[", "]"),
        (Language::Ruby, "a ", ""),
        (Language::Ruby, "a { ", "}"),
        (Language::Ruby, "\"#{", "}\""),
        (Language::Ruby, "{'a': ", "}"),
        (Language::Ruby, "a \"#{", "}\""),
        (Language::Ruby, "a *(", ")"),
        (Language::Ruby, "x a: if b then ", " end"),
        (Language::Ruby, "case 1\nin \"#{", "}\"\nend"),
    ] {
        for n in [30, 200, 50_000] {
            let inner = if l == Language::Java || l == Language::Rust { "" } else { "1" };
            let src = open.repeat(n) + inner + &close.repeat(n);
            let t = Instant::now();
            let r = parse(l, &src);
            assert!(t.elapsed() < Duration::from_secs(10), "{l:?} {open:?} x{n} took {:?}", t.elapsed());
            assert_eq!(r.diagnostics.is_empty(), n < 1000, "{l:?} {open:?} x{n}: {:?}", r.diagnostics.first());
        }
    }
}

#[test]
fn deep_regular_expressions() {
    for (open, close) in [("(", ")"), ("(?<!", ")"), ("[", "]"), ("[a--", "]"), ("(?<a>|", ")"), ("{", ""), ("\\p{L", ""), ("\\u{1", "")] {
        for n in [30, 20_000] {
            for close in [close, ""] {
                let src = format!("/{}a{}/v", open.repeat(n), close.repeat(n));
                let t = Instant::now();
                parse(Language::JavaScript, &src);
                assert!(t.elapsed() < Duration::from_secs(10), "{open:?} x{n} took {:?}", t.elapsed());
            }
        }
    }
}

#[test]
fn many_named_groups() {
    const COUNT: usize = 20_000;
    let nested: String = (0..COUNT).map(|i| format!("(?<a{i}>")).collect::<String>() + &")".repeat(COUNT);
    let siblings = "(?<a>)|".repeat(COUNT);
    let references: String = (0..COUNT).map(|i| format!("(?<a{i}>)\\k<a{i}>")).collect();
    for src in [nested, siblings, references] {
        let t = Instant::now();
        let src = format!("/{src}/");
        assert!(parse(Language::JavaScript, &src).diagnostics.is_empty());
        assert!(t.elapsed() < Duration::from_secs(10), "took {:?}", t.elapsed());
    }
}

/// Each level needs a guess, so repeating failed ones would double the time per level.
#[test]
fn nested_infer_constraints() {
    for (open, close) in [("[infer U extends ", " ? 1 : 0]"), ("() => infer U extends ", " ? 1 : 0")] {
        for n in [30, 200] {
            let src = format!("type A<T> = T extends {}1{} ? 1 : 0;", open.repeat(n), close.repeat(n));
            let t = Instant::now();
            let r = parse(Language::TypeScript, &src);
            assert!(t.elapsed() < Duration::from_secs(10), "{open:?} x{n} took {:?}", t.elapsed());
            assert!(r.diagnostics.is_empty(), "{open:?} x{n}: {:?}", r.diagnostics.first());
        }
    }
}

#[test]
fn recovery_keeps_the_rest() {
    let cases = [
        (Language::JavaScript, "let a = ;\nfunction ok() {}", "ok"),
        (Language::TypeScript, "type A = ;\ninterface ok {}", "ok"),
        (Language::Python, "x = = 1\ndef ok(): pass\n", "ok"),
        (Language::Java, "class A { int x = ; void ok() {} }", "ok"),
        (Language::Rust, "fn a() { let = 1; }\nfn ok() {}", "ok"),
        (Language::Go, "package p\nvar x = )\nfunc ok() {}\n", "ok"),
        (Language::Ruby, "x = )\ndef ok; end\n", "ok"),
    ];
    for (l, src, name) in cases {
        let r = parse(l, src);
        assert!(!r.diagnostics.is_empty() && !r.fatal_error);
        let found = r.program.root().descendants().any(|n| {
            let k = n.kind();
            k != Kind::Error && (n.str("name") == Some(name) || n.str("ident") == Some(name) || n.str("id") == Some(name))
        });
        assert!(found, "{l:?} lost the code after the error");
    }
}

#[test]
fn deep_nesting_in_go() {
    for (open, close) in [("(", ")"), ("[]", "int"), ("- ", "1"), ("func() { _ = ", " }"), ("T{", "}"), ("<-chan ", "int")] {
        for n in [30, 200, 50_000] {
            let close = if close.ends_with(['t', '1']) && close.len() < 4 { close.to_string() } else { close.repeat(n) };
            let inner = if matches!(open, "(" | "func() { _ = ") { "1" } else { "" };
            let src = format!("package p\nvar x = {}{inner}{close}\n", open.repeat(n));
            let t = Instant::now();
            let r = parse(Language::Go, &src);
            assert!(t.elapsed() < Duration::from_secs(10), "{open:?} x{n} took {:?}", t.elapsed());
            assert_eq!(r.diagnostics.is_empty(), n < 1000, "{open:?} x{n}: {:?}", r.diagnostics.first());
        }
    }
}
