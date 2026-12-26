// Draws `benchmark.png` as a web page, from the results of run.js. Take a screenshot of it at twice the size:
//   node tools/benchmark/chart.js <results.json> > chart.html
//   <Chrome> --headless --hide-scrollbars --force-device-scale-factor=2 --window-size=1400,690 --screenshot=benchmark.png chart.html
const fs = require('fs');
const { cpu, results } = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
// Update the versions when measuring again. acorn is left out because it is not a native parser.
const ROWS = {
  'py CPython': ['Python', 'CPython 3.15'], 'rs rustc': ['Rust', 'rustc 1.100'], 'java javac': ['Java', 'javac 27'],
  'dts tsc': ['TypeScript', 'tsc 7.1 (Go)'], 'go go/parser': ['Go', 'go/parser 1.27'], 'rb Prism': ['Ruby', 'Prism (C), Ruby 4.0'],
};
const PANELS = [
  { field: 'time', title: 'Parse time, 10 MB of source', unit: 'ms', word: 'faster' },
  { field: 'cpu', title: 'CPU time, 10 MB of source', unit: 'ms', word: 'less' },
  { field: 'memory', title: 'Peak memory, one ~8 MB file', unit: 'MB', word: 'less' },
];
const LONGEST_BAR = 264;
const rows = results.filter((r) => ROWS[`${r.language} ${r.parser}`]);
if (rows.length !== Object.keys(ROWS).length) throw new Error('some parsers are missing from the results');
const lead = (r, field) => r.theirs[field] / r.ours[field];
rows.sort((a, b) => lead(b, 'time') - lead(a, 'time'));

const bar = (kind, value, panel, longest, note = '') =>
  `<div class="bar"><i class="${kind}" style="width:${((value / longest) * LONGEST_BAR).toFixed(1)}px"></i><span>${value.toFixed(0)} ${panel.unit}</span>${note}</div>`;
const cell = (r, panel) => {
  const longest = Math.max(...rows.flatMap((x) => [x.ours[panel.field], x.theirs[panel.field]]));
  const note = `<b>${lead(r, panel.field).toFixed(1)}× ${panel.word}</b>`;
  return `<td>${bar('ours', r.ours[panel.field], panel, longest, note)}${bar('theirs', r.theirs[panel.field], panel, longest)}</td>`;
};
const row = (r) => {
  const [name, parser] = ROWS[`${r.language} ${r.parser}`];
  return `<tr><th><b>${name}</b><span>${parser}</span></th>${PANELS.map((p) => cell(r, p)).join('')}</tr>`;
};
console.log(`<!doctype html><meta charset="utf-8"><title>polyparse vs native parsers</title>
<style>
  body { margin: 0; padding: 42px 48px; width: 1304px; background: #f5f3ec; color: #1c1b22; font: 15px "Helvetica Neue", "Segoe UI", Arial, sans-serif; }
  h1 { margin: 0 0 9px; font-size: 26px; font-weight: 600; }
  p { margin: 0 0 24px; font-size: 16px; }
  p, span { color: #6b6a70; }
  .key { display: flex; gap: 34px; margin-bottom: 20px; font-size: 16px; font-weight: 500; }
  .key div { display: flex; align-items: center; gap: 8px; }
  .key i { width: 14px; height: 14px; border-radius: 3px; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; }
  tr { border-bottom: 2px solid #e2e0d8; height: 74px; }
  tr:first-child { height: 38px; }
  tr:last-child { border: 0; }
  th { width: 188px; padding: 0; text-align: left; font-weight: 600; font-size: 16px; }
  tr:first-child th:not(:first-child) { width: auto; vertical-align: top; }
  th b, th span { display: block; font-weight: 600; }
  th span { margin-top: 5px; font-size: 14px; font-weight: 400; }
  td { padding: 0; background: linear-gradient(#cfcdc5, #cfcdc5) left / 2px 100% no-repeat; }
  .bar { display: flex; align-items: center; gap: 9px; height: 20px; padding-left: 2px; }
  .bar i { height: 14px; border-radius: 0 3px 3px 0; }
  .bar b { font-weight: 600; font-size: 14px; }
  .bar span { font-size: 14px; }
  .ours { background: #f58220; }
  .theirs { background: #3178c6; }
</style>
<h1>polyparse vs native parsers</h1>
<p>Each language’s native parser on the same files, one at a time, on an ${cpu}; sorted by speedup. Shorter bars are better.</p>
<div class="key"><div><i class="ours"></i>polyparse</div><div><i class="theirs"></i>Native parser</div></div>
<table><tr><th></th>${PANELS.map((p) => `<th>${p.title}</th>`).join('')}</tr>${rows.map(row).join('')}</table>`);
