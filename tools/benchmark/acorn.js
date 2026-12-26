// Times acorn on a folder. See run.js.
const fs = require('fs'), path = require('path');
const acorn = require('internal/deps/acorn/acorn/dist/acorn');
const [dir, seconds] = process.argv.slice(2), options = { ecmaVersion: 'latest', sourceType: 'module' };
const texts = [];
let bytes = 0, rejected = 0, passes = 0, best = Infinity;
for (const f of fs.readdirSync(dir)) {
  const text = fs.readFileSync(path.join(dir, f), 'utf8');
  try { acorn.parse(text, options); texts.push(text); bytes += Buffer.byteLength(text); } catch { rejected++; }
}
for (const end = performance.now() + seconds * 1e3; performance.now() < end;) {
  const start = performance.now();
  for (const t of texts) acorn.parse(t, options);
  best = Math.min(best, performance.now() - start);
  passes++;
}
console.log(JSON.stringify({ mb: bytes / 1e6, speed: bytes / 1e3 / best, passes, rejected }));
