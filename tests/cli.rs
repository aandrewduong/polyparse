//! The command-line tool.

use std::process::{Command, Output};

fn check(threads: &str, dir: &std::path::Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_polyparse")).args(["--threads", threads]).arg(dir).output().unwrap()
}

#[test]
fn threads_do_not_change_the_report() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("threads");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..60 {
        // Files of very different sizes, so that they finish out of order.
        let filler = "x = 1\n".repeat(i % 7 * 500);
        std::fs::write(dir.join(format!("{i:02}.py")), format!("{filler}{}", if i % 3 == 0 { "x = = 1\n" } else { "" })).unwrap();
    }
    std::fs::write(dir.join("30.js"), [0xff, 0xfe]).unwrap();
    let (one, many) = (check("1", &dir), check("8", &dir));
    let errors = String::from_utf8(one.stderr).unwrap();
    assert_eq!(errors, String::from_utf8(many.stderr).unwrap());
    assert_eq!(errors.matches(".py:").count(), 20);
    assert!(errors.contains("30.js: skipped, not UTF-8"));
    assert!(String::from_utf8(many.stdout).unwrap().starts_with("61 files, 20 with errors, 1 skipped;"));
    assert_eq!((one.status.code(), many.status.code()), (Some(1), Some(1)));
}
