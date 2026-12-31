// Compares polyparse with the TypeScript compiler: which files are accepted,
// and the kind and position of every node both trees represent alike.
// Usage: node tools/compare_ts.mjs <typescript 7.1 package folder> <tsc program> <dir> [max files] [--grammar]
//   --grammar  also count the grammar errors that TypeScript's checker reports, not its parser.
//              Needed for strict mode, jumps, regular expressions and other rules of src/js/early.rs.
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
const grammar = process.argv.includes('--grammar');
const [pkg, tsc, dir, max = '1500'] = process.argv.slice(2).filter((a) => a !== '--grammar');
const load = (p) => import(pathToFileURL(path.resolve(pkg, 'dist', p)).href);
const { API } = await load('api/sync/api.js'), { SyntaxKind } = await load('ast/index.js'), { skipTrivia } = await load('ast/scanner.js');
const api = new API({ tsserverPath: tsc, cwd: path.resolve(dir) });
let files = [];
(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) walk(p);
    else if (/\.([cm]?ts|tsx)$/.test(e.name) && fs.statSync(p).size < 600000) files.push(p);
  }
})(dir);
// Real sources are rarer and more demanding than declaration files: put them first.
files.sort((a, b) => /\.d\.[cm]?ts$/.test(a) - /\.d\.[cm]?ts$/.test(b));
const src = files.filter((f) => !/\.d\.[cm]?ts$/.test(f)).length;
files = files.slice(0, +max);
const same = {
  ArrowFunction: 'ArrowFunctionExpression', FunctionExpression: 'FunctionExpression', NewExpression: 'NewExpression',
  ConditionalExpression: 'ConditionalExpression', ConditionalType: 'TSConditionalType', MappedType: 'TSMappedType',
  UnionType: 'TSUnionType', IntersectionType: 'TSIntersectionType', TypeReference: 'TSTypeReference',
  TypeLiteral: 'TSTypeLiteral', FunctionType: 'TSFunctionType', ConstructorType: 'TSConstructorType', ArrayType: 'TSArrayType',
  TupleType: 'TSTupleType', IndexedAccessType: 'TSIndexedAccessType', TypeOperator: 'TSTypeOperator', InferType: 'TSInferType',
  TypeQuery: 'TSTypeQuery', ImportType: 'TSImportType', AsExpression: 'TSAsExpression', NonNullExpression: 'TSNonNullExpression',
  SatisfiesExpression: 'TSSatisfiesExpression', PropertySignature: 'TSPropertySignature', MethodSignature: 'TSMethodSignature',
  TypeParameter: 'TSTypeParameter', TypePredicate: 'TSTypePredicate',
  AwaitExpression: 'AwaitExpression',
  IfStatement: 'IfStatement', ReturnStatement: 'ReturnStatement', ObjectLiteralExpression: 'Object', ArrayLiteralExpression: 'Array',
  EnumMember: 'TSEnumMember', CallExpression: 'CallExpression', PropertyAccessExpression: 'MemberExpression', JsxElement: 'JSXElement',
};
const names = new Set(Object.values(same)), kinds = new Map();
for (const [k, v] of Object.entries(same)) {
  if (SyntaxKind[k] === undefined) throw new Error('no such kind: ' + k);
  kinds.set(SyntaxKind[k], v);
}
// Syntax errors outside the range 1000 to 1999: assignment targets, `super`, `yield` and `await` in
// parameters, `import.x`, `new.target`, and `delete`.
const laterCodes = new Set([2335, 2337, 2357, 2364, 2462, 2487, 2523, 2524, 2660, 2777, 2779, 17012, 17013, 18011, 8020, 17019, 17020]);
const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'target/release/examples/dump');
const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0, nodes: 0 };
let shown = 0;
const show = (m) => shown++ < +(process.env.SHOW ?? 25) && console.log(m);
for (let i = 0; i < files.length; i += 100) {
  const batch = files.slice(i, i + 100);
  const r = spawnSync(bin, ['--utf16'], { input: batch.join('\n'), maxBuffer: 2 ** 31 });
  if (r.status !== 0) throw new Error('dump failed: ' + r.stderr);
  const snapshot = api.createSnapshot({ createPrograms: [{ rootFiles: batch, compilerOptions: { noLib: true, noResolve: true, noCheck: !grammar, allowJs: true, jsx: 1, types: [] } }] });
  const program = snapshot.getProjects()[0].program;
  const errors = new Map();
  const found = [...program.getSyntacticDiagnostics()];
  // Codes from 1000 to 1999 are about syntax, whichever part of the compiler reports them.
  if (grammar) found.push(...program.getSemanticDiagnostics().filter((d) => d.code < 2000 || laterCodes.has(d.code)));
  for (const d of found) if (!errors.has(path.resolve(d.fileName))) errors.set(path.resolve(d.fileName), d);
  let from = 0;
  while (from < r.stdout.length) {
    const to = r.stdout.indexOf(10, from);
    const o = JSON.parse(r.stdout.toString('utf8', from, to));
    from = to + 1;
    const text = fs.readFileSync(o.path, 'utf8');
    if (text.charCodeAt(0) === 0xfeff) continue;
    const sf = program.getSourceFile(o.path);
    if (!sf) throw new Error('not in the program: ' + o.path);
    const err = errors.get(path.resolve(o.path));
    const where = (p) => `${o.path}:${text.slice(0, p).split('\n').length}`;
    if (err) {
      if (o.errors.length) stats.bothReject++;
      else { stats.weAccept++; show(`ACCEPTED ${where(err.pos ?? err.start)} ${err.text ?? err.messageText}`); }
      continue;
    }
    if (o.errors.length) { stats.weReject++; show(`REJECTED ${o.path}${o.errors[0]}`); continue; }
    const theirs = new Map(), ours = new Map();
    const add = (m, k, s, e) => m.set(`${k} ${s} ${e}`, (m.get(`${k} ${s} ${e}`) || 0) + 1);
    (function walk(n, parent) {
      let k = kinds.get(n.kind);
      if (k === 'CallExpression' && n.expression.kind === SyntaxKind.ImportKeyword) k = null;
      if (k === 'TSTypeParameter' && parent.kind === SyntaxKind.MappedType) k = null;
      if (k) add(theirs, k, skipTrivia(text, n.pos), n.end);
      n.forEachChild((c) => walk(c, n));
    })(sf);
    (function walk(n, parent) {
      if (Array.isArray(n)) return n.forEach((c) => walk(c, parent));
      if (!n || typeof n !== 'object') return;
      let k = n.type;
      if (k === 'ObjectExpression' || k === 'ObjectPattern') k = 'Object';
      if (k === 'ArrayExpression' || k === 'ArrayPattern') k = 'Array';
      if (k === 'JSXElement' && !n.closingElement) k = '';
      if (k === 'MemberExpression' && n.computed) k = '';
      // Shapes that TS-ESTree defines differently from TypeScript's own tree.
      if (k === 'FunctionExpression' && (parent.type === 'MethodDefinition' || (parent.type === 'Property' && (parent.method || parent.kind !== 'init')))) k = '';
      if (k === 'TSMethodSignature' && n.kind !== 'method') k = '';
      if (k === 'TSImportType' && parent.type === 'TSTypeQuery') k = '';
      if (k === 'TSTypeQuery' && n.exprName.type === 'TSImportType') k = 'TSImportType';
      // TypeScript has plain type references in `extends` and `implements`.
      if (k === 'TSInterfaceHeritage' || k === 'TSClassImplements') k = 'TSTypeReference';
      if (names.has(k)) add(ours, k, n.start, n.end);
      if (n.type === 'Property' && n.shorthand) return walk(n.value, n);
      if (n.type === 'ImportSpecifier' || n.type === 'ExportSpecifier') return;
      for (const v of Object.values(n)) walk(v, n);
    })(o.ast);
    // Binding patterns, assignment targets and heritage clauses are shaped differently by design.
    const loose = (k) => /^(Object|Array|MemberExpression) /.test(k);
    let bad;
    for (const [k, c] of theirs) { stats.nodes++; if (!loose(k) && ours.get(k) !== c) { bad = ['only in TypeScript', k]; break; } }
    if (!bad) for (const k of ours.keys()) if (!loose(k) && !theirs.has(k)) { bad = ['only in ours', k]; break; }
    if (bad) { stats.differ++; const [, s, e] = bad[1].split(' '); show(`DIFFERS ${where(+s)} ${bad.join(': ')} ${JSON.stringify(text.slice(+s, +e)).slice(0, 160)}`); }
    else stats.same++;
  }
}
api.close();
console.log(`${files.length} files (${Math.min(src, files.length)} not .d.ts)`, JSON.stringify(stats));
