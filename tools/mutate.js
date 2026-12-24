// Writes snippets of real code with one token changed, to find broken code that
// a parser wrongly accepts. Run a comparison script on the result.
// Usage: node tools/mutate.js <out dir> <count> <seed> <extension> <file or folder>...
const fs = require('fs'), path = require('path');
const [out, count, seedArg, ext, ...inputs] = process.argv.slice(2);
let seed = +seedArg * 7919 + 17;
const rnd = (n) => ((seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff) >> 8) % n;
const pick = (a) => a[rnd(a.length)];
const files = [];
const walk = (p) => (fs.statSync(p).isDirectory() ? fs.readdirSync(p).forEach((e) => walk(path.join(p, e))) : p.endsWith(ext) && files.push(p));
inputs.forEach(walk);
// Members of a Java class cannot stand alone.
const java = ext === '.java', indent = java ? '    ' : '';
const start = new RegExp(`^${indent}(?=[^\\s})\\]*/])`), wrap = (s) => (java ? `class X {\n${s}\n}\n` : s + '\n');
const TOKEN = /\s+|\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\$])*`|[\w$]+|=>|->|::|\.\.\.|\?\.|\?\?|&&|\|\||[=!<>]=+|[^\w\s]/g;
const chunksOf = (f) => {
  const blocks = [];
  for (const l of fs.readFileSync(f, 'utf8').replace(/\r/g, '').split('\n')) {
    if (start.test(l) || !blocks.length) blocks.push(l); else blocks[blocks.length - 1] += '\n' + l;
  }
  return blocks.map((b) => (java ? b.replace(/\n}[\s\S]*$/, '') : b)).filter((b) => b.length > 8 && b.length < 1200 && (!java || start.test(b)));
};
const chunks = [];
for (let i = 0; i < Math.min(files.length, 400); i++) chunks.push(...chunksOf(files.length <= 400 ? files[i] : pick(files)));
const significant = (t) => t.map((x, i) => i).filter((i) => !/^(\s|\/\/|\/\*)/.test(t[i]));
fs.mkdirSync(out, { recursive: true });
for (let i = 0; i < +count; i++) {
  const t = pick(chunks).match(TOKEN), at = significant(t);
  if (!at.length) { i--; continue; }
  const k = pick(at), o = pick(at), op = rnd(5);
  if (op === 0) t[k] = '';
  else if (op === 1) t[k] += ' ' + t[k];
  else if (op === 2) [t[k], t[o]] = [t[o], t[k]];
  else {
    const other = pick(chunks).match(TOKEN), token = other[pick(significant(other)) ?? 0] ?? ';';
    t[k] = op === 3 ? token : `${t[k]} ${token}`;
  }
  fs.writeFileSync(path.join(out, `m${i}${ext}`), wrap(t.join('')));
}
