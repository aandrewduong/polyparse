// Times polyparse and each language's own parser on the same files, one after another, and prints a table.
// Usage: node tools/benchmark/run.js <folder from corpus.js> [--tsc <tsc program>] [--baseline <older bench program>]
//          [--seconds <n>] [--json <file for chart.js>]
// Needs `cargo build --release --examples`, and `/usr/bin/time` from macOS or GNU, or PowerShell 7 on Windows. Parsers
// that are not installed are left out. On Windows, `--tsc` must be the native tsc.exe, not the script that starts it.
//
// - Speed is the fastest pass. CPU time is the average over all passes, on every thread, so javac's includes the JVM's
//   compiler and garbage collector. Memory is the peak of a whole process that parses one file of about 8 MB.
// - CPython builds a Python object for every node. Prism's figures are without Ruby objects, only its own tree.
// - tsc and rustc report their own parse time, and tsc's may include reading the files. Their CPU time is that of the
//   whole process. For tsc, that and memory include binding.
// - acorn is written in JavaScript, so it is only a point of reference.
const fs = require('fs'), os = require('os'), path = require('path'), { spawnSync } = require('child_process');
const { parseArgs } = require('util');
const { values: options, positionals: [corpus] } = parseArgs({
  allowPositionals: true,
  options: { tsc: { type: 'string' }, baseline: { type: 'string' }, json: { type: 'string' }, seconds: { type: 'string', default: '1' } },
});
if (!corpus) throw new Error('usage: node run.js <folder from corpus.js> [--tsc <program>] [--baseline <program>] [--seconds <n>] [--json <file>]');
const ROUNDS = 3, REPORTED_RUNS = process.platform === 'win32' ? 15 : 5;
// A JIT or a slow parser needs more time than polyparse to show its best.
const NATIVE_SECONDS = 5 * options.seconds;
const NAMES = { dts: 'TypeScript, `.d.ts`', ts: 'TypeScript, `.ts`', js: 'JavaScript', java: 'Java', go: 'Go', rs: 'Rust', py: 'Python', rb: 'Ruby' };
const bench = path.join(__dirname, '../../target/release/examples/bench');
const here = (f) => path.join(__dirname, f), folder = (l) => path.resolve(corpus, l);
const filesOf = (l) => fs.readdirSync(folder(l)).map((f) => path.join(folder(l), f));
const languages = Object.keys(NAMES).filter((l) => fs.existsSync(folder(l)));
const windows = process.platform === 'win32';
const built = fs.mkdtempSync(path.join(os.tmpdir(), 'polyparse-bench-'));

function run(program, args, env = {}, more = {}) {
  const r = spawnSync(program, args, { encoding: 'utf8', maxBuffer: 2 ** 30, env: { ...process.env, ...env }, ...more });
  if (r.error) throw r.error;
  return r;
}
function build(program, ...args) {
  const r = run(program, args);
  if (r.status !== 0) throw new Error(`${program} failed: ${r.stderr.trim().split('\n')[0]}`);
}
/// Runs a program under `/usr/bin/time`: its output, seconds of CPU time and peak memory in MB.
function measure(program, args, env, cwd = process.cwd()) {
  if (windows) {
    const r = run('pwsh', ['-NoProfile', '-File', here('time.ps1')], env, { input: JSON.stringify({ program, args, folder: cwd }) });
    if (r.status !== 0) throw new Error(`${program} failed: ${r.stderr.trim().split('\n')[0]}`);
    return JSON.parse(r.stdout);
  }
  const mac = process.platform === 'darwin';
  const r = run('/usr/bin/time', [mac ? '-l' : '-v', program, ...args], env, { cwd }), output = r.stdout + r.stderr;
  const number = (pattern) => {
    const found = pattern.exec(r.stderr);
    if (!found) throw new Error(`${program} failed: ${output.trim().split('\n')[0]}`);
    return +found[1];
  };
  const [user, system, peak] = mac
    ? [/([\d.]+) user/, /([\d.]+) sys/, /(\d+)\s+maximum resident set size/]
    : [/User time.*: ([\d.]+)/, /System time.*: ([\d.]+)/, /Maximum resident set size.*: (\d+)/];
  return { output, cpu: number(user) + number(system), memory: number(peak) / (mac ? 1e6 : 1e3) };
}

/// For programs that print `{"mb", "speed", "passes", "rejected"}`, given a folder and how long to run.
function harness(language, program, argsFor) {
  const once = (dir) => measure(program, argsFor(folder(dir), '0'));
  const result = measure(program, argsFor(folder(language), String(NATIVE_SECONDS)));
  const r = JSON.parse(result.output.split('\n').find((l) => l.startsWith('{')));
  if (r.rejected) console.error(`warning: ${program} rejects ${r.rejected} of the ${language} files, which are not in its figures`);
  // Starting, reading the files and checking them once is not part of the passes.
  const cpu = (result.cpu - once(language).cpu) / r.passes / r.mb;
  let memory;
  if (fs.existsSync(folder(`${language}-one`))) {
    const one = once(`${language}-one`);
    if (JSON.parse(one.output.split('\n').find((l) => l.startsWith('{'))).rejected) throw new Error(`${program} rejects the single ${language} file`);
    memory = one.memory;
  }
  return { speed: r.speed, cpu, memory };
}
/// For compilers that report their own parse time in seconds, found by `pattern`.
function reported(language, program, args, pattern, env) {
  const files = filesOf(language), mb = files.reduce((n, f) => n + fs.statSync(f).size, 0) / 1e6;
  let seconds = Infinity;
  const cpus = [];
  for (let i = 0; i < REPORTED_RUNS; i++) {
    const r = measure(program, [...args, ...files.map((f) => path.basename(f))], env, folder(language)), found = pattern.exec(r.output);
    if (!found) throw new Error('no parse time in the output: ' + r.output.slice(0, 200));
    seconds = Math.min(seconds, +found[1]);
    cpus.push(r.cpu);
  }
  // Windows counts CPU time in steps of 16 ms, so the lowest figure would be too low.
  const cpu = windows ? cpus.reduce((a, b) => a + b) / cpus.length : Math.min(...cpus);
  const one = fs.existsSync(folder(`${language}-one`)) && measure(program, [...args, ...filesOf(`${language}-one`)], env);
  return { speed: mb / seconds, cpu: cpu / mb, memory: one ? one.memory : undefined };
}
const TSC = ['--noEmit', '--noCheck', '--noLib', '--noResolve', '--types', '', '--extendedDiagnostics'];
const tsc = (language, ...more) => {
  if (!options.tsc) throw new Error('pass --tsc');
  return reported(language, options.tsc, [...TSC, ...more], /Parse time:\s*([\d.]+)s/);
};
const native = {
  dts: { tsc: () => tsc('dts') },
  ts: { 'tsc, one thread': () => tsc('ts', '--singleThreaded'), 'tsc, all threads': () => tsc('ts') },
  js: { acorn: () => harness('js', process.execPath, (...a) => ['--expose-internals', here('acorn.js'), ...a]) },
  java: {
    javac: () => {
      build('javac', '-d', built, here('Javac.java'));
      return harness('java', 'java', (...a) => ['-cp', built, 'Javac', ...a]);
    },
  },
  go: {
    'go/parser': () => {
      build('go', 'build', '-o', path.join(built, 'goparser'), here('goparser.go'));
      return harness('go', path.join(built, 'goparser'), (...a) => a);
    },
  },
  rs: {
    // rustup's `rustc` starts the real one, which only `/usr/bin/time` would count.
    rustc: () => reported('rs', windows ? path.join(run('rustc', ['--print', 'sysroot']).stdout.trim(), 'bin/rustc.exe') : 'rustc', ['--edition', '2024', '--crate-type', 'lib', '-Z', 'parse-crate-root-only', '-Z', 'time-passes'],
      /time:\s*([\d.]+);.*parse_crate/, { RUSTC_BOOTSTRAP: '1' }),
  },
  py: { CPython: () => harness('py', 'python3', (...a) => [here('cpython.py'), ...a]) },
  rb: { Prism: () => harness('rb', 'ruby', (...a) => [here('prism.rb'), ...a]) },
};

// Alternate between the builds, so that a change in the machine's speed affects both.
const programs = options.baseline ? { baseline: options.baseline, now: bench } : { now: bench };
const best = Object.fromEntries(Object.keys(programs).map((k) => [k, {}]));
for (let round = 0; round < ROUNDS; round++) {
  for (const [name, program] of Object.entries(programs)) {
    const r = run(program, [options.seconds, ...languages.map(folder)]);
    if (r.status !== 0) throw new Error(r.stderr);
    r.stdout.trim().split('\n').map((l) => JSON.parse(l)).forEach((r, i) => {
      if (r.rejected && round === 0) console.error(`warning: polyparse (${name}) rejects ${r.rejected} of the ${languages[i]} files`);
      const old = best[name][languages[i]];
      if (!old || r.speed > old.speed) best[name][languages[i]] = r;
    });
  }
}

const TEN_MB = 10, times = (n) => `${n.toFixed(1)}×`;
const time = (r) => TEN_MB * 1e3 / r.speed, cpu = (r) => r.cpu * TEN_MB * 1e3;
const results = [];
console.log(`Time and CPU time are for ${TEN_MB} MB of source, and memory is for one file of about 8 MB.\n`);
console.log('| Source | Parser | Speed | Time | CPU time | Peak memory |\n| --- | --- | --- | --- | --- | --- |');
const row = (source, parser, r, ours) => {
  const against = (mine, other) => (ours ? ` (${times(other / mine)})` : '');
  console.log(`| ${source} | ${parser} | ${r.speed.toFixed(0)} MB/s${r.note ?? ''} | ${time(r).toFixed(0)} ms${against(time(ours ?? r), time(r))} `
    + `| ${cpu(r).toFixed(0)} ms${against(cpu(ours ?? r), cpu(r))} `
    + `| ${r.memory ? `${r.memory.toFixed(0)} MB${against((ours ?? r).memory, r.memory)}` : ''} |`);
};
for (const l of languages) {
  const ours = { ...harness(l, bench, (dir, seconds) => [seconds, dir]), speed: best.now[l].speed };
  if (options.baseline) ours.note = ` (baseline ${best.baseline[l].speed.toFixed(0)}, ${((ours.speed / best.baseline[l].speed - 1) * 100).toFixed(0)}% faster)`;
  row(NAMES[l], 'polyparse', ours);
  for (const [name, measureNative] of Object.entries(native[l])) {
    try {
      const theirs = measureNative();
      row('', name, theirs, ours);
      const figures = (r) => ({ time: time(r), cpu: cpu(r), memory: r.memory });
      results.push({ language: l, parser: name, ours: figures(ours), theirs: figures(theirs) });
    } catch (e) { console.log(`| | ${name} | left out: ${e.message.split('\n')[0]} | | | |`); }
  }
}
fs.rmSync(built, { recursive: true });
if (options.json) fs.writeFileSync(options.json, JSON.stringify({ cpu: os.cpus()[0].model.replace(/ \d+-Core Processor/, '').trim(), results }, null, 2) + '\n');
