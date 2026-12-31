//! Snippets each language must accept or reject.

use polyparse::{Language, Source, SourceType};

fn errors(ty: SourceType, src: &str) -> Vec<String> {
    Source::from_str(src, ty).parse().diagnostics.iter().map(|d| d.render("test", src)).collect()
}

#[track_caller]
fn accept(ty: SourceType, all: &[&str]) {
    let bad: Vec<_> = all.iter().filter_map(|s| errors(ty, s).into_iter().next()).collect();
    assert!(bad.is_empty(), "rejected valid code:\n{}", bad.join("\n"));
}

#[track_caller]
fn reject(ty: SourceType, all: &[&str]) {
    let bad: Vec<_> = all.iter().filter(|s| errors(ty, s).is_empty()).collect();
    assert!(bad.is_empty(), "accepted invalid code: {bad:#?}");
}

fn lang(l: Language) -> SourceType {
    SourceType::new(l)
}

#[test]
fn javascript() {
    let t = lang(Language::JavaScript);
    accept(t, &[
        "a = b\n/c/g.d",
        "x = a++ / 2; y = /=/.test(z); if (a) /re/.exec(b)",
        "`a${`b${c}`}d`; tag`\\u`; a?.b?.[c]?.(d) ?? e",
        "((a, b = 1, {c, ...d}, [e,,f]) => ({}))(...g)",
        "async () => { for await (const x of y) await z; }",
        "async (x) => x; async x => x; async(x); async\nfoo()",
        "class A extends B { #x = 1; static { this.y = 2 } get a() { return #x in this } static async *[b]() {} 'c' = 3; static static }",
        "let yield_ = function* () { yield; yield* a; yield b }",
        "label: for (;;) { continue label }",
        "import a, { b as c, default as d, 'x y' as e } from 'm' with { type: 'json' }; export * as ns from 'n'; export default class {}",
        "import('x').then(import.meta.url)",
        "({ get, set, async, get a() {}, set a(b) {}, async *b() {}, [c]: d, 'e': f, 1: g, __proto__: null })",
        "[a, b.c, ...d[0]] = [...x]; ({ a, b: { c = 1 }, ...d } = e)",
        "1_000n + 0xFFn + .5e-3 + 0b11 + 0o17; a ** -b; (-a) ** b",
        "do x(); while (0) y()",
        "const a = <div a='1' {...b} c={d}>text &amp; {e} <></> <A.B x:y='z' /></div>",
        "function f() { new.target } new a.b(c).d; new (f())(); new x",
        "if (a) ; else b; var let_; of = 1; get = 2",
        "a\n++b\n--c",
        "a ?? (b || c) ?? d; (a && b) ?? c",
        "#!/usr/bin/env node\nx",
        "x = {}\n[1].a\n;(1)",
    ]);
    reject(
        t,
        &[
            "a b",
            "let x = ;",
            "if (a",
            "{",
            "-a ** b",
            "a ?? b || c",
            "a && b ?? c",
            "x = {a: 1, b: }",
            "1 = 2",
            "class A { constructor",
            "`${a",
            "/a",
            "'a\nb'",
            "await: 1",
            "a => {} ()",
            "for (const x of y, z);",
            "<a></b>",
            "new a?.b()",
            "class extends B {}",
        ],
    );
}

/// Rules that JavaScript engines check before running anything.
#[test]
fn javascript_early_errors() {
    let module = lang(Language::JavaScript);
    let script = module.with_module(false);
    for t in [module, script] {
        accept(t, &[
            "a: b: for (;;) { switch (1) { case 1: continue a; default: break; } }",
            "a: { (function () { a: ; })(); break a } a: ;",
            "class A extends B { constructor(x = super()) { (() => super.y)() } z = () => super.z; static { new.target } }",
            "x = { m() { return super.a }, get b() { return super.b }, eval: 1, static: 2 }; x.let; class C { static static() {} yield() {} }",
            "class A { x = { arguments: 1 }; y = function () { return arguments } }",
            "function f(a) { 'use strict'; function g(b = 1) {} } function h(x = new.target) {}",
            "function* g() { function f() {} (x = yield); yield (y) => 1 } async function h(x = async () => await 1) {}",
            "x = { __proto__: 1, ['__proto__']: 2, __proto__() {} }; ({ __proto__: a, __proto__: b } = {})",
            "'\\0 \\x01 \\\\1'; 0.5; 0; delete x.y; eval('x'); typeof arguments",
            r"/^(?:\d+|[^\]\\]*)$/; /{{(.+?)}}/; /\p{L}\_[\-\_]\</; /(?<y>\d)-\k<y>/; /(?<a>)|(?<a>)/; /\1(a)\2/",
            r"/[\p{L}--[[a-z]&&[^aeiou]]--\q{ab|c}]/v; /\u{1f600}[😀-😁]/u; /(?i-m:a)(?=b)*/; /a{1/; /]/; /[\d-x]/; /[]/; /[^]/",
        ]);
        reject(
            t,
            &[
                "break",
                "switch (1) { case 1: continue }",
                "a: { continue a }",
                "for (;;) { () => { break } }",
                "a: for (;;) { function f() { break a } }",
                "a: { a: ; }",
                "super.x",
                "function f() { super.x }",
                "class A { constructor() { super() } }",
                "class A extends B { m() { super() } }",
                "() => new.target",
                "class A { x = () => arguments }",
                "class A { static { await 1 } }",
                "class A { static { return } }",
                "class A { constructor() {} constructor() {} }",
                "class A { #x; m() { delete this.#x } }",
                "class implements {}",
                "class A { m() { with (a) b } }",
                "function* g(x = yield) {}",
                "async (x = await 1) => 1",
                "async () => { for await (x in y) ; }",
                "function f(a = 1) { 'use strict' }",
                "function f(eval) { 'use strict' }",
                "function public() { 'use strict' }",
                "function f() { 'a'; 'use strict'; 010 }",
                "while (1) a: function f() {}",
                "x = { __proto__: 1, '__proto__': 2 }",
                "/(/",
                "/)/",
                "/a**/",
                "/{1}/",
                "/a{2,1}/",
                "/[b-a]/",
                "/[😀-😁]/",
                "/(?<a>)(?<a>)/",
                "/(?<a>)\\k<b>/",
                "/(?<=a)*/",
                "/(?-:a)/",
                "/(?=a)*/u",
                "/\\-/u",
                "/\\1/u",
                "/]/u",
                "/\\u{110000}/u",
                "/\\P{RGI_Emoji}/v",
                "/[a--b&&c]/v",
                "/[^\\q{ab}]/v",
                "/[(]/v",
            ],
        );
    }
    // Strict mode, which modules are always in.
    let strict = [
        "var package",
        "let.x = 1",
        "x = { static }",
        "yield: 1",
        "eval = 1",
        "arguments++",
        "[eval] = x",
        "({ x: arguments = 1 } = y)",
        "(eval) => 1",
        "try {} catch (eval) {}",
        "delete x",
        "with (a) b",
        "010",
        "09.5",
        "'\\1'",
        "if (1) function f() {}",
        "function f() { var await }",
    ];
    accept(script, &strict);
    reject(module, &strict);
    // Node wraps scripts in a function.
    accept(script, &["return"]);
    reject(module, &["return", "import { static } from 'a'", "import eval from 'a'", "export { let }"]);
    reject(script, &["import.meta"]);
}

#[test]
fn typescript() {
    let t = lang(Language::TypeScript);
    accept(t, &[
        "let x: Map<string, Array<number>> = new Map<string, number[]>()",
        "f<T>(x); a < b > c; a<b>`t`; const g = f<string>; x as unknown as T; y satisfies U; z!; <T>w",
        "type A<in out T extends K = D> = T extends (infer U extends string)[] ? U : never",
        "type M = { readonly [K in keyof T as `x${K}`]?: T[K] }; type N = { -readonly [K in T]-?: K }",
        "type F = new (...a: any[]) => void; type G = abstract new () => T; type H = (this: X, a?: b) => asserts a is c",
        "interface A<T> extends B<T>, C.D { (x: a): b; new (y): z; m?<U>(p: U): void; readonly q: r; [k: string]: v; get g(): h; set g(v) }",
        "abstract class A<T> extends B<T> implements C, D { private readonly x?: number = 1; declare y; constructor(public a, protected override b?) { super() } abstract m(): void; static #p!: q; m2(): void; m2() {} }",
        "enum E { A, B = 1 << 2, 'c' } declare const enum F {} declare module 'm' { export = x } namespace A.B { export let c }",
        "import type { A } from 'a'; import { type B, type as as } from 'b'; import x = require('y'); export type { C }; export as namespace Z",
        "function f(x: string): number; function f(x: any) { return 1 } declare function g(): void; declare global { var z }",
        "const f = <T,>(x: T): x is T => x; const h = async <T>(x: T): Promise<T> => x",
        "@dec() class A { @a.b x; @c() m(@d p) {} } let t: [a: string, b?: number, ...c: d[]]",
        "a ? (b) : c => d; a ? (b, c) : d; let u: unique symbol; let i: import('x').Y<Z>; let q: typeof a.b<c>",
        "type T = | A | B; type O = -1 | `a` | null; for (const x of <any>y) ;",
        "using x = y; accessor; class Q { accessor z = 1 }",
        "x = y as any as Array<Array<Array<number>>>; a?.b!.c; let v = a! + b",
        "type Equal<T, U> = (<V>() => V extends T ? 1 : 2) extends <V>() => V extends U ? 1 : 2 ? true : false",
        "type A<T> = T extends abstract new () => T extends 1 ? 2 : 3 ? 4 : 5; type B<T> = T extends (x: T) => x is T extends 1 ? 2 : 3 ? 4 : 5",
        "declare var package: any; declare function f(eval: any): any; interface A { static: any; let(): void } enum E { package }",
        "type A<T> = T extends (x: [T extends 1 ? 2 : 3]) => T ? 4 : 5; type B<T,> = [T,]; class C { x = arguments }",
        "type A<T> = T extends () => infer R extends string ? 2 : 3 ? 4 : 5; type B<T> = T extends () => (infer R extends string) ? 4 : 5",
    ]);
    accept(t.with_jsx(true), &["const a = <A<string> b={c}>{d as e}</A>; const f = <T,>(x: T) => <div>{x}</div>"]);
    reject(
        t,
        &[
            "let x: = 1",
            "type = ;",
            "interface A { x: }",
            "enum { A }",
            "class A { x: number y }",
            "function f(x: string { }",
            "let a: Array<number = 1",
            "type A<T> = T extends () => infer R extends string ? 4 : 5;",
            "type A<T> = T extends (x: T extends 1 ? 2 : 3) => T ? 4 : 5;",
            "type A = B<C,>;",
            "let x: public;",
            "interface package {}",
            "if (a) ;",
            "a: function f() {}",
            "eval = 1",
            "/\\1/",
        ],
    );
}

#[test]
fn python() {
    let t = lang(Language::Python);
    accept(
        t,
        &[
            "def f(a, /, b: int = 1, *c, d, **e) -> str: ...\n",
            "x = f'a{b!r:>{w}}{c=}' rf'{d[\"e\"]}' + b'z'\n",
            "match x:\n    case [1, *_, {'a': b, **c}] | P(q, r=2) as s if t: pass\n    case -1.5 | a.b: pass\n",
            "match = 1; case = match[0]; type = 2; print(match)\n",
            "async def f():\n  async with a as b, c: pass\n  async for x in y: await z\n  return [i async for i in j if k]\n",
            "with (open(a) as b, open(c) as d,): pass\n",
            "try: pass\nexcept* (A, B) as e: pass\nelse: x\nfinally: y\n",
            "lazy import a.b as c, d\nlazy from . import (e, f)\nlazy = 1; lazy(2); lazy.x\n",
            "t'a{b!r:>{c}}' rt\"{ d }{e=}\"\n",
            "try: pass\nexcept A, B: pass\ntry: pass\nexcept* C, D: pass\n",
            "[*a for a in b]; {*a for a in b}; {**a for a in b}; (*a for a in b); f(*a for a in b)\n",
            "class A[T: int, *U, **V](B, metaclass=C): x: int = 1\ntype X[T] = list[T]\n",
            "lambda *a, b=1, **c: (yield)\n",
            "if (n := len(a)) > 1: a[1:2, ::3, ...] = b,\nelif c: pass\nelse: d\n",
            "a = b = *c, d; e @= f; not g in h; i is not j; k if l else m\n",
            "global_ = [\n  1,\n\n# c\n 2]\n\tx\n".trim_end_matches("\tx\n"),
            "from . import a; from ..b.c import (d as e, f,); import g.h as i\n",
            "@a.b(c)\n@d\ndef f(): return\n",
            "if a:\n\tb\n\tif c:\n\t\td\ne",
            "0xFF + 0b1 + 1_0.5e-3j\n",
        ],
    );
    reject(
        t,
        &[
            "def f(:\n",
            "if x\n  y\n",
            "  x\n y\n",
            "a = = b\n",
            "f(a=1, b)\n",
            "x = 'abc\n",
            "(1, 2\n",
            "for x y: pass\n",
            "if a:\nb\n",
            "1 = x\n",
            "f'{a'\n",
            "class A(: pass\n",
        ],
    );
}

#[test]
fn java() {
    let t = lang(Language::Java);
    accept(t, &[
        "package a.b; import static c.D.*; import e.F; public final class A<T extends B & C> extends D<T> implements E, F {}",
        "class A { int x = 1, y[] = {1, 2,}; static { } { } A(int... a) throws E { this(); } <T> T f(final T t) { return t; } }",
        "record P(int x, @N String... y) implements Q { P { } static int z; }",
        "sealed interface S permits A, B { default void f() {} } non-sealed class A implements S {}",
        "enum E implements F { A(1) { void f() {} }, @X B, ; int g; }",
        "@interface A { int x() default 1; String[] y() default {}; }",
        "class A { void f() { var x = switch (o) { case Integer i when i > 1 -> i; case P(int a, var b) -> { yield a; } case null, default -> 0; }; } }",
        "class A { void f() { switch (x) { case 1, 2: a(); break; default: } for (int i = 0, j = 1; i < j; i++, j--) ; for (var x : y) {} } }",
        "class A { Object o = (Runnable & Serializable) () -> {}; Object p = (a) -> b, q = (int a, int b) -> a + b, r = A::new, s = int[]::new, t = List<String>::size; }",
        "class A { void f() { try (var a = b; c) { } catch (X | Y e) { } finally { } synchronized (z) { } assert a : b; l: while (true) break l; } }",
        "class A { String s = \"\"\"\n  hi \\\n  \"x\"\n  \"\"\"; char c = '\\u0041'; long l = 0x1FL; double d = 1e-3 + .5f + 0x1p3; }",
        "class A { int x = a < b ? c : d; boolean y = a instanceof B<?> b && !(c instanceof D); List<List<Integer>> z = new ArrayList<>() {}; int w = b >>> 2; int[][] v = new int[3][]; }",
        "class A { void f() { a.<T>g().new B(); int yield_ = (int) +1; int k = (b) + 1; X.super.h(); this.<T>i(); } }",
    ]);
    reject(
        t,
        &[
            "class A { int x = ; }",
            "class A { void f( { } }",
            "class { }",
            "class A { void f() { return 1 } }",
            "class A {",
            "class A { int 1x; }",
            "class A { void f() { x + 1; } }",
            "class A { String s = \"a\n\"; }",
        ],
    );
}

#[test]
fn rust() {
    let t = lang(Language::Rust);
    accept(t, &[
        "#![a(b = \"c\")] #[cfg(all(feature = \"x\", not(test)))] #[derive(A, B::C,)] #[doc = \"d\"] #[a::b{c}] #[unsafe(no_mangle)] fn f() {}",
        "pub impl(crate) trait A { final fn f() {} } impl(in a::b) unsafe trait C {} impl (A) for B {} fn g() { super let x = 1; }",
        "#![a] use a::{self, b::*, c as _}; pub(in x::y) mod m { } extern crate z;",
        "fn f<'a, T: 'a + ?Sized + for<'b> Fn(&'b u8) -> R, const N: usize>(x: &'a mut T, (a, ..): (u8, u8)) -> impl Tr + 'a where T: X<Y = Z> { }",
        "struct A; struct B(pub u8, C); struct D<T> where T: E { #[f] g: T } enum E { A, B(u8), C { x: u8 } = 3 } union U { a: u8 }",
        "unsafe impl<T> !Send for A<T> {} impl A { pub const X: u8 = 1; async unsafe extern \"C\" fn f(&mut self) {} type T = u8; }",
        "trait T: A + B { type X<'a>: C where Self: 'a; const N: u8; fn f(self: Box<Self>) {} }",
        "fn f() { let Some(x) = y else { return }; if let A | B = c && d {} while let Some(_) = e.pop() {} 'l: loop { break 'l 1; } }",
        "fn f() { match x { 0..=9 | b'a'..=b'z' => 1, A { b, ref c, .. } if d => { } &(mut e) => 3, [a, .., b] => 4, x @ 1.. => 5, _ => 6, } }",
        "fn f() { let c = move |x: u8, &y| -> u8 { x }; || a; a.b.0.1; a?.await; x as u8 as u16 > y; (a < b) as u8; a..; ..=b; &&a; *b += -c }",
        "fn f() { if x == (S { a: 1 }) {} S { a, b: 2, ..c }; Vec::<u8>::new(); <T as U>::V; a::<B>(c); [0u8; 4]; [1, 2,] }",
        "trait T { fn f(u8); fn g(&u8, A<B>) {} fn h(&mutself); }",
        "m!(\"\\n\\x7f\\u{1F600}\\\n  a\", b\"\\xff\", c\"\\xff\\u{41}\", '\\'', b'\\\\', r\"\\q\", br#\"\\q\"#, 'a);",
        "macro_rules! m { ($($x:expr),* $(,)?) => { $($x)* }; } m![a b, (c)]; fn f() { m! { } m!() + 1; }",
        "fn f() { r#\"a\"b\"#; b\"x\"; c\"y\"; 'a'; '\\u{41}'; 1_000u64; 1.0e-3f32; 0xFFi8; 1.max(2); r#type; }",
        "fn f() { if a {} else if b {} else {} match a {} - 1; unsafe { }; const { 1 }; async move { } ; return; }",
        "static mut X: Option<Box<dyn Fn(u8) -> u8 + Send>> = None; type P = *const fn(u8, ...) -> !; const _: () = ();",
        "/* a /* b */ c */ /// doc\nfn f() { let x: Vec<Vec<u8>> = y; let z = a >> b; let w = a >= b; w >>= 1; }",
    ]);
    reject(
        t,
        &[
            "fn f( {}",
            "fn f(u8) {}",
            "impl A { fn f(& &self) {} }",
            "impl A { fn f(&mutself) {} }",
            "extern \"C\" { fn f(u8); }",
            "trait A { fn f() { fn g(u8) {} } }",
            r#"m!("a\ b");"#,
            r#"m!(b'\q');"#,
            r#"#[doc = "\q"] fn f() {}"#,
            r#"macro_rules! m { () => { "\q" } }"#,
            r#"fn f() { b"\u{41}"; }"#,
            "fn f() { let = 1; }",
            "struct A { x }",
            "fn f() { a b }",
            "fn f() { x as usize < y > z",
            "impl {",
            "fn f() { match x { 1 2 } }",
            "let x = 1;",
            "fn f() { \"abc }",
            "fn f() { a == b == c; }",
            "fn f() {};",
        ],
    );
}

#[test]
fn ruby() {
    let t = lang(Language::Ruby);
    accept(t, &[
        "return :a\nreturn *b\nreturn /x/\nbreak -1\nnext [1]",
        "foo ? :a : :b\nx = a ? 'b' : 'c'\nx ? y.z : w\nx ? {a: 1} : [b]\n(x ? y : z).a\na.b? ? c : d",
        "a = b.c ? d : e\nputs(a ? \"#{b}\" : nil)\nx ? 1 : 2 if y",
        "foo.map(&:bar).each { |a, b = 1, *c, d:, e: 2, **f, &g| a }",
        "foo do |a, (b, c)|\n x\nrescue E\n y\nelse\n z\nensure\n w\nend",
        "raise Foo, 'bar' unless x && y || z",
        "x = [\n  a, # c\n  b\n]\n{\n  a: 1,\n  'b': 2,\n}.each { }",
        "a = if b\n 1\nelsif c\n 2\nelse\n 3\nend\nb = while x do end",
        "def a(b:, c: 1, **) = b\ndef a b, c: 1\nend\ndef a.b; end\ndef A.b() end\ndef `(x) end",
        "foo a, b do end.bar\nfoo(a) do end\nfoo.bar(1) { }.baz\nlambda do |x| end",
        "case\nwhen a then b\nend\ncase a\nwhen 1; b\nelse c\nend",
        "case x\nin {a: Integer | nil => b, **rest} then 1\nin [A(1, *), B[c: 2], *] unless z\n 2\nin 'a'.. | ..5 | nil\n 3\nin a, b\n 4\nin A::B\n 5\nend",
        "x = <<~A.lines.map(&:strip)\n  b #{<<~C}\n    d\n  C\nA\ny",
        "foo <<~A, b: 1\n  'x\nA\nfoo(<<~A) do |x|\n  \"\nA\n  1\nend",
        "%w[a b].each { }\n%i(a)\n%q{a {b} c}\n%(a #{b})\n%r{/a}x\na % b\na %b\nx = 5 % 3",
        "a /b/, c",
        "$1; $~; $!; $:; @a; @@b; $PROGRAM_NAME; $0",
        "a.\n  b\na\n  .b\n\n  .c # x\n  .d",
        "p((1..2).to_a, 1.., (..3))\na[1..]\na[..-2]\na[1, 2]\nx[-1]",
        "a <<= 1; a **= 2; a &&= b; a ||= c; A::B ||= 1; a[b] ||= []; a.b ||= {}",
        "foo[:a][:b].c = 1\nfoo.a, @b = 1\na, = b\n*, a = b\n(a, b), c = d\nself.a, self[1] = 2",
        "begin; a; rescue; b; end until c",
        "class A::B < C::D; end\nclass ::X; end\nmodule A::B; end\nclass << a; end\nclass A < Struct.new(:a) do end; end",
        "a and b or not c\nx = (y and z)\nredirect_to(a) and return\nx or raise 'y'\na && return",
        "->(a) do end\n-> { }\n->a{ }\nfoo -> { x }, 1\nfoo a, ->(b) { c }",
        "puts \"a\" \\\n  \"b\"\n?a\n?\\n\nx == ?a",
        "alias_method :a, :b\nalias a= b=\nalias [] get\nundef a, []",
        "if a then b end\nif (a) b end".split("\nif (a)").next().unwrap(),
        "unless a\nelse\nend\nuntil a; end\nloop { break }\nfor i in 0...n; end",
        "a.class::B\nself.class.name\nfoo.then { }\nfoo.end\n{if: 1, class: 2}",
        "private def a\nend\nprivate attr_reader :x\nmemoize def b = 1",
        "assert_equal [1], a\nassert_equal({ a: 1 }, b)\nfoo a => b, 'c' => 1\nfoo :a => 1",
        "a !~ /b/\n!a\n!!a\n-a.b\n+1\n~a\na.!\na != b",
        "printf(\"%d\\n\", 1)\n\"\\\"\"\n'\\\\'\n\"\\#{x}\"\n'#{x'",
        "def a\n  yield(1, b: 2)\n  yield\n  yield [1]\n  super\n  super()\n  super a\nend",
        "it 'x' do\n expect { a }.to change { b }.by(1)\n expect(a).to be > 1\n expect(a).to eq(b), 'c'\nend",
        "x = y if z rescue w\nx += y rescue z\nx = a rescue b if c",
        "while a = b.c and d\nend\nwhile (a) do end\nuntil x.y do z end",
        "a = {}\na = { }\nfoo({})\nfoo { {} }\nfoo { |x| { a: x } }",
        "foo(&)\nfoo(*)\nfoo(**)\nfoo(a, ...)".split("\nfoo(a").next().unwrap(),
        "def x?(a) a end\ndef x!; end\nx? 1\nx! a, b\nx?(1)",
        "a&.b\na &.b\na & b\na &b\na && b",
        "a ? b : c ? d : e\na ? (b) : (c)\na ?\n  b :\n  c\na == 1 ? 'x' : 'y'\na ? b[:c] : d\na ? A : B",
        "puts a.b c, d: e if f\nputs [a, b].max\nputs -x\nputs(-x)\nputs (1 + 2) * 3\nputs (1), 2",
        "=begin\nx\n=end\na\n__END__\n)))",
        "a.each do |b| b.c do |d| end end\na = b do end\na = b c do end",
    ]);
    reject(
        t,
        &[
            "def",
            "class foo; end",
            "end",
            "foo(",
            "[1, 2",
            "{a: 1",
            "if x",
            "def a; b",
            "'abc",
            "<<~A\nx\n",
            "x = ",
            "a + ",
            "1 = 2",
            "foo.",
            "case x\nend",
            "a b c d: )",
            "foo { |x }",
            "while x",
            "a ? b",
            "1 2",
            "%w[a b",
            "begin; rescue",
            "@",
            "x = 1 y",
            "a && b c",
            "[b 1]",
            "foo 1, bar 2",
            "::b",
            "return a: 1",
            "/a/q",
            "def f(a:, b) end",
            "-> a, { }",
            "a += 1, 2",
        ],
    );
}

/// Cases where Ruby's reading depends on spacing or on which names are variables.
#[test]
fn ruby_ambiguities() {
    let shape = |src: &str| {
        let r = Source::from_str(src, lang(Language::Ruby)).parse();
        assert!(r.diagnostics.is_empty(), "{src}: {:?}", r.diagnostics);
        let last = r.program.root().list("body").last().unwrap();
        format!("{:?}", last.kind())
    };
    for (src, want) in [
        ("a -1", "MethodCall"),
        ("a = 1; a -1", "BinaryCall"),
        ("a [1]", "MethodCall"),
        ("a = 1; a [1]", "Index"),
        ("a = 1; a b", "MethodCall"),
        ("a = 1; a { }", "MethodCall"),
        ("/(?<a>.)/ =~ b; a /2", "BinaryCall"),
        ("a, b = foo 1 rescue 2", "RescueModifier"),
        ("a = foo 1 rescue 2", "Assignment"),
        ("a..\nb", "Range"),
        ("A::B 1", "MethodCall"),
        ("!a.b", "UnaryCall"),
    ] {
        assert_eq!(shape(src), want, "{src}");
    }
}

#[test]
fn fixtures() {
    for (language, name, src) in [
        (Language::Ruby, "app.rb", include_str!("ruby/app.rb")),
        (Language::Ruby, "idioms.rb", include_str!("ruby/idioms.rb")),
        (Language::Ruby, "spec.rb", include_str!("ruby/spec.rb")),
        (Language::Ruby, "tricky.rb", include_str!("ruby/tricky.rb")),
        (Language::TypeScript, "tricky.ts", include_str!("typescript/tricky.ts")),
        (Language::Java, "Tricky.java", include_str!("java/Tricky.java")),
    ] {
        let found = errors(lang(language), src);
        assert!(found.is_empty(), "{name}: {}", found[0]);
    }
}

/// Mistakes that only the languages' own parsers used to catch.
#[test]
fn strictness() {
    reject(
        lang(Language::JavaScript),
        &[
            "[...a, b] = c",
            "[...a,] = b",
            "({...{a}} = b)",
            "function f(...a, b) {}",
            "([a]) = 1",
            "[(a = 1)] = 1",
            "({get a(b) {}})",
            "({set a() {}})",
            "class A { get constructor() {} }",
            "class A { constructor = 1 }",
            "class A { static prototype() {} }",
            "if (1) class A {}",
            "while (1) function f() {}",
            "if (1) let a",
            "for (let a = 1 of b);",
            "for (const a;;);",
            "for (let of b);",
            "let {a};",
            "let let = 1",
            "switch (1) { default: default: }",
            "/a/gg",
            "/a/z",
            "01n",
            "1.5n",
            "0_1",
            "a\\u{2F}b",
            "async () => { await 1 ** 2 }",
            "class A { #x; f() { 1 + #x in a } }",
            "{ import a from 'a' }",
            "function f() { export let a }",
        ],
    );
    accept(
        lang(Language::JavaScript),
        &[
            "[a, ...b] = c; ({a, ...b.c} = d); [...[a, b]] = c",
            "[(a), (b.c)] = d",
            "if (1) var a; else ;",
            "for (var a in b); for (let [a] of b);",
            "/a/dgimsuy; 0x_ && 1".split("; 0x_").next().unwrap(),
            "new import.meta.x()",
            "for (let a, b; ;);",
            "import a, { b } from 'c'",
        ],
    );
    reject(
        lang(Language::TypeScript),
        &["let x: unique string", "import type A, from 'a'", "namespace A;", "@a() (b) class C {}", "declare namespace A { b: number }"],
    );
    let class = |s: &&str| format!("class X {{ {s} }}");
    let method = |s: &&str| format!("class X {{ void m() {{ {s} }} }}");
    let members = [
        "private private int a;",
        "void x;",
        "int a[] = {1,,};",
        "String s = \"\\q\";",
        "void f(int... a, int b) {}",
        "void f(int a,) {}",
        "void f() throws A<B> {}",
        "var a = 1;",
        "record B(int a) { int b; }",
        "interface B { { } }",
        "enum B<T> { C }",
        "class B permits C {}",
        "enum _ {}",
        "abstract { }",
        "record B(final int a) {}",
        "String s = \"\"\"a\"\"\";",
    ];
    let statements = [
        "static int x = 1;",
        "int x = 99999999999;",
        "x = 1_;",
        "A<> b;",
        "try (a()) { }",
        "var x = 1, y = 2;",
        "switch (a) { case 1 -> 2; }",
        "for (a; ;) {}",
        "f = (var a, int b) -> a;",
        "x = super;",
        "_ = 1;",
        "int _;",
        "switch (a) { case default -> a(); }",
    ];
    let java: Vec<String> = members.iter().map(class).chain(statements.iter().map(method)).collect();
    reject(lang(Language::Java), &java.iter().map(String::as_str).collect::<Vec<_>>());
    accept(
        lang(Language::Java),
        &["class X { int x = -2147483648; long y = 0xFFFFFFFFFFFFFFFFL; void m() { int _ = f(); for (var _ : y) {} } }"],
    );
    reject(
        lang(Language::Ruby),
        &[
            "x = foo 1 or 2",
            "x && return 1",
            "[return 1]",
            "[foo -1]",
            "1 + foo [1]",
            "x ? foo :a",
            "x[foo 1 do end]",
            "x = !foo 1",
            "f(not x)",
            "*a, *b = 1",
            "a, *b, = 1",
            "class A < B end",
            "def a..b; end",
            "a&.&.b",
            "f(&b, a)",
            "f(a: 1, b)",
            "def f(a, a); end",
            "def f(*a, *b); end",
            "alias $a b",
            "def f; A = 1; end",
            "def f; class A; end; end",
            "$1 = 1",
            "@1",
            "begin; else; end",
            "foo x = bar 1",
            "foo&.bar, x = 1",
            "return 1 in y",
        ],
    );
    accept(
        lang(Language::Ruby),
        &[
            "x = foo 1 do end",
            "x = y = foo 1",
            "return foo 1 do end",
            "f(foo 1 do end)",
            "!foo 1",
            "foo - 1",
            "x ? foo : a",
            "(x = foo 1) or 2",
            "x && return",
            "class A < B; end",
            "def f; class << self; A = 1; end; end",
            "def f(a, _b, _b); end",
        ],
    );
}

#[test]
fn go() {
    let t = lang(Language::Go);
    let file = |s: &&str| format!("package p\n{s}\n");
    let body = |s: &&str| format!("package p\nfunc f() {{\n{s}\n}}\n");
    let declarations = [
        "import (\n\t\"a\"\n\t. \"b\"\n\t_ \"c\"; d \"d\")",
        "const (\n\tA, B = iota, 1 << iota\n\tC, D\n)\nvar x, y int = 1, 2; var z = 3",
        "type A = B; type C []int; type D [N]int; type E [N * 2]int; type F [...]int",
        "type A[P any] int; type B[P, Q any, R ~int | string] int; type C[P *T,] int; type D[P *struct{}] int; type E[P interface{ ~int }] = []P",
        "type S struct { a, b int; c [3]int `tag`; T; *U; p.V; W[int]; X[int, p.Y]; d []int; e func() }",
        "type I interface { m(a int) (b string); n(); J; p.K; L[int]; ~int | ~[]byte; comparable }",
        "func f(int, ...string) (int, error)\nfunc g(a, b int, c ...string) (d int) { return }\nfunc h[T any](x T) T { return x }",
        "func (r *T[K, _]) m() {}\nfunc (T) n() {}\nfunc (T) o[P any](p P) {}\nvar f func(a, b.C, []d) <-chan int",
        "var a = map[string][]int{\"a\": {1, 2}, \"b\": nil,}\nvar b = [...]struct{ x int }{{1}, 2: {x: 3}}\nvar c = &T{a: 1}\nvar d = []*T{{}}",
        "var a = 0x1F + 0b1_0 + 0o17 + 017 + 1_000.5e-3 + .5 + 0x1.8p-1 + 3i + 08.5\nvar b = 'a' + '\\n' + '\\x41' + '\\u00e9' + '\\''\nvar c = `a\\\nb` + \"\\101\\\"\"",
    ];
    let statements = [
        "if x := f(); x > 0 { } else if y { } else { }\nif (T{}) == x { }\nif f(T{1}) { }",
        "for { }\nfor x { }\nfor i := 0; i < 1; i++ { }\nfor ;; { }\nfor range x { }\nfor i := range 10 { }\nfor k, v = range m { }",
        "switch { case a: b; fallthrough; default: }\nswitch x := y; x { }\nswitch x := y.(type) { case int, []a, func(): }\nswitch a.(type) { }",
        "select { case a <- b: case c, ok := <-d: case <-e: f(); default: }",
        "a, b = b, a; a.b[c] += 1; a++; *p--; a <- <-b; a &^= b &^ c; _ = -a * +b",
        "L: for { break L; continue }\ngoto L\nM:\n}\nfunc g() { N: ; ; ;",
        "go f(); defer func() { }()\n{ }\nvar x int; type T int; const c = 1",
        "a := <-chan int(b); c := (<-chan int)(d); e := []int(nil); f := func(int) { }; g := chan<- int(h); _ = (*T)(p)",
        "f(a, b...); f(a,\n\tb,\n)\nf[int](x); f[int, string](x); _ = a[1:]; _ = a[:2:3]; _ = a[:]; _ = x.(p.T)",
        "x := a.\n\tb().\n\tc()\ny := 1 +\n\t2 /* c */\nreturn",
    ];
    let valid: Vec<String> = declarations.iter().map(file).chain(statements.iter().map(body)).collect();
    accept(t, &valid.iter().map(String::as_str).collect::<Vec<_>>());
    let declarations = [
        "x := 1",
        "func f() int { return 1",
        "type T struct { a }; b",
        "import a",
        "var",
        "func f(a int, string) {}",
        "func f(a ...int, b int) {}",
        "type T[P any,, Q any] int",
        "var a = 08",
        "var a = 1__0",
        "var a = 'ab'",
        "var a = \"\\q\"",
        "var a = 0x",
        "var a = []int{1\n}",
        "func f()\n{ }",
        "type T struct { (A) }",
        "var x int\nimport \"a\"",
        "/* a",
    ];
    let statements = [
        "if x = 1 { }",
        "if x { }\nelse { }",
        "for i := 0; i < 1 { }",
        "a b",
        "a, b",
        "go f",
        "x = [1:2:]",
        "f(a\n)",
        "a[1::2]",
        "switch { x() }",
        "a ? b : c",
        "x = a...",
        "if T{} == x { }",
        "select { case a: b c }",
        "x.(type",
        "a = = b",
    ];
    let invalid: Vec<String> = declarations.iter().map(file).chain(statements.iter().map(body)).collect();
    reject(t, &invalid.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Found by comparing small snippets with `tsc`.
#[test]
fn typescript_rules() {
    accept(
        lang(Language::TypeScript),
        &[
            "interface A<> {} type B<> = 1; (a<b>).c; a<b>?.(); type C = readonly (1 | 2)[]; type D = readonly [1]",
            "abstract class A { protected abstract readonly a: 1; private static override readonly b = 1; public abstract get c(): 1; declare readonly d: 1; static accessor e = 1 }",
            "class A { constructor(private readonly a?: 1, public b = 2, ...c: 3[]) {} set a(b: 1) {} get b(): 1 { return 1 } constructor(a: 1); m<T>(a: T): T { return a } }",
            "const a = { toJSON(this: B): 1 { return 1 }, m<T>(a?: T, b = 1) {}, *g(): any {} }",
            "let x: [a?: 1, ...b: 2[]]; let y: [1, 2?, ...3[]]; enum A { ['a'] = 1, 'b' } try {} catch (e: unknown) {} try {} catch (e: any) {}",
            "declare const a = 1, b = -1, c = E.A, d: 1; declare module 'a' { export const e = 'f' } import type G = require('g'); let h!: 1",
        ],
    );
    reject(
        lang(Language::TypeScript),
        &[
            "import type A, { B } from 'a'",
            "class A { constructor(readonly readonly a: 1) {} }",
            "class A { constructor(readonly private a: 1) {} }",
            "class A { constructor(private {a}: any) {} }",
            "class A { static private a = 1 }",
            "class A { declare declare a: 1 }",
            "class A { accessor readonly a = 1 }",
            "class A { abstract a: 1 }",
            "abstract class A { abstract a = 1 }",
            "abstract class A { abstract m() {} }",
            "class A { readonly m() {} }",
            "type A = { readonly m(): 1 }",
            "function* f(): any;",
            "class A { *m(): any; }",
            "let x: import(A)",
            "let x: import('a', 1)",
            "enum A { [b] = 2 }",
            "let x: [a?: 1, b: 2]",
            "let x!: 1 = 1",
            "let x!",
            "declare let x: 1 = 1",
            "declare const x = 1 + 1",
            "type A = infer U",
            "function f(a?, b) {}",
            "function f(a? = 1) {}",
            "function f(...a?) {}",
            "class A { set a(b): void {} }",
            "class A { set a(b?) {} }",
            "({ get a<T>() { return 1 } })",
            "class A { constructor<T>() {} }",
            "class A { constructor(): 1 {} }",
            "try {} catch (e: string) {}",
            "class A { @a constructor() {} }",
            "module 'a' {}",
            "import type a = b",
            "using x",
            "for (using x in y) {}",
            "let x: readonly 1",
            "a<b>.c",
        ],
    );
}

/// Found by comparing small snippets with `Prism`.
#[test]
fn ruby_rules() {
    accept(
        lang(Language::Ruby),
        &[
            "def slice\n  .slice\nend\ndef nil.a; end\ndef a::b; end",
            "class A.b::C; end\nclass (a)::B; end\nclass self::B < C; end\nmodule @a::B; end",
            "a ..< b\n(a..) != b\na.. << 1\na..<<X\nX",
            "(a == b) == c\na == b && c != d\na < b == c\na == b\n!c",
            "alias $a $b\nalias a b if c\n(alias a b)\nif a then undef b end",
            "case (x in y) when true then 1 end\ncase a and b\nwhen 1 then 2 end",
        ],
    );
    reject(
        lang(Language::Ruby),
        &[
            "def f(A) end",
            "def f(A: 1) end",
            "foo { |a; B| }",
            "->((A, b)) {}",
            "def super.a; end",
            "a == b == c",
            "a <=> b != c",
            "def __FILE__.a; end",
            "alias a @b",
            "undef @a",
            "x = alias a b",
            "foo undef a",
            "case 1 if b\nwhen 1 then 2 end",
            "case x, y = 1\nwhen 1 then 2 end",
            "case x\nin @i then 1 end",
        ],
    );
}

/// Found by comparing small snippets with `rustc`.
#[test]
fn rust_rules() {
    accept(
        lang(Language::Rust),
        &[
            "fn f() { 0x1..2; 0x1.max(2); 1e_3; 1E-3f64; 0b1_u8; 1f16; 0xef32; b\"a\\xff\"; '\\u{1_0}'; 340282366920938463463374607431768211455; } m!(1foo \"a\"b 'a'c);",
        ],
    );
    reject(
        lang(Language::Rust),
        &[
            "fn f() { 1e; }",
            "fn f() { 1.5e; }",
            "fn f() { 0b1.0; }",
            "fn f() { 0x1.0; }",
            "fn f() { 0b1e3; }",
            "fn f() { 1foo; }",
            "fn f() { 1.0u8; }",
            "fn f() { 1i7; }",
            "fn f() { 'a'_; }",
            "fn f() { \"a\"foo; }",
            "fn f() { 'a'u8; }",
            "fn f() { b'é'; }",
            "fn f() { b\"é\"; }",
            "fn f() { '\\u{}'; }",
            "fn f() { '\\u{_1}'; }",
            "fn f() { c\"\\0\"; }",
            "fn f() { '\t'; }",
            "fn f() { 999999999999999999999999999999999999999999; }",
            "m!(1e);",
            "m!(0b12);",
            "m!('a'_);",
        ],
    );
}

/// Errors inside a function that is part of a guess, such as an arrow function's parameters, are kept with their text.
#[test]
fn errors_in_guesses() {
    for src in ["((a = function () { let = ; }) => a)", "((a = class { b c }) => a)"] {
        let r = Source::from_str(src, lang(Language::JavaScript)).parse();
        assert!(!r.diagnostics.is_empty() && r.diagnostics.iter().all(|d| !d.message.is_empty()), "{src}: {:?}", r.diagnostics);
    }
}

/// Found by comparing small snippets with `CPython`.
#[test]
fn python_rules() {
    accept(
        lang(Language::Python),
        &[
            "type A[T: int = 3, *U = *V, **P = [int]] = T\n",
            "match x:\n  case +1 | -1 | 1 + 2j | -1.5 - 2J | 'a' 'b': pass\n  case {'a': 1, -1: 2, b.c: 3, **d,}: pass\n",
            "class A((x for x in y)): pass\n",
            "f'{a:{b:{c}}}' f'{(lambda x: 1)}' f'{a!r}'\n",
            "x[(a := 1):2]; x[a := 1]\n",
            "if a:\n\tb\n\tif c:\n\t    d\ne\n",
            "try: pass\nexcept* A: pass\nexcept* B: pass\n",
            "def f() -> (a, b): pass\n",
        ],
    );
    reject(
        lang(Language::Python),
        &[
            "def f(*, **k): pass\n",
            "x[a:=1:2]\n",
            "try: pass\nexcept*: pass\n",
            "try: pass\nexcept* A: pass\nexcept B: pass\n",
            "match x:\n  case {**a, 'b': 1}: pass\n",
            "match x:\n  case {**_}: pass\n",
            "match x:\n  case 1 as _: pass\n",
            "match x:\n  case 1+2: pass\n",
            "match x:\n  case 1j+2: pass\n",
            "match x:\n  case -a: pass\n",
            "match x:\n  case {a: 1}: pass\n",
            "class A(x for x in y): pass\n",
            "f'{a! r}'\n",
            "f'{a:{b:{c:{d}}}}'\n",
            "f'{lambda x: 1}'\n",
            "1._1\n",
            "def f() -> *a: pass\n",
            "if a:\n\tb\n        c\n",
            "async def f(): await await x\n",
        ],
    );
}

/// Found by comparing small snippets with `go/parser`.
#[test]
fn go_rules() {
    accept(lang(Language::Go), &["package p\nfunc f(a ...int) (b []int)\n", "package p\nfunc f() {\nselect { case a, b := <-c: }\n}\n"]);
    reject(lang(Language::Go), &["package p\nfunc f() (a ...int)\n", "package p\nfunc f() {\nselect { case a, b, c := <-d: }\n}\n"]);
}

/// Found by comparing small snippets with `javac`.
#[test]
fn java_rules() {
    accept(
        lang(Language::Java),
        &[
            "class A { A() { <B>this(); } A(int a) { <B>super(a); } }",
            "class A { double a = 0x0.0000000000001P-1022, b = 4.9e-324, c = 1_0.0_1e1_0, d = 0e-999; float e = 1.4e-45f; }",
            "class A { void m() { switch (a) { case A(var b) -> { } } try (var a = b; c) { } a = b.new C<>(); a = A.super.b(); a = (var b, var c) -> d; a = int[].class; } }",
            "void main() { } int a;",
        ],
    );
    reject(
        lang(Language::Java),
        &[
            "class A { void m() { switch (a) { case var b -> { } } } }",
            "class A { void m() { if (a instanceof var b) { } } }",
            "class A { void m() { try { } catch (var a) { } } }",
            "class A { void m() { try (A a) { } } }",
            "class A { void m() { try (A a = b, c = d) { } } }",
            "class A { void m() { a = new int(); } }",
            "class A { void m() { a = new A<>[1]; } }",
            "class A { void m() { a = b.new C.D(); } }",
            "class A { void m() { a = b.new C[1]; } }",
            "class A { void m() { a = new A<>.C(); } }",
            "class A { void m() { a = (var b[]) -> d; } }",
            "class A { void m() { a = (var... b) -> d; } }",
            "class A { void m() { a = A<B>.class; } }",
            "class A { void m() { a = A.super; } }",
            "class A { void m() { static class B { } } }",
            "class A { void m() { sealed class B { } } }",
            "sealed record A() { }",
            "class A { @X(b = 1,) int a; }",
            "package a; void main() { }",
            "{ }",
            "class A { double a = 1_.5; }",
            "class A { double a = 1._5; }",
            "class A { double a = 1e400; }",
            "class A { double a = 1e-400; }",
            "class A { float a = 1e39f; }",
        ],
    );
}

/// Found by comparing small snippets with `V8`.
#[test]
fn javascript_rules() {
    accept(lang(Language::JavaScript), &["for (let of of b);", "for (let of = 1, a; ;);", "for (let of;;);", "(a?.b)`c`; '\\u{0041}'"]);
    reject(lang(Language::JavaScript), &["for (let of b);", "a?.b`c`", "a?.b.c`d`", "'\\u{}'"]);
}

/// Syntax newer than ES2025, where `tsc` decides.
#[test]
fn newest_javascript() {
    let ok = [
        "import defer * as a from 'a'; import source b from 'b'; import source from from 'c'",
        "import defer from 'a'; import source from 'b'; import defer, { c } from 'c'; import source, * as d from 'd'",
        "import.defer('a'); import.source('b', {}); import.meta",
        "for (await using a of b); for (await using a = b;;); for (await using of of b); for (await using;;);",
        "async function f() { await using a = b, c = d; for await (await using e of f); }",
        "switch (a) { case 1: { using b = c } }",
    ];
    let bad = [
        "import defer a from 'a'",
        "import defer { a } from 'a'",
        "import defer * as a, b from 'a'",
        "import source * as a from 'a'",
        "import source a, { b } from 'a'",
        "import.defer",
        "import.defer()",
        "new import.defer('a')",
        "for (await using a in b);",
        "for (await using a;;);",
        "export using a = b",
        "export await using a = b",
        "switch (a) { case 1: using b = c }",
        "class A { static { await using a = b } }",
    ];
    for language in [Language::JavaScript, Language::TypeScript] {
        accept(lang(language), &ok);
        reject(lang(language), &bad);
    }
    reject(lang(Language::TypeScript), &["declare using a: 1"]);
}
