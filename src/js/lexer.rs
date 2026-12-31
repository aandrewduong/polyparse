use super::*;

const PUNCT: [Op; 33] = operators([
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.",
    "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>", "**",
]);

/// The first line break, which can also be U+2028 or U+2029.
fn line_break(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' | b'\r' => return Some(i),
            0xe2 if b[i + 1] == 0x80 && matches!(b[i + 2], 0xa8 | 0xa9) => return Some(i),
            _ => i += 1,
        }
    }
    None
}

impl<'a> Js<'a> {
    #[inline(always)]
    pub(super) fn lex(&mut self) -> Token {
        let mut nl = false;
        loop {
            match self.c.byte(0) {
                b' ' | b'\t' => self.c.eat_spaces(),
                0x0b | 0x0c => self.c.pos += 1,
                b'\n' | b'\r' => {
                    nl = true;
                    self.c.pos += 1;
                    self.c.eat_spaces();
                }
                b'/' if self.c.byte(1) == b'/' => self.line_comment(),
                b'/' if self.c.byte(1) == b'*' => {
                    let s = self.c.pos;
                    match self.c.block_comment(s + 2) {
                        Some(n) => self.c.pos += n,
                        None => {
                            self.c.pos = self.c.src.len();
                            return self.bad(s, nl, "Unterminated comment");
                        }
                    }
                    nl |= line_break(&self.c.src[s..self.c.pos]).is_some();
                    self.c.comment(s, true);
                }
                b'#' if self.c.pos == 0 && self.c.byte(1) == b'!' => self.line_comment(),
                b'<' if !self.module && self.c.rest().starts_with("<!--") => self.line_comment(),
                b'-' if !self.module && (nl || self.c.pos == 0) && self.c.rest().starts_with("-->") => self.line_comment(),
                0x80.. => {
                    let ch = self.c.rest().chars().next().unwrap();
                    if matches!(ch, '\u{2028}' | '\u{2029}') {
                        nl = true;
                    } else if !(ch.is_whitespace() || ch == '\u{feff}') {
                        break;
                    }
                    self.c.pos += ch.len_utf8();
                }
                _ => break,
            }
        }
        let s = self.c.pos;
        let b = self.c.byte(0);
        let kind = match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                self.c.eat_word();
                if matches!(self.c.byte(0), b'$' | b'\\') {
                    self.c.pos = s;
                    return self.word(s, nl);
                }
                Tk::Word
            }
            b'$' => return self.word(s, nl),
            0 if s >= self.c.src.len() => Tk::Eof,
            b'0'..=b'9' => return self.number(s, nl),
            b'.' if self.c.byte(1).is_ascii_digit() => return self.number(s, nl),
            b'"' | b'\'' => return self.string(s, nl, b),
            b'`' => return self.template_chunk(s, nl),
            b'#' | b'\\' => return self.word(s, nl),
            0x80.. => {
                if is_ident_start(self.c.rest().chars().next().unwrap()) {
                    return self.word(s, nl);
                }
                self.c.eat_char();
                return self.bad(s, nl, "Unexpected character");
            }
            b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b',' | b'~' | b':' | b'@' => {
                self.c.pos += 1;
                Tk::Punct
            }
            b'.' | b'<' | b'>' | b'=' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'?' => {
                let r = &self.c.src.as_bytes()[s..];
                let n = operator_len(r, &PUNCT);
                // `a?.5:b` is a conditional.
                let n = if n == 2 && r.starts_with(b"?.") && r.get(2).is_some_and(|c| c.is_ascii_digit()) { 1 } else { n };
                self.c.pos += n;
                Tk::Punct
            }
            _ => {
                self.c.pos += 1;
                return self.bad(s, nl, "Unexpected character");
            }
        };
        self.token(kind, s, nl)
    }

    fn line_comment(&mut self) {
        let s = self.c.pos;
        let r = self.c.rest();
        self.c.pos += line_break(r).unwrap_or(r.len());
        self.c.comment(s, false);
    }

    #[inline(always)]
    fn token(&self, kind: Tk, s: usize, nl: bool) -> Token {
        let keyword = kind == Tk::Word && is_reserved(&self.c.src[s..self.c.pos]);
        Token { kind, start: s as u32, end: self.c.pos as u32, nl, keyword }
    }

    fn bad(&mut self, s: usize, nl: bool, msg: &'static str) -> Token {
        self.c.lex_error = msg;
        self.token(Tk::Bad, s, nl)
    }

    fn word(&mut self, s: usize, nl: bool) -> Token {
        let mut kind = Tk::Word;
        if self.c.byte(0) == b'#' {
            kind = Tk::Special;
            self.c.pos += 1;
        }
        loop {
            self.c.eat_word();
            match self.c.byte(0) {
                b'$' => self.c.pos += 1,
                b'\\' if self.c.byte(1) == b'u' => {
                    kind = Tk::Special;
                    self.c.pos += 2;
                    let first = self.c.pos == s + 2 || (self.c.pos == s + 3 && self.c.src[s..].starts_with('#'));
                    let digits = match self.c.rest().strip_prefix('{') {
                        Some(r) => &r[..r.find('}').unwrap_or(0)],
                        None => self.c.rest().get(..4).unwrap_or(""),
                    };
                    let c = u32::from_str_radix(digits, 16).ok().and_then(char::from_u32);
                    if !c.is_some_and(|c| c == '$' || if first { is_ident_start(c) } else { is_ident_char(c) }) {
                        return self.bad(s, nl, "Invalid unicode escape in a name");
                    }
                    if self.c.byte(0) == b'{' {
                        match self.c.rest().find('}') {
                            Some(i) => self.c.pos += i + 1,
                            None => return self.bad(s, nl, "Invalid unicode escape"),
                        }
                    } else if self.c.rest().bytes().take(4).filter(u8::is_ascii_hexdigit).count() == 4 {
                        self.c.pos += 4;
                    } else {
                        return self.bad(s, nl, "Invalid unicode escape");
                    }
                }
                _ => break,
            }
        }
        if self.c.pos == s || (kind == Tk::Special && self.c.pos == s + 1) {
            self.c.pos = s + 1;
            return self.bad(s, nl, "Unexpected character");
        }
        self.token(kind, s, nl)
    }

    fn number(&mut self, s: usize, nl: bool) -> Token {
        let radix = match (self.c.byte(0), self.c.byte(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        if radix != 10 {
            self.c.pos += 2;
            let d = self.c.pos;
            while (self.c.byte(0) as char).is_digit(radix) || self.c.byte(0) == b'_' {
                self.c.pos += 1;
            }
            if self.c.pos == d {
                return self.bad(s, nl, "Expected digits after the radix prefix");
            }
        } else {
            let digits = |p: &mut Self| {
                while p.c.byte(0).is_ascii_digit() || p.c.byte(0) == b'_' {
                    p.c.pos += 1;
                }
            };
            digits(self);
            let t = &self.c.src.as_bytes()[s..self.c.pos];
            let legacy_octal = t.len() > 1 && t[0] == b'0' && t.iter().all(|c| (b'0'..=b'7').contains(c));
            if !legacy_octal {
                if self.c.byte(0) == b'.' {
                    self.c.pos += 1;
                    digits(self);
                }
                if self.c.byte(0) | 32 == b'e' {
                    let sign = usize::from(matches!(self.c.byte(1), b'+' | b'-'));
                    if !self.c.byte(1 + sign).is_ascii_digit() {
                        self.c.pos += 1;
                        return self.bad(s, nl, "Invalid exponent in number");
                    }
                    self.c.pos += 1 + sign;
                    digits(self);
                }
            }
        }
        if self.c.byte(0) == b'n' {
            let t = &self.c.src[s..self.c.pos];
            if radix == 10 && (t.contains(['.', 'e', 'E']) || (t.len() > 1 && t.starts_with('0'))) {
                return self.bad(s, nl, "Only integers can be `BigInt`s");
            }
            self.c.pos += 1;
        }
        let e = self.c.pos;
        let text = &self.c.src[s..e];
        let odd = text.contains('_')
            && (text.starts_with("0_")
                || text.ends_with("_n")
                || text[1..].starts_with("x_")
                || text[1..].starts_with("X_")
                || ["o_", "O_", "b_", "B_", "._", "_.", "e_", "E_", "_e", "_E", "+_", "-_"]
                    .iter()
                    .any(|p| radix != 16 && text.contains(p))
                || (text.starts_with('0') && radix == 10 && !text.contains(['.', 'e', 'E'])));
        if odd || text.contains("__") || text.ends_with('_') {
            return self.bad(s, nl, "Misplaced numeric separator");
        }
        self.c.eat_word();
        if self.c.pos > e || self.c.byte(0) == b'$' {
            return self.bad(s, nl, "Identifier cannot directly follow a number");
        }
        self.token(Tk::Num, s, nl)
    }

    fn string(&mut self, s: usize, nl: bool, q: u8) -> Token {
        self.c.pos += 1;
        let b = self.c.src.as_bytes();
        loop {
            match b.get(self.c.pos) {
                None | Some(b'\n' | b'\r') => return self.bad(s, nl, "Unterminated string"),
                Some(b'\\') => {
                    self.c.pos += 1;
                    if b.get(self.c.pos) == Some(&b'\r') && b.get(self.c.pos + 1) == Some(&b'\n') {
                        self.c.pos += 1;
                    }
                    self.c.eat_char();
                }
                Some(&c) => {
                    self.c.pos += 1;
                    if c == q {
                        return self.token(Tk::Str, s, nl);
                    }
                }
            }
        }
    }

    /// Lexes from a backtick or `}` through the next `${` or closing backtick.
    fn template_chunk(&mut self, s: usize, nl: bool) -> Token {
        self.c.pos = s + 1;
        loop {
            match self.c.byte(0) {
                0 if self.c.pos >= self.c.src.len() => return self.bad(s, nl, "Unterminated template literal"),
                b'\\' => {
                    self.c.pos += 1;
                    self.c.eat_char();
                }
                b'`' => {
                    self.c.pos += 1;
                    return self.token(Tk::Template, s, nl);
                }
                b'$' if self.c.byte(1) == b'{' => {
                    self.c.pos += 2;
                    return self.token(Tk::Template, s, nl);
                }
                _ => {
                    self.c.pos += 1;
                    self.c.eat_plain();
                }
            }
        }
    }

    /// Re-lexes the current `}` as the continuation of a template literal.
    pub(super) fn relex_template(&mut self) {
        let t = self.c.tok;
        self.c.tok = self.template_chunk(t.start as usize, t.nl);
    }

    /// Re-lexes the current `/` or `/=` as a regular expression; returns the body's end.
    pub(super) fn relex_regex(&mut self) -> R<u32> {
        let t = self.c.tok;
        self.c.pos = t.start as usize + 1;
        let mut class = false;
        loop {
            match self.c.byte(0) {
                0 | b'\n' | b'\r' if self.c.byte(0) != 0 || self.c.pos >= self.c.src.len() => {
                    self.c.tok = self.bad(t.start as usize, t.nl, "Unterminated regular expression");
                    return self.unexpected();
                }
                b'\\' => {
                    self.c.pos += 1;
                    if self.c.byte(0) != b'\n' {
                        self.c.eat_char();
                    }
                    continue;
                }
                b'[' => class = true,
                b']' => class = false,
                b'/' if !class => break,
                _ => {}
            }
            self.c.pos += 1;
        }
        let end = self.c.pos as u32;
        self.c.pos += 1;
        self.c.eat_word();
        self.c.tok = Token { kind: Tk::Str, start: t.start, end: self.c.pos as u32, nl: t.nl, keyword: false };
        Ok(end)
    }

    /// Re-lexes so that the current token is a lone `>`.
    pub(super) fn at_gt(&mut self) -> bool {
        if self.is(Tk::Punct) && self.text().starts_with('>') {
            self.split(1);
            true
        } else {
            false
        }
    }
    pub(super) fn expect_gt(&mut self) -> R<()> {
        self.at_gt();
        self.expect(">").map(|_| ())
    }
    pub(super) fn at_lt(&mut self) -> bool {
        if self.at("<<") {
            self.split(1);
        }
        self.at("<")
    }

    /// Extends the current word over `-`, as JSX names allow.
    pub(super) fn relex_jsx_name(&mut self) {
        if self.is(Tk::Word) {
            while self.c.byte(0) == b'-' || self.c.byte(0) == b'$' {
                self.c.pos += 1;
                self.c.eat_word();
            }
            self.c.tok.end = self.c.pos as u32;
        }
    }

    /// With `=` current, moves on to a JSX attribute value (strings have no escapes).
    pub(super) fn bump_jsx_value(&mut self) {
        let m = self.c.mark();
        while self.c.byte(0).is_ascii_whitespace() {
            self.c.pos += 1;
        }
        let q = self.c.byte(0);
        if q == b'"' || q == b'\'' {
            let s = self.c.pos;
            let body = &self.c.src[s + 1..];
            self.c.prev_end = self.c.tok.end;
            self.c.tok = match body.find(q as char) {
                Some(i) => {
                    self.c.pos = s + i + 2;
                    self.token(Tk::Str, s, false)
                }
                None => {
                    self.c.pos = self.c.src.len();
                    self.bad(s, false, "Unterminated string")
                }
            };
        } else {
            self.c.reset(m);
            self.bump();
        }
    }

    /// With the end of a tag or child current, moves on to JSX child content.
    pub(super) fn bump_jsx_child(&mut self) {
        self.c.prev_end = self.c.tok.end;
        let s = self.c.pos;
        let r = self.c.rest();
        let n = r.find(['{', '<']).unwrap_or(r.len());
        if n > 0 {
            self.c.pos += n;
            self.c.tok = self.token(Tk::JsxText, s, false);
        } else {
            self.c.pos += usize::from(!r.is_empty());
            self.c.tok = self.token(if r.is_empty() { Tk::Eof } else { Tk::Punct }, s, false);
        }
    }
}

/// Decodes the escapes in a string or template body. `None` if one is invalid.
pub(super) fn cook(s: &str, template: bool) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    let mut high: Option<u32> = None;
    while let Some(c) = it.next() {
        let mut unit = None;
        match c {
            '\\' => match it.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'v' => out.push('\u{b}'),
                '\r' => {
                    it.next_if_eq(&'\n');
                }
                '\n' | '\u{2028}' | '\u{2029}' => {}
                'x' => {
                    let h = it.next()?.to_digit(16)? * 16 + it.next()?.to_digit(16)?;
                    out.push(char::from_u32(h)?);
                }
                'u' => {
                    let mut v = 0u32;
                    if it.next_if_eq(&'{').is_some() {
                        it.peek().filter(|c| c.is_ascii_hexdigit())?;
                        loop {
                            match it.next()? {
                                '}' => break,
                                d => v = v.checked_mul(16)?.checked_add(d.to_digit(16)?)?,
                            }
                        }
                        if v > 0x10ffff {
                            return None;
                        }
                    } else {
                        for _ in 0..4 {
                            v = v * 16 + it.next()?.to_digit(16)?;
                        }
                    }
                    unit = Some(v);
                }
                d @ '0'..='7' => {
                    if template && (d != '0' || it.peek().is_some_and(char::is_ascii_digit)) {
                        return None;
                    }
                    let mut v = d as u32 - 48;
                    for _ in 0..if d <= '3' { 2 } else { 1 } {
                        match it.next_if(|c| ('0'..='7').contains(c)) {
                            Some(c) => v = v * 8 + c as u32 - 48,
                            None => break,
                        }
                    }
                    out.push(char::from_u32(v)?);
                }
                '8' | '9' if template => return None,
                c => out.push(c),
            },
            '\r' if template => {
                it.next_if_eq(&'\n');
                out.push('\n');
            }
            c => out.push(c),
        }
        // Join surrogate pairs; lone surrogates cannot be represented in UTF-8.
        if let Some(u) = unit {
            match (high.take(), u) {
                (Some(h), 0xdc00..=0xdfff) => {
                    out.pop();
                    out.push(char::from_u32(0x10000 + ((h - 0xd800) << 10) + (u - 0xdc00))?);
                }
                (_, 0xd800..=0xdbff) => {
                    high = Some(u);
                    out.push('\u{fffd}');
                }
                _ => out.push(char::from_u32(u).unwrap_or('\u{fffd}')),
            }
        } else {
            high = None;
        }
    }
    Some(out)
}

pub(super) fn number_value(t: &str) -> f64 {
    if let Some(v) = small_int(t) {
        return v;
    }
    let t = t.replace('_', "");
    let radix = match t.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ if t.len() > 1 && t.starts_with('0') && t.bytes().all(|c| (b'0'..=b'7').contains(&c)) => {
            return radix_value(&t[1..], 8);
        }
        _ => return t.parse().unwrap_or(f64::NAN),
    };
    radix_value(&t[2..], radix)
}

fn radix_value(t: &str, radix: u32) -> f64 {
    match u64::from_str_radix(t, radix) {
        Ok(v) => v as f64,
        Err(_) => t.chars().fold(0.0, |a, c| a * radix as f64 + c.to_digit(radix).unwrap_or(0) as f64),
    }
}
