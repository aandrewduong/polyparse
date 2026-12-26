//! The syntax tree shared by every language.
//!
//! Nodes live in flat vectors and refer to each other by index, so building is
//! a series of `push`es and dropping a tree frees a handful of allocations.

use crate::kind::{Kind, FIELDS};
use std::fmt;

/// Half-open byte range into the source.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: u32, end: u32) -> Self {
        Span { start, end }
    }
}

impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}

/// Index of a node in an [`Ast`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct NodeId(pub(crate) u32);

const STATIC_SLOTS: usize = 61;

const NONE: u32 = u32::MAX;

/// A property name, as an index into [`FIELDS`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Field(u16);

impl Field {
    /// Looks a name up while compiling; an unknown one is a compile error.
    pub(crate) const fn new(name: &str) -> Field {
        let mut i = 0;
        while i < FIELDS.len() {
            let (a, b) = (FIELDS[i].as_bytes(), name.as_bytes());
            let mut j = 0;
            while a.len() == b.len() && j < a.len() && a[j] == b[j] {
                j += 1;
            }
            if j == a.len() && a.len() == b.len() {
                return Field(i as u16);
            }
            i += 1;
        }
        panic!("new field name: run `node tools/gen_kinds.js`")
    }
    fn name(self) -> &'static str {
        FIELDS[self.0 as usize]
    }
}

/// A property value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Raw {
    /// Property is absent (never shown to users).
    Skip,
    Null,
    Bool(bool),
    Num(f64),
    Static(&'static str),
    Text(Span),
    /// Range of [`Ast::strings`].
    Owned(u32, u32),
    Node(NodeId),
    List(u32, u32),
}

/// A property in 12 bytes. Trees hold millions, so `(Field, Raw)` would be costly.
#[derive(Clone, Copy)]
struct Prop {
    field: Field,
    tag: Tag,
    a: u32,
    b: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Skip,
    Null,
    Bool,
    Num,
    Static,
    Text,
    Owned,
    Node,
    List,
}

#[derive(Clone, Copy)]
struct NodeData {
    kind: Kind,
    len: u16,
    props: u32,
    span: Span,
}

const _: () = assert!(size_of::<Prop>() == 12 && size_of::<NodeData>() == 16);

/// An arena-backed syntax tree borrowing its source text.
pub struct Ast<'a> {
    source: &'a str,
    nodes: Vec<NodeData>,
    props: Vec<Prop>,
    lists: Vec<u32>,
    /// Text that differs from the source, end to end.
    strings: String,
    /// Fixed strings such as operators, each once.
    statics: Vec<&'static str>,
    /// Emptied lists, to be filled again without allocating.
    spare: Vec<Vec<NodeId>>,
    /// Address, length and index in `statics` of recently used ones.
    static_slots: [(usize, usize, u32); STATIC_SLOTS],
    root: NodeId,
}

#[derive(Clone, Copy)]
pub(crate) struct AstMark(usize, usize, usize, usize);

impl<'a> Ast<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let n = source.len();
        Ast {
            source,
            nodes: Vec::with_capacity(n / 8),
            props: Vec::with_capacity(n / 4),
            lists: Vec::with_capacity(n / 16),
            strings: String::new(),
            statics: Vec::new(),
            spare: Vec::new(),
            static_slots: [(0, 0, 0); STATIC_SLOTS],
            root: NodeId(0),
        }
    }

    /// An empty list, reusing the memory of one that is already in the tree.
    #[inline]
    pub(crate) fn list(&mut self) -> Vec<NodeId> {
        self.spare.pop().unwrap_or_default()
    }
    #[inline]
    pub(crate) fn list_of(&mut self, first: NodeId) -> Vec<NodeId> {
        let mut v = self.list();
        v.push(first);
        v
    }
    #[inline]
    pub(crate) fn recycle(&mut self, mut v: Vec<NodeId>) {
        if (1..=1024).contains(&v.capacity()) && self.spare.len() < 32 {
            v.clear();
            self.spare.push(v);
        }
    }

    pub(crate) fn push(&mut self, kind: Kind, start: u32, end: u32, props: &[(Field, Raw)]) -> NodeId {
        debug_assert!(props.iter().all(|p| !matches!(p.0.name(), "type" | "start" | "end")), "reserved JSON key");
        let first = self.props.len();
        for &(field, value) in props {
            if !matches!(value, Raw::Skip) {
                let p = self.pack(field, value);
                self.props.push(p);
            }
        }
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(NodeData {
            kind,
            len: (self.props.len() - first) as u16,
            props: first as u32,
            span: Span::new(start, end.max(start)),
        });
        id
    }

    #[inline(always)]
    fn pack(&mut self, field: Field, value: Raw) -> Prop {
        let (tag, a, b) = match value {
            Raw::Skip => (Tag::Skip, 0, 0),
            Raw::Null => (Tag::Null, 0, 0),
            Raw::Bool(v) => (Tag::Bool, u32::from(v), 0),
            Raw::Num(v) => (Tag::Num, v.to_bits() as u32, (v.to_bits() >> 32) as u32),
            Raw::Static(v) => {
                // The same few literals come up again and again: remember them by address.
                let slot = (v.as_ptr() as usize ^ v.len()) % STATIC_SLOTS;
                let (address, len, i) = self.static_slots[slot];
                if address == v.as_ptr() as usize && len == v.len() {
                    return Prop { field, tag: Tag::Static, a: i, b: 0 };
                }
                let i = self.statics.iter().position(|s| *s == v).unwrap_or_else(|| {
                    self.statics.push(v);
                    self.statics.len() - 1
                }) as u32;
                self.static_slots[slot] = (v.as_ptr() as usize, v.len(), i);
                (Tag::Static, i, 0)
            }
            Raw::Text(v) => (Tag::Text, v.start, v.end),
            Raw::Owned(a, b) => (Tag::Owned, a, b),
            Raw::Node(v) => (Tag::Node, v.0, 0),
            Raw::List(a, b) => (Tag::List, a, b),
        };
        Prop { field, tag, a, b }
    }

    #[inline]
    fn unpack(&self, p: Prop) -> Raw {
        match p.tag {
            Tag::Skip => Raw::Skip,
            Tag::Null => Raw::Null,
            Tag::Bool => Raw::Bool(p.a != 0),
            Tag::Num => Raw::Num(f64::from_bits(u64::from(p.a) | u64::from(p.b) << 32)),
            Tag::Static => Raw::Static(self.statics[p.a as usize]),
            Tag::Text => Raw::Text(Span::new(p.a, p.b)),
            Tag::Owned => Raw::Owned(p.a, p.b),
            Tag::Node => Raw::Node(NodeId(p.a)),
            Tag::List => Raw::List(p.a, p.b),
        }
    }

    fn props(&self, id: NodeId) -> &[Prop] {
        let n = self.nodes[id.0 as usize];
        &self.props[n.props as usize..n.props as usize + n.len as usize]
    }

    pub(crate) fn mark(&self) -> AstMark {
        AstMark(self.nodes.len(), self.props.len(), self.lists.len(), self.strings.len())
    }

    pub(crate) fn reset(&mut self, m: AstMark) {
        self.nodes.truncate(m.0);
        self.props.truncate(m.1);
        self.lists.truncate(m.2);
        self.strings.truncate(m.3);
    }

    pub(crate) fn set_root(&mut self, id: NodeId) {
        self.root = id;
    }
    pub(crate) fn kind(&self, id: NodeId) -> Kind {
        self.nodes[id.0 as usize].kind
    }
    pub(crate) fn set_kind(&mut self, id: NodeId, k: Kind) {
        self.nodes[id.0 as usize].kind = k;
    }
    pub(crate) fn span(&self, id: NodeId) -> Span {
        self.nodes[id.0 as usize].span
    }
    pub(crate) fn set_span(&mut self, id: NodeId, s: Span) {
        self.nodes[id.0 as usize].span = s;
    }
    pub(crate) fn raw(&self, id: NodeId, field: Field) -> Option<Raw> {
        self.props(id).iter().find(|p| p.field == field).map(|p| self.unpack(*p))
    }
    pub(crate) fn raw_node(&self, id: NodeId, field: Field) -> Option<NodeId> {
        match self.raw(id, field) {
            Some(Raw::Node(n)) => Some(n),
            _ => None,
        }
    }
    pub(crate) fn raw_list(&self, id: NodeId, field: Field) -> Vec<NodeId> {
        match self.raw(id, field) {
            Some(Raw::List(s, l)) => self.lists[s as usize..(s + l) as usize].iter().filter(|&&x| x != NONE).map(|&x| NodeId(x)).collect(),
            _ => Vec::new(),
        }
    }
    pub(crate) fn set(&mut self, id: NodeId, field: Field, v: Raw) {
        let n = self.nodes[id.0 as usize];
        for i in n.props as usize..n.props as usize + n.len as usize {
            if self.props[i].field == field {
                self.props[i] = self.pack(field, v);
            }
        }
    }
    /// Appends a property to a node, relocating its property block.
    pub(crate) fn add(&mut self, id: NodeId, field: Field, v: Raw) {
        let n = self.nodes[id.0 as usize];
        let first = self.props.len();
        self.props.extend_from_within(n.props as usize..n.props as usize + n.len as usize);
        let p = self.pack(field, v);
        self.props.push(p);
        let d = &mut self.nodes[id.0 as usize];
        d.props = first as u32;
        d.len = n.len + 1;
    }

    /// The source text this tree was parsed from.
    pub fn source(&self) -> &'a str {
        self.source
    }
    /// The root node.
    pub fn root(&self) -> Node<'_, 'a> {
        self.node(self.root)
    }
    /// Nodes of some kinds, in no particular order. Much cheaper than walking the tree.
    pub(crate) fn of_kinds(&self, wanted: fn(Kind) -> bool) -> impl Iterator<Item = Node<'_, 'a>> {
        self.nodes.iter().enumerate().filter(move |(_, n)| wanted(n.kind)).map(|(i, _)| self.node(NodeId(i as u32)))
    }
    /// Looks a node up by id.
    pub fn node(&self, id: NodeId) -> Node<'_, 'a> {
        Node { ast: self, id }
    }
    /// Number of allocated nodes.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn view(&self, r: Raw) -> Value<'_, 'a> {
        match r {
            Raw::Skip | Raw::Null => Value::Null,
            Raw::Bool(b) => Value::Bool(b),
            Raw::Num(n) => Value::Number(n),
            Raw::Static(s) => Value::Str(s),
            Raw::Text(s) => Value::Str(&self.source[s.start as usize..s.end as usize]),
            Raw::Owned(a, b) => Value::Str(&self.strings[a as usize..b as usize]),
            Raw::Node(n) => Value::Node(self.node(n)),
            Raw::List(s, l) => Value::List(List { ast: self, items: &self.lists[s as usize..(s + l) as usize] }),
        }
    }

    /// Visits the whole tree without recursion, so deep trees are safe.
    pub fn walk<V: Visitor>(&self, visitor: &mut V) {
        self.root().walk(visitor)
    }

    /// Serialises to JSON: `{"type", "start", "end", ...fields}`.
    pub fn to_json(&self, options: JsonOptions) -> String {
        crate::json::write(self, options)
    }
}

/// Options for [`Ast::to_json`].
#[derive(Clone, Copy, Debug, Default)]
pub struct JsonOptions {
    /// Indent the output.
    pub pretty: bool,
    /// Emit UTF-16 offsets (what JavaScript tooling expects) instead of bytes.
    pub utf16: bool,
}

/// A borrowed handle to one node.
#[derive(Clone, Copy)]
pub struct Node<'t, 'a> {
    ast: &'t Ast<'a>,
    id: NodeId,
}

/// A property value.
#[derive(Clone, Copy, Debug)]
pub enum Value<'t, 'a> {
    Null,
    Bool(bool),
    Number(f64),
    Str(&'t str),
    Node(Node<'t, 'a>),
    List(List<'t, 'a>),
}

/// A list of nodes. Entries are `None` for holes, e.g. `[a,,b]`.
#[derive(Clone, Copy)]
pub struct List<'t, 'a> {
    ast: &'t Ast<'a>,
    items: &'t [u32],
}

impl<'t, 'a> List<'t, 'a> {
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn get(&self, i: usize) -> Option<Node<'t, 'a>> {
        self.items.get(i).filter(|&&x| x != NONE).map(|&x| self.ast.node(NodeId(x)))
    }
    pub fn iter(self) -> impl DoubleEndedIterator<Item = Option<Node<'t, 'a>>> + ExactSizeIterator {
        self.items.iter().map(move |&x| (x != NONE).then(|| self.ast.node(NodeId(x))))
    }
}

impl fmt::Debug for List<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl fmt::Debug for Node<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}@{:?}", self.kind(), self.span())
    }
}

impl<'t, 'a> Node<'t, 'a> {
    pub fn id(&self) -> NodeId {
        self.id
    }
    pub fn kind(&self) -> Kind {
        self.ast.kind(self.id)
    }
    pub fn span(&self) -> Span {
        self.ast.span(self.id)
    }
    /// The exact source text covered by this node.
    pub fn text(&self) -> &'a str {
        let s = self.span();
        &self.ast.source[s.start as usize..s.end as usize]
    }
    /// All properties in declaration order.
    pub fn fields(&self) -> impl DoubleEndedIterator<Item = (&'static str, Value<'t, 'a>)> {
        let ast = self.ast;
        ast.props(self.id).iter().filter(|p| p.tag != Tag::Skip).map(move |p| (p.field.name(), ast.view(ast.unpack(*p))))
    }
    pub fn get(&self, field: &str) -> Option<Value<'t, 'a>> {
        let p = self.ast.props(self.id).iter().find(|p| p.field.name() == field && p.tag != Tag::Skip)?;
        Some(self.ast.view(self.ast.unpack(*p)))
    }
    /// The child node stored under `field`.
    pub fn child(&self, field: &str) -> Option<Node<'t, 'a>> {
        match self.get(field) {
            Some(Value::Node(n)) => Some(n),
            _ => None,
        }
    }
    /// The string stored under `field`.
    pub fn str(&self, field: &str) -> Option<&'t str> {
        match self.get(field) {
            Some(Value::Str(s)) => Some(s),
            _ => None,
        }
    }
    /// The boolean stored under `field`; absent means `false`.
    pub fn flag(&self, field: &str) -> bool {
        matches!(self.get(field), Some(Value::Bool(true)))
    }
    /// The nodes stored in the list `field`, skipping holes.
    pub fn list(&self, field: &str) -> impl Iterator<Item = Node<'t, 'a>> {
        let l = match self.get(field) {
            Some(Value::List(l)) => l,
            _ => List { ast: self.ast, items: &[] },
        };
        l.iter().flatten()
    }
    /// Direct children, in field order.
    pub fn children(&self) -> Vec<Node<'t, 'a>> {
        let mut out = Vec::new();
        for (_, v) in self.fields() {
            match v {
                Value::Node(n) => out.push(n),
                Value::List(l) => out.extend(l.iter().flatten()),
                _ => {}
            }
        }
        out
    }
    /// Pre-order iterator over this node and everything below it.
    pub fn descendants(&self) -> impl Iterator<Item = Node<'t, 'a>> {
        let mut stack = vec![*self];
        std::iter::from_fn(move || {
            let n = stack.pop()?;
            stack.extend(n.children().into_iter().rev());
            Some(n)
        })
    }
    /// Visits this subtree without recursion.
    pub fn walk<V: Visitor>(&self, visitor: &mut V) {
        let mut stack = vec![(*self, false)];
        while let Some((n, done)) = stack.pop() {
            if done {
                visitor.leave(n);
            } else {
                stack.push((n, true));
                if visitor.enter(n) {
                    stack.extend(n.children().into_iter().rev().map(|c| (c, false)));
                }
            }
        }
    }
}

/// Callbacks for [`Ast::walk`].
pub trait Visitor {
    /// Return `false` to skip the children. `leave` is still called.
    fn enter(&mut self, node: Node<'_, '_>) -> bool;
    fn leave(&mut self, _node: Node<'_, '_>) {}
}

/// Conversion into stored values, used by the `node!` macro.
pub(crate) trait IntoRaw {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw;
}
impl IntoRaw for Raw {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        self
    }
}
impl IntoRaw for NodeId {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        Raw::Node(self)
    }
}
impl IntoRaw for bool {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        Raw::Bool(self)
    }
}
impl IntoRaw for f64 {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        Raw::Num(self)
    }
}
impl IntoRaw for &'static str {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        Raw::Static(self)
    }
}
impl IntoRaw for Span {
    fn into_raw(self, _: &mut Ast<'_>) -> Raw {
        Raw::Text(self)
    }
}
impl IntoRaw for String {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw {
        let start = ast.strings.len() as u32;
        ast.strings.push_str(&self);
        Raw::Owned(start, ast.strings.len() as u32)
    }
}
impl<T: IntoRaw> IntoRaw for Option<T> {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw {
        match self {
            Some(v) => v.into_raw(ast),
            None => Raw::Null,
        }
    }
}
impl IntoRaw for Vec<NodeId> {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw {
        let s = ast.lists.len() as u32;
        ast.lists.extend(self.iter().map(|n| n.0));
        let len = self.len() as u32;
        ast.recycle(self);
        Raw::List(s, len)
    }
}
impl IntoRaw for Vec<Option<NodeId>> {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw {
        let s = ast.lists.len() as u32;
        ast.lists.extend(self.iter().map(|n| n.map_or(NONE, |n| n.0)));
        Raw::List(s, self.len() as u32)
    }
}

/// Wraps a value so the property is omitted when it is `None`, `false` or empty.
pub(crate) struct Opt<T>(pub T);
impl<T: IntoRaw> IntoRaw for Opt<T> {
    fn into_raw(self, ast: &mut Ast<'_>) -> Raw {
        match self.0.into_raw(ast) {
            Raw::Null | Raw::Bool(false) | Raw::List(_, 0) => Raw::Skip,
            r => r,
        }
    }
}
