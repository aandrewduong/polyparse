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

/// Properties are packed into 32-bit words, as trees hold millions. The first has the field in its low bits, then one of
/// these tags, then a small number. Values that do not fit in that number take one or two more words.
mod tag {
    /// The small number is one of the constants below.
    pub const UNIT: u32 = 0;
    /// A small whole number.
    pub const INT: u32 = 1;
    pub const STATIC: u32 = 2;
    /// Text near both ends of its node: the distance from each.
    pub const NEAR: u32 = 3;
    /// How many nodes earlier the child is.
    pub const CHILD: u32 = 4;
    // One more word. For ranges it is the start, and the small number is the length.
    pub const NODE: u32 = 5;
    pub const TEXT: u32 = 6;
    pub const OWNED: u32 = 7;
    pub const LIST: u32 = 8;
    // Two more words.
    pub const NUM: u32 = 9;
    pub const LONG_TEXT: u32 = 10;
    pub const LONG_OWNED: u32 = 11;
    pub const LONG_LIST: u32 = 12;
}

const SKIP: u32 = 0;
const NULL: u32 = 1;
const FALSE: u32 = 2;
const TRUE: u32 = 3;
const NO_TEXT: u32 = 4;
const NO_ITEMS: u32 = 5;

const FIELD_BITS: u32 = 10;
const TAG_BITS: u32 = 4;
const SMALL_BITS: u32 = 32 - FIELD_BITS - TAG_BITS;
/// Small numbers are below this.
const SMALL: u32 = 1 << SMALL_BITS;
/// Bits for each distance of `tag::NEAR`.
const NEAR_BITS: u32 = SMALL_BITS / 2;

/// The first word of a property.
#[derive(Clone, Copy)]
struct Head(u32);

impl Head {
    #[inline(always)]
    fn new(field: Field, tag: u32, small: u32) -> Head {
        debug_assert!(small < SMALL);
        Head(u32::from(field.0) | tag << FIELD_BITS | small << (FIELD_BITS + TAG_BITS))
    }
    #[inline(always)]
    fn field(self) -> Field {
        Field((self.0 & ((1 << FIELD_BITS) - 1)) as u16)
    }
    #[inline(always)]
    fn tag(self) -> u32 {
        self.0 >> FIELD_BITS & ((1 << TAG_BITS) - 1)
    }
    #[inline(always)]
    fn small(self) -> u32 {
        self.0 >> (FIELD_BITS + TAG_BITS)
    }
    /// How many words the property takes, this one included.
    #[inline(always)]
    fn words(self) -> usize {
        match self.tag() {
            0..tag::NODE => 1,
            tag::NODE..tag::NUM => 2,
            _ => 3,
        }
    }
    fn is_skip(self) -> bool {
        self.tag() == tag::UNIT && self.small() == SKIP
    }
}

#[derive(Clone, Copy)]
struct NodeData {
    kind: Kind,
    /// Words of properties, from `props` on.
    len: u16,
    props: u32,
    span: Span,
}

const _: () = assert!(FIELDS.len() <= 1 << FIELD_BITS && size_of::<NodeData>() == 16);

/// The memory of a tree, to be used again for the next one.
#[derive(Default)]
pub(crate) struct Buffers {
    nodes: Vec<NodeData>,
    props: Vec<u32>,
    lists: Vec<u32>,
    strings: String,
}

/// An arena-backed syntax tree borrowing its source text.
pub struct Ast<'a> {
    source: &'a str,
    nodes: Vec<NodeData>,
    /// See [`tag`].
    props: Vec<u32>,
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
    pub(crate) fn new(source: &'a str, buffers: Buffers) -> Self {
        let n = source.len();
        let Buffers { mut nodes, mut props, mut lists, mut strings } = buffers;
        nodes.clear();
        nodes.reserve(n / 8);
        props.clear();
        props.reserve(n / 4);
        lists.clear();
        lists.reserve(n / 16);
        strings.clear();
        Ast {
            source,
            nodes,
            props,
            lists,
            strings,
            statics: Vec::new(),
            spare: Vec::new(),
            static_slots: [(0, 0, 0); STATIC_SLOTS],
            root: NodeId(0),
        }
    }

    pub(crate) fn into_buffers(self) -> Buffers {
        Buffers { nodes: self.nodes, props: self.props, lists: self.lists, strings: self.strings }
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
        let id = NodeId(self.nodes.len() as u32);
        let span = Span::new(start, end.max(start));
        for &(field, value) in props {
            if !matches!(value, Raw::Skip) {
                self.pack(id, span, field, value);
            }
        }
        self.nodes.push(NodeData { kind, len: (self.props.len() - first) as u16, props: first as u32, span });
        id
    }

    /// Appends a property of the node `id`, which covers `span`.
    #[inline(always)]
    fn pack(&mut self, id: NodeId, span: Span, field: Field, value: Raw) {
        let one = |tag, small| Head::new(field, tag, small).0;
        match value {
            Raw::Skip => self.props.push(one(tag::UNIT, SKIP)),
            Raw::Null => self.props.push(one(tag::UNIT, NULL)),
            Raw::Bool(v) => self.props.push(one(tag::UNIT, if v { TRUE } else { FALSE })),
            Raw::Num(v) => {
                let (small, bits) = (v as u32, v.to_bits());
                // Comparing bits keeps `-0.0`.
                if small < SMALL && f64::from(small).to_bits() == bits {
                    self.props.push(one(tag::INT, small));
                } else {
                    self.props.extend_from_slice(&[one(tag::NUM, 0), bits as u32, (bits >> 32) as u32]);
                }
            }
            Raw::Static(v) => {
                let i = self.intern(v);
                self.props.push(one(tag::STATIC, i));
            }
            Raw::Text(v) => {
                // Out of range if negative.
                let (before, after) = (v.start.wrapping_sub(span.start), span.end.wrapping_sub(v.end));
                if before < 1 << NEAR_BITS && after < 1 << NEAR_BITS {
                    self.props.push(one(tag::NEAR, before << NEAR_BITS | after));
                } else {
                    self.range(field, [tag::TEXT, tag::LONG_TEXT], v.start, v.end.wrapping_sub(v.start), v.end);
                }
            }
            Raw::Owned(a, b) if a == b => self.props.push(one(tag::UNIT, NO_TEXT)),
            Raw::Owned(a, b) => self.range(field, [tag::OWNED, tag::LONG_OWNED], a, b - a, b),
            Raw::Node(v) => {
                let back = id.0.wrapping_sub(v.0);
                if back < SMALL {
                    self.props.push(one(tag::CHILD, back));
                } else {
                    self.props.extend_from_slice(&[one(tag::NODE, 0), v.0]);
                }
            }
            Raw::List(_, 0) => self.props.push(one(tag::UNIT, NO_ITEMS)),
            Raw::List(a, n) => self.range(field, [tag::LIST, tag::LONG_LIST], a, n, n),
        }
    }

    /// Appends a range with the first tag if its length is small. The second tag is followed by `long` in full.
    #[inline(always)]
    fn range(&mut self, field: Field, tags: [u32; 2], start: u32, len: u32, long: u32) {
        if len < SMALL {
            self.props.extend_from_slice(&[Head::new(field, tags[0], len).0, start]);
        } else {
            self.props.extend_from_slice(&[Head::new(field, tags[1], 0).0, start, long]);
        }
    }

    /// The index of a fixed string in `statics`.
    #[inline(always)]
    fn intern(&mut self, v: &'static str) -> u32 {
        // The same few literals come up again and again: remember them by address.
        let slot = (v.as_ptr() as usize ^ v.len()) % STATIC_SLOTS;
        let (address, len, i) = self.static_slots[slot];
        if address == v.as_ptr() as usize && len == v.len() {
            return i;
        }
        let i = self.statics.iter().position(|s| *s == v).unwrap_or_else(|| {
            self.statics.push(v);
            self.statics.len() - 1
        }) as u32;
        self.static_slots[slot] = (v.as_ptr() as usize, v.len(), i);
        i
    }

    /// Reads the property of node `id` that starts at word `at`.
    #[inline]
    fn unpack(&self, id: NodeId, at: usize) -> Raw {
        let head = Head(self.props[at]);
        let (small, word) = (head.small(), |i: usize| self.props[at + i]);
        match head.tag() {
            tag::UNIT => match small {
                SKIP => Raw::Skip,
                NULL => Raw::Null,
                NO_TEXT => Raw::Owned(0, 0),
                NO_ITEMS => Raw::List(0, 0),
                v => Raw::Bool(v == TRUE),
            },
            tag::INT => Raw::Num(f64::from(small)),
            tag::STATIC => Raw::Static(self.statics[small as usize]),
            tag::NEAR => {
                let span = self.span(id);
                Raw::Text(Span::new(span.start + (small >> NEAR_BITS), span.end - (small & ((1 << NEAR_BITS) - 1))))
            }
            tag::CHILD => Raw::Node(NodeId(id.0 - small)),
            tag::NODE => Raw::Node(NodeId(word(1))),
            tag::TEXT => Raw::Text(Span::new(word(1), word(1) + small)),
            tag::OWNED => Raw::Owned(word(1), word(1) + small),
            tag::LIST => Raw::List(word(1), small),
            tag::NUM => Raw::Num(f64::from_bits(u64::from(word(1)) | u64::from(word(2)) << 32)),
            tag::LONG_TEXT => Raw::Text(Span::new(word(1), word(2))),
            tag::LONG_OWNED => Raw::Owned(word(1), word(2)),
            _ => Raw::List(word(1), word(2)),
        }
    }

    /// Where each property of a node starts, with its first word.
    #[inline]
    fn heads(&self, id: NodeId) -> impl Iterator<Item = (usize, Head)> + '_ {
        let n = self.nodes[id.0 as usize];
        let (mut at, end) = (n.props as usize, n.props as usize + n.len as usize);
        std::iter::from_fn(move || {
            (at < end).then(|| {
                let head = Head(self.props[at]);
                at += head.words();
                (at - head.words(), head)
            })
        })
    }

    /// Writes the properties of a node again, at the end, for a new span and with `change` applied to each.
    fn rewrite(&mut self, id: NodeId, span: Span, change: impl Fn(Field, Raw) -> Raw) {
        let n = self.nodes[id.0 as usize];
        let (mut at, end, first) = (n.props as usize, n.props as usize + n.len as usize, self.props.len());
        while at < end {
            let head = Head(self.props[at]);
            let value = change(head.field(), self.unpack(id, at));
            self.pack(id, span, head.field(), value);
            at += head.words();
        }
        let d = &mut self.nodes[id.0 as usize];
        (d.props, d.len, d.span) = (first as u32, (self.props.len() - first) as u16, span);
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
        let near = self.heads(id).any(|(_, head)| head.tag() == tag::NEAR);
        if near && self.span(id) != s {
            self.rewrite(id, s, |_, v| v);
        } else {
            self.nodes[id.0 as usize].span = s;
        }
    }
    pub(crate) fn raw(&self, id: NodeId, field: Field) -> Option<Raw> {
        self.heads(id).find(|(_, head)| head.field() == field).map(|(at, _)| self.unpack(id, at))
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
    /// Replaces a property, if the node has it.
    pub(crate) fn set(&mut self, id: NodeId, field: Field, v: Raw) {
        let Some((at, head)) = self.heads(id).find(|(_, head)| head.field() == field) else { return };
        let (span, end) = (self.span(id), self.props.len());
        self.pack(id, span, field, v);
        if self.props.len() - end == head.words() {
            self.props.copy_within(end.., at);
            self.props.truncate(end);
        } else {
            self.props.truncate(end);
            self.rewrite(id, span, |f, old| if f == field { v } else { old });
        }
    }
    /// Appends a property to a node, relocating its property block.
    pub(crate) fn add(&mut self, id: NodeId, field: Field, v: Raw) {
        let n = self.nodes[id.0 as usize];
        let mut first = n.props as usize;
        // Nothing to move if the node's properties are the last ones.
        if first + n.len as usize != self.props.len() {
            self.props.extend_from_within(first..first + n.len as usize);
            first = self.props.len() - n.len as usize;
        }
        self.pack(id, n.span, field, v);
        let d = &mut self.nodes[id.0 as usize];
        d.props = first as u32;
        d.len = (self.props.len() - first) as u16;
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
    pub fn fields(&self) -> impl Iterator<Item = (&'static str, Value<'t, 'a>)> {
        let ast = self.ast;
        let id = self.id;
        let shown = ast.heads(id).filter(|(_, head)| !head.is_skip());
        shown.map(move |(at, head)| (head.field().name(), ast.view(ast.unpack(id, at))))
    }
    pub fn get(&self, field: &str) -> Option<Value<'t, 'a>> {
        let (at, _) = self.ast.heads(self.id).find(|(_, head)| head.field().name() == field && !head.is_skip())?;
        Some(self.ast.view(self.ast.unpack(self.id, at)))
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
