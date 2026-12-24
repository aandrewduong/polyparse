// Compares polyparse's Rust trees with rustc's: the kind and position of every
// expression, pattern, type, item, block, `let` and match arm.
// Usage: node tools/compare_rustc_trees.js <file or folder> [max files]
// Only ASCII files under 200 kB are used, as rustc prints positions as columns.
const fs = require('fs'), path = require('path'), { spawn, spawnSync } = require('child_process');
const [input, max = '300'] = process.argv.slice(2);
let files = [];
(function walk(p) {
  if (fs.statSync(p).isDirectory()) return fs.readdirSync(p).forEach((e) => walk(path.join(p, e)));
  if (p.endsWith('.rs') && fs.statSync(p).size < 200000 && !/[^\x00-\x7f]/.test(fs.readFileSync(p, 'latin1'))) files.push(p);
})(input);
const step = Math.max(1, files.length / +max);
files = Array.from({ length: Math.min(files.length, +max) }, (_, i) => files[Math.floor(i * step)]);

// rustc's names on the left, ours on the right.
const EXPR = {
  Array: 'ExprArray', Call: 'ExprCall', MethodCall: 'ExprMethodCall', Tup: 'ExprTuple', Binary: 'ExprBinary', Unary: 'ExprUnary', Lit: 'Lit',
  Cast: 'ExprCast', Let: 'ExprLet', If: 'ExprIf', While: 'ExprWhile', ForLoop: 'ExprForLoop', Loop: 'ExprLoop', Match: 'ExprMatch',
  Closure: 'ExprClosure', Block: 'ExprBlock', Gen: 'ExprAsync', Await: 'ExprAwait', Assign: 'ExprAssign', AssignOp: 'ExprAssignOp',
  Field: 'ExprField', Index: 'ExprIndex', Range: 'ExprRange', Underscore: 'ExprInfer', Path: 'ExprPath', AddrOf: 'ExprReference',
  Break: 'ExprBreak', Continue: 'ExprContinue', Ret: 'ExprReturn', MacCall: 'ExprMacro', Struct: 'ExprStruct', Repeat: 'ExprRepeat',
  Paren: 'ExprParen', Try: 'ExprTry', TryBlock: 'ExprTryBlock', ConstBlock: 'ExprConst', Yield: 'ExprYield',
};
const PAT = {
  Wild: 'PatWild', Ident: 'PatIdent', Struct: 'PatStruct', TupleStruct: 'PatTupleStruct', Or: 'PatOr', Path: 'PatPath', Tuple: 'PatTuple',
  Box: 'PatBox', Ref: 'PatReference', Expr: 'PatLit', Range: 'PatRange', Slice: 'PatSlice', Rest: 'PatRest', Paren: 'PatParen', MacCall: 'PatMacro',
};
const TY = {
  Slice: 'TypeSlice', Array: 'TypeArray', Ptr: 'TypePtr', Ref: 'TypeReference', FnPtr: 'TypeBareFn', BareFn: 'TypeBareFn', Never: 'TypeNever',
  Tup: 'TypeTuple', Path: 'TypePath', TraitObject: 'TypeTraitObject', ImplTrait: 'TypeImplTrait', Paren: 'TypeParen', Infer: 'TypeInfer',
  MacCall: 'TypeMacro',
};
const ITEM = {
  ExternCrate: 'ItemExternCrate', Use: 'ItemUse', Static: 'ItemStatic', Const: 'ItemConst', Fn: 'ItemFn', Mod: 'ItemMod', ForeignMod: 'ItemForeignMod',
  Type: 'ItemType', TyAlias: 'ItemType', Enum: 'ItemEnum', Struct: 'ItemStruct', Union: 'ItemUnion', Trait: 'ItemTrait', TraitAlias: 'ItemTraitAlias',
  Impl: 'ItemImpl', MacCall: 'ItemMacro', MacroDef: 'ItemMacro',
};
const KINDS = { Expr: EXPR, Pat: PAT, Ty: TY, Item: ITEM }, PLAIN = { Local: 'Local', Block: 'Block', Arm: 'Arm' };
const ALIAS = { ExprUnsafe: 'ExprBlock', ExprRawAddr: 'ExprReference', ItemMacro2: 'ItemMacro', PatConst: 'PatLit' };
const known = new Set([EXPR, PAT, TY, ITEM, PLAIN].flatMap(Object.values));

/** Nodes that rustc makes up: `&self` as `self: &Self`, a closure's missing types, and values in attributes. */
function implied(n, stack, text) {
  const t = text.slice(n.start, n.end);
  return (/^(Pat|Type)/.test(n.name) && /^(&\s*('\w+\s+)?)?(mut\s+)?self$/.test(t)) || (n.name === 'TypeInfer' && t !== '_') || stack.some((s) => s.type === 'Attribute')
    // The names in `fn(a: u8)` are not patterns for us.
    || (n.name.startsWith('Pat') && stack.some((s) => /^(BareFnTy|FnPtrTy)$/.test(s.type)));
}

/** Reads the nodes from rustc's indented debug output. */
function theirs(out, lines, text) {
  const found = [], stack = [], unknown = new Set();
  for (const l of out.split('\n')) {
    const depth = l.search(/\S/);
    if (depth < 0) continue;
    while (stack.length && stack[stack.length - 1].depth >= depth) {
      const n = stack.pop();
      if (n.name && n.start !== undefined && !implied(n, stack, text)) found.push(n);
    }
    const open = /^ *(?:\w+: )?([A-Z]\w*) \{$/.exec(l), top = stack[stack.length - 1];
    if (top && depth === top.depth + 4) {
      const kind = /^ *kind: (\w+)/.exec(l), span = /^ *span: .*:(\d+):(\d+): (\d+):(\d+) \(#0\),$/.exec(l);
      if (kind && KINDS[top.type]) {
        top.name = KINDS[top.type][kind[1]];
        if (!top.name) unknown.add(`${top.type} ${kind[1]}`);
      }
      if (span) [top.start, top.end] = [lines[span[1] - 1] + +span[2] - 1, lines[span[3] - 1] + +span[4] - 1];
    }
    if (open) stack.push({ depth, type: open[1], name: PLAIN[open[1]] });
  }
  return [found, unknown];
}

function ours(root, text) {
  const found = [], statements = new Set();
  (function walk(n, up, key) {
    if (Array.isArray(n)) return n.forEach((x) => walk(x, up, key));
    if (!n || typeof n !== 'object') return;
    let name = ALIAS[n.type] ?? n.type;
    if (/^Lit[A-Z]/.test(name) && up?.type !== 'PatLit') name = 'Lit';
    // rustc has a bare path for the trait of an `impl`.
    if (up?.type === 'ItemImpl' && key === 'trait') name = '';
    // It also has a separate kind of statement for macros, except at the end of a block.
    if (name === 'ExprMacro' && (up.type === 'Block' || up.type === 'StmtExpr')) name = '', statements.add(n.end);
    if (known.has(name)) {
      const attrs = n.attrs?.length ? n.attrs[n.attrs.length - 1].end : -1;
      const start = attrs < 0 ? n.start : attrs + /^(\s|\/\/.*)*/.exec(text.slice(attrs))[0].length;
      found.push({ name, start, end: n.end });
    }
    for (const [k, v] of Object.entries(n)) walk(v, n, k);
  })(root);
  return { found, statements };
}

const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0, nodes: 0 };
let shown = 0;
const show = (s) => shown++ < +(process.env.SHOW ?? 20) && console.log(s);
const dump = spawnSync(path.join(__dirname, '..', 'target/release/examples/dump'), [], { input: files.join('\n'), maxBuffer: 2 ** 31 - 1 });
const trees = new Map();
for (let from = 0, to; from < dump.stdout.length; from = to + 1) {
  to = dump.stdout.indexOf(10, from);
  const o = JSON.parse(dump.stdout.toString('utf8', from, to));
  trees.set(o.path, { errors: o.errors, ...(o.errors.length ? {} : ours(o.ast, fs.readFileSync(o.path, 'latin1'))) });
}
function compare(file, out, err) {
  const o = trees.get(file), text = fs.readFileSync(file, 'latin1');
  const bad = /^error/m.exec(err);
  if (bad || o.errors.length) {
    const k = bad ? (o.errors.length ? 'bothReject' : 'weAccept') : 'weReject';
    stats[k]++;
    if (k !== 'bothReject') show(`${k} ${file} ${bad ? err.slice(bad.index, bad.index + 200) : o.errors[0]}`);
    return;
  }
  const lines = [0];
  for (let i = text.indexOf('\n'); i >= 0; i = text.indexOf('\n', i + 1)) lines.push(i + 1);
  const [list, unknown] = theirs(out, lines, text);
  for (const u of unknown) stats[`unknown ${u}`] = (stats[`unknown ${u}`] || 0) + 1;
  // rustc leaves attributes out of a position, and counts `unsafe` as part of its block.
  const key = (n) => `${n.name} ${/^Item|^(Local|Block|Arm)$/.test(n.name) ? '' : n.start} ${n.end}`;
  const count = (l) => l.reduce((m, n) => m.set(key(n), (m.get(key(n)) || 0) + 1), new Map());
  const a = count(list.filter((n) => n.name !== 'ExprMacro' || !o.statements.has(n.end))), b = count(o.found);
  stats.nodes += list.length;
  // Where rustc has a second node for the same text: the type of `|_|`, and what is in `1 =>` and `const { }`.
  const TWICE = { TypeInfer: 'PatWild', Lit: 'PatLit', ExprBlock: 'ExprConst' };
  const twice = (k) => { const [name, , e] = k.split(' '); return TWICE[name] && o.found.some((n) => n.name === TWICE[name] && n.end === +e); };
  const only = [...a].filter(([k, c]) => (b.get(k) || 0) < c && !twice(k)).map(([k]) => ['rustc', k]).concat([...b].filter(([k, c]) => (a.get(k) || 0) < c).map(([k]) => ['ours', k]));
  if (!only.length) return stats.same++;
  stats.differ++;
  for (const [who, k] of only.slice(0, +(process.env.EACH ?? 3))) {
    const [name, s, e] = k.split(' '), from = s === '' ? Math.max(0, e - 60) : +s;
    show(`DIFFERS ${file}:${text.slice(0, from).split('\n').length} only ${who}: ${k} ${JSON.stringify(text.slice(from, +e)).slice(0, 130)}`);
  }
}
let next = 0;
const worker = () => new Promise((done) => {
  (function step() {
    const file = files[next++];
    if (!file) return done();
    const p = spawn('rustc', ['-Zunpretty=ast-tree', '-Zparse-crate-root-only', '--edition', '2024', '--crate-type', 'lib', file], { env: { ...process.env, RUSTC_BOOTSTRAP: '1' } });
    const out = [];
    let err = '';
    p.stdout.on('data', (d) => out.push(d));
    p.stderr.on('data', (d) => (err += d));
    p.on('close', () => { compare(file, Buffer.concat(out).toString('latin1'), err); step(); });
  })();
});
Promise.all(Array.from({ length: 6 }, worker)).then(() => console.log(`${files.length} files`, JSON.stringify(stats)));
