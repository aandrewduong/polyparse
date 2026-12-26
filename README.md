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
cargo run --release -- --check src    # check a folder for syntax errors, using every processor
```

<img alt="polyparse and each language's native parser: parse time, CPU time and peak memory" src="benchmark.png">

## Benchmarks

Each native parser ran alone on the same files as polyparse, on a Ryzen 9 5900X under Windows 11. Times are scaled
from the measured speed to 10 MB of source, and take the best of several runs. When reading the chart:

- polyparse parses each file on one thread, as the library does. Only the command-line tool works on several files at
  once.
- CPU time for javac includes the JVM's compiler and garbage collector threads.
- CPU time and memory for tsc include binding, a small step after parsing.
- CPython's figures include building a Python object for every node.
- Memory includes each program's startup, which is 5 MB for polyparse and several times that for most native parsers.
- TypeScript is measured on one large `.d.ts` file repeated, and the other languages on their own standard library.

On an M2 Pro, polyparse is also faster than each native parser on one thread; tsc's multi-threaded default is 1.26×
faster than single-threaded polyparse.

## Conformance

The `tools/compare_*` scripts check polyparse against each language's reference parser.

| Language | Accepts | Compared with | Files with the same result |
| --- | --- | --- | --- |
| JavaScript, JSX | ES2025 | acorn | 1,400 of 1,400 |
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
- A few invalid Rust literals and pre-2018 parameters are accepted, such as `fn f(&mutself)`.
- Fields are looked up by name at run time. Unlike oxc there is no struct per node type, so the compiler does not catch
  a misspelt field.
- Rust macro arguments are kept as text.
- Number values are `f64`. The exact source is in `raw`, or in `value` for Go.
- There is no Node.js package.

## Contributing

See [AGENTS.md](AGENTS.md) for the layout of the code and how to test a change.

## License

[MIT](LICENSE)
