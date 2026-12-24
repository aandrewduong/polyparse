import type { A, B as C } from "a";
import d, { type E, type as as, default as f } from "b" with { type: "json" };
import * as g from "c";
import h = require("d");
import i = g.j.k;
export * from "e";
export * as l from "f";
export type { A, C };
export { d as default, E as "x y" };
export type m<in out T extends object = {}> = { readonly [K in keyof T as `x${string & K}`]-?: T[K] };
export interface n<T> extends A, C<T> { (x: T): void; new (x: T): n<T>; [k: string]: any; o?(): void; readonly p: T; get q(): T; set q(v: T); }
export enum r { a, b = 1 << 2, "c" = b | 1 }
export const enum s { a = "x" }
export declare namespace t.u { let a: number; function b(): void; }
declare module "v" { export default w; const w: string; }
declare global { interface Window { x: 1 } }
declare function x(a: string, ...b: number[]): asserts a is "y";
declare const y: unique symbol, z: string;
export abstract class aa<T> extends Array<T> implements A, C<T> {
  private static readonly #a = 1;
  declare b: string;
  protected c?: number;
  d!: string;
  accessor e = 1;
  static { this.f; }
  static async *f<U>(this: aa<U>, @dec a?: U): AsyncGenerator<U> { yield* []; await 1; }
  constructor(public a: T, protected readonly b2 = 1, override c2?: T) { super(); }
  abstract g(): void;
  abstract get h(): number;
  get [y]() { return super.length; }
  set i(v: number) { new.target; }
  "j"() {}
  1() {}
  async() {}
  get;
  static static;
  [k: string]: any;
}
function over(a: string): string;
function over(a: number): number;
function over(a: any) { return a; }
@dec @dec.ns() @(dec) class bb {}
const cc = class dd<T> {};
let ee: (a: number, b?: string) => void, ff: new () => A, gg: abstract new (...a: any[]) => A;
let hh: A | C & E, ii: | A | C, jj: (A | C)[], kk: [a: A, b?: C, ...c: E[]], ll: [A, C?, ...E[]];
let mm: typeof g.j, nn: import("x").Y<A>, oo: A extends infer U extends string ? U : never, pp: keyof A, qq: A["b"][number];
let rr: `a${A}b`, ss: -1 | 1n | "a" | true | null | undefined | void | never, tt: { a: A; b(): C, c };
let uu: (this: A) => this is C, vv: typeof import("x"), ww: A<C<E>>, xx: A<C<E<A>>>, yy: (x: any) => asserts x;
const zz = <T,>(a: T): T => a, ab = async <T>(a: T) => await a, ac = async a => a, ad = (a?, ...b) => ({ a });
const ae = a as unknown as A, af = <any>a, ag = a!, ah = a!.b![c]!, ai = a satisfies A, aj = [] as const;
f<A>(a), new f<A>(), f<A>`x`, a < b > c, a < b, c > (d), f<A, C>(), a?.<A>(b), a?.b, a?.[b], a?.(b);
a ? (b) : c => d; a ? (b): c => d : e; a ? (b, c) : d;
if (a) b; else if (c) { } else d;
for (let a = 0, b = 1; a < b; a++, b--) continue;
for (const a of b) break;
for (const a in b) { }
for await (const a of b);
for (;;) { }
for (a.b of c);
while (a) b;
do a; while (b) c;
label: for (;;) { break label; }
switch (a) { case 1: case 2: b; break; default: c; }
try { a; } catch { b; } finally { c; }
try { a; } catch ({ message }: any) { }
throw new Error("x");
var { a: b1, c: { d: d1 = 1 }, ...e1 } = f1, [g1, , h1 = 2, ...i1] = j1;
({ a, b: c.d, [e]: f, ...g } = h);
[a, b.c, [d] = e, ...f] = g;
a ??= b; a ||= c; a &&= d; a **= 2; a >>>= 1;
a ?? b; (a || b) ?? c; a && b || c; -(a ** b); (-a) ** b; a ** -b; a ** b ** c;
typeof a === "b", void 0, delete a.b, !a, ~a, +a, - -a, a++ + ++b, a in b, a instanceof b;
({ a, b: 1, c() { }, get d() { return 1; }, set d(v) { }, async e() { }, *f() { }, async *g() { }, [h]: 1, "i": 2, 3: 4, ...j, get: 1, async: 2 });
`a${b}c${`d${e}`}f`; tag`a${b}\u`; /a[/]b/gi.test(c); a / b / c; a = /b/; a /= b;
0x1F, 0b11, 0o17, 1_000, .5, 1e-3, 1n, "a\
b", '\u{1F600}\x41';
function* gen() { yield; yield a; yield* b; const c = yield d; }
async function asy() { await a; for await (const b of c) { } await using x = y; using z = w; }
(function () { })(); (() => { })(); (async () => { })(); !function () { }();
let of, async, get, set, type, as, from, declare, namespace, module, abstract, readonly, is, infer, satisfies, override, out;
type = 1; declare; namespace; async; abstract; async(a); type(b); of = 1; get.a;
debugger;
export default function () { }
