//! Hand-written, dependency-free parsers for JavaScript, TypeScript (with JSX),
//! Python, Java, Rust, Ruby and Go behind one API.
//!
//! ```
//! use polyparse::{Source, SourceType};
//!
//! let ty = SourceType::from_path("counter.tsx").unwrap();
//! let ret = Source::from_str("const n: number = 1;", ty).parse();
//! assert!(ret.diagnostics.is_empty());
//! assert_eq!(ret.program.root().list("body").count(), 1);
//! ```

// Errors stay boxed to keep `Result` small, and `to_*` methods rewrite nodes in place.
#![allow(clippy::boxed_local, clippy::collapsible_match, clippy::wrong_self_convention)]

mod ast;
mod common;
mod go;
mod java;
mod js;
mod json;
mod kind;
mod module_record;
mod python;
mod ruby;
mod rust;

pub use ast::{Ast, JsonOptions, List, Node, NodeId, Span, Value, Visitor};
pub use common::{Comment, Diagnostic};
pub use kind::Kind;
pub use module_record::{ExportEntry, ImportEntry, ModuleRecord};

use std::path::Path;

/// Supported languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    JavaScript,
    TypeScript,
    Python,
    Java,
    Rust,
    Ruby,
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JsOptions {
    pub typescript: bool,
    pub jsx: bool,
    pub module: bool,
    pub definition: bool,
}

/// What to parse the source as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceType {
    language: Language,
    js: JsOptions,
}

impl SourceType {
    /// Defaults: JavaScript is an ES module with JSX, TypeScript a module without.
    pub fn new(language: Language) -> Self {
        let typescript = language == Language::TypeScript;
        SourceType { language, js: JsOptions { typescript, jsx: !typescript, module: true, definition: false } }
    }

    /// Infers the type from a file name; `None` if the extension is unknown.
    pub fn from_path(path: impl AsRef<Path>) -> Option<Self> {
        let path = path.as_ref();
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let ext = name.rsplit_once('.').map_or("", |e| e.1);
        let language = match ext {
            "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
            "ts" | "mts" | "cts" | "tsx" => Language::TypeScript,
            "py" | "pyi" | "pyw" => Language::Python,
            "java" => Language::Java,
            "rs" => Language::Rust,
            "go" => Language::Go,
            "rb" | "rake" | "gemspec" | "ru" => Language::Ruby,
            _ if matches!(name.as_str(), "gemfile" | "rakefile") => Language::Ruby,
            _ => return None,
        };
        let mut t = Self::new(language);
        t.js.module = !matches!(ext, "cjs" | "cts");
        t.js.jsx = matches!(ext, "js" | "mjs" | "cjs" | "jsx" | "tsx");
        t.js.definition = name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts");
        Some(t)
    }

    pub fn language(&self) -> Language {
        self.language
    }
    /// JavaScript/TypeScript only: parse as an ES module or a script.
    pub fn with_module(mut self, yes: bool) -> Self {
        self.js.module = yes;
        self
    }
    /// JavaScript/TypeScript only: allow JSX.
    pub fn with_jsx(mut self, yes: bool) -> Self {
        self.js.jsx = yes;
        self
    }
}

/// Source text plus how to read it.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    text: &'a str,
    ty: SourceType,
}

/// The result of parsing. A tree is always returned, even with errors.
pub struct ParserReturn<'a> {
    /// The syntax tree. Unparseable statements become [`Kind::Error`] nodes.
    pub program: Ast<'a>,
    /// Syntax errors, in source order.
    pub diagnostics: Vec<Diagnostic>,
    pub comments: Vec<Comment>,
    /// ESM imports and exports (JavaScript and TypeScript only).
    pub module_record: ModuleRecord,
    /// The parser gave up before the end, so `program` is incomplete.
    pub fatal_error: bool,
}

/// Stack used on the caller's thread before switching to a dedicated one.
const INLINE_STACK: u32 = 256 << 10;
const DEEP_STACK: u32 = 512 << 20;

impl<'a> Source<'a> {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &'a str, ty: SourceType) -> Self {
        Source { text, ty }
    }

    /// Parses the source. To parse many, a [`Parser`] is faster.
    pub fn parse(self) -> ParserReturn<'a> {
        self.parse_with(ast::Buffers::default())
    }

    fn parse_with(self, buffers: ast::Buffers) -> ParserReturn<'a> {
        if self.text.len() >= u32::MAX as usize {
            let message = "Source is larger than 4 GiB".into();
            let mut c = common::Core::new("", 0, buffers);
            let root = c.ast.push(Kind::Error, 0, 0, &[]);
            c.ast.set_root(root);
            c.diags.push(Diagnostic { message, span: Span::default() });
            c.gave_up = true;
            return self.finish(c);
        }
        let mut c = self.run(INLINE_STACK, buffers);
        if c.too_deep {
            // Rare: retry deeply nested code on a thread with a large stack.
            c = std::thread::scope(|s| {
                std::thread::Builder::new()
                    .stack_size(DEEP_STACK as usize)
                    .spawn_scoped(s, || self.run(DEEP_STACK - (16 << 20), ast::Buffers::default()))
                    .ok()
                    .and_then(|h| h.join().ok())
            })
            .unwrap_or(c);
        }
        self.finish(c)
    }

    fn run(self, stack: u32, buffers: ast::Buffers) -> common::Core<'a> {
        match self.ty.language {
            Language::JavaScript | Language::TypeScript => js::parse(self.text, stack, buffers, self.ty.js),
            Language::Python => python::parse(self.text, stack, buffers),
            Language::Java => java::parse(self.text, stack, buffers),
            Language::Rust => rust::parse(self.text, stack, buffers),
            Language::Ruby => ruby::parse(self.text, stack, buffers),
            Language::Go => go::parse(self.text, stack, buffers),
        }
    }

    fn finish(self, mut c: common::Core<'a>) -> ParserReturn<'a> {
        c.diags.sort_by_key(|d| d.span.start);
        // Peeking and rewinding can lex the same comment twice.
        c.comments.sort_by_key(|c| c.span.start);
        c.comments.dedup();
        let module_record = match self.ty.language {
            Language::JavaScript | Language::TypeScript => ModuleRecord::collect(&c.ast, c.diags.is_empty()),
            _ => ModuleRecord::default(),
        };
        ParserReturn { program: c.ast, diagnostics: c.diags, comments: c.comments, module_record, fatal_error: c.gave_up }
    }
}

/// Parses many sources, one after another, faster than [`Source::parse`] by reusing memory.
///
/// Hand each result back once done with it. The parser then keeps its memory, which is as much as the largest source
/// needed, until it is dropped. Use one parser per thread.
///
/// ```
/// use polyparse::{Language, Parser, Source, SourceType};
///
/// let mut parser = Parser::new();
/// for text in ["a = 1", "b = 2"] {
///     let ret = parser.parse(Source::from_str(text, SourceType::new(Language::Python)));
///     assert!(ret.diagnostics.is_empty());
///     parser.recycle(ret);
/// }
/// ```
#[derive(Default)]
pub struct Parser {
    buffers: ast::Buffers,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }
    /// Parses a source, using the memory of the last recycled result.
    pub fn parse<'a>(&mut self, source: Source<'a>) -> ParserReturn<'a> {
        source.parse_with(std::mem::take(&mut self.buffers))
    }
    /// Takes back the memory of a result.
    pub fn recycle(&mut self, ret: ParserReturn<'_>) {
        self.buffers = ret.program.into_buffers();
    }
}

#[doc = include_str!("../README.md")]
#[cfg(doctest)]
struct ReadmeExamples;
