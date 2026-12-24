// Compares polyparse with the TypeScript compiler: which files are accepted,
// and the kind and position of every node both trees represent alike.
// Usage: NODE_PATH=$(npm root -g) node tools/compare_ts.js <dir> [max files]
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const ts = require('typescript');
const [dir, max = '1500'] = process.argv.slice(2);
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
  // Reverse enum lookups yield these aliases.
  FirstTypeNode: 'TSTypePredicate', LastTypeNode: 'TSImportType', AwaitExpression: 'AwaitExpression',
  IfStatement: 'IfStatement', ReturnStatement: 'ReturnStatement', ObjectLiteralExpression: 'Object', ArrayLiteralExpression: 'Array',
  EnumMember: 'TSEnumMember', CallExpression: 'CallExpression', PropertyAccessExpression: 'MemberExpression', JsxElement: 'JSXElement',
};
const names = new Set(Object.values(same));
const bin = path.join(__dirname, '..', 'target/release/examples/dump');
const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0, nodes: 0 };
let shown = 0;
const show = (m) => shown++ < 25 && console.log(m);
for (let i = 0; i < files.length; i += 100) {
  const batch = files.slice(i, i + 100);
  const r = spawnSync(bin, ['--utf16'], { input: batch.join('\n'), maxBuffer: 2 ** 31 });
  if (r.status !== 0) throw new Error('dump failed: ' + r.stderr);
  let from = 0;
  while (from < r.stdout.length) {
    const to = r.stdout.indexOf(10, from);
    const o = JSON.parse(r.stdout.toString('utf8', from, to));
    from = to + 1;
    const text = fs.readFileSync(o.path, 'utf8');
    if (text.charCodeAt(0) === 0xfeff) continue;
    const sf = ts.createSourceFile(o.path, text, ts.ScriptTarget.Latest, false);
    const err = sf.parseDiagnostics[0];
    const where = (p) => `${o.path}:${ts.getLineAndCharacterOfPosition(sf, p).line + 1}`;
    if (err) {
      if (o.errors.length) stats.bothReject++;
      else { stats.weAccept++; show(`ACCEPTED ${where(err.start)} ${ts.flattenDiagnosticMessageText(err.messageText, ' ')}`); }
      continue;
    }
    if (o.errors.length) { stats.weReject++; show(`REJECTED ${o.path}${o.errors[0]}`); continue; }
    const theirs = new Map(), ours = new Map();
    const add = (m, k, s, e) => m.set(`${k} ${s} ${e}`, (m.get(`${k} ${s} ${e}`) || 0) + 1);
    (function walk(n, parent) {
      let k = same[ts.SyntaxKind[n.kind]] || (n.kind === ts.SyntaxKind.JsxElement && 'JSXElement');
      if (k === 'CallExpression' && n.expression.kind === ts.SyntaxKind.ImportKeyword) k = null;
      if (k === 'TSTypeParameter' && parent.kind === ts.SyntaxKind.MappedType) k = null;
      if (k) add(theirs, k, ts.skipTrivia(text, n.pos), n.end);
      ts.forEachChild(n, (c) => walk(c, n));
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
console.log(`${files.length} files (${Math.min(src, files.length)} not .d.ts)`, JSON.stringify(stats));
