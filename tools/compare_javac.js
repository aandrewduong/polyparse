// Compares polyparse with javac: accepted files, and the kind and position of
// the node types listed in JavacDump.java.
// Usage: node tools/compare_javac.js <jdk home> <dir> [max files] [offset]
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const [jdk, dir, max = '1500', offset = '0'] = process.argv.slice(2);
let files = [];
(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) walk(p);
    else if (e.name.endsWith('.java')) files.push(p);
  }
})(dir);
const step = Math.max(1, files.length / +max);
files = Array.from({ length: Math.min(files.length, +max) }, (_, i) => files[Math.min(files.length - 1, Math.floor(i * step) + +offset)]);
const run = (cmd, args, input) => {
  const r = spawnSync(cmd, args, { input, maxBuffer: 2 ** 31 });
  if (r.status !== 0) throw new Error(`${cmd} failed: ${r.status} ${r.stderr}`);
  return r.stdout;
};
const kinds = new Set([...fs.readFileSync(path.join(__dirname, 'JavacDump.java'), 'utf8').matchAll(/"[A-Z_]+ (\w+)"/g)].map((m) => m[1]));
const theirs = new Map();
let cur;
for (const l of run(path.join(jdk, 'bin/java'), [path.join(__dirname, 'JavacDump.java')], files.join('\n')).toString().split(/\r?\n/)) {
  if (l.startsWith('F\t')) { const [, p, e, message] = l.split('\t'); theirs.set(p, (cur = { errors: +e, message, nodes: new Map() })); }
  else if (l) cur.nodes.set(l, (cur.nodes.get(l) || 0) + 1);
}
const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0, nodes: 0 };
let shown = 0;
const show = (m) => shown++ < +(process.env.SHOW ?? 12) && console.log(m.slice(0, 500));
for (let i = 0; i < files.length; i += 100) {
  const out = run(path.join(__dirname, '..', 'target/release/examples/dump'), ['--utf16'], files.slice(i, i + 100).join('\n'));
  for (let from = 0, to; from < out.length; from = to + 1) {
    to = out.indexOf(10, from);
    const o = JSON.parse(out.toString('utf8', from, to)), t = theirs.get(o.path);
    if (t.errors || o.errors.length) {
      const k = t.errors ? (o.errors.length ? 'bothReject' : 'weAccept') : 'weReject';
      stats[k]++;
      if (k !== 'bothReject') show(`${k} ${o.path} ${o.errors[0] || t.message}`);
      continue;
    }
    const ours = new Map();
    (function walk(n) {
      if (Array.isArray(n)) return n.forEach(walk);
      if (!n || typeof n !== 'object') return;
      let k = n.type === 'ClassType' && n.typeArguments ? 'Parameterized' : n.type;
      if (k === 'ElementValuePair') k = 'AssignmentExpression';
      if (k === 'AssignmentExpression' && n.operator && n.operator !== '=') k = ''; // a separate kind in javac
      let end = n.end;
      if (kinds.has(k)) { const s = `${k} ${n.start} ${end}`; ours.set(s, (ours.get(s) || 0) + 1); }
      for (const v of Object.values(n)) walk(v);
    })(o.ast);
    let bad;
    const text = fs.readFileSync(o.path, 'utf8');
    for (const [k, c] of t.nodes) {
      stats.nodes++;
      const [kind, s, e] = k.split(' ');
      if (ours.get(k) === c || e === '-1') continue;
      // javac models enum constants as `new` expressions, and `@A(x)` as `@A(value = x)`.
      const src = text.slice(+s, +e);
      if (kind === 'ClassInstanceCreation' && !/^(\w+\.)*new\b|^[^({]+\.\s*new\b/.test(src) && /^\s*[({"]/.test(src)) continue;
      if (kind === 'EnumDeclaration' && !/\benum\b/.test(src.split('{')[0])) continue; // a constant's body
      if ((kind === 'Parameterized' || kind === 'Annotation') && ours.has(k)) continue; // `List<T> a, b` repeats the type
      if (kind === 'AssignmentExpression' && !src.includes('=')) continue;
      // javac synthesises `super()` calls and folds concatenated strings.
      bad = ['only in javac', k]; break;
    }
    if (!bad) for (const k of ours.keys()) {
      const op = k.startsWith('BinaryExpression');
      if (!op && !t.nodes.has(k)) { bad = ['only in ours', k]; break; }
    }
    if (bad) { const [, s, e] = bad[1].split(' '); stats.differ++; show(`DIFFERS ${o.path} ${bad.join(': ')} ${JSON.stringify(text.slice(+s, +e)).slice(0, 200)}`); }
    else stats.same++;
  }
}
console.log(files.length + ' files', JSON.stringify(stats));
