//! Times parsing of the files in some folders, already in memory, on one thread.
//! Usage: bench [--reuse] <seconds> <folder>...   With 0 seconds, parses each file just once.
//!   With --reuse, one `Parser` parses every file, reusing memory.
//!   Prints one line of JSON per folder; see `tools/benchmark/run.js`.

use polyparse::{Parser, Source, SourceType};
use std::hint::black_box;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let reuse = args.next_if(|a| a == "--reuse").is_some();
    let seconds = args.next().and_then(|s| s.parse().ok()).expect("usage: bench [--reuse] <seconds> <folder>...");
    for folder in args {
        let files = read(&folder).unwrap_or_else(|e| panic!("{folder}: {e}"));
        println!("{}", time(&files, Duration::from_secs_f64(seconds), reuse));
    }
}

fn read(folder: &str) -> std::io::Result<Vec<(String, SourceType)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if let Some(ty) = SourceType::from_path(&path) {
            files.push((std::fs::read_to_string(path)?, ty));
        }
    }
    Ok(files)
}

/// The fastest pass over all files, which is the one least disturbed by other programs.
fn time(files: &[(String, SourceType)], limit: Duration, reuse: bool) -> String {
    let mut parser = Parser::new();
    let mut parse = |text: &str, ty| {
        if !reuse {
            return Source::from_str(black_box(text), ty).parse().diagnostics.is_empty();
        }
        let ret = parser.parse(Source::from_str(black_box(text), ty));
        let valid = ret.diagnostics.is_empty();
        parser.recycle(ret);
        valid
    };
    let megabytes = files.iter().map(|f| f.0.len()).sum::<usize>() as f64 / 1e6;
    let rejected = files.iter().filter(|(text, ty)| !parse(text, *ty)).count();
    let (started, mut best, mut passes) = (Instant::now(), Duration::MAX, 0);
    while started.elapsed() < limit {
        let pass = Instant::now();
        for (text, ty) in files {
            black_box(parse(text, *ty));
        }
        best = best.min(pass.elapsed());
        passes += 1;
    }
    format!("{{\"mb\":{megabytes:.3},\"speed\":{:.1},\"passes\":{passes},\"rejected\":{rejected}}}", megabytes / best.as_secs_f64())
}
