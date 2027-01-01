# Notes for coding agents

polyparse is one crate with no dependencies. Keep it that way: no crates, no `unsafe`, no parser generators.

## Layout

| Path | Contents |
| --- | --- |
| `src/lib.rs` | Public API, `SourceType`, the reusable `Parser`, and the retry of deeply nested code on a larger stack |
| `src/ast.rs` | The tree: flat vectors of nodes, properties packed into 32-bit words, and lists |
| `src/common.rs` | Shared lexer state, the `node!` macro and token helpers |
| `src/js/`, `src/python.rs`, `src/java.rs`, `src/rust.rs`, `src/ruby.rs`, `src/go.rs` | One recursive-descent parser each |
| `src/js/early.rs`, `src/js/regex.rs` | Rules that depend on context, such as strict mode, and the inside of regular expressions |
| `src/kind.rs` | Generated node kinds and field names. Never edit it by hand. |
| `src/main.rs` | The command line tool |
| `examples/dump.rs` | Prints trees as JSON for the comparison scripts |
| `examples/bench.rs` | Times parsing for the benchmark |
| `tools/` | The generator for `kind.rs`, the comparison scripts and the benchmark |

## Build and test

```sh
node tools/gen_kinds.js    # after using a new node kind or field name
cargo fmt
cargo clippy --all-targets
cargo test
```

Run the generator before `cargo fmt`. A missing field name fails the build with a message that says so.
The examples in `README.md` run as doctests.

After changing a parser, also search for inputs that crash it, with any number as the seed:

```sh
POLYPARSE_FUZZ=1 cargo test --test robust mutated
```

## Correctness

The language's own parser decides what is right, not intuition. Reproduce a bug with the matching script first, and run
the script again after the fix. Each one explains its usage at the top and needs `cargo build --release --examples`.

| Language | Script | Needs |
| --- | --- | --- |
| JavaScript | `tools/compare_acorn.js` | `node --expose-internals` |
| TypeScript | `tools/compare_ts.mjs` | The `typescript` 7.1 package and its `tsc` program |
| Python | `tools/compare_cpython.py` | CPython 3.15 |
| Java | `tools/compare_javac.js` | JDK 27 |
| Rust | `tools/compare_rustc_trees.js`, and `tools/compare_rustc.js` for altered snippets | rustc |
| Ruby | `tools/compare_prism.mjs` | The `@ruby/prism` package |
| Go | `tools/compare_go/main.go` | Go 1.27 |

- Run them on real code as well as snippets. Ruby's and Rust's libraries exposed gaps that thousands of made-up snippets
  missed.
- Use the newest release of each language. New syntax often shows up in its own library first.
- Check that a script compared as many files as you gave it.
- Matching on valid code says nothing about broken code. `tools/mutate.js` writes snippets with one token changed for the
  scripts to compare. Those for Go, Python and Ruby have this built in or accept its output.
- Rejecting valid code is worse than accepting broken code. After adding a rule, run the script on a whole library.
- A script may smooth over a naming difference between the two trees. It must not hide a difference in structure.
- Add a case to `tests/syntax.rs` for code to accept or reject, or `tests/tree.rs` for the shape of a tree.
- For JavaScript, V8 and acorn decide. For TypeScript, `tsc` does, even where engines differ. Run `compare_ts.mjs` with
  `--grammar` after changing `src/js/early.rs`, as `tsc` reports most of those errors in its checker.
- When adding a language, add a sample to `tests/robust.rs`, which feeds every sample to every parser.

## Writing parser code

- Lexing is on demand: `c.tok` is the current token and `c.pos` is just after it. Parsers re-read a token when its
  meaning depends on context, such as a regular expression or a template.
- `node!` ends a node at the last token consumed, so build it before consuming a separator.
- Wrap every recursive rule in `nest`, or deeply nested input overflows the stack.
- Undo speculation with `mark` and `reset`. If nested code can trigger the same guess again, remember failed positions,
  or parsing takes exponential time.
- Input is untrusted. Never slice a string at an offset that may split a character, and never panic.
- `type`, `start` and `end` are reserved field names.

## Performance

Measure release builds, before and after, on several languages, and report peak memory as well as speed. Changes to
`src/ast.rs` and `src/common.rs` affect every language. For a change that should not alter the trees, compare the output
of `examples/dump.rs` from before and after: it should be identical, for broken code as well.

- Compare tokens with literals through `at`, which compiles to a length check and an integer comparison. Reserved words
  are recognised once, when lexed: use `c.tok.keyword`.
- To tell many tokens apart, match on `self.bytes()` with byte strings, which compiles to a decision tree. Matching on
  `self.text()` compares it with one string after another.
- Tokens are lexed straight into `c.tok` by `advance`, field by field. Copying a token just after writing it in parts
  stalls the processor, and was the slowest line in every language.
- Start a list of nodes with `c.ast.list()`, which reuses memory, unless it is usually empty and then dropped.
- Most properties fit in one word, as small numbers and distances rather than full offsets. `set`, `add` and `set_span` may
  write a node's properties again elsewhere, so do not use them on nodes older than a `mark` that may be `reset`.
- `raw` and `set` take `name!("field")`, which is resolved while compiling.
- `Parser` hands the memory of one tree to the next. Clear anything added to `Buffers` in `Ast::new`, or it leaks into the
  next tree.
- Profile first. Of the ideas that sounded good, reserving more memory for each tree, skipping eight spaces at a time
  and avoiding the second parse of CommonJS files gained nothing. Neither did keeping the token that `peek` found,
  although a fifth of all lexing on `.d.ts` files is for `peek`.

## Packaging

- `include` in `Cargo.toml` lists what is published: the source, one example, the README and the license. Check it with
  `cargo package --list`.
- `rust-version` is the oldest supported Rust. Clippy warns about newer library functions, but not about newer syntax.
- Never run `cargo publish` unless asked: a published version cannot be deleted.

## Benchmark

```sh
cargo build --release --examples
node --expose-internals tools/benchmark/corpus.js <new folder> <node_modules folder>
node tools/benchmark/run.js <that folder> --tsc <tsc program> --baseline <bench program of an older build>
```

`bench --reuse` times one `Parser` for all files instead of fresh memory for each.

This compares speed, CPU time and peak memory with each native parser, and speed with an older build if given. It takes
about two minutes, or four on Windows, where it needs PowerShell 7 and the native `tsc.exe`. Run nothing else meanwhile,
and repeat it before trusting a difference below 3%.

`benchmark.png` and the figures in `README.md` come from this, on a Ryzen 9 5900X. To
draw the chart again, pass `--json` and see `tools/benchmark/chart.js`. Do not change the figures without measuring
again, and keep the notes on what each native parser's figure includes.
