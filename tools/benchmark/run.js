// Times polyparse and each language's own parser on the same files, one after another, and prints a table.
// Usage: node tools/benchmark/run.js <folder from corpus.js> [--tsc <tsc program>] [--baseline <older bench program>] [--seconds <n>]
// Needs `cargo build --release --examples`. Parsers that are not installed are left out.
//
// What the figures of the native parsers include:
// - CPython: building a Python object for every node. Prism: no Ruby objects, only its own tree.
// - tsc and rustc: the parse time they report themselves. tsc may include reading the files.
// - acorn is written in JavaScript, so it is only a point of reference.
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const { parseArgs } = require('util');
const { values: options, positionals: [corpus] } = parseArgs({
  allowPositionals: true,
  options: { tsc: { type: 'string' }, baseline: { type: 'string' }, seconds: { type: 'string', default: '1' } },
});
if (!corpus) throw new Error('usage: node run.js <folder from corpus.js> [--tsc <program>] [--baseline <program>] [--seconds <n>]');
const ROUNDS = 3, REPORTED_RUNS = 5;
// A JIT or a slow parser needs more time than polyparse to show its best.
const NATIVE_SECONDS = 5 * options.seconds;
const NAMES = { dts: 'TypeScript, `.d.ts`', ts: 'TypeScript, `.ts`', js: 'JavaScript', java: 'Java', go: 'Go', rs: 'Rust', py: 'Python', rb: 'Ruby' };
const bench = path.join(__dirname, '../../target/release/examples/bench');
const here = (f) => path.join(__dirname, f), folder = (l) => path.resolve(corpus, l);
const languages = Object.keys(NAMES).filter((l) => fs.existsSync(folder(l)));

function run(program, args, env = {}) {
  const r = spawnSync(program, args, { encoding: 'utf8', maxBuffer: 2 ** 30, env: { ...process.env, ...env } });
  if (r.error) throw r.error;
  return r;
}
/// For programs that print `{"mb", "speed", "rejected"}`.
function harness(program, args) {
  const r = run(program, args);
  if (r.status !== 0) throw new Error(r.stderr.trim().split('\n')[0]);
  return r.stdout.trim().split('\n').map((l) => JSON.parse(l));
}
/// For compilers that report their own parse time, found by `pattern` in seconds.
function reported(language, program, args, pattern, env) {
  const files = fs.readdirSync(folder(language)).map((f) => path.join(folder(language), f));
  const mb = files.reduce((n, f) => n + fs.statSync(f).size, 0) / 1e6;
  let best = Infinity;
  for (let i = 0; i < REPORTED_RUNS; i++) {
    const r = run(program, [...args, ...files], env), found = pattern.exec(r.stdout + r.stderr);
    if (!found) throw new Error('no parse time in the output: ' + (r.stdout + r.stderr).slice(0, 200));
    best = Math.min(best, +found[1]);
  }
  return { mb, speed: mb / best, rejected: 0 };
}
const TSC = ['--noEmit', '--noCheck', '--noLib', '--noResolve', '--types', '', '--extendedDiagnostics'];
const tsc = (language, ...more) => {
  if (!options.tsc) throw new Error('pass --tsc');
  return reported(language, options.tsc, [...TSC, ...more], /Parse time:\s*([\d.]+)s/);
};
const own = (language, program, ...args) => harness(program, [...args, folder(language), String(NATIVE_SECONDS)])[0];
const native = {
  dts: { 'tsc, one thread': () => tsc('dts', '--singleThreaded') },
  ts: { 'tsc, one thread': () => tsc('ts', '--singleThreaded'), 'tsc, all threads': () => tsc('ts') },
  js: { acorn: () => own('js', process.execPath, '--expose-internals', here('acorn.js')) },
  java: { javac: () => own('java', 'java', here('Javac.java')) },
  go: { 'go/parser': () => own('go', 'go', 'run', here('goparser.go')) },
  rs: {
    rustc: () => reported('rs', 'rustc', ['--edition', '2024', '--crate-type', 'lib', '-Z', 'parse-crate-root-only', '-Z', 'time-passes'],
      /time:\s*([\d.]+);.*parse_crate/, { RUSTC_BOOTSTRAP: '1' }),
  },
  py: { CPython: () => own('py', 'python3', here('cpython.py')) },
  rb: { Prism: () => own('rb', 'ruby', here('prism.rb')) },
};

// Alternate between the builds, so that a change in the machine's speed affects both.
const programs = options.baseline ? { baseline: options.baseline, now: bench } : { now: bench };
const best = Object.fromEntries(Object.keys(programs).map((k) => [k, {}]));
for (let round = 0; round < ROUNDS; round++) {
  for (const [name, program] of Object.entries(programs)) {
    harness(program, [options.seconds, ...languages.map(folder)]).forEach((r, i) => {
      if (r.rejected) console.error(`warning: polyparse (${name}) rejects ${r.rejected} of the ${languages[i]} files`);
      const old = best[name][languages[i]];
      if (!old || r.speed > old.speed) best[name][languages[i]] = r;
    });
  }
}
const speed = (n) => `${n.toFixed(0)} MB/s`;
console.log(`| Source | ${options.baseline ? 'Baseline | ' : ''}polyparse | Native parser | polyparse is |`);
console.log(`| --- | ${options.baseline ? '--- | ' : ''}--- | --- | --- |`);
for (const l of languages) {
  const now = best.now[l], change = options.baseline && (now.speed / best.baseline[l].speed - 1) * 100;
  const ours = options.baseline ? `${speed(best.baseline[l].speed)} | ${speed(now.speed)} (${change < 0 ? '' : '+'}${change.toFixed(0)}%)` : speed(now.speed);
  for (const [name, time] of Object.entries(native[l])) {
    let theirs = '', ratio = '';
    try {
      const r = time();
      if (r.rejected) console.error(`warning: ${name} rejects ${r.rejected} files, which are not in its figure`);
      [theirs, ratio] = [`${name}: ${speed(r.speed)}`, `${(now.speed / r.speed).toFixed(1)}× as fast`];
    } catch (e) { theirs = `${name}: left out, ${e.message.split('\n')[0]}`; }
    console.log(`| ${NAMES[l]}, ${now.mb.toFixed(1)} MB | ${ours} | ${theirs} | ${ratio} |`);
  }
}
