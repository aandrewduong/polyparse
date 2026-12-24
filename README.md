# `polyparse`

Fast, hand-written parsers for **JavaScript, TypeScript, Python, Java, Rust, Ruby and Go** behind one Rust API,
modelled on [oxc's parser](https://oxc.rs/docs/guide/usage/parser). No dependencies.

## Get started

```sh
cargo add --git https://github.com/aandrewduong/polyparse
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

Or try it from the command line, in a clone of this repository:

```sh
cargo run --release -- file.py        # print the tree as JSON
cargo run --release -- --check src    # check a folder for syntax errors
```

<img alt="polyparse and each language's native parser: parse time, CPU time and peak memory" src="benchmark.png">

## Benchmarks

Each native parser ran alone on the same files as polyparse, on a Ryzen 9 5900X under Windows 11. Times are scaled
from the measured speed to 10 MB of source, and take the best of several runs. When reading the chart:

- CPU time for javac includes the JVM's compiler and garbage collector threads.
- CPU time and memory for tsc include binding, a small step after parsing.
- CPython's figures include building a Python object for every node.
- Memory includes each program's startup, from 7 to 45 MB for the native parsers and 5 MB for polyparse.
- The Rust and TypeScript speeds come from a few files repeated to about 8 MB, so they are less varied than the others.

## Conformance

The `tools/compare_*` scripts check polyparse against each language's reference parser.

| Language | Accepts | Compared with | Files with the same result |
| --- | --- | --- | --- |
| JavaScript, JSX | ES2025 | acorn | 1,400 of 1,400 |
| TypeScript, TSX | 5.x | TypeScript 4.5 | 541 of 541, mostly `.d.ts` |
| Python | 3.12 | CPython 3.12 | 998 of 998 |
| Java | 21, unnamed variables, module imports | javac 21 | 1,059 of 1,059 |
| Ruby | 3.x | Prism 2.3 | 1,540 of 1,540 |
| Go | 1.24 | `go/parser` 1.24 | 7,117 of 7,117 |
| Rust | 2021 and 2024 | rustc 1.100 | Accept or reject only, on altered snippets |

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

- It checks syntax, not meaning. Undefined exports, duplicate declarations, types and invalid regular expressions are
  not reported.
- Some misplaced Ruby is accepted, such as `x = foo 1 or 2`, which Ruby itself rejects.
- Fields are looked up by name at run time. Unlike oxc there is no struct per node type, so the compiler does not catch
  a misspelt field.
- Rust macro arguments are kept as text.
- Number values are `f64`. The exact source is in `raw`, or in `value` for Go.
- There is no Node.js package.

## Contributing

See [AGENTS.md](AGENTS.md) for the layout of the code and how to test a change.

## License

[MIT](LICENSE)
