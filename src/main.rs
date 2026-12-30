//! Command-line front end. `polyparse --help` lists the options.

use polyparse::{JsonOptions, Language, Parser, ParserReturn, Source, SourceType};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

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
  --threads <n>   Files to check at once (default: one per processor)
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

fn read(path: &Path) -> Result<String, String> {
    let data = if path.as_os_str() == "-" {
        let mut v = Vec::new();
        std::io::stdin().read_to_end(&mut v).map(|_| v)
    } else {
        std::fs::read(path)
    };
    data.map_err(|e| e.to_string()).and_then(|d| String::from_utf8(d).map_err(|_| "not UTF-8".into()))
}

fn parse<'a>(parser: &mut Parser, text: &'a str, ty: SourceType, script: bool) -> ParserReturn<'a> {
    let ret = parser.parse(Source::from_str(text, if script { ty.with_module(false) } else { ty }));
    // CommonJS files share the `.js` extension with modules.
    let retry = ty.language() == Language::JavaScript && !script && !ret.diagnostics.is_empty() && !ret.module_record.has_module_syntax;
    if retry {
        parser.recycle(ret);
        parser.parse(Source::from_str(text, ty.with_module(false)))
    } else {
        ret
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// The errors of a file, each with its line.
fn report(ret: &ParserReturn, path: &Path, text: &str) -> String {
    ret.diagnostics.iter().map(|d| format!("{}\n", d.render(&shown(path), text))).collect()
}

struct Checked {
    messages: String,
    /// `None` if the file could not be read.
    bytes: Option<usize>,
    bad: bool,
}

/// Checks files on several threads, reporting them in order.
fn check(files: &[(PathBuf, SourceType)], script: bool, quiet: bool, threads: usize) -> bool {
    let threads = threads.clamp(1, files.len().max(1));
    let (next, started) = (AtomicUsize::new(0), Instant::now());
    let (mut bad, mut skipped, mut bytes) = (0, 0, 0);
    let (send, receive) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (send, next) = (send.clone(), &next);
            scope.spawn(move || {
                let mut parser = Parser::new();
                while let Some((i, (path, ty))) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, files.get(i)?))) {
                    let checked = match read(path) {
                        Ok(text) => {
                            let ret = parse(&mut parser, &text, *ty, script);
                            let messages = if quiet { String::new() } else { report(&ret, path, &text) };
                            let bad = !ret.diagnostics.is_empty();
                            parser.recycle(ret);
                            Checked { messages, bytes: Some(text.len()), bad }
                        }
                        Err(e) => Checked { messages: format!("{}: skipped, {e}\n", shown(path)), bytes: None, bad: false },
                    };
                    if send.send((i, checked)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(send);
        let (mut waiting, mut due) = (BTreeMap::new(), 0);
        for (i, checked) in receive {
            waiting.insert(i, checked);
            while let Some(c) = waiting.remove(&due) {
                eprint!("{}", c.messages);
                bad += usize::from(c.bad);
                skipped += usize::from(c.bytes.is_none());
                bytes += c.bytes.unwrap_or(0);
                due += 1;
            }
        }
    });
    let (mb, seconds) = (bytes as f64 / 1e6, started.elapsed().as_secs_f64());
    print(&format!(
        "{} files, {bad} with errors, {skipped} skipped; {mb:.1} MB checked in {:.0} ms ({:.0} MB/s, {threads} thread{})",
        files.len(),
        seconds * 1e3,
        mb / seconds.max(1e-9),
        if threads == 1 { "" } else { "s" }
    ));
    bad == 0 && skipped == 0
}

fn run() -> Result<bool, String> {
    let (mut only_check, mut script, mut quiet, mut comments, mut modules) = (false, false, false, false, false);
    let mut threads = std::thread::available_parallelism().map_or(1, |n| n.get());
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
            "--check" => only_check = true,
            "--script" => script = true,
            "--quiet" => quiet = true,
            "--comments" => comments = true,
            "--modules" => modules = true,
            "--compact" => json.pretty = false,
            "--utf16" => json.utf16 = true,
            "--threads" => {
                let n = args.next().ok_or("--threads needs a value")?;
                threads = n.parse().ok().filter(|n| *n > 0).ok_or(format!("`{n}` is not a number of threads"))?;
            }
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
            only_check = true;
            collect(p, &mut files).map_err(|e| format!("{i}: {e}"))?;
        } else {
            files.push(p.to_path_buf());
        }
    }
    let files = files
        .into_iter()
        .map(|p| match lang.or_else(|| SourceType::from_path(&p)) {
            Some(ty) => Ok((p, ty)),
            None => Err(format!("{}: unknown file type, use --lang", shown(&p))),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [(path, ty)] = &files[..] else { return Ok(check(&files, script, quiet, threads)) };
    if only_check {
        return Ok(check(&files, script, quiet, threads));
    }

    let text = read(path).map_err(|e| format!("{}: {e}", shown(path)))?;
    let ret = parse(&mut Parser::new(), &text, *ty, script);
    if !quiet {
        eprint!("{}", report(&ret, path, &text));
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
    Ok(ret.diagnostics.is_empty())
}
