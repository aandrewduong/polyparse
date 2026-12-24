// Compares the Ruby parser with Prism, Ruby's official one: which snippets both
// accept, and the kind, position and name or value of every node.
//
// Usage: node tools/compare_prism.mjs <@ruby/prism folder> <file or folder>... [--mutate N] [--random N] [--seed N] [--show N] [--chunks 0]
//   --mutate  also try N snippets from the files with one token changed
//   --chunks  0 compares whole files only, which suits large libraries
//   --random  also try N snippets made up from a small grammar
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const args = process.argv.slice(2), opt = { mutate: 0, random: 0, seed: 1, show: 40 }, inputs = [];
for (let i = 0; i < args.length; i++) args[i].startsWith('--') ? (opt[args[i].slice(2)] = +args[++i]) : inputs.push(args[i]);
const { loadPrism } = await import(pathToFileURL(path.join(inputs.shift(), 'src/index.js')).href);
const prism = await loadPrism();
let seed = opt.seed * 7919 + 17;
const rnd = (n) => ((seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff) >> 8) % n;
const pick = (a) => a[rnd(a.length)];

// ---- snippets ----
const files = [];
const walk = (p) => (fs.statSync(p).isDirectory() ? fs.readdirSync(p).forEach((e) => walk(path.join(p, e))) : p.endsWith('.rb') && files.push(p));
inputs.forEach(walk);
const samples = [], chunks = [];
const accepted = (s) => prism(Buffer.from(s)).errors.length === 0;
for (const f of files) {
  const s = fs.readFileSync(f, 'utf8').replace(/\r\n/g, '\n');
  if (opt.whole !== 0) samples.push([f, s]);
  // Statements, taken on their own.
  const r = prism(Buffer.from(s)), bytes = Buffer.from(s);
  if (opt.chunks === 0) continue;
  const visit = (n) => {
    if (n.constructor.name === 'StatementsNode') for (const b of n.body) {
      const t = bytes.subarray(b.location.startOffset, b.location.startOffset + b.location.length).toString();
      if (t.length < 700 && accepted(t)) chunks.push(t);
    }
    n.compactChildNodes().forEach(visit);
  };
  visit(r.value);
}
for (const [i, c] of chunks.entries()) samples.push([`chunk ${i}`, c]);
for (let i = 0; i < opt.mutate; i++) {
  const t = pick(chunks).match(/\n[ \t]*|[ \t]+|[\w@$]+[?!]?|=>|->|&\.|&&|\|\||\.\.\.?|::|[^\w\s]/g), k = rnd(t.length), o = rnd(t.length);
  const op = rnd(5);
  if (op === 0) t.splice(k, 1);
  else if (op === 1) t.splice(k, 0, t[k]);
  else if (op === 2) [t[k], t[o]] = [t[o], t[k]];
  else if (op === 3) t.splice(k, 0, ' ');
  else t[k] = pick(pick(chunks).match(/[\w@$]+[?!]?|=>|->|&\.|&&|\|\||\.\.\.?|::|[^\w\s]/g) || ['x']);
  samples.push([`mutation ${i}`, t.join('')]);
}
const E = (d) => {
  const e = () => E(d - 1), sp = () => pick([' ', '']), v = () => pick(['a', 'b', 'x', 'y', '@i', 'A', '1', '2.5', ':s', '"t"', 'nil', '$g', 'foo', 'self']);
  if (d <= 0) return v();
  return pick([
    () => v(), () => v(),
    () => `${e()} ${pick(['+', '-', '*', '/', '%', '**', '==', '<=>', '<', '>=', '<<', '&', '|', '^', '&&', '||', '..', '...', '=~', '!='])} ${e()}`,
    () => `${v()}${sp()}${pick(['+', '-', '*', '/', '%', '[', '&', '<<', '?', ':', '::', '('])}${sp()}${e()}${pick(['', '', ']', ')', '/'])}`,
    () => `${e()} ? ${e()} : ${e()}`, () => `${pick(['!', '-', '~', 'not ', 'defined? '])}${e()}`,
    () => `(${e()})`, () => `[${e()}, ${e()}]`, () => `{a: ${e()}, ${v()} => ${e()}}`,
    () => `${v()}.${pick(['m', 'n?', 'class'])}(${e()})`, () => `${v()}.m ${e()}`, () => `foo ${e()}, ${e()}`, () => `foo ${e()}`, () => `foo k: ${e()}`,
    () => `foo ${pick(['*', '&', '**', '-', ':', '::', '!'])}${e()}`, () => `foo ${e()} do |x| ${e()} end`, () => `foo ${e()} { |y| ${e()} }`, () => `x.m { ${e()} }`,
    () => `x = ${e()}`, () => `y ${pick(['+=', '||=', '&&=', '<<='])} ${e()}`, () => `x.y = ${e()}`, () => `x[${e()}] = ${e()}`, () => `x[${e()}]`,
    () => `x, y = ${e()}, ${e()}`, () => `*x = ${e()}`, () => `->(x) { ${e()} }`, () => `-> x do ${e()} end`,
    () => `if ${e()} then ${e()} else ${e()} end`, () => `case ${e()} when ${e()} then ${e()} end`, () => `case ${e()} in ${v()} then ${e()} end`,
    () => `"a#{${e()}}"`, () => `/r#{${e()}}/`, () => `%w[a b]`, () => `begin ${e()} rescue ${e()} end`, () => `while ${e()} do ${e()} end`,
    () => `return ${e()}`, () => `yield ${e()}`, () => `${e()} rescue ${e()}`, () => `${e()} if ${e()}`, () => `${e()} and ${e()}`, () => `def f(x) = ${e()}`,
    () => `(${e()}; ${e()})`, () => `${e()}.m`, () => `${e()}[${e()}]`, () => `${e()} in ${pick(['x', '[x, *]', '{k:}', 'A', '1 | 2'])}`,
  ])();
};
for (let i = 0; i < opt.random; i++) samples.push([`random ${i}`, Array.from({ length: 1 + rnd(2) }, () => E(1 + rnd(3))).join('\n')]);

// ---- both trees as sets of "Kind start end detail" ----
const RENAME = {
  FindPatternNode: 'ArrayPattern', FlipFlopNode: 'Range', ForwardingSuperNode: 'Super', AssocNode: 'Pair', AssocSplatNode: 'DoubleSplat',
  RequiredKeywordParameterNode: 'KeywordParameter', OptionalKeywordParameterNode: 'KeywordParameter', PinnedVariableNode: 'PinnedExpression',
  BackReferenceReadNode: 'GlobalVariable', NumberedReferenceReadNode: 'GlobalVariable', EmbeddedStatementsNode: 'Interpolation', EmbeddedVariableNode: 'Interpolation',
  MatchLastLineNode: 'RegularExpression', InterpolatedMatchLastLineNode: 'RegularExpression', InterpolatedRegularExpressionNode: 'RegularExpression',
  XStringNode: 'ShellCommand', InterpolatedXStringNode: 'ShellCommand', MultiWriteNode: 'MultiAssignment', AliasMethodNode: 'Alias', AliasGlobalVariableNode: 'Alias',
};
const SKIP = new Set(['Statements', 'Arguments', 'Parameters', 'BlockParameters', 'Else', 'Ensure', 'Program', 'MatchWrite', 'ShareableConstant', 'ImplicitRest', 'NumberedParameters', 'ItParameters', 'ErrorRecovery']);
const IMPLICIT = /^(it|_[1-9])$/;
const text = (v) => (typeof v === 'string' ? v : v.value).replace(/^\ufeff/, '');
function theirs(root) {
  const out = [];
  const go = (n, up) => {
    const t = n.constructor.name, s = n.location.startOffset, e = s + n.location.length;
    let kind = RENAME[t] || t.replace(/Node$/, ''), detail = '', kids = n.compactChildNodes();
    const m = t.match(/^(LocalVariable|InstanceVariable|ClassVariable|GlobalVariable|Constant|ConstantPath|Call|Index)(And|Or|Operator)?(Read|Write|Target)Node$/);
    if (m) {
      kind = m[1];
      if (m[3] === 'Write') kind = m[2] ? 'OperatorAssignment' : 'Assignment';
      else if (kind === 'Index') { kind = 'Call'; detail = '[]'; }
      else if (kind === 'Call') detail = n.name.replace(/=$/, '');
      else if (kind !== 'ConstantPath') detail = n.name;
    }
    if (t === 'ItLocalVariableReadNode' || (kind === 'LocalVariable' && IMPLICIT.test(detail))) return;
    if (t === 'CallNode') { detail = n.name; if (IMPLICIT.test(detail) && !kids.length) return; }
    if (t === 'DefNode') detail = n.name;
    if (t === 'ImplicitNode') return;
    if (t === 'MatchWriteNode') return go(n.call, n);
    if (t === 'ParenthesesNode' && !n.body && up?.constructor.name === 'CallNode' && up.name === '!') return;
    if (kind === 'GlobalVariable') detail = '';
    if (t === 'BeginNode' && !n.beginKeywordLoc) kind = '';
    if (t === 'IfNode' || t === 'UnlessNode') if (up?.constructor.name === 'InNode') kind = '';
    if (t === 'MultiTargetNode' && up?.constructor.name === 'ForNode') kind = '';
    if (t === 'RequiredParameterNode' && up?.constructor.name === 'SplatNode') return;
    if (t === 'SplatNode' && up?.constructor.name === 'MultiTargetNode' && n.expression?.constructor.name === 'RequiredParameterNode') return void out.push(`Splat ${s} ${e} `);
    if (t === 'StringNode') return void out.push(`String ${s} ${e} ${JSON.stringify(text(n.unescaped))}`);
    if (t === 'InterpolatedStringNode' || t === 'InterpolatedSymbolNode') {
      const cat = (x) => (x.constructor.name === 'StringNode' ? text(x.unescaped) : x.constructor.name === 'InterpolatedStringNode' ? x.parts.map(cat).join('') : '#');
      const plain = n.parts.every((x) => x.constructor.name === 'StringNode');
      out.push(t[12] === 'S' && t.includes('Symbol') ? `Symbol ${s} ${JSON.stringify(cat({ constructor: { name: 'InterpolatedStringNode' }, parts: n.parts }))}` : `String ${s} ${e} ${JSON.stringify(n.parts.map(cat).join(''))}`);
      const inner = (x) => (x.constructor.name === 'StringNode' ? 0 : x.constructor.name === 'InterpolatedStringNode' ? x.parts.forEach(inner) : go(x, n));
      if (!plain) n.parts.forEach(inner);
      return;
    }
    if (t === 'SymbolNode') return void out.push(`Symbol ${s} ${JSON.stringify(text(n.unescaped))}`);
    if (kind === 'RegularExpression' || kind === 'ShellCommand') kids = kids.filter((x) => x.constructor.name !== 'StringNode');
    if (t === 'IntegerNode') { const v = Number(n.value); detail = Number.isSafeInteger(v) ? v : ''; }
    if (t === 'FloatNode') detail = n.value;
    if (t === 'RationalNode' || t === 'ImaginaryNode') kids = [];
    if (kind && !SKIP.has(kind)) out.push(['Rescue', 'When', 'In'].includes(kind) ? `${kind} ${s}` : `${kind} ${s} ${e} ${detail}`);
    for (const k of kids) go(k, n);
  };
  go(root);
  return out;
}
function ours(root) {
  const out = [];
  const push = (n, kind, detail = '', end = n.end) => out.push(`${kind} ${n.start} ${end} ${detail}`);
  const go = (n, up, key) => {
    if (Array.isArray(n)) return n.forEach((x) => go(x, up, key));
    if (!n || typeof n !== 'object') return;
    const skip = new Set();
    switch (n.type) {
      case 'Program': case 'Parameters': case 'Guard': break;
      case 'MethodCall': if (IMPLICIT.test(n.name) && !n.receiver && !n.arguments && !n.block) return; push(n, 'Call', n.name); break;
      case 'Index': push(n, 'Call', '[]'); break;
      case 'BinaryCall': push(n, 'Call', n.operator); break;
      case 'UnaryCall': push(n, 'Call', /[+-]/.test(n.operator) ? n.operator + '@' : n.operator); break;
      case 'Not': // Prism has no node for the parentheses of `not(a)`.
        push(n, 'Call', '!');
        if (n.expression.type === 'Parentheses' && (n.expression.start === n.start + 3 || !n.expression.body.length)) { go(n.expression.body, n); return; }
        break;
      case 'Ternary': push(n, 'If'); break;
      case 'LocalVariable': if (key === 'locals') push(n, 'BlockLocalVariable'); else if (!IMPLICIT.test(n.name)) push(n, n.type, n.name); break;
      case 'InstanceVariable': case 'ClassVariable': case 'Constant': push(n, n.type, n.name); break;
      case 'Assignment': case 'OperatorAssignment': {
        const t = n.target, call = t.type === 'MethodCall' || t.type === 'Index';
        if (call && n.type === 'Assignment') push(n, 'Call', t.type === 'Index' ? '[]=' : t.name + '='); else push(n, n.type);
        if (call) { go(t.receiver, n); go(t.arguments, n); } else if (t.type === 'ConstantPath') go(t, n);
        skip.add('target');
        break;
      }
      case 'DestructuredParameter': push(n, 'MultiTarget'); break;
      case 'RestParameter': push(n, up.type === 'DestructuredParameter' ? 'Splat' : n.type); break;
      case 'Def': push(n, 'Def', n.name); break;
      case 'SelfNode': push(n, 'Self'); break;
      case 'Rescue': case 'When': case 'In': out.push(`${n.type} ${n.start}`); break;
      case 'Hash': push(n, n.braces ? 'Hash' : 'KeywordHash'); break;
      case 'String': push(n, 'String', JSON.stringify(text(n.value))); return;
      case 'Symbol': out.push(`Symbol ${n.start} ${JSON.stringify(n.value)}`); return;
      case 'InterpolatedString': case 'InterpolatedSymbol': {
        const cat = (x) => (x.type === 'String' ? x.value : x.type === 'InterpolatedString' ? x.parts.map(cat).join('') : '#');
        const v = JSON.stringify(n.parts.map(cat).join(''));
        n.type === 'InterpolatedSymbol' ? out.push(`Symbol ${n.start} ${v}`) : push(n, 'String', v);
        const inner = (x) => (x.type === 'String' ? 0 : x.type === 'InterpolatedString' ? x.parts.forEach(inner) : go(x, n));
        n.parts.forEach(inner);
        return;
      }
      case 'RegularExpression': case 'ShellCommand': push(n, n.type); go(n.parts.filter((x) => x.type !== 'String'), n); return;
      case 'Integer': push(n, n.type, Number.isSafeInteger(n.value) ? n.value : ''); break;
      case 'Float': push(n, n.type, n.value); break;
      default: push(n, n.type);
    }
    for (const [k, v] of Object.entries(n)) if (!skip.has(k)) go(v, n, k);
  };
  go(root);
  return out;
}

// ---- compare ----
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'compare-prism-'));
const names = samples.map(([, s], i) => { const p = path.join(dir, `${i}.rb`); fs.writeFileSync(p, s); return p; });
const dump = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'target/release/examples/dump');
const lines = spawnSync(dump, [], { input: names.join('\n'), maxBuffer: 2 ** 30 }).stdout.toString().trim().split('\n');
fs.rmSync(dir, { recursive: true });
// Rules about meaning rather than syntax, which polyparse leaves out.
const SEMANTIC = /void value|Invalid (yield|break|next|redo|retry)|no such local|capture in alternative|no anonymous|numbered param|reg(exp|ular)|char-class|group|circular/i;
const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0, nodes: 0 };
let shown = 0;
const show = (kind, name, src, why) => shown++ < opt.show && console.log(`${kind} [${name}] ${why}\n${src.length > 300 ? src.slice(0, 300) + '...' : src}\n`);
samples.forEach(([name, src], i) => {
  const o = JSON.parse(lines[i]);
  let r;
  try { r = prism(Buffer.from(src)); } catch (e) { return show('PRISM FAILED', name, src, e.message); }
  const bad = r.errors.length > 0;
  if (bad || o.errors.length) {
    if (bad && !o.errors.length && r.errors.every((e) => SEMANTIC.test(e.message))) { stats.semantic = (stats.semantic || 0) + 1; return; }
    const k = bad ? (o.errors.length ? 'bothReject' : 'weAccept') : 'weReject';
    stats[k]++;
    if (k !== 'bothReject') show(k, name, src, bad ? r.errors[0].message : o.errors[0]);
    return;
  }
  const a = theirs(r.value).sort(), b = ours(o.ast).sort();
  stats.nodes += a.length;
  const count = (l) => l.reduce((m, x) => m.set(x, (m.get(x) || 0) + 1), new Map());
  const ca = count(a), cb = count(b);
  const onlyA = [...ca].filter(([k, c]) => (cb.get(k) || 0) < c).map((x) => x[0]), onlyB = [...cb].filter(([k, c]) => (ca.get(k) || 0) < c).map((x) => x[0]);
  if (!onlyA.length && !onlyB.length) return stats.same++;
  stats.differ++;
  show('DIFFERS', name, src, `\n  only Prism: ${onlyA.slice(0, 4).join(' | ')}\n  only ours:  ${onlyB.slice(0, 4).join(' | ')}`);
});
console.log(`${samples.length} snippets`, JSON.stringify(stats));
