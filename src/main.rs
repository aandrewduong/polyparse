//! Command-line front end. `polyparse --help` lists the options.

use polyparse::{JsonOptions, Language, Source, SourceType};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP: &str = "\
Parse JavaScript, TypeScript, Python, Java, Rust, Ruby and Go.

Usage: polyparse [options] <file or directory>...
       polyparse --lang <language> -        (read standard input)

One file prints its syntax tree as JSON. Several files, or a directory, are
only checked for syntax errors.

  --check         Only report errors, even for one file
  --lang <l>      js, jsx, ts, tsx, py, java, rs, rb or go (default: by extension)
  --script        Treat JavaScript as a script rather than a module
  --compact       Print JSON on one line
  --utf16         Print offsets in UTF-16 units, as JavaScript tools expect
  --comments      Print comments instead of the tree
  --modules       Print ESM imports and exports instead of the tree
  --quiet         Print only the summary when checking
  -h, --help      Show this help

Exit status is 1 if any file has syntax errors, 2 for usage or I/O errors.";

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("polyparse: {e}");
            ExitCode::from(2)
        }
    }
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        // Symlinks are not followed, which also avoids cycles.
        let ty = e.file_type()?;
        if ty.is_dir() {
            if !matches!(e.file_name().to_str(), Some(".git" | "target")) {
                collect(&e.path(), out)?;
            }
        } else if ty.is_file() && SourceType::from_path(e.path()).is_some() {
            out.push(e.path());
        }
    }
    Ok(())
}

/// Prints a line, exiting quietly if the reader has gone away.
fn print(s: &str) {
    use std::io::Write;
    if writeln!(std::io::stdout(), "{s}").is_err() {
        std::process::exit(0);
    }
}

fn run() -> Result<bool, String> {
    let (mut check, mut script, mut quiet, mut comments, mut modules) = (false, false, false, false, false);
    let mut lang = None;
    let mut json = JsonOptions { pretty: true, utf16: false };
    let mut inputs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print(HELP);
                return Ok(true);
            }
            "--check" => check = true,
            "--script" => script = true,
            "--quiet" => quiet = true,
            "--comments" => comments = true,
            "--modules" => modules = true,
            "--compact" => json.pretty = false,
            "--utf16" => json.utf16 = true,
            "--lang" => {
                let l = args.next().ok_or("--lang needs a value")?;
                lang = Some(SourceType::from_path(format!("x.{l}")).ok_or(format!("unknown language `{l}`"))?);
            }
            _ if a.starts_with("--") => return Err(format!("unknown option `{a}` (see --help)")),
            _ => inputs.push(a),
        }
    }
    if inputs.is_empty() {
        return Err("no input files (see --help)".into());
    }
    let mut files = Vec::new();
    for i in &inputs {
        let p = Path::new(i);
        if p.is_dir() {
            check = true;
            collect(p, &mut files).map_err(|e| format!("{i}: {e}"))?;
        } else {
            files.push(p.to_path_buf());
        }
    }
    check |= files.len() > 1;

    let (mut bad, mut skipped, mut bytes, mut time) = (0usize, 0usize, 0usize, Duration::ZERO);
    for path in &files {
        let shown = path.display().to_string().replace('\\', "/");
        let stdin = shown == "-";
        let ty = lang.or_else(|| SourceType::from_path(path)).ok_or(format!("{shown}: unknown file type, use --lang"))?;
        let data = if stdin {
            let mut v = Vec::new();
            std::io::stdin().read_to_end(&mut v).map(|_| v)
        } else {
            std::fs::read(path)
        };
        let text = match data.map_err(|e| e.to_string()).and_then(|d| String::from_utf8(d).map_err(|_| "not UTF-8".into())) {
            Ok(t) => t,
            Err(e) if check => {
                eprintln!("{shown}: skipped, {e}");
                skipped += 1;
                continue;
            }
            Err(e) => return Err(format!("{shown}: {e}")),
        };
        let ty = if script { ty.with_module(false) } else { ty };
        let t = Instant::now();
        let mut ret = Source::from_str(&text, ty).parse();
        // CommonJS files share the `.js` extension with modules.
        let is_js = ty.language() == Language::JavaScript;
        if is_js && !script && !ret.diagnostics.is_empty() && !ret.module_record.has_module_syntax {
            ret = Source::from_str(&text, ty.with_module(false)).parse();
        }
        time += t.elapsed();
        bytes += text.len();
        bad += usize::from(!ret.diagnostics.is_empty());
        if !quiet {
            for d in &ret.diagnostics {
                eprintln!("{}", d.render(&shown, &text));
            }
        }
        if check {
            continue;
        }
        if comments {
            for c in &ret.comments {
                print(&format!("{:?} {}", c.span, &text[c.span.start as usize..c.span.end as usize]));
            }
        } else if modules {
            for i in &ret.module_record.imports {
                print(&format!("import {:?} {i:?}", i.module));
            }
            for e in &ret.module_record.exports {
                print(&format!("export {:?} {e:?}", e.exported));
            }
            for d in &ret.module_record.dynamic_imports {
                print(&format!("dynamic import {}", &text[d.start as usize..d.end as usize]));
            }
        } else {
            print(&ret.program.to_json(json));
        }
    }
    if check {
        let mb = bytes as f64 / 1e6;
        let rate = mb / time.as_secs_f64().max(1e-9);
        print(&format!(
            "{} files, {bad} with errors, {skipped} skipped; {mb:.1} MB parsed in {:.0} ms ({rate:.0} MB/s)",
            files.len(),
            time.as_secs_f64() * 1e3
        ));
    }
    Ok(bad == 0 && skipped == 0)
}
