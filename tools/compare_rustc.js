// Compares which snippets polyparse and rustc accept. Valid items are taken
// from the given files, and each is also mutated by deleting, repeating or
// swapping one token. rustc only parses here; it does not check types.
// Usage: node tools/compare_rustc.js <scratch dir> <count> <file.rs>...
const fs = require('fs'), path = require('path'), { spawn, spawnSync } = require('child_process');
const [dir, count, ...inputs] = process.argv.slice(2);
let seed = 12345;
const rnd = (n) => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) >> 8) % n;
const items = inputs.flatMap((f) => fs.readFileSync(f, 'utf8').replace(/\r/g, '').split(/\n(?=(?:pub |fn |impl|struct |enum |trait |unsafe |async |const |static |type |macro_rules|mod |#\[))/))
  .filter((s) => s.length < 1500 && s.trim());
const samples = [];
for (let i = 0; i < +count; i++) {
  const src = items[rnd(items.length)];
  if (i % 5 === 0) { samples.push(src + "\nfn z() {}"); continue; }
  const t = src.match(/\s+|\/\/[^\n]*|"(?:\\.|[^"\\])*"|'(?:\\.[^']*|[^'\\])'|\w+|[^\w\s]/g), k = rnd(t.length);
  const op = rnd(3), other = rnd(t.length);
  if (op === 0) t.splice(k, 1);
  else if (op === 1) t.splice(k, 0, ' ', t[k], ' ');
  else [t[k], t[other]] = [t[other], t[k]];
  samples.push(t.join("") + "\nfn z() {}");
}
fs.mkdirSync(dir, { recursive: true });
const files = samples.map((s, i) => { const f = path.join(dir, `s${i}.rs`); fs.writeFileSync(f, s); return f; });
const ours = spawnSync(path.join(__dirname, '..', 'target/release/examples/dump'), [], { input: files.join('\n'), maxBuffer: 2 ** 30 })
  .stdout.toString().trim().split('\n').map((l) => JSON.parse(l).errors);
const theirs = [];
let next = 0;
const worker = () => new Promise((done) => {
  const step = () => {
    const i = next++;
    if (i >= files.length) return done();
    const p = spawn('rustc', ['--edition', '2021', '-Zparse-crate-root-only', '--crate-type', 'lib', files[i]], { env: { ...process.env, RUSTC_BOOTSTRAP: '1' } });
    let err = '';
    p.stderr.on('data', (d) => (err += d));
    p.on('close', (code) => { theirs[i] = code ? (err.match(/^error.*/m) || [err])[0] : ''; step(); });
  };
  step();
});
Promise.all(Array.from({ length: 6 }, worker)).then(() => {
  const n = { bothAccept: 0, bothReject: 0, weReject: 0, weAccept: 0 };
  files.forEach((f, i) => {
    const k = theirs[i] ? (ours[i].length ? 'bothReject' : 'weAccept') : ours[i].length ? 'weReject' : 'bothAccept';
    n[k]++;
    if (k === 'weReject' || k === 'weAccept') console.log(k, path.basename(f), theirs[i] || ours[i][0]);
  });
  console.log(JSON.stringify(n));
});
