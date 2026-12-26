//! Checks the inside of a regular expression, without building a tree for it.
//!
//! Without the `u` or `v` flag, the lenient grammar for old websites applies (Annex B of the specification).

use crate::common::{is_ident_char, is_ident_start};
use crate::Span;
use std::collections::HashSet;

pub(super) struct Invalid {
    /// Relative to the start of the pattern.
    pub span: Span,
    pub message: &'static str,
}

type R<T> = Result<T, Invalid>;

/// Classes nested deeper than this are not checked, to protect the stack.
const MAX_CLASS_DEPTH: u32 = 100;
/// Repeated names are only looked for among this many, and this deep, or crafted input would take too long.
const MAX_COMPARED_NAMES: usize = 500;
const MAX_COMPARED_DEPTH: usize = 100;
const MAX_CODE_POINT: u32 = 0x10ffff;
const UNKNOWN_GROUP: &str = "This group does not exist";
const NOTHING_TO_REPEAT: &str = "There is nothing to repeat here";
const INVALID_ESCAPE: &str = "Invalid escape in a regular expression";
const RANGE_ORDER: &str = "This range is out of order";

/// Properties that can match more than one character, and so cannot be negated.
const STRING_PROPERTIES: [&str; 7] = [
    "Basic_Emoji",
    "Emoji_Keycap_Sequence",
    "RGI_Emoji",
    "RGI_Emoji_Flag_Sequence",
    "RGI_Emoji_Modifier_Sequence",
    "RGI_Emoji_Tag_Sequence",
    "RGI_Emoji_ZWJ_Sequence",
];

/// The alternative of each enclosing group, as pairs of a group's number and an alternative's.
type Path = Vec<(u32, u32)>;

struct Regex<'a> {
    src: &'a str,
    pos: usize,
    /// The `u` or `v` flag.
    unicode: bool,
    /// The `v` flag.
    sets: bool,
    /// The pattern has a named group, so `\k` must name one.
    named: bool,
    groups: u32,
    /// References must exist even without the `u` flag, as in TypeScript.
    strict_references: bool,
    names: HashSet<String>,
    /// Where each name is, up to the limits above.
    named_groups: Vec<(String, Path)>,
    references: Vec<(String, Span)>,
}

/// What one part of a class matches.
#[derive(Clone, Copy)]
enum Atom {
    /// The code unit that ends a range, and the one that starts a range. They only differ for a
    /// character outside the basic plane without the `u` flag, which counts as two.
    Char(u32, u32),
    /// Several characters, or strings of them.
    Set { strings: bool },
}

const SET: Atom = Atom::Set { strings: false };

fn one(c: u32) -> Atom {
    Atom::Char(c, c)
}

pub(super) fn check(src: &str, flags: &str, strict_references: bool) -> R<()> {
    let sets = flags.contains('v');
    let (groups, named) = count_groups(src, sets);
    let mut r = Regex {
        src,
        pos: 0,
        unicode: sets || flags.contains('u'),
        sets,
        named,
        groups,
        strict_references,
        names: HashSet::new(),
        named_groups: Vec::new(),
        references: Vec::new(),
    };
    r.pattern()?;
    match r.references.into_iter().find(|(name, _)| !r.names.contains(name)) {
        Some((_, span)) => Err(Invalid { span, message: UNKNOWN_GROUP }),
        None => Ok(()),
    }
}

/// The number of capturing groups, and whether any has a name.
fn count_groups(src: &str, sets: bool) -> (u32, bool) {
    let b = src.as_bytes();
    let (mut i, mut groups, mut named, mut class) = (0, 0, false, 0u32);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'[' if class == 0 || sets => class += 1,
            b']' => class = class.saturating_sub(1),
            b'(' if class == 0 => {
                let rest = &b[i + 1..];
                let name = rest.starts_with(b"?<") && !matches!(rest.get(2), Some(b'=' | b'!'));
                named |= name;
                groups += u32::from(name || rest.first() != Some(&b'?'));
            }
            _ => {}
        }
        i += 1;
    }
    (groups, named)
}

impl<'a> Regex<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn byte(&self, off: usize) -> u8 {
        self.src.as_bytes().get(self.pos + off).copied().unwrap_or(0)
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }
    fn eat(&mut self, s: &str) -> bool {
        let hit = self.rest().starts_with(s);
        if hit {
            self.pos += s.len();
        }
        hit
    }
    fn span_from(&self, from: usize) -> Span {
        Span::new(from as u32, self.pos as u32)
    }
    fn fail<T>(&self, from: usize, message: &'static str) -> R<T> {
        Err(Invalid { span: self.span_from(from), message })
    }

    /// Groups are kept on a heap-allocated stack, as they can be nested without limit.
    fn pattern(&mut self) -> R<()> {
        // Where each open group starts, and whether it can be repeated.
        let mut open: Vec<(usize, bool)> = Vec::new();
        let mut path: Path = vec![(0, 0)];
        let mut opened = 0;
        let mut repeatable = false;
        while let Some(c) = self.peek() {
            let from = self.pos;
            match c {
                '(' => {
                    let can_repeat = self.group_start(&path)?;
                    open.push((from, can_repeat));
                    opened += 1;
                    path.push((opened, 0));
                    repeatable = false;
                    continue;
                }
                '*' | '+' | '?' => {
                    self.pos += 1;
                    if !repeatable {
                        return self.fail(from, NOTHING_TO_REPEAT);
                    }
                    self.eat("?");
                    repeatable = false;
                    continue;
                }
                '{' => {
                    if let Some((min, max)) = self.braces() {
                        if !repeatable {
                            return self.fail(from, NOTHING_TO_REPEAT);
                        }
                        if min > max {
                            return self.fail(from, "The numbers of this quantifier are out of order");
                        }
                        self.eat("?");
                        repeatable = false;
                        continue;
                    }
                }
                _ => {}
            }
            self.pos += c.len_utf8();
            repeatable = match c {
                ')' => {
                    let Some((_, can_repeat)) = open.pop() else {
                        return self.fail(from, "This `)` has no matching `(`");
                    };
                    path.pop();
                    can_repeat
                }
                '|' => {
                    if let Some(alternative) = path.last_mut() {
                        alternative.1 += 1;
                    }
                    false
                }
                '^' | '$' => false,
                '[' => {
                    self.class(from, 0)?;
                    true
                }
                '\\' if matches!(self.byte(0), b'b' | b'B') => {
                    self.pos += 1;
                    false
                }
                '\\' => {
                    self.escape(from)?;
                    true
                }
                '{' | '}' | ']' if self.unicode => {
                    return self.fail(from, "This character must be escaped when using the `u` or `v` flag");
                }
                _ => true,
            };
        }
        match open.pop() {
            Some((from, _)) => {
                self.pos = from + 1;
                self.fail(from, "This group is never closed")
            }
            None => Ok(()),
        }
    }

    /// Moves past `(`, `(?:` and so on. Returns whether the group can be repeated.
    fn group_start(&mut self, path: &Path) -> R<bool> {
        let from = self.pos;
        self.pos += 1;
        if !self.eat("?") || self.eat(":") {
            return Ok(true);
        }
        if self.eat("=") || self.eat("!") {
            // Old websites repeat lookaheads.
            return Ok(!self.unicode);
        }
        if self.eat("<=") || self.eat("<!") {
            return Ok(false);
        }
        if self.byte(0) == b'<' {
            let name = self.group_name()?;
            // The same name can only be used again where both groups cannot match at once.
            let apart = |other: &Path| other.iter().zip(path).any(|(a, b)| a.0 == b.0 && a.1 != b.1);
            if self.named_groups.iter().any(|(n, other)| *n == name && !apart(other)) {
                return self.fail(from, "Another group already has this name");
            }
            if self.named_groups.len() < MAX_COMPARED_NAMES && path.len() < MAX_COMPARED_DEPTH {
                self.named_groups.push((name.clone(), path.clone()));
            }
            self.names.insert(name);
            return Ok(true);
        }
        let flags = self.pos;
        while matches!(self.byte(0), b'i' | b'm' | b's' | b'-') {
            self.pos += 1;
        }
        let seen = &self.src[flags..self.pos];
        let repeated = seen.char_indices().any(|(i, c)| seen[..i].contains(c));
        if seen.is_empty() || seen == "-" || repeated || !self.eat(":") {
            return self.fail(from, "Invalid group");
        }
        Ok(true)
    }

    /// `<name>`, with its escapes decoded.
    fn group_name(&mut self) -> R<String> {
        const INVALID: &str = "Invalid group name";
        let from = self.pos;
        if !self.eat("<") {
            return self.fail(from, INVALID);
        }
        let mut name = String::new();
        loop {
            let c = match self.next() {
                Some('>') if !name.is_empty() => return Ok(name),
                Some('\\') if self.eat("u") => self.code_point(true).and_then(char::from_u32),
                c => c,
            };
            match c {
                Some(c) if c == '$' || if name.is_empty() { is_ident_start(c) } else { is_ident_char(c) } => name.push(c),
                _ => return self.fail(from, INVALID),
            }
        }
    }

    /// What is inside the `{}` that follows, if that is only a name, a number or the like.
    fn braced(&self) -> Option<&'a str> {
        let inside = self.rest().strip_prefix('{')?;
        let length = inside.bytes().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'=' | b',')).count();
        inside[length..].starts_with('}').then(|| &inside[..length])
    }

    /// `{1}`, `{1,}` or `{1,2}`, if that is what follows.
    fn braces(&mut self) -> Option<(u64, u64)> {
        let inside = self.braced()?;
        let number = |s: &str| (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().unwrap_or(u64::MAX));
        let range = match inside.split_once(',') {
            None => number(inside).map(|n| (n, n)),
            Some((min, "")) => number(min).map(|n| (n, u64::MAX)),
            Some((min, max)) => number(min).zip(number(max)),
        }?;
        self.pos += inside.len() + 2;
        Some(range)
    }

    /// The digits after `\u`. Leaves the position alone if they are invalid.
    fn code_point(&mut self, unicode: bool) -> Option<u32> {
        if unicode && self.byte(0) == b'{' {
            let digits = self.braced()?;
            let digits_only = !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_hexdigit());
            let value = digits.trim_start_matches('0');
            let value = if value.is_empty() { 0 } else { u32::from_str_radix(value, 16).ok()? };
            if !digits_only || value > MAX_CODE_POINT {
                return None;
            }
            self.pos += digits.len() + 2;
            return Some(value);
        }
        let high = self.hex(4)?;
        if unicode && (0xd800..0xdc00).contains(&high) {
            let after = self.pos;
            if self.eat("\\u") {
                if let Some(low @ 0xdc00..=0xdfff) = self.hex(4) {
                    return Some(0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00));
                }
            }
            self.pos = after;
        }
        Some(high)
    }

    fn hex(&mut self, n: usize) -> Option<u32> {
        let digits = self.rest().get(..n).filter(|d| d.bytes().all(|c| c.is_ascii_hexdigit()))?;
        self.pos += n;
        u32::from_str_radix(digits, 16).ok()
    }

    /// The rest of an escape outside a class, after its `\`.
    fn escape(&mut self, from: usize) -> R<()> {
        match self.byte(0) {
            b'1'..=b'9' => {
                let digits = self.rest().bytes().take_while(u8::is_ascii_digit).count();
                let number: u32 = self.rest()[..digits].parse().unwrap_or(u32::MAX);
                if number <= self.groups {
                    self.pos += digits;
                    return Ok(());
                }
                if self.unicode || self.strict_references {
                    self.pos += digits;
                    return self.fail(from, UNKNOWN_GROUP);
                }
            }
            b'k' if self.unicode || self.named || (self.strict_references && self.byte(1) == b'<') => {
                self.pos += 1;
                let name = self.group_name()?;
                self.references.push((name, self.span_from(from)));
                return Ok(());
            }
            _ => {}
        }
        self.character_escape(from, false).map(|_| ())
    }

    /// The part of an escape that means the same inside and outside a class.
    fn character_escape(&mut self, from: usize, class: bool) -> R<Atom> {
        let Some(c) = self.next() else {
            return self.fail(from, INVALID_ESCAPE);
        };
        let value = match c {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => return Ok(SET),
            'p' | 'P' if self.unicode => return self.property(from, c == 'P'),
            'f' => 0xc,
            'n' => 0xa,
            'r' => 0xd,
            't' => 0x9,
            'v' => 0xb,
            'b' if class => 0x8,
            '-' if class && self.unicode => u32::from(c),
            'c' => {
                let letter = self.byte(0);
                if letter.is_ascii_alphabetic() || (class && !self.unicode && (letter.is_ascii_digit() || letter == b'_')) {
                    self.pos += 1;
                    u32::from(letter & 31)
                } else if self.unicode {
                    return self.fail(from, INVALID_ESCAPE);
                } else {
                    // Just a backslash, with an ordinary `c` after it.
                    self.pos -= 1;
                    u32::from('\\')
                }
            }
            '0' if !self.byte(0).is_ascii_digit() => 0,
            '0'..='9' if self.unicode => return self.fail(from, INVALID_ESCAPE),
            '0'..='7' => {
                let mut value = u32::from(c) - 48;
                for _ in 0..if c <= '3' { 2 } else { 1 } {
                    if !(b'0'..=b'7').contains(&self.byte(0)) {
                        break;
                    }
                    value = value * 8 + u32::from(self.byte(0) - b'0');
                    self.pos += 1;
                }
                value
            }
            'x' | 'u' => {
                let value = if c == 'x' { self.hex(2) } else { self.code_point(self.unicode) };
                match value {
                    Some(v) => v,
                    None if self.unicode => return self.fail(from, INVALID_ESCAPE),
                    None => u32::from(c),
                }
            }
            'k' if self.named => return self.fail(from, INVALID_ESCAPE),
            _ if self.unicode => {
                let punctuator = class && self.sets && "&-!#%,:;<=>@`~".contains(c);
                if !punctuator && !"^$\\.*+?()[]{}|/".contains(c) {
                    return self.fail(from, INVALID_ESCAPE);
                }
                u32::from(c)
            }
            _ => return Ok(self.literal(c)),
        };
        Ok(one(value))
    }

    fn literal(&self, c: char) -> Atom {
        let mut units = [0; 2];
        match c.encode_utf16(&mut units) {
            [high, low] if !self.unicode => Atom::Char(u32::from(*low), u32::from(*high)),
            _ => one(u32::from(c)),
        }
    }

    /// `{Name}` or `{Name=Value}` after `\p`. Unicode adds names every year, so only their form is checked.
    fn property(&mut self, from: usize, negated: bool) -> R<Atom> {
        let inside = self.braced().unwrap_or_default();
        let word = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        let known = match inside.split_once('=') {
            Some((name, value)) => matches!(name, "General_Category" | "gc" | "Script" | "sc" | "Script_Extensions" | "scx") && word(value),
            None => word(inside),
        };
        let strings = STRING_PROPERTIES.contains(&inside);
        if !known || (strings && (negated || !self.sets)) {
            return self.fail(from, "Invalid Unicode property");
        }
        self.pos += inside.len() + 2;
        Ok(Atom::Set { strings })
    }

    // ---- classes -----------------------------------------------------------

    /// The rest of a class, after its `[`. Returns whether it can match a string of several characters.
    fn class(&mut self, from: usize, depth: u32) -> R<bool> {
        let negated = self.eat("^");
        if !self.sets {
            self.class_ranges(from)?;
            return Ok(false);
        }
        if depth > MAX_CLASS_DEPTH {
            self.pos = self.src.len();
            return Ok(false);
        }
        let strings = self.class_set(from, depth)?;
        if negated && strings {
            return self.fail(from, "A negated class cannot contain strings");
        }
        Ok(strings)
    }

    fn unclosed<T>(&mut self, from: usize) -> R<T> {
        self.pos = from + 1;
        self.fail(from, "This class is never closed")
    }

    /// The contents of a class without the `v` flag.
    fn class_ranges(&mut self, from: usize) -> R<()> {
        loop {
            let at = self.pos;
            if self.eat("]") {
                return Ok(());
            }
            let left = self.class_atom(from)?;
            if self.byte(0) != b'-' || matches!(self.byte(1), b']' | 0) {
                continue;
            }
            self.pos += 1;
            let right = self.class_atom(from)?;
            match (left, right) {
                (Atom::Char(start, _), Atom::Char(_, end)) if start > end => return self.fail(at, RANGE_ORDER),
                (Atom::Char(..), Atom::Char(..)) => {}
                _ if self.unicode => return self.fail(at, "A range needs a single character at each end"),
                _ => {}
            }
        }
    }

    fn class_atom(&mut self, class: usize) -> R<Atom> {
        let from = self.pos;
        match self.next() {
            None => self.unclosed(class),
            Some('\\') => self.character_escape(from, true),
            Some(c) => Ok(self.literal(c)),
        }
    }

    /// The contents of a class with the `v` flag: a union, or operands joined by `--` or `&&`.
    fn class_set(&mut self, from: usize, depth: u32) -> R<bool> {
        if self.eat("]") {
            return Ok(false);
        }
        let first = self.set_operand(from, depth)?;
        for operator in ["--", "&&"] {
            if self.rest().starts_with(operator) {
                return self.set_operation(from, depth, first, operator);
            }
        }
        let (mut at, mut left, mut strings) = (self.pos, first, false);
        loop {
            strings |= matches!(left, Atom::Set { strings: true });
            if self.byte(0) == b'-' {
                self.pos += 1;
                let right = self.set_operand(from, depth)?;
                match (left, right) {
                    (Atom::Char(start, _), Atom::Char(_, end)) if start <= end => {}
                    (Atom::Char(..), Atom::Char(..)) => return self.fail(at, RANGE_ORDER),
                    _ => return self.fail(at, "A range needs a single character at each end"),
                }
            }
            if self.eat("]") {
                return Ok(strings);
            }
            at = self.pos;
            left = self.set_operand(from, depth)?;
        }
    }

    fn set_operation(&mut self, from: usize, depth: u32, first: Atom, operator: &str) -> R<bool> {
        let has_strings = |a: Atom| matches!(a, Atom::Set { strings: true });
        let mut strings = has_strings(first);
        while !self.eat("]") {
            let at = self.pos;
            if self.pos == self.src.len() {
                return self.unclosed(from);
            }
            if !self.eat(operator) || (operator == "&&" && self.byte(0) == b'&') {
                return self.fail(at, "Class operators cannot be mixed without brackets");
            }
            let operand = self.set_operand(from, depth)?;
            strings &= operator == "--" || has_strings(operand);
        }
        Ok(strings)
    }

    fn set_operand(&mut self, class: usize, depth: u32) -> R<Atom> {
        let from = self.pos;
        if self.eat("[") {
            return Ok(Atom::Set { strings: self.class(from, depth + 1)? });
        }
        if self.eat("\\q{") {
            return self.class_strings(from);
        }
        self.set_character(class)
    }

    /// The rest of `\q{abc|d}`.
    fn class_strings(&mut self, from: usize) -> R<Atom> {
        let (mut strings, mut length) = (false, 0);
        loop {
            let end = self.eat("}");
            if end || self.eat("|") {
                strings |= length != 1;
                length = 0;
                if end {
                    return Ok(Atom::Set { strings });
                }
                continue;
            }
            if matches!(self.set_character(from)?, Atom::Set { .. }) {
                return self.fail(from, INVALID_ESCAPE);
            }
            length += 1;
        }
    }

    fn set_character(&mut self, class: usize) -> R<Atom> {
        let from = self.pos;
        let Some(c) = self.next() else {
            return self.unclosed(class);
        };
        if c == '\\' {
            return self.character_escape(from, true);
        }
        let doubled = self.peek() == Some(c) && "&!#$%*+,.:;<=>?@^`~".contains(c);
        if doubled || "()[]{}/-|".contains(c) {
            return self.fail(from, "This character must be escaped in a class when using the `v` flag");
        }
        Ok(self.literal(c))
    }
}
