// Compares polyparse's JavaScript trees with the copy of acorn bundled in Node.
// Usage: node --expose-internals tools/compare_acorn.js <dir> [max files]
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const acorn = require('internal/deps/acorn/acorn/dist/acorn');
const [dir, max = '2000'] = process.argv.slice(2);
let files = [];
(function walk(d) {
  for (const e of fs.readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) walk(p);
    else if (/\.[cm]?js$/.test(e.name) && fs.statSync(p).size < 400000) files.push(p);
  }
})(dir);
const step = Math.max(1, files.length / +max);
files = Array.from({ length: Math.min(files.length, +max) }, (_, i) => files[Math.floor(i * step)]);

function diff(a, b, at) {
  if (a === b) return null;
  if (a && b && typeof a === 'object' && typeof b === 'object') {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
      if (k === 'value' && (a.regex || a.bigint || typeof a.raw === 'string' && /\\u[dD][89a-fA-F]/.test(a.raw))) continue;
      if (k === 'sourceType') continue;
      if (k === 'cooked' && /\\u[dD][89a-fA-F]/.test(a.raw)) continue;
      const d = diff(a[k], b[k], `${at}.${k}`);
      if (d) return d;
    }
    return null;
  }
  return `${at}: acorn ${JSON.stringify(a)?.slice(0, 80)} vs ours ${JSON.stringify(b)?.slice(0, 80)}`;
}
const bin = path.join(__dirname, '..', 'target/release/examples/dump');
const stats = { same: 0, bothReject: 0, weReject: 0, weAccept: 0, differ: 0 };
let shown = 0;
const show = (m) => shown++ < 25 && console.log(m);
for (const mode of ['module', 'script']) {
  const batch = [];
  for (const f of files) {
    const text = fs.readFileSync(f, 'utf8');
    if (text.charCodeAt(0) === 0xfeff || text.includes('\ufffd')) continue;
    let ast, err;
    try { ast = acorn.parse(text, { ecmaVersion: 'latest', sourceType: mode, allowReturnOutsideFunction: mode === 'script', allowHashBang: true }); }
    catch (e) { err = e.message; }
    if (mode === 'module' ? ast || /\b(import|export)\b/.test(text) : !ast || !/^\s*(import|export)\b/m.test(text)) batch.push({ f, ast, err });
    if (batch.length === 200) flush();
  }
  flush();
  function flush() {
    if (!batch.length) return;
    const args = ['--utf16', ...(mode === 'script' ? ['--script'] : [])];
    const r = spawnSync(bin, args, { input: batch.map((b) => b.f).join('\n'), maxBuffer: 2 ** 31 });
    if (r.status !== 0) throw new Error('dump failed: ' + r.status + r.stderr);
    let from = 0;
    for (const { f, ast, err } of batch) {
      const to = r.stdout.indexOf(10, from);
      const o = JSON.parse(r.stdout.toString('utf8', from, to));
      from = to + 1;
      if (err && o.errors.length) stats.bothReject++;
      else if (err) { stats.weAccept++; show(`ACCEPTED ${mode} ${f}: ${err}`); }
      else if (o.errors.length) { stats.weReject++; show(`REJECTED ${mode} ${f}${o.errors[0]}`); }
      else {
        const d = diff(JSON.parse(JSON.stringify(ast, (k, v) => (typeof v === 'bigint' ? null : v))), o.ast, '');
        if (d) { stats.differ++; show(`DIFFERS ${mode} ${f} ${d}`); } else stats.same++;
      }
    }
    batch.length = 0;
  }
}
console.log(files.length + ' files', JSON.stringify(stats));
