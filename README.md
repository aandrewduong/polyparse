# `polyparse`

[![CI](https://github.com/aandrewduong/polyparse/actions/workflows/ci.yml/badge.svg)](https://github.com/aandrewduong/polyparse/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/polyparse-ast)](https://crates.io/crates/polyparse-ast)
[![docs.rs](https://img.shields.io/docsrs/polyparse-ast)](https://docs.rs/polyparse-ast)

Fast, hand-written parsers for **JavaScript, TypeScript, Python, Java, Rust, Ruby and Go** behind one Rust API,
modelled on [oxc's parser](https://oxc.rs/docs/guide/usage/parser). No dependencies.

## Get started

The crate is called `polyparse-ast`, and the library and command are called `polyparse`. The crate named `polyparse` is
unrelated.

```sh
cargo add polyparse-ast
```

```rust
use polyparse::{Kind, Source, SourceType};

let text = "const add = (a: number, b: number) => a + b";
let ty = SourceType::from_path("add.ts").unwrap();
let ret = Source::from_str(text, ty).parse();

for d in &ret.diagnostics {
    eprintln!("{}", d.render("add.ts", text));
}
let arrows = ret.program.root().descendants().filter(|n| n.kind() == Kind::ArrowFunctionExpression);
assert_eq!(arrows.count(), 1);
```

To parse many files, keep a `Parser` and hand each result back to it. Reusing the memory makes parsing faster, most of all
for JavaScript and TypeScript:

```rust
use polyparse::{Parser, Source, SourceType};

let mut parser = Parser::new();
for (path, text) in [("a.py", "x = 1"), ("b.go", "package b")] {
    let ret = parser.parse(Source::from_str(text, SourceType::from_path(path).unwrap()));
    assert!(ret.diagnostics.is_empty());
    parser.recycle(ret);
}
```

Or use it from the command line:

```sh
cargo install polyparse-ast
polyparse file.py        # print the tree as JSON
polyparse --check src    # check a folder for syntax errors, using every processor
```

<img alt="polyparse and each language's native parser: parse time, CPU time and peak memory" src="benchmark.png">

## Benchmarks

Each native parser ran alone on the same files as polyparse, on an AMD Ryzen 9 5900X with Windows 11. Times are
scaled from the measured speed to 10 MB of source. Parse time is the best of several runs.

| Language | polyparse | Native parser | Parse time | CPU time | Peak memory |
| --- | --- | --- | --- | --- | --- |
| Python | 127 MB/s | CPython 3.15, 12 MB/s | 10.8× faster | 10.9× less | 18.1× less |
| Rust | 138 MB/s | rustc 1.100, 29 MB/s | 4.8× faster | 6.3× less | 4.9× less |
| Java | 187 MB/s | javac 27, 66 MB/s | 2.9× faster | 6.7× less | 11.3× less |
| TypeScript | 387 MB/s | tsc 7.1, 162 MB/s | 2.4× faster | 8.5× less | 2.8× less |
| Go | 140 MB/s | go/parser 1.27, 77 MB/s | 1.8× faster | 2.1× less | 1.8× less |
| Ruby | 114 MB/s | Prism, Ruby 4.0, 71 MB/s | 1.6× faster | 1.7× less | 3.5× less |

When reading these figures:

- polyparse parses each file on one thread, as the library does. Only the command-line tool works on several files at
  once.
- CPU time for javac includes the JVM's compiler and garbage collector threads.
- tsc and rustc report their own parse time, but their CPU time is that of the whole program. For tsc, CPU time and
  memory include binding, a small step after parsing.
- CPython's figures include building a Python object for every node. Prism's do not include building Ruby objects.
- Memory includes each program's startup.
- TypeScript is measured on `lib.dom.d.ts` repeated, which is mostly comments, and the other languages on their own
  standard library.

On 501 ordinary `.ts` files (10 MB, mostly from the `effect` and `zod` packages), single-threaded polyparse is 7.6× faster
than tsc on one thread and 2.5× faster than tsc on all threads. tsc counts opening the files as parsing, and polyparse
does not. With the same source in 8 files, where that matters little, the figures are 6.4× and 2.1×.

To run it yourself, see [AGENTS.md](AGENTS.md#benchmark).

## Conformance

The `tools/compare_*` scripts check polyparse against each language's reference parser.

| Language | Accepts | Compared with | Files with the same result |
| --- | --- | --- | --- |
| JavaScript, JSX | ES2025, `using`, `import defer` and `import source` | acorn | 1,400 of 1,400 |
| TypeScript, TSX | 7.1 | TypeScript 7.1 | 1,565 of 1,565, mostly `.d.ts` |
| Python | 3.15 | CPython 3.15 | 1,038 of 1,038 |
| Java | 27 | javac 27 | 1,268 of 1,268 |
| Ruby | 4.0 | Prism 2.3 | 1,540 of 1,540 |
| Go | 1.27 | `go/parser` 1.27 | 11,508 of 11,508 |
| Rust | 2024 edition and earlier | rustc 1.100 | 2,739 of 2,739 |

They also run on thousands of snippets with one token changed, to find broken code that polyparse wrongly accepts. That
was 0 of 4,000 for Java, 0 of 3,000 for JavaScript, 1 of 3,000 for TypeScript and 55 of 12,113 for Ruby, whose snippets
include made-up combinations.

Go is compared on every field and position, and JavaScript on the whole tree. The others are compared on the kind and
position of their nodes, plus names and values where the script maps them. JSX has only hand-written tests.

## What you get

`parse()` always returns a tree, even for broken code:

| Field | Contents |
| --- | --- |
| `program` | The syntax tree. A statement that cannot be parsed becomes an `Error` node and parsing resumes after it. |
| `diagnostics` | Syntax errors in source order |
| `comments` | Every comment with its span |
| `module_record` | ESM imports, exports, `import()` and `import.meta` (JavaScript and TypeScript) |
| `fatal_error` | The parser gave up early (over 100 errors, or nesting deeper than about 3,000 levels) |

One `Node` type serves every language. A node has a `Kind`, a byte span and named fields, read with `child`, `list`,
`str`, `flag` or `get`. Use `descendants()` or a `Visitor` to walk it, and `to_json()` to export it.
`JsonOptions { utf16: true, .. }` gives the offsets JavaScript tools expect.

Names follow each language's usual tree: ESTree and TS-ESTree, CPython's `ast`, `syn` and `go/ast`, and more loosely
Eclipse JDT for Java and Prism for Ruby. To see them for some code, print its tree from the command line.

## Limits

- It checks syntax, not meaning. Types and duplicate or undefined names are not checked, although JavaScript engines
  report some of these before running code. The names of Unicode properties in regular expressions are not either.
- `.js` files are parsed as modules, which are always in strict mode. Use `with_module(false)` for older scripts. The
  command-line tool tries both.
- Some unlikely combinations of Ruby calls without parentheses are accepted, although Ruby rejects them.
- Rust parameters without a name are accepted in traits, such as `fn f(&mutself);`, although only the 2015 edition allows
  them.
- Fields are looked up by name at run time. Unlike oxc there is no struct per node type, so the compiler does not catch
  a misspelt field.
- Rust macro arguments are kept as text.
- Number values are `f64`. The exact source is in `raw`, or in `value` for Go.
- There is no Node.js package.

## Contributing

See [AGENTS.md](AGENTS.md) for the layout of the code and how to test a change.

## License

[MIT](LICENSE)
