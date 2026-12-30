// Gathers about 10 MB of real source per language from the installed toolchains, for run.js.
// Usage: node --expose-internals tools/benchmark/corpus.js <new folder> <node_modules folder>
//   JavaScript and TypeScript come from the packages in the second folder. Languages without a toolchain are left out.
const fs = require('fs'), os = require('os'), path = require('path'), { execFileSync } = require('child_process');
const acorn = require('internal/deps/acorn/acorn/dist/acorn');
const [out, packages] = process.argv.slice(2);
if (!packages) throw new Error('usage: node --expose-internals corpus.js <new folder> <node_modules folder>');
const LIMIT = 10e6, ONE_FILE = 8e6, MIN_FILE = 500, MAX_FILE = 400e3, DOM_COPIES = 10;

const ask = (program, ...args) => execFileSync(program, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
function* walk(dir, accept, skip = []) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { if (!skip.includes(e.name)) yield* walk(p, accept, skip); }
    else if (e.isFile() && accept(e.name)) yield p;
  }
}
const ending = (ext) => (name) => name.endsWith(ext);
const isModule = (text) => {
  if (!/^(import|export)\b/m.test(text)) return false;
  try { acorn.parse(text, { ecmaVersion: 'latest', sourceType: 'module' }); return true; } catch { return false; }
};
function javaSources() {
  const settings = execFileSync('sh', ['-c', 'java -XshowSettings:properties -version 2>&1'], { encoding: 'utf8' });
  const home = /java\.home = (.*)/.exec(settings)[1].trim(), dir = fs.mkdtempSync(path.join(os.tmpdir(), 'polyparse-java-'));
  execFileSync('unzip', ['-q', path.join(home, 'lib/src.zip'), 'java.base/**', '-d', dir]);
  return dir;
}

const sources = {
  js: () => walk(packages, ending('.js')),
  ts: () => walk(packages, (n) => n.endsWith('.ts') && !n.endsWith('.d.ts')),
  py: () => walk(ask('python3', '-c', 'import sysconfig; print(sysconfig.get_path("stdlib"))'), ending('.py'), ['test', 'tests', 'idlelib', 'site-packages']),
  java: () => walk(javaSources(), (n) => n.endsWith('.java') && !/^(module|package)-info/.test(n)),
  rs: () => walk(path.join(ask('rustc', '--print', 'sysroot'), 'lib/rustlib/src/rust'), ending('.rs'), ['tests', 'benches']),
  rb: () => walk(ask('ruby', '-e', 'puts RbConfig::CONFIG["rubylibdir"]'), ending('.rb'), ['gems']),
  go: () => walk(path.join(ask('go', 'env', 'GOROOT'), 'src'), ending('.go'), ['testdata']),
};

/// A fixed shuffle, so that the same toolchains always give the same files.
function shuffle(list) {
  let seed = 1;
  for (let i = list.length - 1; i > 0; i--) {
    seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
    const j = (seed >> 8) % (i + 1);
    [list[i], list[j]] = [list[j], list[i]];
  }
  return list;
}
function choose(language) {
  const seen = new Set();
  let size = 0;
  for (const p of shuffle([...sources[language]()])) {
    if (size > LIMIT) break;
    const data = fs.readFileSync(p), text = data.toString('utf8');
    if (data.length < MIN_FILE || data.length > MAX_FILE || seen.has(text) || text.includes('\ufffd')) continue;
    if (language === 'js' && !isModule(text)) continue;
    seen.add(text);
    size += data.length;
  }
  return [...seen];
}

/// Many files as one, to measure memory. Files that only make sense alone are left out.
const join = {
  js: null, ts: null,
  py: (texts) => texts.join('\n'),
  rb: (texts) => texts.filter((t) => !/^__END__/m.test(t)).join('\n'),
  rs: (texts) => texts.map((t, i) => `mod m${i} {\n${t}\n}\n`).join(''),
  java: (texts) => texts.map((t) => t.replace(/^(package|import)\s[^;]*;/gm, '')).join('\n'),
  go: (texts) => 'package p\n' + texts.map((t) => t.replace(/^package\s+\w+/gm, '').replace(/^import\s*(\([^)]*\)|.*)/gm, '')).join('\n'),
};
function writeOne(language, texts) {
  if (!join[language]) return;
  const chosen = [];
  // Ruby's library is smaller than this, so some of it comes twice.
  for (let i = 0, size = 0; size < ONE_FILE; i++) {
    chosen.push(texts[i % texts.length]);
    size += Buffer.byteLength(chosen[i]);
  }
  fs.mkdirSync(path.join(out, `${language}-one`));
  fs.writeFileSync(path.join(out, `${language}-one/0.${language}`), join[language](chosen));
}

fs.mkdirSync(out); // Fails if it exists, rather than mixing two sets of files.
for (const language of Object.keys(sources)) {
  let texts;
  try { texts = choose(language); } catch (e) { console.log(`${language}: left out, ${e.message.split('\n')[0]}`); continue; }
  const dir = path.join(out, language);
  fs.mkdirSync(dir);
  writeOne(language, texts);
  // rustc only reports how long a whole crate takes.
  if (language === 'rs') texts = [join.rs(texts)];
  texts.forEach((t, i) => fs.writeFileSync(path.join(dir, `${i}.${language}`), t));
  console.log(`${language}: ${texts.length} files, ${(texts.reduce((n, t) => n + Buffer.byteLength(t), 0) / 1e6).toFixed(1)} MB`);
}
const dom = walk(packages, (n) => n === 'lib.dom.d.ts').next().value;
if (dom) {
  const text = fs.readFileSync(dom, 'utf8');
  for (const [dir, copies] of [['dts', DOM_COPIES], ['dts-one', Math.round(ONE_FILE / text.length)]]) {
    fs.mkdirSync(path.join(out, dir));
    fs.writeFileSync(path.join(out, dir, 'dom.d.ts'), text.repeat(copies));
  }
  console.log(`dts: lib.dom.d.ts, ${DOM_COPIES} times`);
}
