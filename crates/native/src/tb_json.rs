//! Toolbox page "JSON": an editor that validates as you type (errors with line and column and a
//! jump to them), Format / Minify / Sort keys / Escape / Unescape / Repair ("almost JSON" such
//! as JS object literals or Python dicts), a collapsible tree with path (JSONPath, JavaScript,
//! Python) and value copy, a JSONPath-style query box, JSON ⇄ CSV, TypeScript / Rust (serde) /
//! Go / JSON Schema generation, a diff against a second document, JSON Schema validation, a
//! search over keys and values in the tree and stats.
//!
//! The parser below is its own: it keeps keys in the order they were written (serde_json would
//! sort them without `preserve_order`), keeps numbers as written (no precision loss) and reports
//! where an error is. Parsing and every derived view run on worker threads, so a 5 MB input does
//! not stall the UI; very large inputs are shown in a virtual read-only viewer.

// ---- LOGIC START (pure, no egui: unit tested) ----

use std::fmt::Write as _;

/// A parsed JSON value. Objects keep their keys in source order; numbers keep their text.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

/// Containers nested deeper than this are refused (keeps the recursive code within its stack).
pub const MAX_DEPTH: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ErrKind {
    Empty,
    Eof,
    Unexpected(char),
    ExpectValue,
    ExpectColon,
    ExpectCommaOrBrace,
    ExpectCommaOrBracket,
    ExpectKey,
    TrailingComma,
    BadNumber,
    BadEscape,
    BadUnicode,
    ControlChar,
    Unterminated,
    Trailing,
    TooDeep,
}

/// A parse error: what went wrong and where (byte offset, 1-based line and column in chars).
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    pub kind: ErrKind,
    pub offset: usize,
    pub line: usize,
    pub col: usize,
}

impl ParseError {
    pub fn message(&self) -> String {
        use crate::i18n::t;
        match self.kind {
            ErrKind::Empty => t("Chưa có nội dung").to_string(),
            ErrKind::Eof => t("JSON kết thúc đột ngột (thiếu dấu đóng?)").to_string(),
            ErrKind::Unexpected(c) => format!("{} '{}'", t("Ký tự không mong đợi"), c.escape_debug()),
            ErrKind::ExpectValue => t("Cần một giá trị (chuỗi, số, true, false, null, đối tượng hoặc mảng)").to_string(),
            ErrKind::ExpectColon => t("Thiếu dấu ':' sau khoá").to_string(),
            ErrKind::ExpectCommaOrBrace => t("Thiếu dấu ',' hoặc '}'").to_string(),
            ErrKind::ExpectCommaOrBracket => t("Thiếu dấu ',' hoặc ']'").to_string(),
            ErrKind::ExpectKey => t("Cần một khoá trong dấu nháy kép").to_string(),
            ErrKind::TrailingComma => t("Dấu phẩy thừa ở cuối").to_string(),
            ErrKind::BadNumber => t("Số không hợp lệ").to_string(),
            ErrKind::BadEscape => t("Chuỗi thoát (\\) không hợp lệ").to_string(),
            ErrKind::BadUnicode => t("Mã \\u không hợp lệ (cần 4 chữ số hex)").to_string(),
            ErrKind::ControlChar => t("Ký tự điều khiển trong chuỗi (cần thoát, vd. \\t)").to_string(),
            ErrKind::Unterminated => t("Chuỗi chưa đóng dấu nháy kép").to_string(),
            ErrKind::Trailing => t("Còn nội dung sau giá trị JSON").to_string(),
            ErrKind::TooDeep => t("Lồng quá sâu").to_string(),
        }
    }

    /// "Dòng 3, cột 14: …"
    pub fn describe(&self) -> String {
        format!("{} {}, {} {}: {}", crate::i18n::t("Dòng"), self.line, crate::i18n::t("cột"), self.col, self.message())
    }
}

/// 1-based line and column (in chars) of a byte offset.
pub fn line_col(s: &str, offset: usize) -> (usize, usize) {
    let mut off = offset.min(s.len());
    while !s.is_char_boundary(off) {
        off -= 1;
    }
    let before = &s.as_bytes()[..off];
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    let start = before.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    (line, s[start..off].chars().count() + 1)
}

/// The text around a byte offset, on its line, at most `width` chars, with a `^` under the
/// offset on a second line (tabs shown as spaces so the caret lines up).
pub fn error_snippet(s: &str, offset: usize, width: usize) -> String {
    let mut off = offset.min(s.len());
    while !s.is_char_boundary(off) {
        off -= 1;
    }
    let start = s[..off].rfind('\n').map_or(0, |i| i + 1);
    let end = s[off..].find('\n').map_or(s.len(), |i| off + i);
    let line: Vec<char> = s[start..end].trim_end_matches('\r').chars().map(|c| if c == '\t' || c.is_control() { ' ' } else { c }).collect();
    let col = s[start..off].chars().count();
    let width = width.max(8);
    // A window of the line that keeps the offset in view, a third from the left.
    let from = col.saturating_sub(width / 3).min(line.len().saturating_sub(width));
    let to = (from + width).min(line.len());
    let mut out = String::new();
    if from > 0 {
        out.push('…');
    }
    out.extend(&line[from.min(to)..to]);
    if to < line.len() {
        out.push('…');
    }
    out.push('\n');
    let pad = col - from.min(col) + usize::from(from > 0);
    out.push_str(&" ".repeat(pad));
    out.push('^');
    out
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn err(&self, kind: ErrKind, at: usize) -> ParseError {
        let (line, col) = line_col(self.s, at);
        ParseError { kind, offset: at, line, col }
    }

    fn ws(&mut self) {
        while let Some(c) = self.b.get(self.i) {
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn here(&self) -> char {
        self.s[self.i..].chars().next().unwrap_or(' ')
    }

    fn value(&mut self) -> Result<Value, ParseError> {
        self.ws();
        match self.peek() {
            None => Err(self.err(ErrKind::Eof, self.i)),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'n') => self.literal("null", Value::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            Some(b'}' | b']' | b',' | b':') => Err(self.err(ErrKind::ExpectValue, self.i)),
            Some(_) => Err(self.err(ErrKind::Unexpected(self.here()), self.i)),
        }
    }

    fn literal(&mut self, word: &str, v: Value) -> Result<Value, ParseError> {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(self.err(ErrKind::ExpectValue, self.i))
        }
    }

    fn enter(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err(ErrKind::TooDeep, self.i));
        }
        self.i += 1;
        Ok(())
    }

    fn object(&mut self) -> Result<Value, ParseError> {
        self.enter()?;
        let mut fields = Vec::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            self.depth -= 1;
            return Ok(Value::Obj(fields));
        }
        loop {
            self.ws();
            match self.peek() {
                Some(b'"') => {}
                None => return Err(self.err(ErrKind::Eof, self.i)),
                Some(b'}') if !fields.is_empty() => return Err(self.err(ErrKind::TrailingComma, self.i)),
                Some(_) => return Err(self.err(ErrKind::ExpectKey, self.i)),
            }
            let k = self.string()?;
            self.ws();
            match self.peek() {
                Some(b':') => self.i += 1,
                None => return Err(self.err(ErrKind::Eof, self.i)),
                Some(_) => return Err(self.err(ErrKind::ExpectColon, self.i)),
            }
            let v = self.value()?;
            fields.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                None => return Err(self.err(ErrKind::Eof, self.i)),
                Some(_) => return Err(self.err(ErrKind::ExpectCommaOrBrace, self.i)),
            }
        }
        self.depth -= 1;
        Ok(Value::Obj(fields))
    }

    fn array(&mut self) -> Result<Value, ParseError> {
        self.enter()?;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            self.depth -= 1;
            return Ok(Value::Arr(items));
        }
        loop {
            self.ws();
            if self.peek() == Some(b']') && !items.is_empty() {
                return Err(self.err(ErrKind::TrailingComma, self.i));
            }
            items.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                None => return Err(self.err(ErrKind::Eof, self.i)),
                Some(_) => return Err(self.err(ErrKind::ExpectCommaOrBracket, self.i)),
            }
        }
        self.depth -= 1;
        Ok(Value::Arr(items))
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let at = self.i;
        let h = self.s.get(self.i..self.i + 4).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
        match h {
            Some(h) => {
                self.i += 4;
                Ok(u32::from_str_radix(h, 16).unwrap_or(0xfffd))
            }
            None => Err(self.err(ErrKind::BadUnicode, at)),
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        let start = self.i;
        self.i += 1;
        let mut out = String::new();
        let mut run = self.i;
        loop {
            match self.peek() {
                None => return Err(self.err(ErrKind::Unterminated, start)),
                Some(b'"') => {
                    out.push_str(&self.s[run..self.i]);
                    self.i += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    out.push_str(&self.s[run..self.i]);
                    let esc = self.i;
                    self.i += 1;
                    let c = match self.peek() {
                        None => return Err(self.err(ErrKind::Unterminated, start)),
                        Some(b'"') => '"',
                        Some(b'\\') => '\\',
                        Some(b'/') => '/',
                        Some(b'b') => '\u{8}',
                        Some(b'f') => '\u{c}',
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'u') => {
                            self.i += 1;
                            let mut u = self.hex4()?;
                            if (0xd800..0xdc00).contains(&u) && self.s[self.i..].starts_with("\\u") {
                                let save = self.i;
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xdc00..0xe000).contains(&lo) {
                                    u = 0x10000 + ((u - 0xd800) << 10) + (lo - 0xdc00);
                                } else {
                                    self.i = save;
                                }
                            }
                            self.i -= 1;
                            char::from_u32(u).unwrap_or('\u{fffd}')
                        }
                        Some(_) => return Err(self.err(ErrKind::BadEscape, esc)),
                    };
                    out.push(c);
                    self.i += 1;
                    run = self.i;
                }
                Some(b'\n' | b'\r') => return Err(self.err(ErrKind::Unterminated, self.i)),
                Some(c) if c < 0x20 => return Err(self.err(ErrKind::ControlChar, self.i)),
                Some(_) => self.i += 1,
            }
        }
    }

    fn digits(&mut self) -> usize {
        let a = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.i - a
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.i += 1;
                if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    return Err(self.err(ErrKind::BadNumber, start));
                }
            }
            Some(c) if c.is_ascii_digit() => {
                self.digits();
            }
            _ => return Err(self.err(ErrKind::BadNumber, start)),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return Err(self.err(ErrKind::BadNumber, start));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return Err(self.err(ErrKind::BadNumber, start));
            }
        }
        Ok(Value::Num(self.s[start..self.i].to_string()))
    }
}

/// Parses a whole JSON text (a leading BOM is allowed).
pub fn parse(s: &str) -> Result<Value, ParseError> {
    let mut p = Parser { s, b: s.as_bytes(), i: 0, depth: 0 };
    if s.starts_with('\u{feff}') {
        p.i = 3;
    }
    p.ws();
    if p.i >= s.len() {
        return Err(p.err(ErrKind::Empty, p.i));
    }
    let v = p.value()?;
    p.ws();
    if p.i < s.len() {
        return Err(p.err(ErrKind::Trailing, p.i));
    }
    Ok(v)
}

/// The byte offset of the first `\u` escape that is half of a surrogate pair, as in `"\ud800"`:
/// valid JSON, but not a character, so `parse` puts U+FFFD in its place. Any text is accepted.
pub fn lone_surrogate(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let hex = |i: usize| s.get(i..i + 4).filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit())).and_then(|h| u32::from_str_radix(h, 16).ok());
    let mut i = 0;
    while let Some(n) = b.get(i..).and_then(|r| r.iter().position(|c| *c == b'\\')) {
        let at = i + n;
        // Past the escaped character: the second backslash of `\\` starts nothing.
        i = at + 2;
        if b.get(at + 1) != Some(&b'u') {
            continue;
        }
        match hex(at + 2) {
            Some(0xd800..=0xdbff) if b.get(at + 6..at + 8) == Some(&b"\\u"[..]) && matches!(hex(at + 8), Some(0xdc00..=0xdfff)) => i = at + 12,
            Some(0xd800..=0xdfff) => return Some(at),
            _ => {}
        }
    }
    None
}

/// What a result made from a text with a `lone_surrogate` says.
fn lone_text() -> &'static str {
    t("Có mã \\uD800–\\uDFFF đứng lẻ (nửa ký tự): kết quả thay nó bằng ký tự “\u{fffd}”.")
}

/// Parses a stream of JSON values one after another: JSON Lines / NDJSON (one value per line)
/// or concatenated documents (`{…}{…}`, pretty-printed ones too). Errors carry the position in
/// the whole text.
pub fn parse_stream(s: &str) -> Result<Vec<Value>, ParseError> {
    let mut p = Parser { s, b: s.as_bytes(), i: 0, depth: 0 };
    if s.starts_with('\u{feff}') {
        p.i = 3;
    }
    let mut out = vec![];
    loop {
        p.ws();
        if p.i >= s.len() {
            break;
        }
        p.depth = 0;
        out.push(p.value()?);
    }
    if out.is_empty() {
        return Err(p.err(ErrKind::Empty, p.i));
    }
    Ok(out)
}

/// An array as JSON Lines: each item minified on its own line (with a final newline).
pub fn to_lines(v: &Value) -> Result<String, String> {
    let Value::Arr(a) = v else { return Err(crate::i18n::t("Cần một mảng để chuyển thành JSON Lines").to_string()) };
    let mut out = String::new();
    for x in a {
        write_val(&mut out, x, Indent::Min, 0);
        out.push('\n');
    }
    Ok(out)
}

/// The JSONPath of the place at byte `offset` of (possibly broken) JSON text: the key or item
/// the cursor is in, e.g. `$.books[1].title`. A key's own text counts as its value's place.
pub fn path_at(s: &str, offset: usize) -> String {
    enum Fr {
        /// The current key (None before the first key or right after a comma).
        Obj(Option<String>),
        Arr(usize),
    }
    let b = s.as_bytes();
    let end = offset.min(b.len());
    let mut stack: Vec<Fr> = vec![];
    let mut i = 0;
    while i < end {
        match b[i] {
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let j = j.min(b.len());
                // A string where a key is expected names the key.
                if let Some(Fr::Obj(k @ None)) = stack.last_mut() {
                    let raw = if s.is_char_boundary(j) { &s[i..j] } else { "" };
                    *k = Some(unescape_string(&format!("{raw}\"")).unwrap_or_else(|_| raw.trim_start_matches('"').to_string()));
                }
                i = j + 1;
                continue;
            }
            b'{' => stack.push(Fr::Obj(None)),
            b'[' => stack.push(Fr::Arr(0)),
            b'}' | b']' => {
                stack.pop();
            }
            b',' => match stack.last_mut() {
                Some(Fr::Obj(k)) => *k = None,
                Some(Fr::Arr(n)) => *n += 1,
                None => {}
            },
            _ => {}
        }
        i += 1;
    }
    let mut out = String::from("$");
    for f in &stack {
        match f {
            Fr::Obj(Some(k)) => out.push_str(&key_step(k)),
            Fr::Obj(None) => break,
            Fr::Arr(n) => {
                let _ = write!(out, "[{n}]");
            }
        }
    }
    out
}

/// The index just past the value starting at byte `i` of valid JSON text (strings, containers
/// and scalars; brackets inside strings are skipped). None when the text ends first.
fn skip_value(b: &[u8], i: usize) -> Option<usize> {
    let skip_str = |mut j: usize| -> Option<usize> {
        j += 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return Some(j + 1),
                _ => j += 1,
            }
        }
        None
    };
    match *b.get(i)? {
        b'"' => skip_str(i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = skip_str(j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r') {
                j += 1;
            }
            (j > i).then_some(j)
        }
    }
}

/// Where the node at `steps` (see `resolve`) is written in the valid JSON text `s`: the byte
/// offset of its key for an object entry, of its first char otherwise. None when the steps do
/// not fit the text (it changed).
pub fn locate(s: &str, steps: &[u32]) -> Option<usize> {
    let b = s.as_bytes();
    let ws = |mut i: usize| {
        while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        i
    };
    let mut i = ws(if s.starts_with('\u{feff}') { 3 } else { 0 });
    let mut key_at = None;
    for &step in steps {
        let open = *b.get(i)?;
        if open != b'{' && open != b'[' {
            return None;
        }
        i = ws(i + 1);
        for k in 0..=step {
            if matches!(b.get(i), None | Some(b'}' | b']')) {
                return None;
            }
            key_at = None;
            if open == b'{' {
                key_at = Some(i);
                i = ws(skip_value(b, i)?);
                if b.get(i) != Some(&b':') {
                    return None;
                }
                i = ws(i + 1);
            }
            if k == step {
                break;
            }
            i = ws(skip_value(b, i)?);
            if b.get(i) != Some(&b',') {
                return None;
            }
            i = ws(i + 1);
        }
    }
    Some(key_at.unwrap_or(i))
}

// ---------- writing ----------

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Indent {
    Two,
    Four,
    Tab,
    Min,
}

pub fn write_str(out: &mut String, s: &str) {
    out.push('"');
    let mut run = 0;
    for (i, c) in s.char_indices() {
        let esc = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{8}' => "\\b",
            '\u{c}' => "\\f",
            c if (c as u32) < 0x20 => "",
            _ => continue,
        };
        out.push_str(&s[run..i]);
        if esc.is_empty() {
            let _ = write!(out, "\\u{:04x}", c as u32);
        } else {
            out.push_str(esc);
        }
        run = i + c.len_utf8();
    }
    out.push_str(&s[run..]);
    out.push('"');
}

fn pad(out: &mut String, ind: Indent, level: usize) {
    out.push('\n');
    let unit = match ind {
        Indent::Two => "  ",
        Indent::Four => "    ",
        Indent::Tab => "\t",
        Indent::Min => "",
    };
    for _ in 0..level {
        out.push_str(unit);
    }
}

fn write_val(out: &mut String, v: &Value, ind: Indent, level: usize) {
    let pretty = ind != Indent::Min;
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Num(n) => out.push_str(n),
        Value::Str(s) => write_str(out, s),
        Value::Arr(a) if a.is_empty() => out.push_str("[]"),
        Value::Obj(o) if o.is_empty() => out.push_str("{}"),
        Value::Arr(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    pad(out, ind, level + 1);
                }
                write_val(out, x, ind, level + 1);
            }
            if pretty {
                pad(out, ind, level);
            }
            out.push(']');
        }
        Value::Obj(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    pad(out, ind, level + 1);
                }
                write_str(out, k);
                out.push_str(if pretty { ": " } else { ":" });
                write_val(out, x, ind, level + 1);
            }
            if pretty {
                pad(out, ind, level);
            }
            out.push('}');
        }
    }
}

/// The value as JSON text, pretty with the given indent or minified.
pub fn to_text(v: &Value, ind: Indent) -> String {
    let mut out = String::new();
    write_val(&mut out, v, ind, 0);
    out
}

/// Sorts every object's keys (stable, by code point), all the way down.
pub fn sort_keys(v: &mut Value) {
    match v {
        Value::Arr(a) => a.iter_mut().for_each(sort_keys),
        Value::Obj(o) => {
            o.sort_by(|a, b| a.0.cmp(&b.0));
            o.iter_mut().for_each(|(_, x)| sort_keys(x));
        }
        _ => {}
    }
}

/// The text as one JSON string literal ("a\"b\n…").
pub fn escape_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    write_str(&mut out, text);
    out
}

/// The content of a JSON string literal. Text without the surrounding quotes is accepted too.
pub fn unescape_string(text: &str) -> Result<String, ParseError> {
    let t = text.trim();
    let wrapped;
    let src = if t.starts_with('"') {
        t
    } else {
        wrapped = format!("\"{t}\"");
        &wrapped
    };
    match parse(src) {
        Ok(Value::Str(s)) => Ok(s),
        Ok(_) => Err(ParseError { kind: ErrKind::ExpectValue, offset: 0, line: 1, col: 1 }),
        Err(e) => Err(e),
    }
}

// ---------- repair ----------

/// What `repair` changed, once each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    Comments,
    Quotes,
    Keys,
    TrailingComma,
    MissingComma,
    Literals,
    Numbers,
    Closers,
    Strays,
    Escapes,
}

impl Fix {
    pub fn label(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Fix::Comments => t("bỏ chú thích"),
            Fix::Quotes => t("đổi nháy đơn / nháy cong thành nháy kép"),
            Fix::Keys => t("thêm nháy cho khoá"),
            Fix::TrailingComma => t("bỏ dấu phẩy thừa"),
            Fix::MissingComma => t("thêm dấu phẩy thiếu"),
            Fix::Literals => t("đổi True/False/None/undefined/NaN"),
            Fix::Numbers => t("sửa số (+1, .5, 5.)"),
            Fix::Closers => t("đóng ngoặc còn thiếu"),
            Fix::Strays => t("bỏ ký tự thừa"),
            Fix::Escapes => t("sửa ký tự thoát (\\x41, \\ lẻ, ký tự điều khiển)"),
        }
    }
}

/// Turns "almost JSON" (JavaScript object literals, Python dicts, JSON with comments) into
/// JSON: comments go, single and curly quotes become double quotes, bare keys get quoted,
/// trailing commas go, missing commas between values are added, True / None / undefined / NaN
/// become JSON literals, `+1` / `.5` / `5.` are fixed and unclosed brackets are closed. The
/// result is parsed and written with `ind`; what was fixed comes back too.
pub fn repair(src: &str, ind: Indent) -> Result<(String, Vec<Fix>), ParseError> {
    let cs: Vec<char> = src.trim_start_matches('\u{feff}').chars().collect();
    let mut out = String::with_capacity(src.len() + 16);
    let mut fixes: Vec<Fix> = vec![];
    fn note(f: Fix, fixes: &mut Vec<Fix>) {
        if !fixes.contains(&f) {
            fixes.push(f);
        }
    }
    // The closers still expected, innermost last.
    let mut stack: Vec<char> = vec![];
    // The last thing written ends a value (so a new value needs a comma first).
    let mut after_value = false;
    let n = cs.len();
    let next_solid = |mut j: usize| {
        while j < n && cs[j].is_whitespace() {
            j += 1;
        }
        cs.get(j).copied()
    };
    let mut i = 0;
    while i < n {
        let c = cs[i];
        // A value starting right after another one, inside a container: add the comma.
        let starts_value = matches!(c, '{' | '[' | '"' | '\'' | '“' | '”' | '‘' | '’' | '-' | '+' | '.') || c.is_alphanumeric() || c == '_' || c == '$';
        if starts_value && after_value && !stack.is_empty() {
            out.push(',');
            note(Fix::MissingComma, &mut fixes);
            after_value = false;
        }
        match c {
            _ if c.is_whitespace() => {
                // JSON only allows these four; a no-break space (text copied from a web page),
                // \v or \f between tokens becomes a plain space.
                if matches!(c, ' ' | '\t' | '\n' | '\r') {
                    out.push(c);
                } else {
                    out.push(' ');
                    note(Fix::Strays, &mut fixes);
                }
                i += 1;
            }
            '/' if cs.get(i + 1) == Some(&'/') => {
                while i < n && cs[i] != '\n' {
                    i += 1;
                }
                note(Fix::Comments, &mut fixes);
            }
            '/' if cs.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < n && !(cs[i] == '*' && cs.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i = (i + 2).min(n);
                out.push(' ');
                note(Fix::Comments, &mut fixes);
            }
            '#' => {
                while i < n && cs[i] != '\n' {
                    i += 1;
                }
                note(Fix::Comments, &mut fixes);
            }
            '"' | '\'' | '“' | '”' | '‘' | '’' => {
                let close: &[char] = match c {
                    '"' => &['"'],
                    '\'' => &['\''],
                    _ => &['”', '“', '’', '‘'],
                };
                if c != '"' {
                    note(Fix::Quotes, &mut fixes);
                }
                out.push('"');
                i += 1;
                while i < n && !close.contains(&cs[i]) {
                    match cs[i] {
                        '\\' => {
                            let hex = |from: usize, len: usize| from + len <= n && cs[from..from + len].iter().all(char::is_ascii_hexdigit);
                            match cs.get(i + 1).copied() {
                                // \' is not a JSON escape.
                                Some('\'') => {
                                    out.push('\'');
                                    i += 2;
                                }
                                Some(e @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't')) => {
                                    out.push('\\');
                                    out.push(e);
                                    i += 2;
                                }
                                Some('u') if hex(i + 2, 4) => {
                                    out.push_str("\\u");
                                    i += 2;
                                }
                                // Python / JS \x41.
                                Some('x') if hex(i + 2, 2) => {
                                    out.push_str("\\u00");
                                    out.extend(&cs[i + 2..i + 4]);
                                    i += 4;
                                    note(Fix::Escapes, &mut fixes);
                                }
                                // A line continuation (backslash at the end of a line).
                                Some('\n') => {
                                    i += 2;
                                    note(Fix::Escapes, &mut fixes);
                                }
                                Some('\r') => {
                                    i += if cs.get(i + 2) == Some(&'\n') { 3 } else { 2 };
                                    note(Fix::Escapes, &mut fixes);
                                }
                                // A lone backslash (a Windows path such as C:\data): kept as text.
                                _ => {
                                    out.push_str("\\\\");
                                    i += 1;
                                    note(Fix::Escapes, &mut fixes);
                                }
                            }
                            continue;
                        }
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        ch if (ch as u32) < 0x20 => {
                            let _ = write!(out, "\\u{:04x}", ch as u32);
                            note(Fix::Escapes, &mut fixes);
                        }
                        ch => out.push(ch),
                    }
                    i += 1;
                }
                out.push('"');
                i += 1;
                after_value = true;
            }
            '{' | '[' => {
                stack.push(if c == '{' { '}' } else { ']' });
                out.push(c);
                after_value = false;
                i += 1;
            }
            '}' | ']' => {
                if !stack.contains(&c) {
                    note(Fix::Strays, &mut fixes);
                    i += 1;
                    continue;
                }
                let solid = out.trim_end().len();
                if out[..solid].ends_with(',') {
                    out.remove(solid - 1);
                    note(Fix::TrailingComma, &mut fixes);
                }
                while let Some(top) = stack.pop() {
                    out.push(top);
                    if top == c {
                        break;
                    }
                    note(Fix::Closers, &mut fixes);
                }
                after_value = true;
                i += 1;
            }
            ',' => {
                if after_value {
                    out.push(',');
                } else {
                    note(Fix::TrailingComma, &mut fixes);
                }
                after_value = false;
                i += 1;
            }
            ':' => {
                out.push(':');
                after_value = false;
                i += 1;
            }
            _ if c.is_alphanumeric() || matches!(c, '_' | '$' | '-' | '+' | '.') => {
                let a = i;
                i += 1;
                while i < n && (cs[i].is_alphanumeric() || matches!(cs[i], '_' | '$' | '.' | '+' | '-')) {
                    // A sign only continues a number after an exponent.
                    if matches!(cs[i], '+' | '-') && !matches!(cs[i - 1], 'e' | 'E') {
                        break;
                    }
                    i += 1;
                }
                let word: String = cs[a..i].iter().collect();
                let in_obj = stack.last() == Some(&'}');
                let is_key = in_obj && next_solid(i) == Some(':');
                if is_key {
                    note(Fix::Keys, &mut fixes);
                    write_str(&mut out, &word);
                } else {
                    match word.as_str() {
                        "true" | "false" | "null" => out.push_str(&word),
                        "True" | "TRUE" => {
                            out.push_str("true");
                            note(Fix::Literals, &mut fixes);
                        }
                        "False" | "FALSE" => {
                            out.push_str("false");
                            note(Fix::Literals, &mut fixes);
                        }
                        "None" | "NULL" | "Null" | "undefined" | "NaN" | "Infinity" | "-Infinity" | "+Infinity" => {
                            out.push_str("null");
                            note(Fix::Literals, &mut fixes);
                        }
                        w => match fix_number(w) {
                            Some((num, changed)) => {
                                if changed {
                                    note(Fix::Numbers, &mut fixes);
                                }
                                out.push_str(&num);
                            }
                            // A bare word: keep it as a string.
                            None => {
                                note(Fix::Quotes, &mut fixes);
                                write_str(&mut out, w);
                            }
                        },
                    }
                }
                after_value = !is_key;
            }
            _ => {
                note(Fix::Strays, &mut fixes);
                i += 1;
            }
        }
    }
    let solid = out.trim_end().len();
    if out[..solid].ends_with(',') {
        out.truncate(solid - 1);
        note(Fix::TrailingComma, &mut fixes);
    }
    if !stack.is_empty() {
        note(Fix::Closers, &mut fixes);
        while let Some(top) = stack.pop() {
            out.push(top);
        }
    }
    let v = parse(&out)?;
    Ok((to_text(&v, ind), fixes))
}

/// A number as JSON, and whether it had to change: "+1" → "1", ".5" → "0.5", "5." → "5",
/// "0x1F" → "31". None when the word is not a number.
fn fix_number(w: &str) -> Option<(String, bool)> {
    let (neg, body) = match w.as_bytes().first() {
        Some(b'-') => (true, &w[1..]),
        Some(b'+') => (false, &w[1..]),
        _ => (false, w),
    };
    let sign = if neg { "-" } else { "" };
    // Digit separators (Python / JS `1_000_000`).
    let plain;
    let body = if body.contains('_') && body.starts_with(|c: char| c.is_ascii_digit()) {
        plain = body.replace('_', "");
        plain.as_str()
    } else {
        body
    };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        let n = u64::from_str_radix(hex, 16).ok()?;
        return Some((format!("{sign}{n}"), true));
    }
    let mut s = body.to_string();
    if s.starts_with('.') {
        s.insert(0, '0');
    }
    if s.ends_with('.') {
        s.pop();
    }
    s = s.replace(".e", "e").replace(".E", "E");
    let out = format!("{sign}{s}");
    match parse(&out) {
        Ok(Value::Num(_)) => Some((out.clone(), out != w)),
        _ => None,
    }
}

/// A short one-line preview of a value, cut near `max` chars.
pub fn preview(v: &Value, max: usize) -> String {
    let mut out = String::new();
    preview_into(&mut out, v, max);
    if out.len() > max {
        let mut cut = max;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push('…');
    }
    out
}

fn preview_into(out: &mut String, v: &Value, max: usize) {
    if out.len() > max {
        return;
    }
    match v {
        Value::Arr(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if out.len() > max {
                    return;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                preview_into(out, x, max);
            }
            out.push(']');
        }
        Value::Obj(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if out.len() > max {
                    return;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                // A huge key is cut too: the preview is built every frame.
                let mut cut = k.len().min(max);
                while !k.is_char_boundary(cut) {
                    cut -= 1;
                }
                write_str(out, &k[..cut]);
                out.push_str(": ");
                preview_into(out, x, max);
            }
            out.push('}');
        }
        Value::Str(s) if s.len() > max => {
            let mut cut = max;
            while !s.is_char_boundary(cut) {
                cut -= 1;
            }
            write_str(out, &s[..cut]);
        }
        _ => write_val(out, v, Indent::Min, 0),
    }
}

// ---------- paths ----------

fn is_ident(k: &str) -> bool {
    let mut c = k.chars();
    c.next().is_some_and(|f| f.is_alphabetic() || f == '_' || f == '$') && c.all(|x| x.is_alphanumeric() || x == '_' || x == '$')
}

/// The path step of a key: `.name`, or `['odd key']` when it is not a plain name.
pub fn key_step(k: &str) -> String {
    if is_ident(k) {
        format!(".{k}")
    } else {
        format!("['{}']", k.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// The child at each step (array index or object entry index).
pub fn resolve<'a>(root: &'a Value, steps: &[u32]) -> Option<&'a Value> {
    let mut v = root;
    for &s in steps {
        v = match v {
            Value::Arr(a) => a.get(s as usize)?,
            Value::Obj(o) => &o.get(s as usize)?.1,
            _ => return None,
        };
    }
    Some(v)
}

/// The `$.a[0].b` path of a node given by steps.
pub fn path_of(root: &Value, steps: &[u32]) -> String {
    let mut out = String::from("$");
    let mut v = root;
    for &s in steps {
        match v {
            Value::Arr(a) => {
                let _ = write!(out, "[{s}]");
                match a.get(s as usize) {
                    Some(x) => v = x,
                    None => break,
                }
            }
            Value::Obj(o) => match o.get(s as usize) {
                Some((k, x)) => {
                    out.push_str(&key_step(k));
                    v = x;
                }
                None => break,
            },
            _ => break,
        }
    }
    out
}

/// The visible rows of the tree (each the steps to its node), pre-order. `open` tells whether a
/// container shows its children; stops after `cap` rows.
pub fn flatten(root: &Value, open: &dyn Fn(&[u32]) -> bool, cap: usize) -> Vec<Box<[u32]>> {
    let mut rows = Vec::new();
    // (node, steps, next child)
    let mut stack: Vec<(&Value, Vec<u32>, usize)> = vec![(root, vec![], 0)];
    rows.push(Vec::new().into_boxed_slice());
    if !open(&[]) {
        return rows;
    }
    while let Some((v, steps, next)) = stack.last_mut() {
        let len = match v {
            Value::Arr(a) => a.len(),
            Value::Obj(o) => o.len(),
            _ => 0,
        };
        if *next >= len {
            stack.pop();
            continue;
        }
        let i = *next;
        *next += 1;
        let child = match v {
            Value::Arr(a) => &a[i],
            Value::Obj(o) => &o[i].1,
            _ => unreachable!(),
        };
        let mut s = steps.clone();
        s.push(i as u32);
        if rows.len() >= cap {
            break;
        }
        rows.push(s.clone().into_boxed_slice());
        let container = matches!(child, Value::Arr(a) if !a.is_empty()) || matches!(child, Value::Obj(o) if !o.is_empty());
        if container && open(&s) {
            stack.push((child, s, 0));
        }
    }
    rows
}

/// Whether `hay` contains `needle_lower` (already lower-cased), ignoring case.
fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if needle_lower.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle_lower.as_bytes());
        return n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    hay.to_lowercase().contains(needle_lower)
}

/// The most nodes "search in tree" lists.
pub const SEARCH_CAP: usize = 10_000;

/// Nodes whose key or scalar value contains `needle` (case-insensitive; strings by their text,
/// numbers as written, `true` / `false` / `null`), in document order, at most `cap`; true when
/// the list stopped at the cap.
pub fn search(root: &Value, needle: &str, cap: usize) -> (Vec<Vec<u32>>, bool) {
    let n = needle.trim().to_lowercase();
    let mut out = Vec::new();
    if n.is_empty() {
        return (out, false);
    }
    let scalar_hit = |v: &Value| match v {
        Value::Str(s) => contains_ci(s, &n),
        Value::Num(s) => contains_ci(s, &n),
        Value::Bool(b) => contains_ci(if *b { "true" } else { "false" }, &n),
        Value::Null => contains_ci("null", &n),
        _ => false,
    };
    if scalar_hit(root) {
        out.push(Vec::new());
    }
    // (container, its steps, next child)
    let mut stack: Vec<(&Value, Vec<u32>, usize)> = vec![(root, Vec::new(), 0)];
    while let Some((v, steps, next)) = stack.last_mut() {
        let (child, key) = match v {
            Value::Arr(a) if *next < a.len() => (&a[*next], None),
            Value::Obj(o) if *next < o.len() => (&o[*next].1, Some(o[*next].0.as_str())),
            _ => {
                stack.pop();
                continue;
            }
        };
        let mut s = steps.clone();
        s.push(*next as u32);
        *next += 1;
        if key.is_some_and(|k| contains_ci(k, &n)) || scalar_hit(child) {
            if out.len() >= cap {
                return (out, true);
            }
            out.push(s.clone());
        }
        if matches!(child, Value::Arr(_) | Value::Obj(_)) {
            stack.push((child, s, 0));
        }
    }
    (out, false)
}

/// The length in bytes of the longest line of `s`.
pub fn longest_line(s: &str) -> usize {
    s.split('\n').map(str::len).max().unwrap_or(0)
}

/// How a path is written for copying.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathStyle {
    /// `$.books[0].title`
    JsonPath,
    /// `data.books[0]["odd key"]`
    Js,
    /// `data["books"][0]["title"]`
    Python,
}

/// The path of a node in the given style; `base` names the root variable (JS, Python).
pub fn path_styled(root: &Value, steps: &[u32], style: PathStyle, base: &str) -> String {
    if style == PathStyle::JsonPath {
        return path_of(root, steps);
    }
    let mut out = String::from(base);
    let mut v = root;
    for &s in steps {
        match v {
            Value::Arr(a) => {
                let _ = write!(out, "[{s}]");
                match a.get(s as usize) {
                    Some(x) => v = x,
                    None => break,
                }
            }
            Value::Obj(o) => match o.get(s as usize) {
                Some((k, x)) => {
                    if style == PathStyle::Js && is_ts_ident(k) {
                        let _ = write!(out, ".{k}");
                    } else {
                        out.push('[');
                        write_str(&mut out, k);
                        out.push(']');
                    }
                    v = x;
                }
                None => break,
            },
            _ => break,
        }
    }
    out
}

// ---------- diff ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// Only in the second document.
    Added,
    /// Only in the first.
    Removed,
    /// Same kind of value, different content.
    Changed,
    /// A different kind of value (e.g. string → number).
    Type,
}

/// One difference: the path (JSONPath style), previews of both sides and the steps of the
/// deepest node of the first document on the path (for showing it in the tree).
#[derive(Clone, Debug, PartialEq)]
pub struct DiffItem {
    pub kind: DiffKind,
    pub path: String,
    pub left: Option<String>,
    pub right: Option<String>,
    pub steps: Vec<u32>,
}

/// A decimal number written as text, exactly: its sign, its significant digits (no leading or
/// trailing zeros; empty for zero) and the power of ten they are multiplied by. Accepts JSON
/// numbers and the looser `+1`, `.5`, `5.`; None for anything else.
pub fn num_parts(s: &str) -> Option<(bool, String, i64)> {
    let s = s.trim();
    let (neg, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(i) => {
            let e = &body[i + 1..];
            let digits = e.trim_start_matches(['+', '-']);
            if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) || e.len() - digits.len() > 1 {
                return None;
            }
            // A huge exponent is clamped: still far beyond any digit count.
            let v: i64 = digits.parse().unwrap_or(i64::MAX / 4).min(i64::MAX / 4);
            (&body[..i], if e.starts_with('-') { -v } else { v })
        }
        None => (body, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if int.is_empty() && frac.is_empty() || !int.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let all = format!("{int}{frac}");
    let mut exp = exp - frac.len() as i64;
    let lead = all.trim_start_matches('0');
    let digits = lead.trim_end_matches('0');
    exp += (lead.len() - digits.len()) as i64;
    if digits.is_empty() {
        return Some((false, String::new(), 0));
    }
    Some((neg, digits.to_string(), exp))
}

/// Compares two numbers written as text exactly (no f64 rounding: 12345678901234567890 and
/// 12345678901234567891 differ; 1, 1.0 and 1e0 are equal). None when one is not a number.
pub fn num_cmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (na, da, ea) = num_parts(a)?;
    let (nb, db, eb) = num_parts(b)?;
    // -1 / 0 / 1 for negative, zero, positive.
    let sign = |neg: bool, d: &str| if d.is_empty() { 0 } else if neg { -1 } else { 1 };
    let (sa, sb) = (sign(na, &da), sign(nb, &db));
    if sa != sb || sa == 0 {
        return Some(sa.cmp(&sb));
    }
    // Magnitudes: first by the position of the leading digit, then digit by digit.
    let mag = (da.len() as i64 + ea).cmp(&(db.len() as i64 + eb)).then_with(|| da.as_bytes().cmp(db.as_bytes()));
    Some(if sa < 0 { mag.reverse() } else { mag })
}

/// Whether `a` is a whole multiple of `b`, both written as text, worked out on their digits: in f64
/// 111856.93 / 0.01 is not whole. None when one is not a number, `b` is 0 or has over 37 digits.
fn is_multiple(a: &str, b: &str) -> Option<bool> {
    let (_, da, ea) = num_parts(a)?;
    let (_, db, eb) = num_parts(b)?;
    if db.is_empty() || db.len() > 37 {
        return None;
    }
    if da.is_empty() {
        return Some(true);
    }
    // The digits of `a` do not end in 0, so nothing makes up for a finer last place than `b`'s.
    if ea < eb {
        return Some(false);
    }
    let m: u128 = db.parse().ok()?;
    let mut rem = da.bytes().fold(0u128, |r, c| (r * 10 + (c - b'0') as u128) % m);
    // m has fewer than 128 factors 2 or 5: more zeros than that change nothing.
    for _ in 0..(ea - eb).min(128) {
        rem = rem * 10 % m;
    }
    Some(rem == 0)
}

/// Whether a number written as text is a whole number (`1.0`, `1e3`, `12345678901234567890`).
fn is_integer(s: &str) -> bool {
    num_parts(s).is_some_and(|(_, d, e)| d.is_empty() || e >= 0)
}

fn same_scalar(a: &Value, b: &Value) -> bool {
    match (a, b) {
        // 1, 1.0 and 1e0 are the same number; big integers are compared digit by digit.
        (Value::Num(x), Value::Num(y)) => x == y || num_cmp(x, y).is_some_and(|o| o.is_eq()),
        _ => a == b,
    }
}

fn kind_of(v: &Value) -> u8 {
    match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Num(_) => 2,
        Value::Str(_) => 3,
        Value::Arr(_) => 4,
        Value::Obj(_) => 5,
    }
}

struct Differ {
    items: Vec<DiffItem>,
    /// Added, removed, changed (type changes included).
    counts: (usize, usize, usize),
    cap: usize,
    /// Arrays are compared as bags of items.
    unordered: bool,
}

impl Differ {
    fn push(&mut self, kind: DiffKind, path: &str, steps: &[u32], l: Option<&Value>, r: Option<&Value>) {
        match kind {
            DiffKind::Added => self.counts.0 += 1,
            DiffKind::Removed => self.counts.1 += 1,
            _ => self.counts.2 += 1,
        }
        if self.items.len() < self.cap {
            self.items.push(DiffItem { kind, path: path.to_string(), left: l.map(|v| preview(v, 120)), right: r.map(|v| preview(v, 120)), steps: steps.to_vec() });
        }
    }

    fn walk(&mut self, a: &Value, b: &Value, path: &mut String, steps: &mut Vec<u32>) {
        match (a, b) {
            (Value::Obj(x), Value::Obj(y)) => {
                // The first entry of a repeated key is the one compared.
                let mut ym: std::collections::HashMap<&str, &Value> = std::collections::HashMap::with_capacity(y.len());
                for (k, v) in y.iter().rev() {
                    ym.insert(k, v);
                }
                let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(x.len());
                for (i, (k, va)) in x.iter().enumerate() {
                    if !seen.insert(k) {
                        continue;
                    }
                    let len = path.len();
                    path.push_str(&key_step(k));
                    steps.push(i as u32);
                    match ym.get(k.as_str()) {
                        Some(vb) => self.walk(va, vb, path, steps),
                        None => self.push(DiffKind::Removed, path, steps, Some(va), None),
                    }
                    steps.pop();
                    path.truncate(len);
                }
                let mut seen_y: std::collections::HashSet<&str> = std::collections::HashSet::with_capacity(y.len());
                for (k, vb) in y.iter() {
                    if !seen_y.insert(k) || seen.contains(k.as_str()) {
                        continue;
                    }
                    let len = path.len();
                    path.push_str(&key_step(k));
                    self.push(DiffKind::Added, path, steps, None, Some(vb));
                    path.truncate(len);
                }
            }
            (Value::Arr(x), Value::Arr(y)) if self.unordered => {
                // Items are matched by content wherever they are; what is left unmatched on
                // both sides is paired in order (to show what changed inside), the rest is
                // added or removed.
                let mut pool: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
                for (j, v) in y.iter().enumerate().rev() {
                    pool.entry(canon(v, true)).or_default().push(j);
                }
                let mut left = vec![];
                for (i, v) in x.iter().enumerate() {
                    match pool.get_mut(&canon(v, true)).and_then(|js| js.pop()) {
                        Some(_) => {}
                        None => left.push(i),
                    }
                }
                let mut right: Vec<usize> = pool.into_values().flatten().collect();
                right.sort_unstable();
                for (n, &i) in left.iter().enumerate() {
                    let len = path.len();
                    let _ = write!(path, "[{i}]");
                    steps.push(i as u32);
                    match right.get(n) {
                        Some(&j) => self.walk(&x[i], &y[j], path, steps),
                        None => self.push(DiffKind::Removed, path, steps, Some(&x[i]), None),
                    }
                    steps.pop();
                    path.truncate(len);
                }
                for &j in right.iter().skip(left.len()) {
                    let len = path.len();
                    let _ = write!(path, "[{j}]");
                    self.push(DiffKind::Added, path, steps, None, Some(&y[j]));
                    path.truncate(len);
                }
            }
            (Value::Arr(x), Value::Arr(y)) => {
                for i in 0..x.len().max(y.len()) {
                    let len = path.len();
                    let _ = write!(path, "[{i}]");
                    match (x.get(i), y.get(i)) {
                        (Some(va), Some(vb)) => {
                            steps.push(i as u32);
                            self.walk(va, vb, path, steps);
                            steps.pop();
                        }
                        (Some(va), None) => {
                            steps.push(i as u32);
                            self.push(DiffKind::Removed, path, steps, Some(va), None);
                            steps.pop();
                        }
                        (None, Some(vb)) => self.push(DiffKind::Added, path, steps, None, Some(vb)),
                        (None, None) => {}
                    }
                    path.truncate(len);
                }
            }
            _ if kind_of(a) != kind_of(b) => self.push(DiffKind::Type, path, steps, Some(a), Some(b)),
            _ if !same_scalar(a, b) => self.push(DiffKind::Changed, path, steps, Some(a), Some(b)),
            _ => {}
        }
    }
}

/// The differences from `a` to `b`: objects are compared key by key (order does not matter),
/// arrays index by index. The first `cap` items and the number of differences of each kind
/// (added, removed, changed).
pub fn diff(a: &Value, b: &Value, cap: usize) -> (Vec<DiffItem>, (usize, usize, usize)) {
    diff_with(a, b, cap, false)
}

/// `diff`, optionally ignoring the order of array items (`unordered`): `[1,2]` and `[2,1]` are
/// then the same, and an item is only reported when no equal item is on the other side.
pub fn diff_with(a: &Value, b: &Value, cap: usize, unordered: bool) -> (Vec<DiffItem>, (usize, usize, usize)) {
    let mut d = Differ { items: vec![], counts: (0, 0, 0), cap, unordered };
    d.walk(a, b, &mut String::from("$"), &mut vec![]);
    (d.items, d.counts)
}

/// A text that is the same for equal values: keys sorted (first of a repeated key kept),
/// numbers by value; with `unordered`, array items sorted too.
fn canon(v: &Value, unordered: bool) -> String {
    fn walk(v: &Value, unordered: bool, out: &mut String) {
        match v {
            Value::Num(n) => match num_parts(n) {
                Some((neg, d, e)) => {
                    let _ = write!(out, "{}{}e{}", if neg { "-" } else { "" }, if d.is_empty() { "0" } else { &d }, e);
                }
                None => out.push_str(n),
            },
            Value::Arr(a) => {
                let mut items: Vec<String> = a
                    .iter()
                    .map(|x| {
                        let mut s = String::new();
                        walk(x, unordered, &mut s);
                        s
                    })
                    .collect();
                if unordered {
                    items.sort_unstable();
                }
                out.push('[');
                out.push_str(&items.join(","));
                out.push(']');
            }
            Value::Obj(o) => {
                let mut seen = std::collections::HashSet::new();
                let mut fields: Vec<&(String, Value)> = o.iter().filter(|(k, _)| seen.insert(k.as_str())).collect();
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                out.push('{');
                for (i, (k, x)) in fields.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_str(out, k);
                    out.push(':');
                    walk(x, unordered, out);
                }
                out.push('}');
            }
            _ => write_val(out, v, Indent::Min, 0),
        }
    }
    let mut out = String::new();
    walk(v, unordered, &mut out);
    out
}

/// A plain-text report, one difference per line: "+ path: new", "- path: old",
/// "~ path: old → new".
pub fn diff_report<'a>(items: impl Iterator<Item = &'a DiffItem>) -> String {
    let mut out = String::new();
    for d in items {
        let sign = match d.kind {
            DiffKind::Added => '+',
            DiffKind::Removed => '-',
            DiffKind::Changed | DiffKind::Type => '~',
        };
        let _ = match (&d.left, &d.right) {
            (Some(l), Some(r)) => writeln!(out, "{sign} {}: {l} → {r}", d.path),
            (Some(v), None) | (None, Some(v)) => writeln!(out, "{sign} {}: {v}", d.path),
            (None, None) => writeln!(out, "{sign} {}", d.path),
        };
    }
    out
}

// ---------- flatten / unflatten keys ----------

/// `{"a": {"b": [1, 2]}}` → `{"a.b.0": 1, "a.b.1": 2}`. Empty objects and arrays stay as
/// leaves so they survive the round trip; a scalar root is returned as it is.
pub fn flatten_keys(v: &Value) -> Value {
    fn walk(prefix: &mut String, v: &Value, out: &mut Vec<(String, Value)>) {
        let step = |prefix: &mut String, k: &str, x: &Value, out: &mut Vec<(String, Value)>| {
            let len = prefix.len();
            if len > 0 {
                prefix.push('.');
            }
            prefix.push_str(k);
            walk(prefix, x, out);
            prefix.truncate(len);
        };
        match v {
            Value::Obj(m) if !m.is_empty() => {
                for (k, x) in m {
                    step(prefix, k, x, out);
                }
            }
            Value::Arr(a) if !a.is_empty() => {
                for (i, x) in a.iter().enumerate() {
                    step(prefix, &i.to_string(), x, out);
                }
            }
            _ => out.push((prefix.clone(), v.clone())),
        }
    }
    match v {
        Value::Obj(m) if !m.is_empty() => {}
        Value::Arr(a) if !a.is_empty() => {}
        _ => return v.clone(),
    }
    let mut out = Vec::new();
    walk(&mut String::new(), v, &mut out);
    Value::Obj(out)
}

/// The reverse of `flatten_keys`: an object with dotted keys becomes nested objects; an object
/// whose keys are exactly 0..n becomes an array. Errors when a key is both a value and a parent
/// ("a" and "a.b") or repeats.
pub fn unflatten_keys(v: &Value) -> Result<Value, String> {
    #[derive(Default)]
    struct Node {
        leaf: Option<Value>,
        kids: Vec<(String, Node)>,
        idx: std::collections::HashMap<String, usize>,
    }
    fn finish(n: Node) -> Value {
        if let Some(v) = n.leaf {
            return v;
        }
        let k = n.kids.len();
        let mut slots: Vec<Option<Value>> = (0..k).map(|_| None).collect();
        let mut is_arr = k > 0;
        for (key, _) in &n.kids {
            let ok = !(key.len() > 1 && key.starts_with('0')) && key.bytes().all(|b| b.is_ascii_digit()) && !key.is_empty();
            match key.parse::<usize>() {
                Ok(i) if ok && i < k && slots[i].is_none() => slots[i] = Some(Value::Null),
                _ => {
                    is_arr = false;
                    break;
                }
            }
        }
        if is_arr {
            let mut slots: Vec<Option<Value>> = (0..k).map(|_| None).collect();
            for (key, kid) in n.kids {
                let i: usize = key.parse().unwrap_or(0);
                slots[i] = Some(finish(kid));
            }
            return Value::Arr(slots.into_iter().map(|s| s.unwrap_or(Value::Null)).collect());
        }
        Value::Obj(n.kids.into_iter().map(|(k, kid)| (k, finish(kid))).collect())
    }
    let Value::Obj(m) = v else { return Err(t("Cần một đối tượng có khoá dạng a.b.c").to_string()) };
    let mut root = Node::default();
    for (key, val) in m {
        let mut n = &mut root;
        let parts: Vec<&str> = key.split('.').collect();
        for (pi, part) in parts.iter().enumerate() {
            if n.leaf.is_some() {
                return Err(tf(format!("Khoá “{}” xung đột với một giá trị đã có", key)));
            }
            let i = match n.idx.get(*part) {
                Some(i) => *i,
                None => {
                    n.kids.push((part.to_string(), Node::default()));
                    n.idx.insert(part.to_string(), n.kids.len() - 1);
                    n.kids.len() - 1
                }
            };
            n = &mut n.kids[i].1;
            if pi + 1 == parts.len() && (n.leaf.is_some() || !n.kids.is_empty()) {
                return Err(tf(format!("Khoá “{}” xung đột với một giá trị đã có", key)));
            }
        }
        n.leaf = Some(val.clone());
    }
    Ok(finish(root))
}

// ---------- sort arrays ----------

fn num_val(s: &str) -> f64 {
    s.parse::<f64>().unwrap_or(f64::NAN)
}

/// The value at a dotted path inside `v` ("author.name", "tags.0").
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    let mut cur = v;
    for part in key.split('.') {
        cur = match cur {
            Value::Obj(m) => &m.iter().find(|(k, _)| k == part)?.1,
            Value::Arr(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Order for sorting: null < booleans < numbers < strings < arrays < objects; numbers by value,
/// strings case-insensitively first.
fn cmp_val(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let ka = kind_of(a);
    let kb = kind_of(b);
    if ka != kb {
        return ka.cmp(&kb);
    }
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Num(x), Value::Num(y)) => num_cmp(x, y).or_else(|| num_val(x).partial_cmp(&num_val(y))).unwrap_or(Ordering::Equal),
        (Value::Str(x), Value::Str(y)) => x.to_lowercase().cmp(&y.to_lowercase()).then_with(|| x.cmp(y)),
        (Value::Arr(x), Value::Arr(y)) => x.len().cmp(&y.len()),
        (Value::Obj(x), Value::Obj(y)) => x.len().cmp(&y.len()),
        _ => Ordering::Equal,
    }
}

/// Sorts arrays in place (stable), at every depth. With a key: the arrays whose items are all
/// objects, by the value at that dotted key (items without it go last). Without one: the arrays
/// of plain values (no objects or arrays). Returns how many arrays were sorted.
pub fn sort_arrays(v: &mut Value, key: &str, desc: bool) -> usize {
    let key = key.trim();
    let mut n = 0;
    match v {
        Value::Obj(m) => {
            for (_, x) in m.iter_mut() {
                n += sort_arrays(x, key, desc);
            }
        }
        Value::Arr(a) => {
            for x in a.iter_mut() {
                n += sort_arrays(x, key, desc);
            }
            if key.is_empty() {
                if !a.is_empty() && a.iter().all(|x| !matches!(x, Value::Arr(_) | Value::Obj(_))) {
                    a.sort_by(|x, y| if desc { cmp_val(y, x) } else { cmp_val(x, y) });
                    n += 1;
                }
            } else if !a.is_empty() && a.iter().all(|x| matches!(x, Value::Obj(_))) && a.iter().any(|x| field(x, key).is_some()) {
                a.sort_by(|x, y| match (field(x, key), field(y, key)) {
                    (Some(p), Some(q)) => {
                        if desc {
                            cmp_val(q, p)
                        } else {
                            cmp_val(p, q)
                        }
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                });
                n += 1;
            }
        }
        _ => {}
    }
    n
}

// ---------- JSON Schema validation (a practical subset) ----------

/// One place where the document breaks the schema: its path, the steps to it (for the tree)
/// and why.
#[derive(Clone, Debug, PartialEq)]
pub struct SchemaErr {
    pub path: String,
    pub steps: Vec<u32>,
    pub msg: String,
}

fn sget<'a>(s: &'a Value, k: &str) -> Option<&'a Value> {
    match s {
        Value::Obj(m) => m.iter().find(|(x, _)| x == k).map(|x| &x.1),
        _ => None,
    }
}

fn snum(s: &Value, k: &str) -> Option<f64> {
    match sget(s, k) {
        Some(Value::Num(n)) => n.parse().ok(),
        _ => None,
    }
}

/// A numeric keyword as written, for exact comparisons (`num_cmp`): f64 would call
/// 9007199254740993 equal to a maximum of 9007199254740992.
fn snum_text<'a>(s: &'a Value, k: &str) -> Option<&'a str> {
    match sget(s, k) {
        Some(Value::Num(n)) => Some(n.as_str()),
        _ => None,
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Num(n) => {
            if is_integer(n) {
                "integer"
            } else {
                "number"
            }
        }
        Value::Str(_) => "string",
        Value::Arr(_) => "array",
        Value::Obj(_) => "object",
    }
}

fn type_ok(v: &Value, want: &str) -> bool {
    let have = type_name(v);
    have == want || (want == "number" && have == "integer")
}

/// Same value for `enum` / `const` / `uniqueItems`: numbers by value, objects ignoring key order.
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Num(_), Value::Num(_)) => same_scalar(a, b),
        (Value::Arr(x), Value::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q)),
        // By canonical text: a repeated key cannot make {"a":1,"a":1} equal {"a":1,"b":2}.
        (Value::Obj(_), Value::Obj(_)) => canon(a, false) == canon(b, false),
        _ => a == b,
    }
}

struct Checker<'a> {
    root: &'a Value,
    out: Vec<SchemaErr>,
    total: usize,
    cap: usize,
    /// Compiled `pattern`s, by their text (None when it does not compile).
    res: std::collections::HashMap<String, Option<regex::Regex>>,
}

impl<'a> Checker<'a> {
    fn push(&mut self, path: &str, steps: &[u32], msg: String) {
        self.total += 1;
        if self.out.len() < self.cap {
            self.out.push(SchemaErr { path: path.to_string(), steps: steps.to_vec(), msg });
        }
    }

    /// A local `$ref` ("#", "#/$defs/x", "#/definitions/x", JSON-pointer escapes).
    fn deref(&self, r: &str) -> Option<&'a Value> {
        let p = r.strip_prefix('#')?;
        let mut cur = self.root;
        for part in p.split('/').skip(1) {
            let part = part.replace("~1", "/").replace("~0", "~");
            cur = match cur {
                Value::Obj(m) => &m.iter().find(|(k, _)| *k == part)?.1,
                Value::Arr(a) => a.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    /// The number of errors `v` gives against `s` (for anyOf / oneOf / not), without keeping them.
    fn count(&mut self, v: &Value, s: &'a Value, depth: usize, hops: usize) -> usize {
        let (out, total, cap) = (std::mem::take(&mut self.out), self.total, self.cap);
        self.cap = 0;
        self.check(v, s, &mut String::new(), &mut Vec::new(), depth, hops);
        let n = self.total - total;
        self.out = out;
        self.total = total;
        self.cap = cap;
        n
    }

    /// `depth` counts every nested check (bounds the stack); `hops` only those on the same value
    /// ($ref, allOf, anyOf…), reset when a child of the value is checked. A recursive schema
    /// (`{"properties": {"c": {"$ref": "#"}}}`) thus checks a deep document, while a `$ref`
    /// loop that never moves into the document stops quickly (and anyOf over it cannot branch
    /// for long).
    fn check(&mut self, v: &Value, s: &'a Value, path: &mut String, steps: &mut Vec<u32>, depth: usize, hops: usize) {
        if depth > 1200 || hops > 16 {
            self.push(path, steps, t("Schema lồng quá sâu (vòng lặp $ref?)").to_string());
            return;
        }
        match s {
            Value::Bool(true) => return,
            Value::Bool(false) => return self.push(path, steps, t("Schema là false: không giá trị nào hợp lệ").to_string()),
            Value::Obj(_) => {}
            _ => return,
        }
        if let Some(Value::Str(r)) = sget(s, "$ref") {
            match self.deref(r) {
                Some(target) => self.check(v, target, path, steps, depth + 1, hops + 1),
                None => self.push(path, steps, tf(format!("Không tìm thấy $ref “{}” (chỉ hỗ trợ tham chiếu trong cùng schema)", r))),
            }
        }
        // type
        if let Some(ty) = sget(s, "type") {
            let wants: Vec<&str> = match ty {
                Value::Str(x) => vec![x.as_str()],
                Value::Arr(a) => a.iter().filter_map(|x| if let Value::Str(x) = x { Some(x.as_str()) } else { None }).collect(),
                _ => vec![],
            };
            if !wants.is_empty() && !wants.iter().any(|w| type_ok(v, w)) {
                return self.push(path, steps, tf(format!("Sai kiểu: cần {}, đang là {}", wants.join(" | "), type_name(v))));
            }
        }
        if let Some(Value::Arr(opts)) = sget(s, "enum") {
            if !opts.iter().any(|o| json_eq(o, v)) {
                let list: Vec<String> = opts.iter().take(8).map(|o| preview(o, 30)).collect();
                self.push(path, steps, tf(format!("Không thuộc enum: {}", list.join(", "))));
            }
        }
        if let Some(c) = sget(s, "const") {
            if !json_eq(c, v) {
                self.push(path, steps, tf(format!("Phải bằng {}", preview(c, 40))));
            }
        }
        match v {
            Value::Num(n) => {
                let x = num_val(n);
                let limit = |k: &str, bad: fn(std::cmp::Ordering) -> bool| snum_text(s, k).filter(|l| num_cmp(n, l).is_some_and(bad));
                if let Some(lim) = limit("minimum", std::cmp::Ordering::is_lt) {
                    self.push(path, steps, tf(format!("{} nhỏ hơn minimum {}", n, lim)));
                }
                if let Some(lim) = limit("maximum", std::cmp::Ordering::is_gt) {
                    self.push(path, steps, tf(format!("{} lớn hơn maximum {}", n, lim)));
                }
                if let Some(lim) = limit("exclusiveMinimum", std::cmp::Ordering::is_le) {
                    self.push(path, steps, tf(format!("{} phải lớn hơn {}", n, lim)));
                }
                if let Some(lim) = limit("exclusiveMaximum", std::cmp::Ordering::is_ge) {
                    self.push(path, steps, tf(format!("{} phải nhỏ hơn {}", n, lim)));
                }
                if let Some(d) = snum(s, "multipleOf").filter(|d| *d > 0.0) {
                    let ok = snum_text(s, "multipleOf").and_then(|d| is_multiple(n, d)).unwrap_or_else(|| {
                        let q = x / d;
                        (q - q.round()).abs() <= 1e-9f64.max(q.abs() * 4.0 * f64::EPSILON)
                    });
                    if !ok {
                        self.push(path, steps, tf(format!("{} không chia hết cho {}", n, d)));
                    }
                }
            }
            Value::Str(st) => {
                let len = st.chars().count() as f64;
                if let Some(lim) = snum(s, "minLength").filter(|l| len < *l) {
                    self.push(path, steps, tf(format!("Chuỗi dài {} ký tự, cần ít nhất {}", len, lim)));
                }
                if let Some(lim) = snum(s, "maxLength").filter(|l| len > *l) {
                    self.push(path, steps, tf(format!("Chuỗi dài {} ký tự, tối đa {}", len, lim)));
                }
                if let Some(Value::Str(pat)) = sget(s, "pattern") {
                    let re = self.res.entry(pat.clone()).or_insert_with(|| regex::Regex::new(pat).ok()).clone();
                    match re {
                        Some(re) if !re.is_match(st) => self.push(path, steps, tf(format!("Không khớp pattern {}", pat))),
                        Some(_) => {}
                        None => self.push(path, steps, tf(format!("pattern không hợp lệ (cú pháp regex của Rust): {}", pat))),
                    }
                }
            }
            Value::Arr(a) => {
                let len = a.len() as f64;
                if let Some(lim) = snum(s, "minItems").filter(|l| len < *l) {
                    self.push(path, steps, tf(format!("Mảng có {} phần tử, cần ít nhất {}", len, lim)));
                }
                if let Some(lim) = snum(s, "maxItems").filter(|l| len > *l) {
                    self.push(path, steps, tf(format!("Mảng có {} phần tử, tối đa {}", len, lim)));
                }
                if matches!(sget(s, "uniqueItems"), Some(Value::Bool(true))) {
                    // By canonical text (keys sorted, numbers by value): linear, not pairwise,
                    // so a 100 000-item array is checked in moments.
                    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::with_capacity(a.len());
                    for (i, x) in a.iter().enumerate() {
                        if let Some(j) = seen.insert(canon(x, false), i) {
                            self.push(path, steps, tf(format!("Phần tử [{}] trùng với [{}] (uniqueItems)", i, j)));
                            break;
                        }
                    }
                }
                // prefixItems (2020-12) or items as an array (older drafts) for the first items.
                let prefix: &[Value] = match (sget(s, "prefixItems"), sget(s, "items")) {
                    (Some(Value::Arr(p)), _) => p,
                    (_, Some(Value::Arr(p))) => p,
                    _ => &[],
                };
                let rest = match sget(s, "items") {
                    Some(x @ (Value::Obj(_) | Value::Bool(_))) => Some(x),
                    _ => match sget(s, "additionalItems") {
                        Some(x @ (Value::Obj(_) | Value::Bool(_))) if !prefix.is_empty() => Some(x),
                        _ => None,
                    },
                };
                for (i, x) in a.iter().enumerate() {
                    let sub = if i < prefix.len() { Some(&prefix[i]) } else { rest };
                    if let Some(sub) = sub {
                        let len = path.len();
                        let _ = write!(path, "[{i}]");
                        steps.push(i as u32);
                        self.check(x, sub, path, steps, depth + 1, 0);
                        steps.pop();
                        path.truncate(len);
                    }
                }
                if let Some(c) = sget(s, "contains") {
                    if !a.iter().any(|x| self.count(x, c, depth + 1, 0) == 0) {
                        self.push(path, steps, t("Không phần tử nào thoả “contains”").to_string());
                    }
                }
            }
            Value::Obj(o) => {
                let len = o.len() as f64;
                if let Some(lim) = snum(s, "minProperties").filter(|l| len < *l) {
                    self.push(path, steps, tf(format!("Có {} khoá, cần ít nhất {}", len, lim)));
                }
                if let Some(lim) = snum(s, "maxProperties").filter(|l| len > *l) {
                    self.push(path, steps, tf(format!("Có {} khoá, tối đa {}", len, lim)));
                }
                if let Some(Value::Arr(req)) = sget(s, "required") {
                    // Sets and maps for big objects: scanning took half a minute with 100 000 keys.
                    let have: Option<std::collections::HashSet<&str>> = (req.len() > 32 && o.len() > 32).then(|| o.iter().map(|e| e.0.as_str()).collect());
                    for r in req {
                        if let Value::Str(k) = r {
                            if !have.as_ref().map_or_else(|| o.iter().any(|(x, _)| x == k), |h| h.contains(k.as_str())) {
                                self.push(path, steps, tf(format!("Thiếu khoá bắt buộc “{}”", k)));
                            }
                        }
                    }
                }
                let props = match sget(s, "properties") {
                    Some(Value::Obj(p)) => p.as_slice(),
                    _ => &[],
                };
                let pats: Vec<(&String, &'a Value)> = match sget(s, "patternProperties") {
                    Some(Value::Obj(p)) => p.iter().map(|(k, v)| (k, v)).collect(),
                    _ => vec![],
                };
                let extra = sget(s, "additionalProperties");
                // Reversed: the first of two equal keys counts.
                let by_key: Option<std::collections::HashMap<&str, &'a Value>> = (props.len() > 32 && o.len() > 32).then(|| props.iter().rev().map(|(k, v)| (k.as_str(), v)).collect());
                for (i, (k, x)) in o.iter().enumerate() {
                    let len = path.len();
                    path.push_str(&key_step(k));
                    steps.push(i as u32);
                    let mut known = false;
                    if let Some(sub) = by_key.as_ref().map_or_else(|| props.iter().find(|(pk, _)| pk == k).map(|e| &e.1), |m| m.get(k.as_str()).copied()) {
                        known = true;
                        self.check(x, sub, path, steps, depth + 1, 0);
                    }
                    for (pat, sub) in &pats {
                        let re = self.res.entry((*pat).clone()).or_insert_with(|| regex::Regex::new(pat).ok()).clone();
                        if re.is_some_and(|re| re.is_match(k)) {
                            known = true;
                            self.check(x, sub, path, steps, depth + 1, 0);
                        }
                    }
                    if !known {
                        match extra {
                            Some(Value::Bool(false)) => self.push(path, steps, tf(format!("Khoá “{}” không được phép (additionalProperties: false)", k))),
                            Some(sub @ Value::Obj(_)) => self.check(x, sub, path, steps, depth + 1, 0),
                            _ => {}
                        }
                    }
                    steps.pop();
                    path.truncate(len);
                }
            }
            _ => {}
        }
        // Combinators.
        if let Some(Value::Arr(all)) = sget(s, "allOf") {
            for sub in all {
                self.check(v, sub, path, steps, depth + 1, hops + 1);
            }
        }
        if let Some(Value::Arr(any)) = sget(s, "anyOf") {
            if !any.is_empty() && !any.iter().any(|sub| self.count(v, sub, depth + 1, hops + 1) == 0) {
                self.push(path, steps, tf(format!("Không khớp schema nào trong anyOf ({} lựa chọn)", any.len())));
            }
        }
        if let Some(Value::Arr(one)) = sget(s, "oneOf") {
            let ok = one.iter().filter(|sub| self.count(v, sub, depth + 1, hops + 1) == 0).count();
            if ok != 1 {
                self.push(path, steps, tf(format!("Khớp {} schema trong oneOf, cần đúng 1", ok)));
            }
        }
        if let Some(sub) = sget(s, "not") {
            if self.count(v, sub, depth + 1, hops + 1) == 0 {
                self.push(path, steps, t("Khớp schema trong “not”").to_string());
            }
        }
    }
}

/// Validates `doc` against `schema` (JSON Schema, a practical subset: type, enum, const,
/// properties, required, additionalProperties, patternProperties, items / prefixItems,
/// min/max(Length|Items|Properties), minimum / maximum / exclusive*, multipleOf, pattern,
/// uniqueItems, contains, allOf / anyOf / oneOf / not, local $ref). Unknown keywords
/// (format, $id, title…) are ignored. The first `cap` errors and the number of errors.
pub fn validate_schema(doc: &Value, schema: &Value, cap: usize) -> Result<(Vec<SchemaErr>, usize), String> {
    if !matches!(schema, Value::Obj(_) | Value::Bool(_)) {
        return Err(t("Schema phải là một đối tượng JSON (hoặc true / false)").to_string());
    }
    let mut c = Checker { root: schema, out: Vec::new(), total: 0, cap, res: std::collections::HashMap::new() };
    c.check(doc, schema, &mut String::from("$"), &mut Vec::new(), 0, 0);
    Ok((c.out, c.total))
}

// ---------- query (JSONPath subset) ----------

/// A compiled regular expression of a `=~` filter (compared by its pattern).
#[derive(Clone, Debug)]
struct Re(regex::Regex);

impl PartialEq for Re {
    fn eq(&self, o: &Self) -> bool {
        self.0.as_str() == o.0.as_str()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Lit {
    Null,
    Bool(bool),
    /// The number as written (compared exactly, see `num_cmp`).
    Num(String),
    Str(String),
    Re(Re),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `=~`: the string (or number as written) matches a regular expression.
    Match,
}

/// The condition of a filter: tests on the item joined with `&&`, `||`, `!` and parentheses.
#[derive(Clone, Debug, PartialEq)]
enum Cond {
    /// `@.a.b` (exists) or `@.a op literal`.
    Test(Vec<Sel>, Option<(Op, Lit)>),
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
}

#[derive(Clone, Debug, PartialEq)]
enum Sel {
    Name(String),
    Index(i64),
    Wild,
    /// `[start:end:step]` (RFC 9535: a negative step walks backwards, 0 selects nothing).
    Slice(Option<i64>, Option<i64>, Option<i64>),
    /// `?(@.a.b)`, `?(@.a op literal)`, combined with `&&` / `||` / `!`.
    Filter(Cond),
}

#[derive(Clone, Debug, PartialEq)]
struct Seg {
    desc: bool,
    sels: Vec<Sel>,
}

struct QParser<'a> {
    c: Vec<char>,
    i: usize,
    _s: &'a str,
    /// Nesting of `!` and `(` in a filter, bounded so a pathological query cannot overflow the stack.
    depth: usize,
}

fn qerr(msg: &str, at: usize) -> String {
    format!("{} ({} {})", msg, crate::i18n::t("vị trí"), at + 1)
}

impl QParser<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn eat(&mut self, ch: char) -> bool {
        if self.peek() == Some(ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }
    fn name(&mut self) -> String {
        let a = self.i;
        while self.peek().is_some_and(|c| !matches!(c, '.' | '[' | ']' | '(' | ')' | ',' | ' ' | '=' | '!' | '<' | '>' | '&' | '|')) {
            self.i += 1;
        }
        self.c[a..self.i].iter().collect()
    }
    fn int(&mut self) -> Option<i64> {
        let a = self.i;
        if self.peek() == Some('-') {
            self.i += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let t: String = self.c[a..self.i].iter().collect();
        if t.is_empty() || t == "-" {
            self.i = a;
            return None;
        }
        t.parse().ok()
    }
    fn quoted(&mut self) -> Result<String, String> {
        let q = self.peek().unwrap_or('\'');
        let at = self.i;
        self.i += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(qerr(crate::i18n::t("Chuỗi chưa đóng"), at)),
                Some('\\') => {
                    self.i += 1;
                    match self.peek() {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(c) => out.push(c),
                        None => return Err(qerr(crate::i18n::t("Chuỗi chưa đóng"), at)),
                    }
                    self.i += 1;
                }
                Some(c) if c == q => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Steps after `@` in a filter: `.a`, `['a']`, `[0]`.
    fn rel_path(&mut self) -> Result<Vec<Sel>, String> {
        let mut out = vec![];
        loop {
            if self.eat('.') {
                let n = self.name();
                if n.is_empty() {
                    return Err(qerr(crate::i18n::t("Thiếu tên khoá"), self.i));
                }
                out.push(Sel::Name(n));
            } else if self.peek() == Some('[') {
                self.i += 1;
                self.ws();
                if matches!(self.peek(), Some('\'' | '"')) {
                    out.push(Sel::Name(self.quoted()?));
                } else if let Some(n) = self.int() {
                    out.push(Sel::Index(n));
                } else {
                    return Err(qerr(crate::i18n::t("Bộ chọn không hợp lệ"), self.i));
                }
                self.ws();
                if !self.eat(']') {
                    return Err(qerr(crate::i18n::t("Thiếu ']'"), self.i));
                }
            } else {
                return Ok(out);
            }
        }
    }

    fn literal(&mut self) -> Result<Lit, String> {
        self.ws();
        match self.peek() {
            Some('\'' | '"') => Ok(Lit::Str(self.quoted()?)),
            _ => {
                let a = self.i;
                while self.peek().is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '+' | '.' | '_')) {
                    self.i += 1;
                }
                let t: String = self.c[a..self.i].iter().collect();
                match t.as_str() {
                    "null" => Ok(Lit::Null),
                    "true" => Ok(Lit::Bool(true)),
                    "false" => Ok(Lit::Bool(false)),
                    _ if num_parts(&t).is_some() => Ok(Lit::Num(t)),
                    _ => Err(qerr(crate::i18n::t("Giá trị so sánh không hợp lệ"), a)),
                }
            }
        }
    }

    /// The pattern of `=~`: `/re/` (an `i` after it ignores case) or a quoted string.
    fn regex(&mut self) -> Result<Lit, String> {
        self.ws();
        let at = self.i;
        let (pat, ci) = if self.eat('/') {
            let mut pat = String::new();
            loop {
                match self.peek() {
                    None => return Err(qerr(crate::i18n::t("Chuỗi chưa đóng"), at)),
                    Some('/') => {
                        self.i += 1;
                        break;
                    }
                    Some('\\') if self.c.get(self.i + 1) == Some(&'/') => {
                        pat.push('/');
                        self.i += 2;
                    }
                    Some(c) => {
                        pat.push(c);
                        self.i += 1;
                    }
                }
            }
            (pat, self.eat('i'))
        } else if matches!(self.peek(), Some('\'' | '"')) {
            (self.quoted()?, false)
        } else {
            return Err(qerr(crate::i18n::t("Cần biểu thức chính quy dạng /…/ sau =~"), at));
        };
        regex::RegexBuilder::new(&pat)
            .case_insensitive(ci)
            .size_limit(1 << 20)
            .build()
            .map(|r| Lit::Re(Re(r)))
            .map_err(|_| qerr(crate::i18n::t("Biểu thức chính quy không hợp lệ"), at))
    }

    /// One test: `@.path`, optionally compared with a literal.
    fn test(&mut self) -> Result<Cond, String> {
        if !self.eat('@') {
            return Err(qerr(crate::i18n::t("Bộ lọc cần bắt đầu bằng @"), self.i));
        }
        let path = self.rel_path()?;
        self.ws();
        let ops = [("==", Op::Eq), ("!=", Op::Ne), ("=~", Op::Match), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt), ("=", Op::Eq)];
        let mut cmp = None;
        for (t, op) in ops {
            let tc: Vec<char> = t.chars().collect();
            if self.c[self.i..].starts_with(&tc) {
                self.i += tc.len();
                let lit = if op == Op::Match { self.regex()? } else { self.literal()? };
                cmp = Some((op, lit));
                break;
            }
        }
        Ok(Cond::Test(path, cmp))
    }

    /// `!x`, `(x)` or a test.
    fn unary(&mut self) -> Result<Cond, String> {
        self.ws();
        if self.depth >= 64 {
            return Err(qerr(crate::i18n::t("Bộ lọc lồng nhau quá sâu"), self.i));
        }
        self.depth += 1;
        let r = self.unary_inner();
        self.depth -= 1;
        r
    }

    fn unary_inner(&mut self) -> Result<Cond, String> {
        if self.c[self.i..].starts_with(&['!']) && self.c.get(self.i + 1) != Some(&'=') {
            self.i += 1;
            return Ok(Cond::Not(Box::new(self.unary()?)));
        }
        if self.eat('(') {
            let c = self.or_cond()?;
            self.ws();
            if !self.eat(')') {
                return Err(qerr(crate::i18n::t("Thiếu ')'"), self.i));
            }
            return Ok(c);
        }
        self.test()
    }

    fn and_cond(&mut self) -> Result<Cond, String> {
        let mut c = self.unary()?;
        loop {
            self.ws();
            if !self.c[self.i..].starts_with(&['&', '&']) {
                return Ok(c);
            }
            self.i += 2;
            c = Cond::And(Box::new(c), Box::new(self.unary()?));
        }
    }

    fn or_cond(&mut self) -> Result<Cond, String> {
        let mut c = self.and_cond()?;
        loop {
            self.ws();
            if !self.c[self.i..].starts_with(&['|', '|']) {
                return Ok(c);
            }
            self.i += 2;
            c = Cond::Or(Box::new(c), Box::new(self.and_cond()?));
        }
    }

    fn filter(&mut self) -> Result<Sel, String> {
        // after '?': `(cond)` or a bare cond (`[?@.a > 1 && @.b]`).
        Ok(Sel::Filter(self.or_cond()?))
    }

    fn bracket(&mut self) -> Result<Vec<Sel>, String> {
        // after '['
        let mut sels = vec![];
        loop {
            self.ws();
            match self.peek() {
                Some('*') => {
                    self.i += 1;
                    sels.push(Sel::Wild);
                }
                Some('\'' | '"') => sels.push(Sel::Name(self.quoted()?)),
                Some('?') => {
                    self.i += 1;
                    sels.push(self.filter()?);
                }
                Some(_) => {
                    let a = self.int();
                    self.ws();
                    if self.eat(':') {
                        self.ws();
                        let b = self.int();
                        self.ws();
                        let step = if self.eat(':') {
                            self.ws();
                            self.int()
                        } else {
                            None
                        };
                        sels.push(Sel::Slice(a, b, step));
                    } else if let Some(n) = a {
                        sels.push(Sel::Index(n));
                    } else {
                        return Err(qerr(crate::i18n::t("Bộ chọn không hợp lệ"), self.i));
                    }
                }
                None => return Err(qerr(crate::i18n::t("Thiếu ']'"), self.i)),
            }
            self.ws();
            if self.eat(',') {
                continue;
            }
            if self.eat(']') {
                return Ok(sels);
            }
            return Err(qerr(crate::i18n::t("Thiếu ']'"), self.i));
        }
    }

    fn parse(&mut self) -> Result<Vec<Seg>, String> {
        let mut segs = vec![];
        self.ws();
        if !self.eat('$') {
            // "a.b" or ".a" without the "$": read as "$.a.b".
            if self.peek().is_some_and(|c| c != '.' && c != '[') {
                let n = self.name();
                if n.is_empty() {
                    return Err(qerr(crate::i18n::t("Truy vấn cần bắt đầu bằng $"), self.i));
                }
                segs.push(Seg { desc: false, sels: vec![if n == "*" { Sel::Wild } else { Sel::Name(n) }] });
            }
        }
        loop {
            self.ws();
            match self.peek() {
                None => return Ok(segs),
                Some('.') => {
                    self.i += 1;
                    let desc = self.eat('.');
                    if desc && self.peek() == Some('[') {
                        self.i += 1;
                        segs.push(Seg { desc, sels: self.bracket()? });
                        continue;
                    }
                    if self.eat('*') {
                        segs.push(Seg { desc, sels: vec![Sel::Wild] });
                        continue;
                    }
                    let n = self.name();
                    if n.is_empty() {
                        return Err(qerr(crate::i18n::t("Thiếu tên khoá"), self.i));
                    }
                    segs.push(Seg { desc, sels: vec![Sel::Name(n)] });
                }
                Some('[') => {
                    self.i += 1;
                    segs.push(Seg { desc: false, sels: self.bracket()? });
                }
                Some(c) => return Err(qerr(&format!("{} '{c}'", crate::i18n::t("Ký tự không mong đợi")), self.i)),
            }
        }
    }
}

fn test_filter(v: &Value, c: &Cond) -> bool {
    match c {
        Cond::Test(path, cmp) => test_one(v, path, cmp),
        Cond::Not(x) => !test_filter(v, x),
        Cond::And(a, b) => test_filter(v, a) && test_filter(v, b),
        Cond::Or(a, b) => test_filter(v, a) || test_filter(v, b),
    }
}

fn test_one(v: &Value, path: &[Sel], cmp: &Option<(Op, Lit)>) -> bool {
    let mut cur = v;
    for s in path {
        let next = match (s, cur) {
            (Sel::Name(k), Value::Obj(o)) => o.iter().find(|(x, _)| x == k).map(|e| &e.1),
            (Sel::Index(i), Value::Arr(a)) => {
                let i = if *i < 0 { a.len() as i64 + i } else { *i };
                usize::try_from(i).ok().and_then(|i| a.get(i))
            }
            _ => None,
        };
        match next {
            Some(n) => cur = n,
            None => return false,
        }
    }
    let Some((op, lit)) = cmp else { return true };
    if let Lit::Re(Re(re)) = lit {
        return match cur {
            Value::Str(s) | Value::Num(s) => re.is_match(s),
            _ => false,
        };
    }
    let ord = match (cur, lit) {
        (Value::Null, Lit::Null) => Some(std::cmp::Ordering::Equal),
        (Value::Bool(a), Lit::Bool(b)) => Some(a.cmp(b)),
        (Value::Num(a), Lit::Num(b)) => num_cmp(a, b),
        (Value::Str(a), Lit::Str(b)) => Some(a.as_str().cmp(b.as_str())),
        _ => None,
    };
    match ord {
        None => *op == Op::Ne,
        Some(o) => match op {
            Op::Eq => o.is_eq(),
            Op::Ne => o.is_ne(),
            Op::Lt => o.is_lt(),
            Op::Le => o.is_le(),
            Op::Gt => o.is_gt(),
            Op::Ge => o.is_ge(),
            Op::Match => false,
        },
    }
}

/// The most results a query returns (the rest is reported as cut).
pub const QUERY_CAP: usize = 50_000;

/// The indexes `[start:end:step]` selects in an array of `len` items, in order (RFC 9535):
/// negative bounds count from the end, a negative step walks backwards, step 0 selects nothing.
pub fn slice_indices(len: usize, start: Option<i64>, end: Option<i64>, step: i64) -> Vec<usize> {
    let n = len as i64;
    let norm = |x: i64| if x < 0 { n.saturating_add(x) } else { x };
    let mut out = vec![];
    if step > 0 {
        let lo = start.map_or(0, norm).clamp(0, n);
        let hi = end.map_or(n, norm).clamp(0, n);
        let mut i = lo;
        while i < hi {
            out.push(i as usize);
            i = i.saturating_add(step);
        }
    } else if step < 0 {
        let hi = start.map_or(n - 1, norm).clamp(-1, n - 1);
        let lo = end.map_or(-1, norm).clamp(-1, n - 1);
        let mut i = hi;
        while i > lo {
            out.push(i as usize);
            i = i.saturating_add(step);
        }
    }
    out
}

fn apply(v: &Value, steps: &[u32], sel: &Sel, out: &mut Vec<Vec<u32>>) {
    let push = |out: &mut Vec<Vec<u32>>, i: usize| {
        let mut s = steps.to_vec();
        s.push(i as u32);
        out.push(s);
    };
    match (sel, v) {
        (Sel::Name(k), Value::Obj(o)) => {
            if let Some(i) = o.iter().position(|(x, _)| x == k) {
                push(out, i);
            }
        }
        (Sel::Wild, Value::Arr(a)) => (0..a.len()).for_each(|i| push(out, i)),
        (Sel::Wild, Value::Obj(o)) => (0..o.len()).for_each(|i| push(out, i)),
        (Sel::Index(i), Value::Arr(a)) => {
            let i = if *i < 0 { a.len() as i64 + i } else { *i };
            if i >= 0 && (i as usize) < a.len() {
                push(out, i as usize);
            }
        }
        (Sel::Slice(s, e, step), Value::Arr(a)) => slice_indices(a.len(), *s, *e, step.unwrap_or(1)).into_iter().for_each(|i| push(out, i)),
        (Sel::Filter(cond), Value::Arr(a)) => {
            for (i, x) in a.iter().enumerate() {
                if test_filter(x, cond) {
                    push(out, i);
                }
            }
        }
        (Sel::Filter(cond), Value::Obj(o)) => {
            for (i, (_, x)) in o.iter().enumerate() {
                if test_filter(x, cond) {
                    push(out, i);
                }
            }
        }
        _ => {}
    }
}

/// Runs a JSONPath-style query (`$.a[*].b`, `..id`, `$.a[0:2]`, `$.a[?(@.n > 1)]`). Gives the
/// steps of each match (see `resolve` / `path_of`) and whether the list was cut at QUERY_CAP.
pub fn query(root: &Value, q: &str) -> Result<(Vec<Vec<u32>>, bool), String> {
    // Depth first, so only final matches count towards the cap: capping every step looked at the
    // first 50 000 items only and missed matches further down.
    fn run(v: &Value, steps: Vec<u32>, segs: &[Seg], out: &mut Vec<Vec<u32>>) -> bool {
        let Some((seg, rest)) = segs.split_first() else {
            if out.len() >= QUERY_CAP {
                return true;
            }
            out.push(steps);
            return false;
        };
        // The node and, for `..`, all its descendants, pre-order.
        let mut stack: Vec<(&Value, Vec<u32>)> = vec![(v, steps)];
        while let Some((n, s)) = stack.pop() {
            for sel in &seg.sels {
                let mut hits = Vec::new();
                apply(n, &s, sel, &mut hits);
                for h in hits {
                    if let Some(x) = resolve(n, &h[s.len()..]) {
                        if run(x, h, rest, out) {
                            return true;
                        }
                    }
                }
            }
            if seg.desc {
                let kids: Vec<&Value> = match n {
                    Value::Arr(a) => a.iter().collect(),
                    Value::Obj(o) => o.iter().map(|e| &e.1).collect(),
                    _ => vec![],
                };
                for (i, k) in kids.into_iter().enumerate().rev() {
                    // Scalars have nothing to select: not copying their steps halves the work.
                    if matches!(k, Value::Arr(_) | Value::Obj(_)) {
                        let mut c = s.clone();
                        c.push(i as u32);
                        stack.push((k, c));
                    }
                }
            }
        }
        false
    }
    let segs = QParser { c: q.chars().collect(), i: 0, _s: q, depth: 0 }.parse()?;
    let mut nodes = Vec::new();
    let cut = run(root, Vec::new(), &segs, &mut nodes);
    Ok((nodes, cut))
}

/// Example queries that match something in this very document: its first list of objects (looked
/// for near the top), a comparison and a text filter on that list, a key at any level.
pub fn query_examples(root: &Value) -> Vec<String> {
    let mut out = vec!["$.*".to_string()];
    let mut queue: std::collections::VecDeque<(&Value, Vec<u32>)> = [(root, vec![])].into();
    let mut list = None;
    let mut seen = 0;
    while let Some((v, s)) = queue.pop_front() {
        seen += 1;
        if seen > 2000 {
            break;
        }
        if let Value::Arr(a) = v {
            if let Some(Value::Obj(o)) = a.first() {
                if !o.is_empty() {
                    list = Some((s, o));
                    break;
                }
            }
        }
        let kids: Vec<&Value> = match v {
            Value::Arr(a) => a.iter().take(50).collect(),
            Value::Obj(o) => o.iter().take(50).map(|e| &e.1).collect(),
            _ => vec![],
        };
        for (i, k) in kids.into_iter().enumerate() {
            let mut c = s.clone();
            c.push(i as u32);
            queue.push_back((k, c));
        }
    }
    // A key too long to read as an example is left out.
    let short = |k: &str| !k.is_empty() && k.chars().count() <= 24;
    let Some((s, first)) = list else {
        if let Value::Obj(o) = root {
            for (k, _) in o.iter().filter(|e| short(&e.0)).take(3) {
                out.push(format!("${}", key_step(k)));
            }
        }
        return out;
    };
    let base = path_of(root, &s);
    if base.chars().count() > 60 {
        return out;
    }
    out.push(format!("{base}[0]"));
    out.push(format!("{base}[-1:]"));
    if let Some((k, _)) = first.iter().find(|e| short(&e.0) && !matches!(e.1, Value::Arr(_) | Value::Obj(_))) {
        out.push(format!("{base}[*]{}", key_step(k)));
    }
    if let Some((k, Value::Num(n))) = first.iter().filter(|e| short(&e.0) && matches!(&e.1, Value::Num(n) if n.len() <= 12)).last() {
        out.push(format!("{base}[?(@{} >= {n})]", key_step(k)));
    }
    for (k, v) in first.iter().filter(|e| short(&e.0)) {
        let Value::Str(x) = v else { continue };
        if let Some(w) = x.split(|c: char| !c.is_ascii_alphanumeric()).find(|w| (3..=16).contains(&w.len())) {
            out.push(format!("{base}[?(@{} =~ /{}/i)]", key_step(k), w.to_ascii_lowercase()));
            break;
        }
    }
    if let Some((k, _)) = first.iter().find(|e| is_ident(&e.0) && short(&e.0)) {
        out.push(format!("$..{k}"));
    }
    out
}

/// What can be typed next at the end of a query that ends in a (possibly empty) key name:
/// (the key, the whole query with it). The keys are those the document has at that place, for
/// `.`, `..` and `@.` inside a filter.
pub fn query_completions(root: &Value, q: &str) -> Vec<(String, String)> {
    const MOST: usize = 12;
    let cut = q.char_indices().rev().take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '-' | '$')).last().map_or(q.len(), |(i, _)| i);
    let (head, part) = q.split_at(cut);
    let Some(before) = head.strip_suffix('.') else { return vec![] };
    // The last bracket still open, if any: the name is then inside a filter.
    let mut open: Vec<usize> = vec![];
    let mut quote = None;
    for (i, c) in head.char_indices() {
        match (quote, c) {
            (Some(x), c) if c == x => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '[') => open.push(i),
            (None, ']') => {
                open.pop();
            }
            _ => {}
        }
    }
    if quote.is_some() {
        return vec![];
    }
    let part = part.to_lowercase();
    let mut keys: Vec<String> = vec![];
    let add = |v: &Value, keys: &mut Vec<String>| {
        if let Value::Obj(o) = v {
            for (k, _) in o.iter().take(500) {
                let low = k.to_lowercase();
                if keys.len() < MOST && !k.is_empty() && k.chars().count() <= 40 && low != part && low.starts_with(&part) && !keys.iter().any(|x| x == k) {
                    keys.push(k.clone());
                }
            }
        }
    };
    let desc = before.ends_with('.');
    if before.ends_with('@') {
        // Inside a filter: the keys of the items it runs over.
        let Some(&at) = open.last() else { return vec![] };
        let base = if at == 0 { "$" } else { &q[..at] };
        for s in query(root, base).map(|r| r.0).unwrap_or_default().iter().take(50) {
            match resolve(root, s) {
                Some(Value::Arr(a)) => a.iter().take(200).for_each(|x| add(x, &mut keys)),
                Some(Value::Obj(o)) => o.iter().take(200).for_each(|x| add(&x.1, &mut keys)),
                _ => {}
            }
        }
    } else if !open.is_empty() {
        return vec![];
    } else {
        let base = if desc { &before[..before.len() - 1] } else { before };
        let base = if base.is_empty() { "$" } else { base };
        let nodes = query(root, base).map(|r| r.0).unwrap_or_default();
        let mut seen = 0;
        for s in nodes.iter().take(2000) {
            let Some(v) = resolve(root, s) else { continue };
            if !desc {
                add(v, &mut keys);
                continue;
            }
            let mut stack = vec![v];
            while let Some(v) = stack.pop() {
                seen += 1;
                if seen > 20_000 || keys.len() >= MOST {
                    break;
                }
                add(v, &mut keys);
                match v {
                    Value::Arr(a) => stack.extend(a.iter().take(1000).rev()),
                    Value::Obj(o) => stack.extend(o.iter().take(1000).rev().map(|e| &e.1)),
                    _ => {}
                }
            }
        }
    }
    keys.into_iter()
        .map(|k| {
            let full = if is_ident(&k) { format!("{head}{k}") } else { format!("{}{}", if desc { head } else { before }, key_step(&k)) };
            (k, full)
        })
        .collect()
}

/// The arrays a CSV can be made from: (steps, path, items), those reached through objects only,
/// at most 40, the document itself first when it is an array.
pub fn csv_sources(root: &Value) -> Vec<(Vec<u32>, String, usize)> {
    let mut out = vec![];
    let mut queue: std::collections::VecDeque<(&Value, Vec<u32>)> = [(root, vec![])].into();
    let mut seen = 0;
    while let Some((v, s)) = queue.pop_front() {
        seen += 1;
        if seen > 20_000 || out.len() >= 40 {
            break;
        }
        match v {
            Value::Arr(a) if !a.is_empty() => out.push((s.clone(), path_of(root, &s), a.len())),
            Value::Obj(o) => {
                for (i, (_, x)) in o.iter().enumerate().take(5000) {
                    if matches!(x, Value::Arr(_) | Value::Obj(_)) {
                        let mut c = s.clone();
                        c.push(i as u32);
                        queue.push_back((x, c));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The array the CSV shows when none was chosen: the document itself if it is one, else the
/// longest array of objects in it (`{"data": [...]}` is a table with a wrapper), else the whole
/// document as one row (None).
pub fn csv_auto(root: &Value, sources: &[(Vec<u32>, String, usize)]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, (s, _, n)) in sources.iter().enumerate() {
        if s.is_empty() {
            return Some(i);
        }
        let table = matches!(resolve(root, s), Some(Value::Arr(a)) if matches!(a.first(), Some(Value::Obj(_))));
        if table && best.is_none_or(|b| sources[b].2 < *n) {
            best = Some(i);
        }
    }
    best
}

// ---------- CSV ----------

fn csv_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => n.clone(),
        Value::Str(s) => s.clone(),
        _ => to_text(v, Indent::Min),
    }
}

fn csv_quote(s: &str, delim: char) -> String {
    if s.contains(delim) || s.contains(['"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn flat_into(prefix: &str, v: &Value, flatten: bool, out: &mut Vec<(String, String)>) {
    match v {
        Value::Obj(o) if flatten && !o.is_empty() => {
            for (k, x) in o {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flat_into(&key, x, flatten, out);
            }
        }
        _ => out.push((prefix.to_string(), csv_cell(v))),
    }
}

/// The most cells (rows × columns, empty ones too) a CSV is made with.
const CSV_CELLS: usize = 50_000_000;

/// JSON → CSV: an array of objects (or one object) becomes a header row and a row each; the
/// columns are every key in first-seen order. Nested objects become `a.b` columns when
/// `flatten`, arrays stay JSON text. Gives (csv, rows, columns).
pub fn to_csv(v: &Value, delim: char, flatten: bool) -> Result<(String, usize, usize), String> {
    let items: Vec<&Value> = match v {
        Value::Arr(a) => a.iter().collect(),
        Value::Obj(_) => vec![v],
        _ => return Err(crate::i18n::t("Cần một mảng đối tượng (hoặc một đối tượng) để chuyển sang CSV").to_string()),
    };
    let mut cols: Vec<String> = vec![];
    let mut index: std::collections::HashMap<String, usize> = Default::default();
    let mut rows: Vec<Vec<(usize, String)>> = vec![];
    for it in &items {
        let mut cells = vec![];
        match it {
            Value::Obj(o) => o.iter().for_each(|(k, x)| flat_into(k, x, flatten, &mut cells)),
            Value::Arr(a) => a.iter().enumerate().for_each(|(i, x)| cells.push((i.to_string(), csv_cell(x)))),
            _ => cells.push(("value".to_string(), csv_cell(it))),
        }
        let row = cells
            .into_iter()
            .map(|(k, c)| {
                let i = *index.entry(k.clone()).or_insert_with(|| {
                    cols.push(k);
                    cols.len() - 1
                });
                (i, c)
            })
            .collect();
        rows.push(row);
        // Items with keys of their own (maps by id) make as many columns as cells: the text would
        // take gigabytes.
        if cols.len().saturating_mul(items.len()) > CSV_CELLS {
            return Err(crate::i18n::tf(format!("Bảng quá lớn: hơn {} cột cho {} dòng. Các phần tử có khoá quá khác nhau.", cols.len(), items.len())));
        }
    }
    let mut out = String::new();
    out.push_str(&cols.iter().map(|c| csv_quote(c, delim)).collect::<Vec<_>>().join(&delim.to_string()));
    out.push('\n');
    let mut line = vec![String::new(); cols.len()];
    for r in &rows {
        line.iter_mut().for_each(String::clear);
        for (i, c) in r {
            line[*i] = csv_quote(c, delim);
        }
        out.push_str(&line.join(&delim.to_string()));
        out.push('\n');
    }
    Ok((out, rows.len(), cols.len()))
}

/// The delimiter a CSV text most likely uses: the most frequent of , ; tab | in its first line.
pub fn detect_delim(text: &str) -> char {
    let first = text.lines().next().unwrap_or("");
    let mut best = (',', 0);
    for d in [',', ';', '\t', '|'] {
        let mut n = 0;
        let mut q = false;
        for c in first.chars() {
            if c == '"' {
                q = !q;
            } else if c == d && !q {
                n += 1;
            }
        }
        if n > best.1 {
            best = (d, n);
        }
    }
    best.0
}

/// RFC 4180 records (quoted fields may hold the delimiter, quotes and newlines).
pub fn csv_records(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut recs = vec![];
    let mut rec = vec![];
    let mut field = String::new();
    let mut q = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if q {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    q = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            q = true;
        } else if c == delim {
            rec.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            rec.push(std::mem::take(&mut field));
            recs.push(std::mem::take(&mut rec));
            any = false;
        } else {
            field.push(c);
        }
    }
    if any {
        rec.push(field);
        recs.push(rec);
    }
    recs.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    recs
}

fn infer_cell(s: &str) -> Value {
    match s {
        "" | "null" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => {
            let first = s.as_bytes()[0];
            if first == b'-' || first.is_ascii_digit() || ((first == b'{' || first == b'[') && s.len() > 1) {
                // A half surrogate pair would be lost: the cell stays the text it is.
                if let Some(v) = parse(s).ok().filter(|_| lone_surrogate(s).is_none()) {
                    return v;
                }
            }
            Value::Str(s.to_string())
        }
    }
}

fn insert_path(obj: &mut Vec<(String, Value)>, parts: &[&str], v: Value) {
    let (head, rest) = (parts[0], &parts[1..]);
    if rest.is_empty() {
        obj.push((head.to_string(), v));
        return;
    }
    match obj.iter().position(|(k, _)| k == head) {
        Some(i) => match &mut obj[i].1 {
            Value::Obj(inner) => insert_path(inner, rest, v),
            _ => obj.push((parts.join("."), v)),
        },
        None => {
            let mut inner = vec![];
            insert_path(&mut inner, rest, v);
            obj.push((head.to_string(), Value::Obj(inner)));
        }
    }
}

/// CSV → JSON: an array with an object per row, keyed by the header row. Cells are typed
/// (empty → null, numbers, true/false, JSON objects/arrays); `a.b` headers become nested
/// objects when `unflatten`. `delim` None detects it.
pub fn from_csv(text: &str, delim: Option<char>, unflatten: bool) -> Result<Value, String> {
    let d = delim.unwrap_or_else(|| detect_delim(text));
    let recs = csv_records(text, d);
    let Some((head, body)) = recs.split_first() else { return Err(crate::i18n::t("CSV trống").to_string()) };
    let mut rows = vec![];
    for r in body {
        let mut obj = vec![];
        for (i, cell) in r.iter().enumerate() {
            let name = head.get(i).cloned().unwrap_or_else(|| format!("column{}", i + 1));
            let v = infer_cell(cell);
            if unflatten && name.contains('.') && !name.starts_with('.') && !name.ends_with('.') {
                let parts: Vec<&str> = name.split('.').collect();
                insert_path(&mut obj, &parts, v);
            } else {
                obj.push((name, v));
            }
        }
        for name in head.iter().skip(r.len()) {
            obj.push((name.clone(), Value::Null));
        }
        rows.push(Value::Obj(obj));
    }
    Ok(Value::Arr(rows))
}

// ---------- code generation ----------

#[derive(Clone, Debug, PartialEq)]
enum K {
    Unknown,
    Bool,
    Int,
    Float,
    Str,
    Arr(Box<Ty>),
    /// (key, type, optional)
    Obj(Vec<(String, Ty, bool)>),
    Any,
}

#[derive(Clone, Debug, PartialEq)]
struct Ty {
    k: K,
    null: bool,
}

fn infer(v: &Value) -> Ty {
    infer_all(&[v])
}

/// The type all of `vs` fit in. The items of all arrays, and the values of each key, are gathered
/// first and typed together: merging item types one pair at a time was quadratic for objects used
/// as maps (thousands of keys).
fn infer_all(vs: &[&Value]) -> Ty {
    let mut t = Ty { k: K::Unknown, null: false };
    let mut items: Option<Vec<&Value>> = None;
    let mut objs = 0usize;
    // (key, its values, the last object it was seen in): a repeated key counts once per object.
    let mut fields: Vec<(&str, Vec<&Value>, usize)> = vec![];
    let mut index: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for v in vs {
        match v {
            Value::Null => t.null = true,
            Value::Bool(_) => t = merge(t, K::Bool),
            Value::Num(n) => {
                let int = !n.contains(['.', 'e', 'E']) && n.parse::<i64>().is_ok();
                t = merge(t, if int { K::Int } else { K::Float });
            }
            Value::Str(_) => t = merge(t, K::Str),
            Value::Arr(a) => items.get_or_insert_with(Vec::new).extend(a),
            Value::Obj(o) => {
                objs += 1;
                for (k, x) in o {
                    let i = *index.entry(k).or_insert_with(|| {
                        fields.push((k, vec![], 0));
                        fields.len() - 1
                    });
                    if fields[i].2 != objs {
                        fields[i].1.push(x);
                        fields[i].2 = objs;
                    }
                }
            }
        }
    }
    if let Some(items) = items {
        t = merge(t, K::Arr(Box::new(infer_all(&items))));
    }
    if objs > 0 {
        t = merge(t, K::Obj(fields.into_iter().map(|(k, x, _)| (k.to_string(), infer_all(&x), x.len() < objs)).collect()));
    }
    t
}

/// The type a value of kind `b` fits in too.
fn merge(a: Ty, b: K) -> Ty {
    let k = match (a.k, b) {
        (K::Unknown, x) => x,
        (K::Int, K::Float) | (K::Float, K::Int) => K::Float,
        (x, y) if x == y => x,
        _ => K::Any,
    };
    Ty { k, null: a.null }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    TypeScript,
    Rust,
    Go,
    /// JSON Schema (draft 2020-12).
    Schema,
    /// The document itself as YAML.
    Yaml,
}

/// Go initialisms written in capitals ("userId" → "UserID").
const GO_INITIALISMS: &[&str] = &["id", "url", "uri", "api", "http", "https", "json", "xml", "html", "uuid", "ip", "sql", "css", "db", "ui", "os", "cpu", "tcp", "udp", "ttl", "utc"];

/// An exported Go field name: words from separators and camel humps, each capitalised,
/// initialisms in capitals.
fn go_name(k: &str) -> String {
    let mut words: Vec<String> = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = k.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let hump = c.is_uppercase() && i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit() || (chars[i - 1].is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase())));
        if hump && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut out = String::new();
    for w in words {
        let l = w.to_lowercase();
        if GO_INITIALISMS.contains(&l.as_str()) {
            out.push_str(&l.to_uppercase());
        } else {
            let mut c = l.chars();
            if let Some(f) = c.next() {
                out.extend(f.to_uppercase());
                out.extend(c);
            }
        }
    }
    if out.is_empty() {
        out.push_str("Field");
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'F');
    }
    out
}

/// "user_info" / "user-info" / "userInfo" → "UserInfo".
fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if up {
                out.extend(c.to_uppercase());
                up = false;
            } else {
                out.push(c);
            }
        } else {
            up = true;
        }
    }
    if out.is_empty() {
        out.push_str("Item");
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'T');
    }
    out
}

/// A plural name as its singular, for the item type of an array ("categories" → "category").
fn singular(s: &str) -> String {
    let l = s.to_lowercase();
    if l.ends_with("ies") && s.len() > 3 {
        format!("{}y", &s[..s.len() - 3])
    } else if ["sses", "xes", "ches", "shes", "zes"].iter().any(|e| l.ends_with(e)) {
        s[..s.len() - 2].to_string()
    } else if l.ends_with('s') && !l.ends_with("ss") && s.len() > 1 {
        s[..s.len() - 1].to_string()
    } else {
        format!("{s}Item")
    }
}

/// "firstName" / "first-name" / "First Name" → "first_name".
fn snake(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_alphanumeric() {
            if c.is_uppercase() {
                let prev_lower = i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
                let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
                let prev_upper = i > 0 && chars[i - 1].is_uppercase();
                if !out.is_empty() && !out.ends_with('_') && (prev_lower || (prev_upper && next_lower)) {
                    out.push('_');
                }
                out.extend(c.to_lowercase());
            } else {
                out.push(c);
            }
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("field");
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "f_");
    }
    out
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "static", "struct", "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final",
    "gen", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

struct Gen {
    lang: Lang,
    defs: Vec<(String, String)>,
    /// Shapes already given a name, so identical objects share one type.
    seen: Vec<(Vec<(String, Ty, bool)>, String)>,
}

impl Gen {
    fn unique(&self, base: String) -> String {
        if !self.defs.iter().any(|d| d.0 == base) {
            return base;
        }
        (2..).map(|n| format!("{base}{n}")).find(|n| !self.defs.iter().any(|d| d.0 == *n)).unwrap_or(base)
    }

    fn obj(&mut self, fields: &[(String, Ty, bool)], hint: &str) -> String {
        if let Some((_, n)) = self.seen.iter().find(|(f, _)| f == fields) {
            return n.clone();
        }
        let name = self.unique(pascal(hint));
        let idx = self.defs.len();
        self.defs.push((name.clone(), String::new()));
        self.seen.push((fields.to_vec(), name.clone()));
        let mut body = String::new();
        match self.lang {
            Lang::TypeScript => {
                let _ = writeln!(body, "export interface {name} {{");
                for (k, t, opt) in fields {
                    let ty = self.ts(t, k);
                    let key = if is_ts_ident(k) { k.clone() } else { escape_string(k) };
                    let _ = writeln!(body, "  {key}{}: {ty};", if *opt { "?" } else { "" });
                }
                body.push('}');
            }
            Lang::Rust => {
                let _ = writeln!(body, "#[derive(Debug, Clone, Serialize, Deserialize)]");
                let _ = writeln!(body, "pub struct {name} {{");
                let mut used: Vec<String> = vec![];
                for (k, t, opt) in fields {
                    let mut f = snake(k);
                    if used.contains(&f) {
                        f = (2..).map(|n| format!("{f}_{n}")).find(|n| !used.contains(n)).unwrap_or(f);
                    }
                    used.push(f.clone());
                    let ident = if RUST_KEYWORDS.contains(&f.as_str()) {
                        format!("r#{f}")
                    } else if matches!(f.as_str(), "self" | "super" | "crate") {
                        format!("{f}_")
                    } else {
                        f.clone()
                    };
                    let field_name = ident.trim_start_matches("r#");
                    let mut ty = self.rs(t, k);
                    let is_value = ty == "serde_json::Value";
                    if *opt && !is_value && !ty.starts_with("Option<") {
                        ty = format!("Option<{ty}>");
                    }
                    let mut attrs = vec![];
                    if field_name != k {
                        attrs.push(format!("rename = {}", escape_string(k)));
                    }
                    if *opt {
                        attrs.push("default".to_string());
                        if !is_value {
                            attrs.push("skip_serializing_if = \"Option::is_none\"".to_string());
                        }
                    }
                    if !attrs.is_empty() {
                        let _ = writeln!(body, "    #[serde({})]", attrs.join(", "));
                    }
                    let _ = writeln!(body, "    pub {ident}: {ty},");
                }
                body.push('}');
            }
            Lang::Go | Lang::Schema | Lang::Yaml => {
                let mut rows: Vec<(String, String, String)> = vec![];
                let mut used: Vec<String> = vec![];
                for (k, t, opt) in fields {
                    let mut f = go_name(k);
                    if used.contains(&f) {
                        f = (2..).map(|n| format!("{f}{n}")).find(|n| !used.contains(n)).unwrap_or(f);
                    }
                    used.push(f.clone());
                    let mut ty = self.go(t, k);
                    let pointer_ok = !ty.starts_with('*') && !ty.starts_with("[]") && ty != "any";
                    if *opt && pointer_ok {
                        ty = format!("*{ty}");
                    }
                    let tag_key = k.replace('\\', "\\\\").replace('"', "\\\"").replace('`', "");
                    let tag = format!("`json:\"{}{}\"`", tag_key, if *opt { ",omitempty" } else { "" });
                    rows.push((f, ty, tag));
                }
                // Columns lined up as gofmt does.
                let w1 = rows.iter().map(|r| r.0.chars().count()).max().unwrap_or(0);
                let w2 = rows.iter().map(|r| r.1.chars().count()).max().unwrap_or(0);
                let _ = writeln!(body, "type {name} struct {{");
                for (f, ty, tag) in rows {
                    let _ = writeln!(body, "\t{f:<w1$} {ty:<w2$} {tag}");
                }
                body.push('}');
            }
        }
        self.defs[idx].1 = body;
        name
    }

    fn go(&mut self, t: &Ty, hint: &str) -> String {
        let base = match &t.k {
            K::Unknown | K::Any => return "any".to_string(),
            K::Bool => "bool".to_string(),
            K::Int => "int64".to_string(),
            K::Float => "float64".to_string(),
            K::Str => "string".to_string(),
            K::Arr(e) => return format!("[]{}", self.go(e, &singular(hint))),
            K::Obj(f) => self.obj(f, hint),
        };
        if t.null { format!("*{base}") } else { base }
    }

    fn ts(&mut self, t: &Ty, hint: &str) -> String {
        let base = match &t.k {
            K::Unknown if t.null => return "null".to_string(),
            K::Unknown | K::Any => "unknown".to_string(),
            K::Bool => "boolean".to_string(),
            K::Int | K::Float => "number".to_string(),
            K::Str => "string".to_string(),
            K::Arr(e) => {
                let inner = self.ts(e, &singular(hint));
                if inner.contains(' ') { format!("({inner})[]") } else { format!("{inner}[]") }
            }
            K::Obj(f) => self.obj(f, hint),
        };
        if t.null && base != "unknown" { format!("{base} | null") } else { base }
    }

    fn rs(&mut self, t: &Ty, hint: &str) -> String {
        let base = match &t.k {
            K::Unknown | K::Any => return "serde_json::Value".to_string(),
            K::Bool => "bool".to_string(),
            K::Int => "i64".to_string(),
            K::Float => "f64".to_string(),
            K::Str => "String".to_string(),
            K::Arr(e) => format!("Vec<{}>", self.rs(e, &singular(hint))),
            K::Obj(f) => self.obj(f, hint),
        };
        if t.null { format!("Option<{base}>") } else { base }
    }
}

fn is_ts_ident(k: &str) -> bool {
    let mut c = k.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_' || f == '$') && c.all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '$')
}

/// TypeScript interfaces or Rust serde structs for the value's shape. Array items are merged:
/// keys missing in some items become optional, null makes a type nullable.
pub fn codegen(v: &Value, lang: Lang, root: &str) -> String {
    if lang == Lang::Yaml {
        return to_yaml(v);
    }
    let root = if root.trim().is_empty() { "Root".to_string() } else { pascal(root) };
    let ty = infer(v);
    if lang == Lang::Schema {
        let mut s = match schema_of(&ty) {
            Value::Obj(o) => o,
            _ => vec![],
        };
        s.insert(0, ("$schema".to_string(), Value::Str("https://json-schema.org/draft/2020-12/schema".into())));
        s.insert(1, ("title".to_string(), Value::Str(root)));
        return to_text(&Value::Obj(s), Indent::Two) + "\n";
    }
    let mut g = Gen { lang, defs: vec![], seen: vec![] };
    let mut head = String::new();
    match &ty.k {
        K::Obj(f) if !ty.null => {
            g.obj(f, &root);
        }
        _ => {
            let item_hint = format!("{root}Item");
            let t = match lang {
                Lang::TypeScript => {
                    let inner = match &ty.k {
                        K::Arr(e) => {
                            let i = g.ts(e, &item_hint);
                            let i = if i.contains(' ') { format!("({i})[]") } else { format!("{i}[]") };
                            if ty.null { format!("{i} | null") } else { i }
                        }
                        _ => g.ts(&ty, &item_hint),
                    };
                    format!("export type {root} = {inner};")
                }
                Lang::Rust => {
                    let inner = match &ty.k {
                        K::Arr(e) => {
                            let i = format!("Vec<{}>", g.rs(e, &item_hint));
                            if ty.null { format!("Option<{i}>") } else { i }
                        }
                        _ => g.rs(&ty, &item_hint),
                    };
                    format!("pub type {root} = {inner};")
                }
                Lang::Go | Lang::Schema | Lang::Yaml => {
                    let inner = match &ty.k {
                        K::Arr(e) => format!("[]{}", g.go(e, &item_hint)),
                        _ => g.go(&ty, &item_hint),
                    };
                    format!("type {root} {inner}")
                }
            };
            head = t;
        }
    }
    let mut parts: Vec<String> = vec![];
    if lang == Lang::Rust {
        parts.push("use serde::{Deserialize, Serialize};".to_string());
    }
    if !head.is_empty() {
        parts.push(head);
    }
    parts.extend(g.defs.into_iter().map(|d| d.1));
    parts.join("\n\n") + "\n"
}

/// The JSON Schema of an inferred type (no `$defs`: objects are written in place).
fn schema_of(t: &Ty) -> Value {
    let s = |x: &str| Value::Str(x.to_string());
    let typed = |name: &str, null: bool| if null { Value::Arr(vec![s(name), s("null")]) } else { s(name) };
    let mut o: Vec<(String, Value)> = vec![];
    match &t.k {
        K::Unknown if t.null => o.push(("type".into(), s("null"))),
        K::Unknown | K::Any => {}
        K::Bool => o.push(("type".into(), typed("boolean", t.null))),
        K::Int => o.push(("type".into(), typed("integer", t.null))),
        K::Float => o.push(("type".into(), typed("number", t.null))),
        K::Str => o.push(("type".into(), typed("string", t.null))),
        K::Arr(e) => {
            o.push(("type".into(), typed("array", t.null)));
            o.push(("items".into(), schema_of(e)));
        }
        K::Obj(fields) => {
            o.push(("type".into(), typed("object", t.null)));
            o.push(("properties".into(), Value::Obj(fields.iter().map(|(k, ft, _)| (k.clone(), schema_of(ft))).collect())));
            let req: Vec<Value> = fields.iter().filter(|f| !f.2).map(|f| s(&f.0)).collect();
            if !req.is_empty() {
                o.push(("required".into(), Value::Arr(req)));
            }
        }
    }
    Value::Obj(o)
}

// ---------- YAML ----------

/// Whether a string can be written as a plain YAML scalar: it starts with a letter or `_`, holds
/// only letters, digits, spaces and `_ - . / ( ) @ +`, does not end with a space and is not a word
/// YAML (1.1 or 1.2) reads as a boolean or null. Anything else is quoted.
fn yaml_plain(s: &str) -> bool {
    let ok_char = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.' | '/' | '(' | ')' | '@' | '+');
    let reserved = ["true", "false", "yes", "no", "on", "off", "y", "n", "null"];
    s.starts_with(|c: char| c.is_alphabetic() || c == '_') && !s.ends_with(' ') && s.chars().all(ok_char) && !reserved.iter().any(|r| r.eq_ignore_ascii_case(s))
}

/// A YAML double-quoted scalar: JSON-style escapes, and \u for what YAML may not hold raw
/// (control chars, DEL and the C1 range, U+FFFE / U+FFFF).
fn yaml_quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn yaml_scalar(out: &mut String, v: &Value) {
    match v {
        Value::Str(s) if yaml_plain(s) => out.push_str(s),
        Value::Str(s) => yaml_quote(out, s),
        Value::Arr(_) => out.push_str("[]"),
        Value::Obj(_) => out.push_str("{}"),
        _ => write_val(out, v, Indent::Min, 0),
    }
}

/// A non-empty container as YAML lines at `ind` spaces; with `inline_first` the first line goes
/// right after what is already written (the "- " of a list item).
fn yaml_block(out: &mut String, v: &Value, ind: usize, inline_first: bool) {
    let open = |x: &Value| matches!(x, Value::Arr(a) if !a.is_empty()) || matches!(x, Value::Obj(o) if !o.is_empty());
    let lead = |out: &mut String, i: usize| {
        if i > 0 || !inline_first {
            for _ in 0..ind {
                out.push(' ');
            }
        }
    };
    match v {
        Value::Arr(a) => {
            for (i, x) in a.iter().enumerate() {
                lead(out, i);
                out.push_str("- ");
                if open(x) {
                    yaml_block(out, x, ind + 2, true);
                } else {
                    yaml_scalar(out, x);
                    out.push('\n');
                }
            }
        }
        Value::Obj(o) => {
            for (i, (k, x)) in o.iter().enumerate() {
                lead(out, i);
                if yaml_plain(k) {
                    out.push_str(k);
                } else {
                    yaml_quote(out, k);
                }
                out.push(':');
                if open(x) {
                    out.push('\n');
                    yaml_block(out, x, ind + 2, false);
                } else {
                    out.push(' ');
                    yaml_scalar(out, x);
                    out.push('\n');
                }
            }
        }
        _ => {
            yaml_scalar(out, v);
            out.push('\n');
        }
    }
}

/// The value as block-style YAML (keys in their order, numbers as written, strings quoted only
/// when a plain scalar would read as something else).
pub fn to_yaml(v: &Value) -> String {
    let mut out = String::new();
    yaml_block(&mut out, v, 0, false);
    if out.is_empty() {
        // An empty array or object.
        yaml_scalar(&mut out, v);
        out.push('\n');
    }
    out
}

// ---------- nested JSON strings ----------

/// Strings whose text is a JSON object or array (a payload logged as text: `"{\"a\":1}"`)
/// replaced by the parsed value, all the way down (inside what was parsed too). A string is
/// left as it is when expanding it would nest deeper than MAX_DEPTH or lose a half surrogate
/// pair (`lone_surrogate`). Returns how many strings
/// were replaced.
pub fn expand_json_strings(v: &mut Value) -> usize {
    fn walk(v: &mut Value, depth: usize) -> usize {
        match v {
            Value::Str(s) => {
                let t = s.trim();
                let looks = (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']'));
                let Some(mut inner) = looks.then(|| parse(t).ok().filter(|_| lone_surrogate(t).is_none())).flatten() else { return 0 };
                let n = 1 + walk(&mut inner, depth);
                if depth + stats(&inner).depth > MAX_DEPTH {
                    return 0;
                }
                *v = inner;
                n
            }
            Value::Arr(a) => a.iter_mut().map(|x| walk(x, depth + 1)).sum(),
            Value::Obj(o) => o.iter_mut().map(|(_, x)| walk(x, depth + 1)).sum(),
            _ => 0,
        }
    }
    walk(v, 0)
}

/// A file's text: UTF-8, or UTF-16 with a byte order mark (what `>` writes in Windows
/// PowerShell), without the mark. None when it is neither.
pub fn decode_text(bytes: Vec<u8>) -> Option<String> {
    let units = |f: fn([u8; 2]) -> u16| bytes[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<u16>>();
    let wide = match bytes.get(..2) {
        Some([0xff, 0xfe]) => Some(units(u16::from_le_bytes)),
        Some([0xfe, 0xff]) => Some(units(u16::from_be_bytes)),
        _ => None,
    };
    match wide {
        Some(u) if bytes.len() % 2 == 0 => String::from_utf16(&u).ok(),
        Some(_) => None,
        None => String::from_utf8(bytes).ok().map(|s| s.trim_start_matches('\u{feff}').to_string()),
    }
}

/// The part of a line longer than `cut` bytes to show: its start, or from a little before byte
/// `mark` when that is further in. Both ends on char boundaries.
pub fn line_window(line: &str, cut: usize, mark: Option<usize>) -> (usize, usize) {
    let floor = |mut i: usize| {
        i = i.min(line.len());
        while !line.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let from = match mark {
        Some(m) if line.len() > cut && m > 60 => floor(m.min(line.len()) - 40.min(m.min(line.len()))),
        _ => 0,
    };
    (from, floor(from + cut))
}

// ---------- stats ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub objects: usize,
    pub arrays: usize,
    pub keys: usize,
    pub strings: usize,
    pub numbers: usize,
    pub bools: usize,
    pub nulls: usize,
    /// Levels of nested containers (a scalar is 0, `{}` is 1, `{"a":[]}` is 2).
    pub depth: usize,
}

pub fn stats(v: &Value) -> Stats {
    let mut s = Stats::default();
    let mut stack = vec![(v, 0usize)];
    while let Some((v, d)) = stack.pop() {
        match v {
            Value::Null => s.nulls += 1,
            Value::Bool(_) => s.bools += 1,
            Value::Num(_) => s.numbers += 1,
            Value::Str(_) => s.strings += 1,
            Value::Arr(a) => {
                s.arrays += 1;
                s.depth = s.depth.max(d + 1);
                stack.extend(a.iter().map(|x| (x, d + 1)));
            }
            Value::Obj(o) => {
                s.objects += 1;
                s.keys += o.len();
                s.depth = s.depth.max(d + 1);
                stack.extend(o.iter().map(|x| (&x.1, d + 1)));
            }
        }
    }
    s
}

/// "1.2 KB", "3.4 MB".
pub fn human_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / 1024.0 / 1024.0)
    }
}

/// Byte offset where each line starts.
pub fn line_starts(s: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(s.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1));
    v
}

/// What a run of JSON text is, for syntax colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tok {
    Key,
    Str,
    Num,
    Lit,
    Punct,
    Plain,
}

/// Splits (possibly broken) JSON text into coloured runs: (start byte, kind), each run up to the
/// next one's start. Whitespace joins the run before it; every start is a char boundary.
pub fn tokens(s: &str) -> Vec<(usize, Tok)> {
    let b = s.as_bytes();
    let mut runs: Vec<(usize, Tok)> = vec![];
    let mut i = 0usize;
    while i < b.len() {
        let (end, tok) = match b[i] {
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let j = (j + usize::from(j < b.len() && b[j] == b'"')).min(b.len());
                let mut k = j;
                while k < b.len() && matches!(b[k], b' ' | b'\t' | b'\r') {
                    k += 1;
                }
                (j, if b.get(k) == Some(&b':') { Tok::Key } else { Tok::Str })
            }
            b'-' | b'0'..=b'9' => {
                let mut j = i + 1;
                while j < b.len() && matches!(b[j], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    j += 1;
                }
                (j, Tok::Num)
            }
            b'a'..=b'z' => {
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                (j, if matches!(&s[i..j], "true" | "false" | "null") { Tok::Lit } else { Tok::Plain })
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => (i + 1, Tok::Punct),
            b' ' | b'\t' | b'\n' | b'\r' => (i + 1, runs.last().map_or(Tok::Plain, |r| r.1)),
            _ => (i + 1, Tok::Plain),
        };
        // An escape before a multi-byte char can stop inside it: move on to the char's end.
        let mut end = end.min(b.len());
        while end < b.len() && !s.is_char_boundary(end) {
            end += 1;
        }
        if runs.last().is_none_or(|r| r.1 != tok) {
            runs.push((i, tok));
        }
        i = end;
    }
    runs
}

// ---- LOGIC END ----

// ---- UI ----

use crate::i18n::{t, tf};
use crate::icons;
use crate::kit;
use crate::tb_markdown::{file_name, hash_of, keep_eol, same_path, split_eol, stamp_of, Stamp};
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Inputs above this are shown in a virtual read-only viewer instead of the editor.
const LARGE: usize = 512 * 1024;
/// A line longer than this sends the input to the viewer too.
const LONG_LINE: usize = 64 * 1024;
/// Outputs (CSV) above this are shown in the virtual viewer too.
const OUT_LARGE: usize = 200 * 1024;
/// The most rows the tree lists.
const TREE_CAP: usize = 200_000;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MONO: f32 = 13.0;
/// The height of the editor's status bar.
const STATUS_H: f32 = 30.0;
/// The space around the text of the paste boxes. Set on the frame: egui ignores `TextEdit::margin`
/// when a frame is given, and the text touched the border.
const BOX_PAD: egui::Margin = egui::Margin::symmetric(8, 6);

const SAMPLE: &str = r#"{
  "store": "DevSuite Books",
  "open": true,
  "rating": 4.7,
  "address": { "city": "Hà Nội", "street": "12 Tràng Tiền", "zip": "100000" },
  "books": [
    { "id": 1, "title": "Rust in Action", "price": 39.5, "tags": ["rust", "systems"], "author": { "name": "Tim McNamara" } },
    { "id": 2, "title": "Designing Data-Intensive Applications", "price": 45, "tags": ["data"], "author": { "name": "Martin Kleppmann" }, "inStock": false },
    { "id": 3, "title": "The Pragmatic Programmer", "price": 32.99, "tags": [], "author": { "name": "Dave Thomas" }, "inStock": true, "note": null }
  ]
}
"#;

fn spawn<T: Send + 'static>(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    // A big stack: the parser and writer recurse once per nesting level (up to MAX_DEPTH).
    let _ = std::thread::Builder::new().name("tb-json".into()).stack_size(32 << 20).spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    rx
}

/// A result computed on a worker thread for a key; the last finished one stays readable while a
/// newer one is computed.
struct Bg<K, T> {
    done: Option<(K, T)>,
    pending: Option<(K, mpsc::Receiver<T>)>,
    /// A key whose worker died without a result (a panic): not started again, or a job that
    /// always fails would be respawned on every frame.
    failed: Option<K>,
}

impl<K, T> Default for Bg<K, T> {
    fn default() -> Self {
        Self { done: None, pending: None, failed: None }
    }
}

impl<K: PartialEq + Clone, T: Send + 'static> Bg<K, T> {
    /// Takes a finished result in; true when one arrived.
    fn poll(&mut self) -> bool {
        let Some((k, rx)) = &self.pending else { return false };
        match rx.try_recv() {
            Ok(v) => {
                let k = k.clone();
                self.pending = None;
                self.done = Some((k, v));
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.failed = self.pending.take().map(|p| p.0);
                false
            }
        }
    }
    fn has(&self, key: &K) -> bool {
        self.done.as_ref().is_some_and(|d| d.0 == *key) || self.pending.as_ref().is_some_and(|d| d.0 == *key) || self.failed.as_ref() == Some(key)
    }
    fn start(&mut self, ctx: &egui::Context, key: K, f: impl FnOnce() -> T + Send + 'static) {
        self.pending = Some((key, spawn(ctx, f)));
    }
    fn get(&self) -> Option<&T> {
        self.done.as_ref().map(|d| &d.1)
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

/// How a file's bytes are text.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Enc {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl Enc {
    fn of(bytes: &[u8]) -> Enc {
        match bytes {
            [0xef, 0xbb, 0xbf, ..] => Enc::Utf8Bom,
            [0xff, 0xfe, ..] => Enc::Utf16Le,
            [0xfe, 0xff, ..] => Enc::Utf16Be,
            _ => Enc::Utf8,
        }
    }

    /// Writes `s` to `path` in this encoding, atomically.
    fn write(self, path: &Path, s: &str) -> Result<(), String> {
        let wide = |f: fn(u16) -> [u8; 2]| std::iter::once(0xfeff).chain(s.encode_utf16()).flat_map(f).collect::<Vec<u8>>();
        match self {
            Enc::Utf8 => crate::theme::write_atomic(path, s),
            Enc::Utf8Bom => crate::theme::write_atomic(path, &format!("\u{feff}{s}")),
            Enc::Utf16Le => crate::tb_image::write_bytes_atomic(path, &wide(u16::to_le_bytes)),
            Enc::Utf16Be => crate::tb_image::write_bytes_atomic(path, &wide(u16::to_be_bytes)),
        }
    }
}

/// The file the editor's text was read from or saved to. The editor has `\n` line ends; the
/// file keeps its own, and its encoding.
#[derive(Clone, Debug)]
struct DocFile {
    path: PathBuf,
    enc: Enc,
    crlf: bool,
    /// The file's stamp and the hash of its text (with `\n`) when last read or written here.
    stamp: Option<Stamp>,
    hash: u64,
}

/// A text the toolbar's undo or redo puts back, with the file it belongs to: another file's text
/// must never be saved under the name of the one open now.
struct Step {
    text: String,
    file: Option<DocFile>,
}

/// How saving the document went.
enum Wrote {
    Done(DocFile),
    /// Not written: the file holds something else than what was last read or written here.
    Conflict,
    Failed(String),
}

/// A file's bytes, unless there are too many of them.
fn read_capped(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE {
        return Err(tf(format!("Tệp quá lớn ({}), tối đa 64 MB", human_bytes(len as usize))));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// Reads a file for the editor (worker thread). The stamp is taken first, so a change made while
/// it is read is noticed when saving.
fn read_doc(path: PathBuf) -> Result<(String, DocFile), String> {
    let stamp = stamp_of(&path);
    let bytes = read_capped(&path)?;
    let enc = Enc::of(&bytes);
    let text = decode_text(bytes).ok_or_else(|| t("Tệp không phải văn bản UTF-8").to_string())?;
    let (text, crlf) = split_eol(text);
    let hash = hash_of(&text);
    Ok((text, DocFile { path, enc, crlf, stamp, hash }))
}

/// Mixed line ends are worked out line by line only up to this size.
const MIXED_MAX: usize = 4 * 1024 * 1024;

/// Writes `text` to `f` (worker thread), unless the file was changed by something else since; `force`
/// writes anyway.
fn write_doc(text: &str, mut f: DocFile, force: bool) -> Wrote {
    let hash = hash_of(text);
    let mut old = None;
    if !force {
        let now = stamp_of(&f.path);
        old = read_capped(&f.path).ok().and_then(decode_text);
        if now.is_some() && now != f.stamp {
            let disk = old.as_ref().map(|s| hash_of(&split_eol(s.clone()).0));
            // Not readable as text: changed too.
            if disk.is_none_or(|d| d != f.hash && d != hash) {
                return Wrote::Conflict;
            }
        }
    }
    let old = old.filter(|o| o.len() <= MIXED_MAX);
    if let Err(e) = f.enc.write(&f.path, &keep_eol(text, old.as_deref(), f.crlf)) {
        return Wrote::Failed(e);
    }
    f.stamp = stamp_of(&f.path);
    f.hash = hash;
    Wrote::Done(f)
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum View {
    Tree,
    Query,
    Csv,
    Code,
    Stats,
    Diff,
    Schema,
}

/// Where an opened file goes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Dest {
    Editor,
    Csv,
    Diff,
    Schema,
}

/// Which differences the diff list shows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum DiffShow {
    All,
    Added,
    Removed,
    Changed,
}

/// Differences kept for the list.
const DIFF_CAP: usize = 20_000;
/// Schema errors kept for the list.
const SCHEMA_CAP: usize = 20_000;

type SchemaOut = Result<(Arc<Vec<SchemaErr>>, usize), String>;

type DiffOut = Result<(Arc<Vec<DiffItem>>, (usize, usize, usize)), String>;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum CsvDir {
    ToCsv,
    FromCsv,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
enum Delim {
    Auto,
    Comma,
    Semi,
    Tab,
}

impl Delim {
    fn ch(self) -> Option<char> {
        match self {
            Delim::Auto => None,
            Delim::Comma => Some(','),
            Delim::Semi => Some(';'),
            Delim::Tab => Some('\t'),
        }
    }
}

/// What the page keeps between runs (native-tb-json.json).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    indent: Indent,
    view: View,
    lang: Lang,
    root: String,
    flatten: bool,
    out_delim: Delim,
    in_delim: Delim,
    csv_dir: CsvDir,
    split: f32,
    /// The editor's share of the height in the narrow (stacked) layout.
    split_v: f32,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { indent: Indent::Two, view: View::Tree, lang: Lang::TypeScript, root: "Root".into(), flatten: true, out_delim: Delim::Comma, in_delim: Delim::Auto, csv_dir: CsvDir::ToCsv, split: 0.5, split_v: 0.45 }
    }
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-json.json")
}

/// Runs `write` for snapshot number `my` unless a newer snapshot was issued (it writes itself)
/// or already written, so threads finishing out of order never leave an older file behind.
fn newest_write(seq: &AtomicU64, lock: &Mutex<u64>, my: u64, write: impl FnOnce()) -> bool {
    let mut last = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *last >= my || seq.load(Ordering::SeqCst) != my {
        return false;
    }
    write();
    *last = my;
    true
}

// Settings are read with `theme::load_or_keep`: a file that cannot be read or parsed is kept (a
// `.bad-<ms>` copy is made of a broken one), is never written in this run, and its problem is
// shown once as a toast.
static LOAD_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Loads `path` with [`crate::theme::load_or_keep`]; `keep` is set while the file must not be
/// written. No copy is made in tests or screenshot runs.
fn load_kept<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep: &std::sync::atomic::AtomicBool) -> T {
    let k = crate::theme::load_or_keep::<T>(path, !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
    keep.store(k.blocked, std::sync::atomic::Ordering::Relaxed);
    if let Some(m) = k.problem {
        LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    }
    k.value
}

/// Shows (once) what went wrong loading the settings.
fn show_load_problems(ctx: &egui::Context) {
    let list = std::mem::take(&mut *LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in list {
        kit::toast(ctx, kit::Kind::Error, m);
    }
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn load_saved() -> Saved {
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// A parse of one version of the input.
struct Parsed {
    doc: Result<Arc<Value>, ParseError>,
    stats: Stats,
    min_len: usize,
    ms: f64,
    /// See `lone_surrogate`.
    lone: Option<usize>,
}

fn parse_job(text: String) -> Parsed {
    let t0 = Instant::now();
    match parse(&text) {
        Ok(v) => {
            let stats = stats(&v);
            let min_len = to_text(&v, Indent::Min).len();
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            // The text is dropped here, off the UI thread.
            Parsed { doc: Ok(Arc::new(v)), stats, min_len, ms, lone: lone_surrogate(&text) }
        }
        Err(e) => Parsed { doc: Err(e), stats: Stats::default(), min_len: 0, ms: t0.elapsed().as_secs_f64() * 1000.0, lone: None },
    }
}

/// The last input that parsed: the views on the right show it.
#[derive(Clone)]
struct Good {
    gen: u64,
    doc: Arc<Value>,
    stats: Stats,
    min_len: usize,
    ms: f64,
    /// See `lone_surrogate`.
    lone: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Format,
    Minify,
    Sort,
    Escape,
    Unescape,
    FromCsv,
    Repair,
    Flatten,
    Unflatten,
    SortArrays,
    /// JSON Lines / concatenated values → one array.
    LinesToArray,
    /// An array → JSON Lines.
    ArrayToLines,
    /// Strings holding JSON → the values they hold.
    ExpandStrings,
}

type Rows = Arc<Vec<Box<[u32]>>>;
/// A node to copy the value of: its steps and the indent (None: minified).
type CopyReq = (Vec<u32>, Option<Indent>);
/// Search in the tree: the results in order, whether they stopped at the cap, the same as a set.
type FindOut = (Arc<Vec<Vec<u32>>>, bool, Arc<HashSet<Vec<u32>>>);
type QueryOut = Result<(Arc<Vec<Vec<u32>>>, bool), String>;
/// The arrays the CSV can be made from (see `csv_sources`) and the one picked when none is chosen.
type CsvSources = (Vec<(Vec<u32>, String, usize)>, Option<usize>);
/// A text box's coloured text (and whether for the dark theme), kept while both stay the same.
/// Never the laid-out galley: it points into the glyph atlas, which a font added later replaces.
type Laid = Option<(bool, egui::text::LayoutJob)>;
/// Steps back the toolbar keeps, and the most text they may hold.
const UNDO_STEPS: usize = 20;
const UNDO_BYTES: usize = 96 * 1024 * 1024;

struct Tree {
    /// Containers shallower than this are open unless toggled.
    auto: usize,
    toggled: HashSet<Vec<u32>>,
    ver: u64,
    rows: Bg<(u64, u64), Rows>,
    sel: Option<Vec<u32>>,
    /// Scroll the selected row into view once the rows are current.
    reveal: bool,
    /// Everything but the way to the selected row was closed, to get it within TREE_CAP rows.
    alone: bool,
}

impl Default for Tree {
    fn default() -> Self {
        Tree { auto: 2, toggled: HashSet::new(), ver: 0, rows: Bg::default(), sel: None, reveal: false, alone: false }
    }
}

impl Tree {
    fn is_open(&self, s: &[u32]) -> bool {
        (s.len() < self.auto) != self.toggled.contains(s)
    }
    fn toggle(&mut self, s: &[u32]) {
        if !self.toggled.remove(s) {
            self.toggled.insert(s.to_vec());
        }
        self.ver += 1;
    }
    fn set_all(&mut self, open: bool) {
        self.auto = if open { usize::MAX } else { 1 };
        self.toggled.clear();
        self.ver += 1;
    }
}

pub struct State {
    input: String,
    /// Bumped on every change of the input.
    gen: u64,
    /// When the input was last typed in; None parses at once.
    edited: Option<Instant>,
    parse: Bg<u64, Parsed>,
    good: Option<Good>,
    lines: (u64, Arc<Vec<usize>>),
    line_count: (u64, usize),
    s: Saved,
    saved: Saved,
    /// The file Ctrl+S writes to; None: it asks.
    file: Option<DocFile>,
    /// Bumped when `file` becomes another one: a save that ends later does not bring it back.
    file_ver: u64,
    /// The input's hash, by input version.
    input_hash: std::cell::Cell<(u64, u64)>,
    /// The document being written: (`file_ver`, how it went).
    doc_job: Bg<u64, Wrote>,
    /// The file changed on disk: asks before writing over it.
    conflict: bool,
    /// The editor's own Ctrl+Z starts anew: it must not bring back another file's text.
    forget_undo: bool,
    /// The running action makes another document, not a new form of the one open.
    detach: bool,
    /// The texts the toolbar's actions replaced, oldest first.
    undo: Vec<Step>,
    /// The texts undos replaced, put back by "Làm lại" (cleared by any new change).
    redo: Vec<Step>,
    /// What "Xoá", an opened file or a generated schema took out of the CSV box, document B and
    /// the schema box, to put back.
    dropped: [String; 3],
    /// What was done, the new text, and whether it lost a `lone_surrogate`.
    action: Bg<u64, (String, Result<String, String>, bool)>,
    seq: u64,
    jump: Option<usize>,
    force_edit: bool,
    big_goto: Option<usize>,
    hl: Laid,
    tree: Tree,
    q_text: String,
    q_res: Bg<(u64, String), QueryOut>,
    /// The example queries of a version of the document.
    q_examples: (u64, Vec<String>),
    /// The keys that can come next in the query box: (key, whole query).
    q_next: Bg<(u64, String), Arc<Vec<(String, String)>>>,
    /// Put the focus in the query box, the cursor at its end.
    q_focus: bool,
    /// The path of the array chosen for the CSV ("$": the whole document); None: picked for you.
    csv_src: Option<String>,
    csv_srcs: (u64, CsvSources),
    csv_out: Bg<(u64, char, bool, Vec<u32>), Result<(Arc<String>, usize, usize, Arc<Vec<usize>>), String>>,
    csv_in: String,
    code_out: Bg<(u64, Lang, String), Arc<String>>,
    /// The generated code's colours.
    code_hl: crate::syntax::Cache,
    /// A file being read: (where it goes, its text and, for the editor, the file).
    open_file: Bg<u64, (Dest, Result<(String, Option<DocFile>), String>)>,
    /// The second document of the diff, its version and when it was last typed in.
    diff_b: String,
    diff_gen: u64,
    diff_edited: Option<Instant>,
    diff_res: Bg<(u64, u64, bool), DiffOut>,
    diff_show: DiffShow,
    /// "Sort arrays": the dotted key and the direction.
    sort_key: String,
    sort_desc: bool,
    /// The schema to validate against, its version and when it was last typed in.
    schema_text: String,
    schema_gen: u64,
    schema_edited: Option<Instant>,
    schema_res: Bg<(u64, u64), SchemaOut>,
    /// The schema box's coloured layout, kept while its text does not change.
    schema_hl: Laid,
    diff_hl: Laid,
    /// "Generate from document": the schema text being made.
    schema_make: Bg<u64, String>,
    schema_confirm: bool,
    /// A copy whose text is made on a worker (values of big documents): (text, toast).
    /// The text, what to say, and whether it lost a `lone_surrogate`.
    copy_out: Bg<u64, (String, String, bool)>,
    /// A file being written: the message to show.
    save_job: Bg<u64, Result<String, String>>,
    /// The longest line of the input, by input version.
    long_line: (u64, usize),
    /// Search in the tree: the text, its results and which result is shown.
    find: String,
    find_res: Bg<(u64, String), FindOut>,
    find_at: Option<usize>,
    find_focus: bool,
    /// The parse error's char index: (input version, byte offset, char index).
    err_ci: (u64, usize, usize),
    /// "So sánh": ignore the order of array items.
    diff_unordered: bool,
    /// The place last shown with "Hiện trong ô soạn thảo", for the read-only viewer: (input version, offset).
    big_mark: (u64, usize),
    /// Screenshot runs only: open the "Biến đổi" menu once.
    demo_menu: bool,
    /// The input version and the action of the running action.
    action_from: (u64, Act),
    /// The editor's cursor (char index), while the editor is shown.
    cursor: Option<usize>,
    /// The JSONPath at the cursor: (input version, cursor, path).
    cursor_path: (u64, usize, String),
}

impl Default for State {
    fn default() -> Self {
        let s = load_saved();
        // Screenshot runs only: DEVSUITE_NATIVE_JSON = "sample" (the example document), "full" (also
        // a query, a document B, a CSV and a schema), "bad" (a document with an error), "menu" (the
        // "Biến đổi" menu open), "find" (a search), "next" (a half-typed query), "file:<path>"
        // or "conflict:<path>" (that file open, and the question about a change on disk).
        let demo = std::env::var_os("DEVSUITE_NATIVE_SHOT").and_then(|_| std::env::var("DEVSUITE_NATIVE_JSON").ok()).unwrap_or_default();
        let full = matches!(demo.as_str(), "full" | "menu" | "find" | "next") || demo.starts_with("file:");
        let opened = demo.strip_prefix("file:").or(demo.strip_prefix("conflict:")).and_then(|f| read_doc(f.into()).ok());
        State {
            input: match demo.as_str() {
                "bad" => SAMPLE.replacen("4.7,", "4.7", 1),
                d => match &opened {
                    Some((s, _)) => s.clone(),
                    None if full || d == "sample" => SAMPLE.into(),
                    None => String::new(),
                },
            },
            conflict: opened.is_some() && demo.starts_with("conflict:"),
            file: opened.map(|o| o.1),
            file_ver: 0,
            input_hash: (u64::MAX, 0).into(),
            doc_job: Bg::default(),
            forget_undo: false,
            detach: false,
            gen: 0,
            edited: None,
            parse: Bg::default(),
            good: None,
            lines: (u64::MAX, Arc::new(vec![0])),
            line_count: (u64::MAX, 1),
            saved: s.clone(),
            s,
            undo: vec![],
            redo: vec![],
            dropped: Default::default(),
            action: Bg::default(),
            seq: 0,
            jump: None,
            force_edit: false,
            big_goto: None,
            hl: None,
            tree: Tree::default(),
            q_text: if demo == "next" { "$.books[*].t".into() } else if full { "$.books[?(@.price < 40)]".into() } else { String::new() },
            q_res: Bg::default(),
            q_examples: (u64::MAX, vec![]),
            q_next: Bg::default(),
            q_focus: false,
            csv_src: None,
            csv_srcs: (u64::MAX, (vec![], None)),
            csv_out: Bg::default(),
            csv_in: if full { "id,name,address.city,note\n1,Lê Minh Anh,Hà Nội,\"Khách quen, giao buổi sáng\"\n2,Trần Quốc Bảo,Đà Nẵng,\n".into() } else { String::new() },
            code_out: Bg::default(),
            code_hl: Default::default(),
            open_file: Bg::default(),
            diff_b: if full { SAMPLE.replace("39.5", "41").replace(", \"note\": null", "") } else { String::new() },
            diff_gen: 0,
            diff_edited: None,
            diff_res: Bg::default(),
            diff_show: DiffShow::All,
            sort_key: String::new(),
            sort_desc: false,
            schema_text: if full { r#"{"required": ["owner"], "properties": {"rating": {"type": "string"}}}"#.into() } else { String::new() },
            schema_gen: 0,
            schema_edited: None,
            schema_res: Bg::default(),
            schema_hl: None,
            diff_hl: None,
            schema_make: Bg::default(),
            schema_confirm: false,
            copy_out: Bg::default(),
            save_job: Bg::default(),
            long_line: (u64::MAX, 0),
            find: if demo == "find" { "rust".into() } else { String::new() },
            find_res: Bg::default(),
            find_at: None,
            find_focus: false,
            err_ci: (u64::MAX, 0, 0),
            diff_unordered: false,
            big_mark: (u64::MAX, 0),
            demo_menu: demo == "menu",
            action_from: (0, Act::Format),
            cursor: None,
            cursor_path: (u64::MAX, 0, String::new()),
        }
    }
}

/// Key, string, number and literal colours.
fn syn(p: &Palette) -> [Color32; 4] {
    if p.dark {
        [Color32::from_rgb(0x7c, 0xc4, 0xfa), Color32::from_rgb(0x9f, 0xd4, 0x9a), Color32::from_rgb(0xf2, 0xb2, 0x77), Color32::from_rgb(0xd5, 0xa6, 0xf7)]
    } else {
        [Color32::from_rgb(0x0b, 0x5c, 0xad), Color32::from_rgb(0x1a, 0x7f, 0x37), Color32::from_rgb(0xb3, 0x59, 0x00), Color32::from_rgb(0x82, 0x50, 0xdf)]
    }
}

fn red(p: &Palette) -> Color32 {
    if p.dark { Color32::from_rgb(0xf8, 0x71, 0x6c) } else { Color32::from_rgb(0xcf, 0x22, 0x2e) }
}

/// JSON syntax colours for the editor (tolerant of broken input).
fn highlight(s: &str, p: &Palette) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(MONO);
    let [key, string, num, lit] = syn(p);
    let mut job = egui::text::LayoutJob::default();
    let runs = tokens(s);
    for (n, (a, tok)) in runs.iter().enumerate() {
        let z = runs.get(n + 1).map_or(s.len(), |r| r.0);
        let c = match tok {
            Tok::Key => key,
            Tok::Str => string,
            Tok::Num => num,
            Tok::Lit => lit,
            Tok::Punct => p.fg2,
            Tok::Plain => p.fg,
        };
        job.append(&s[*a..z], 0.0, egui::TextFormat::simple(font.clone(), c));
    }
    job
}

fn copy(ctx: &egui::Context, text: String, what: &'static str) {
    ctx.copy_text(text);
    kit::toast(ctx, kit::Kind::Ok, what);
}

/// The text a "copy value" gives: a string's own text, anything else as JSON.
fn value_text(v: &Value, ind: Indent) -> String {
    match v {
        Value::Str(s) => s.clone(),
        _ => to_text(v, ind),
    }
}

/// The JSON of the first of `nodes`, or of all of them as an array.
fn nodes_text(doc: &Value, nodes: &[Vec<u32>], list: bool, ind: Indent) -> String {
    if list {
        return to_text(&Value::Arr(nodes.iter().filter_map(|s| resolve(doc, s).cloned()).collect()), ind);
    }
    nodes.first().and_then(|s| resolve(doc, s)).map_or(String::new(), |v| to_text(v, ind))
}

fn kind_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Num(_) => t("số"),
        Value::Str(_) => t("chuỗi"),
        Value::Arr(_) => t("mảng"),
        Value::Obj(_) => t("đối tượng"),
    }
}

fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// A small icon button painted at `rect` (row actions).
fn row_icon(ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, id: egui::Id, icon: &str, tip: &str) -> bool {
    let r = ui.interact(rect, id, Sense::click());
    let bg = if r.hovered() { crate::theme::bg4(p) } else { p.bg3 };
    ui.painter().rect_filled(rect, 5.0, bg);
    icons::paint(ui, rect.shrink(4.0), icon, 14.0, if r.hovered() { p.fg } else { p.fg2 });
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r.on_hover_text(tip).clicked()
}

/// A virtual read-only text view (line numbers, only the visible lines laid out): for inputs
/// and outputs too big for a text editor. `mark` is the byte offset of the error, or of a place to
/// show: a line too long to show whole is shown around it. Returns the view's response (click
/// focuses it).
fn viewer(ui: &mut egui::Ui, p: &Palette, id: &str, text: &str, starts: &[usize], err_line: Option<usize>, goto: Option<usize>, mark: Option<usize>) -> egui::Response {
    let font = egui::FontId::monospace(MONO);
    let row_h = ui.fonts_mut(|f| f.row_height(&font)).ceil() + 2.0;
    let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
    let n = starts.len();
    let gutter = 18.0 + cw * n.to_string().len().max(2) as f32;
    let outer = ui.available_rect_before_wrap();
    // Registered before the scroll area, so its scroll bars stay on top of it.
    let resp = ui.interact(outer, ui.scope_id().with((id, "focus")), Sense::click());
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut sa = egui::ScrollArea::both().id_salt(id).auto_shrink(false);
    if let Some(l) = goto {
        sa = sa.vertical_scroll_offset(((l as f32 - 5.0) * row_h).max(0.0));
    }
    const CUT: usize = 4000;
    let red = red(p);
    sa.show_rows(ui, row_h, n, |ui, range| {
        // (line, its shown part, bytes left out before and after it, the mark in the shown part)
        let lines: Vec<(usize, &str, usize, usize, Option<usize>)> = range
            .map(|l| {
                let a = starts[l];
                let z = starts.get(l + 1).map_or(text.len(), |e| e.saturating_sub(1)).max(a);
                let line = text[a..z].trim_end_matches('\r');
                let m = mark.filter(|m| (a..=a + line.len()).contains(m)).map(|m| m - a);
                let (from, to) = line_window(line, CUT, m);
                (l, &line[from..to], from, line.len() - to, m.map(|m| m - from))
            })
            .collect();
        let widest = lines.iter().map(|x| x.1.chars().count() + if x.2 > 0 { 20 } else { 0 } + if x.3 > 0 { 16 } else { 0 }).max().unwrap_or(0);
        let w = (gutter + 16.0 + widest as f32 * cw).max(ui.available_width());
        for (l, line, before, rest, m) in lines {
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::hover());
            if err_line == Some(l + 1) {
                ui.painter().rect_filled(r, 0.0, red.gamma_multiply(0.14));
            }
            let g = egui::Rect::from_min_size(r.min, Vec2::new(gutter, row_h));
            ui.painter().rect_filled(g, 0.0, p.bg2);
            ui.painter().text(egui::pos2(g.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, (l + 1).to_string(), font.clone(), if err_line == Some(l + 1) { red } else { p.fg3 });
            let mut x = g.right() + 8.0;
            if before > 0 {
                let r = ui.painter().text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, format!("(+{}) …", human_bytes(before)), egui::FontId::proportional(11.5), p.fg3);
                x = r.right() + 6.0;
            }
            // The exact spot: a tinted cell with a thick underline, as in the editor.
            if let Some(m) = m.filter(|m| line.is_char_boundary(*m)) {
                let mx = x + ui.painter().layout_no_wrap(line[..m].to_string(), font.clone(), p.fg).size().x;
                let c = if err_line == Some(l + 1) { red } else { p.accent };
                let cell = egui::Rect::from_x_y_ranges(mx..=mx + cw.max(4.0), r.top()..=r.bottom());
                ui.painter().rect_filled(cell, 2.0, c.gamma_multiply(0.28));
                ui.painter().rect_filled(egui::Rect::from_x_y_ranges(cell.x_range(), cell.bottom() - 2.0..=cell.bottom()), 0.0, c);
            }
            let gal = ui.painter().layout_no_wrap(line.to_string(), font.clone(), p.fg);
            let tw = gal.size().x;
            ui.painter().galley(egui::pos2(x, r.center().y - gal.size().y / 2.0), gal, p.fg);
            if rest > 0 {
                ui.painter().text(egui::pos2(x + tw + 6.0, r.center().y), egui::Align2::LEFT_CENTER, format!("… (+{})", human_bytes(rest)), egui::FontId::proportional(11.5), p.fg3);
            }
        }
    });
    resp
}

/// Lays a text box out without wrapping: rows of a table or lines of code broken at the box's edge
/// cannot be told apart (the box scrolls sideways instead).
fn unwrapped(ui: &egui::Ui, buf: &dyn egui::TextBuffer, _width: f32) -> Arc<egui::Galley> {
    let job = egui::text::LayoutJob::simple(buf.as_str().to_string(), egui::FontId::monospace(MONO), ui.visuals().text_color(), f32::INFINITY);
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Lays a JSON text box out: coloured, not wrapped (egui keeps the galley while it is valid).
fn json_layout(ui: &egui::Ui, buf: &dyn egui::TextBuffer, p: &Palette, hl: &mut Laid) -> Arc<egui::Galley> {
    let job = json_job(buf.as_str(), p, hl);
    ui.fonts_mut(|f| f.layout_job(job))
}

/// `highlight` for a text box; `hl` keeps the last one: colouring a big text on every frame would
/// make the page sluggish.
fn json_job(s: &str, p: &Palette, hl: &mut Laid) -> egui::text::LayoutJob {
    if let Some((_, job)) = hl.as_ref().filter(|(dark, job)| *dark == p.dark && job.text == s) {
        return job.clone();
    }
    let mut job = highlight(s, p);
    job.wrap.max_width = f32::INFINITY;
    *hl = Some((p.dark, job.clone()));
    job
}

/// Cuts a monospace text with "…" to fit `width`.
fn elide_mono(ui: &egui::Ui, text: &str, width: f32, size: f32) -> String {
    kit::elide_with(text, width, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::monospace(size), Color32::WHITE).size().x))
}

/// A read-only output: a selectable text box, or the virtual viewer when it is big.
/// `hl`: colour it as that language.
fn out_view(ui: &mut egui::Ui, p: &Palette, id: &str, text: &str, starts: Option<&[usize]>, mut hl: Option<(&mut crate::syntax::Cache, crate::syntax::Lang)>) {
    if let (true, Some(st)) = (text.len() > OUT_LARGE, starts) {
        egui::Frame::new().stroke(Stroke::new(1.0, p.border)).corner_radius(6).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            viewer(ui, p, id, text, st, None, None, None);
        });
        return;
    }
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(2).show(ui, |ui| {
        let size = ui.available_size();
        egui::ScrollArea::both().id_salt(id).auto_shrink(false).max_height(size.y).show(ui, |ui| {
            let mut s: &str = text;
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, w: f32| match &mut hl {
                Some((cache, lang)) => {
                    let mut job = cache.get(buf.as_str(), *lang, p.dark, p.fg, &egui::FontId::monospace(MONO));
                    job.wrap.max_width = f32::INFINITY;
                    ui.fonts_mut(|f| f.layout_job(job))
                }
                None => unwrapped(ui, buf, w),
            };
            ui.add(egui::TextEdit::multiline(&mut s).layouter(&mut lay).font(egui::FontId::monospace(MONO)).code_editor().frame(egui::Frame::NONE.inner_margin(BOX_PAD)).desired_width(f32::INFINITY).min_size(Vec2::new(size.x - 8.0, size.y - 8.0)));
        });
    });
}

impl State {
    fn bump(&mut self, immediate: bool) {
        self.gen += 1;
        self.edited = if immediate { None } else { Some(Instant::now()) };
    }

    /// Keeps a replaced text for "Hoàn tác"; the oldest ones go when there are too many.
    fn keep(&mut self, old: Step) {
        self.undo.push(old);
        while self.undo.len() > 1 && (self.undo.len() > UNDO_STEPS || self.undo.iter().map(|s| s.text.len()).sum::<usize>() > UNDO_BYTES) {
            self.undo.remove(0);
        }
    }

    /// Puts `s` in the editor as the text of `file` (None: of no file yet).
    fn set_input(&mut self, s: String, file: Option<DocFile>) {
        let old = Step { text: std::mem::replace(&mut self.input, split_eol(s).0), file: self.file.clone() };
        // Formatting what is formatted already is not a step to undo.
        if !old.text.trim().is_empty() && old.text != self.input {
            self.keep(old);
        }
        self.redo.clear();
        self.set_file(file);
        self.replaced();
    }

    fn set_file(&mut self, file: Option<DocFile>) {
        let same = match (&self.file, &file) {
            (Some(a), Some(b)) => same_path(&a.path, &b.path),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.file_ver += 1;
            self.forget_undo = true;
            self.conflict = false;
        }
        self.file = file;
    }

    /// Puts a step back; gives the one it replaced.
    fn put_step(&mut self, s: Step) -> Step {
        let old = Step { text: std::mem::replace(&mut self.input, s.text), file: self.file.clone() };
        // For the file that is open, what is known of it now is newer than the step.
        if !matches!((&self.file, &s.file), (Some(a), Some(b)) if same_path(&a.path, &b.path)) {
            self.set_file(s.file);
        }
        self.replaced();
        old
    }

    /// Whether the editor holds text that is in no file.
    fn dirty(&self) -> bool {
        let Some(f) = &self.file else { return !self.input.trim().is_empty() && self.input != SAMPLE };
        if self.input_hash.get().0 != self.gen {
            self.input_hash.set((self.gen, hash_of(&self.input)));
        }
        self.input_hash.get().1 != f.hash
    }

    /// What closing DevSuite would lose: this page keeps no draft of the editor's text.
    pub fn unsaved(&self) -> Option<String> {
        self.dirty().then(|| self.file.as_ref().map_or_else(|| t("(không tên)").to_string(), |f| file_name(&f.path)))
    }

    /// Bookkeeping after the whole input was replaced by the toolbar.
    fn replaced(&mut self) {
        self.force_edit = false;
        self.cursor = None;
        self.bump(true);
    }

    /// The parse of the current input, when it is done.
    fn cur(&self) -> Option<&Parsed> {
        self.parse.done.as_ref().filter(|d| d.0 == self.gen).map(|d| &d.1)
    }

    fn cur_error(&self) -> Option<ParseError> {
        self.cur().and_then(|c| c.doc.as_ref().err()).filter(|e| e.kind != ErrKind::Empty).cloned()
    }

    fn checking(&self) -> bool {
        !self.input.trim().is_empty() && self.cur().is_none()
    }

    /// Whether the input goes to the read-only viewer: it is big, or it has a line so long (a
    /// minified document) that laying it out and painting it each frame would stall the editor.
    fn too_big(&mut self) -> bool {
        if self.input.len() > LARGE {
            return true;
        }
        if self.input.len() <= LONG_LINE {
            return false;
        }
        if self.long_line.0 != self.gen {
            self.long_line = (self.gen, longest_line(&self.input));
        }
        self.long_line.1 > LONG_LINE
    }

    fn line_count(&mut self) -> usize {
        if self.line_count.0 != self.gen {
            self.line_count = (self.gen, self.input.bytes().filter(|b| *b == b'\n').count() + 1);
        }
        self.line_count.1
    }

    /// Takes in finished work and starts the parse once typing has paused.
    fn pump(&mut self, ctx: &egui::Context) {
        if self.parse.poll() {
            let old = self.good.as_ref().map(|g| (g.gen, g.doc.clone(), g.stats.keys));
            if let Some((g, pr)) = &self.parse.done {
                match &pr.doc {
                    Ok(d) => self.good = Some(Good { gen: *g, doc: d.clone(), stats: pr.stats.clone(), min_len: pr.min_len, ms: pr.ms, lone: pr.lone }),
                    Err(e) if e.kind == ErrKind::Empty => self.good = None,
                    Err(_) => {}
                }
            }
            // Freeing the millions of small pieces of a big document takes 50 ms and more: not
            // on the UI thread.
            if let Some((_, doc, _)) = old.filter(|o| o.2 > 20_000 && self.good.as_ref().is_none_or(|g| g.gen != o.0)) {
                std::thread::spawn(move || drop(doc));
            }
        }
        if self.action.poll() {
            if let Some((_, (label, res, lone))) = self.action.done.take() {
                let (from_gen, act) = self.action_from;
                match res {
                    // The editor was typed in while the action ran on the older text: putting
                    // the result in would throw those edits away.
                    Ok(_) if act != Act::FromCsv && from_gen != self.gen => {
                        kit::toast(ctx, kit::Kind::Error, t("Nội dung đã đổi trong lúc xử lý: bỏ qua kết quả, hãy thử lại"));
                    }
                    Ok(s) => {
                        if self.s.view == View::Csv && self.s.csv_dir == CsvDir::FromCsv && label == t("Đã chuyển CSV sang JSON") {
                            self.s.view = View::Tree;
                        }
                        let file = self.file.clone().filter(|_| !self.detach);
                        self.set_input(s, file);
                        kit::toast(ctx, kit::Kind::Ok, label);
                        if lone {
                            kit::toast(ctx, kit::Kind::Error, format!("{} {}", lone_text(), t("Bấm Hoàn tác để lấy lại bản cũ.")));
                        }
                    }
                    Err(e) => kit::toast(ctx, kit::Kind::Error, e),
                }
            }
        }
        if self.doc_job.poll() {
            if let Some((ver, how)) = self.doc_job.done.take() {
                let changed = t("Tệp đã bị chương trình khác sửa sau khi mở hoặc lưu ở đây. Ghi đè sẽ làm mất các thay đổi đó.");
                match how {
                    Wrote::Done(f) => {
                        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", f.path.display())));
                        if ver == self.file_ver {
                            // The same text under a new name: Ctrl+Z goes on.
                            let forget = self.forget_undo;
                            self.set_file(Some(f));
                            self.forget_undo = forget;
                        }
                    }
                    Wrote::Conflict if ver == self.file_ver => self.conflict = true,
                    Wrote::Conflict => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {}", changed))),
                    Wrote::Failed(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {}", e))),
                }
            }
        }
        if self.open_file.poll() {
            if let Some((_, (dest, res))) = self.open_file.done.take() {
                match res {
                    Ok((s, _)) if dest == Dest::Csv => replace_box(&mut self.csv_in, &mut self.dropped[0], s),
                    Ok((s, _)) if dest == Dest::Schema => {
                        replace_box(&mut self.schema_text, &mut self.dropped[2], s);
                        self.schema_gen += 1;
                        self.schema_edited = None;
                    }
                    Ok((s, _)) if dest == Dest::Diff => {
                        replace_box(&mut self.diff_b, &mut self.dropped[1], s);
                        self.diff_gen += 1;
                        self.diff_edited = None;
                    }
                    Ok((s, file)) => self.set_input(s, file),
                    Err(e) => kit::toast(ctx, kit::Kind::Error, e),
                }
            }
        }
        if self.copy_out.poll() {
            if let Some((_, (text, what, lone))) = self.copy_out.done.take() {
                ctx.copy_text(text);
                kit::toast(ctx, kit::Kind::Ok, what);
                if lone {
                    kit::toast(ctx, kit::Kind::Error, lone_text());
                }
            }
        }
        if self.save_job.poll() {
            match self.save_job.done.take() {
                Some((_, Ok(m))) => kit::toast(ctx, kit::Kind::Ok, m),
                Some((_, Err(e))) => kit::toast(ctx, kit::Kind::Error, e),
                None => {}
            }
        }
        if self.schema_make.poll() {
            if let Some((_, s)) = self.schema_make.done.take() {
                replace_box(&mut self.schema_text, &mut self.dropped[2], s);
                self.schema_gen += 1;
                self.schema_edited = None;
                self.schema_hl = None;
            }
        }
        if !self.parse.has(&self.gen) {
            let n = self.input.len();
            let delay = Duration::from_millis(if n < 64 * 1024 { 150 } else if n < 1024 * 1024 { 300 } else { 600 });
            let waited = self.edited.map(|t| t.elapsed());
            match waited {
                Some(w) if w < delay => ctx.request_repaint_after(delay - w),
                _ => {
                    if self.input.trim().is_empty() {
                        self.parse.pending = None;
                        self.parse.done = Some((self.gen, Parsed { doc: Err(ParseError { kind: ErrKind::Empty, offset: 0, line: 1, col: 1 }), stats: Stats::default(), min_len: 0, ms: 0.0, lone: None }));
                        self.good = None;
                    } else {
                        let text = self.input.clone();
                        self.parse.start(ctx, self.gen, move || parse_job(text));
                    }
                }
            }
        }
    }

    fn run(&mut self, ctx: &egui::Context, act: Act) {
        if self.action.busy() {
            return;
        }
        let text = if act == Act::FromCsv { self.csv_in.clone() } else { self.input.clone() };
        if text.trim().is_empty() {
            return;
        }
        let (indent, flatten, delim) = (self.s.indent, self.s.flatten, self.s.in_delim.ch());
        let (sort_key, sort_desc) = (self.sort_key.trim().to_string(), self.sort_desc);
        self.seq += 1;
        self.action_from = (self.gen, act);
        self.detach = act == Act::FromCsv;
        let job = move |text: &str| -> (String, Result<String, String>) {
            let (label, res) = match act {
                Act::Format => (t("Đã định dạng"), parse(&text).map(|v| to_text(&v, indent)).map_err(|e| e.describe())),
                Act::Minify => (t("Đã rút gọn"), parse(&text).map(|v| to_text(&v, Indent::Min)).map_err(|e| e.describe())),
                Act::Sort => {
                    let compact = !text.trim().contains('\n');
                    let r = parse(&text).map(|mut v| {
                        sort_keys(&mut v);
                        to_text(&v, if compact { Indent::Min } else { indent })
                    });
                    (t("Đã sắp xếp khoá"), r.map_err(|e| e.describe()))
                }
                Act::Escape => (t("Đã chuyển thành chuỗi JSON"), Ok(escape_string(&text))),
                Act::Unescape => (t("Đã lấy nội dung chuỗi"), unescape_string(&text).map_err(|e| e.describe())),
                Act::FromCsv => (t("Đã chuyển CSV sang JSON"), from_csv(&text, delim, flatten).map(|v| to_text(&v, indent))),
                Act::Flatten => (t("Đã làm phẳng khoá"), parse(&text).map(|v| to_text(&flatten_keys(&v), indent)).map_err(|e| e.describe())),
                Act::Unflatten => {
                    let r = parse(&text).map_err(|e| e.describe()).and_then(|v| unflatten_keys(&v)).map(|v| to_text(&v, indent));
                    (t("Đã dựng lại cấu trúc lồng"), r)
                }
                Act::SortArrays => {
                    let r = parse(&text).map_err(|e| e.describe()).and_then(|mut v| {
                        let n = sort_arrays(&mut v, &sort_key, sort_desc);
                        if n == 0 {
                            return Err(if sort_key.is_empty() { t("Không có mảng giá trị đơn nào để sắp xếp").to_string() } else { tf(format!("Không có mảng đối tượng nào có khoá “{}”", sort_key)) });
                        }
                        Ok((n, to_text(&v, indent)))
                    });
                    return match r {
                        Ok((n, s)) => (tf(format!("Đã sắp xếp {} mảng", n)), Ok(s)),
                        Err(e) => (String::new(), Err(e)),
                    };
                }
                Act::LinesToArray => {
                    return match parse_stream(&text) {
                        Ok(v) => (tf(format!("Đã gộp {} giá trị thành một mảng", v.len())), Ok(to_text(&Value::Arr(v), indent))),
                        Err(e) => (String::new(), Err(e.describe())),
                    };
                }
                Act::ArrayToLines => (t("Đã chuyển mảng thành JSON Lines"), parse(&text).map_err(|e| e.describe()).and_then(|v| to_lines(&v))),
                Act::ExpandStrings => {
                    let r = parse(&text).map_err(|e| e.describe()).and_then(|mut v| match expand_json_strings(&mut v) {
                        0 => Err(t("Không có chuỗi nào chứa đối tượng hoặc mảng JSON").to_string()),
                        n => Ok((n, to_text(&v, indent))),
                    });
                    return match r {
                        Ok((n, s)) => (tf(format!("Đã mở {} chuỗi JSON lồng", n)), Ok(s)),
                        Err(e) => (String::new(), Err(e)),
                    };
                }
                Act::Repair => {
                    return match repair(&text, indent) {
                        Ok((s, fixes)) if fixes.is_empty() => (t("JSON đã hợp lệ: chỉ định dạng lại").to_string(), Ok(s)),
                        Ok((s, fixes)) => (tf(format!("Đã sửa JSON: {}", fixes.iter().map(|f| f.label()).collect::<Vec<_>>().join(", "))), Ok(s)),
                        Err(e) => (String::new(), Err(tf(format!("Không sửa được tự động — {}", e.message())))),
                    };
                }
            };
            (label.to_string(), res)
        };
        self.action.start(ctx, self.seq, move || {
            // These two do not read the text as JSON: nothing in it changes.
            let lone = !matches!(act, Act::Escape | Act::FromCsv) && lone_surrogate(&text).is_some();
            let (label, res) = job(&text);
            (label, res, lone)
        });
    }

    fn open(&mut self, ctx: &egui::Context, dest: Dest) {
        let to_csv = dest == Dest::Csv;
        let mut d = rfd::FileDialog::new().set_title(t("Mở tệp"));
        d = if to_csv { d.add_filter("CSV", &["csv", "tsv", "txt"]) } else { d.add_filter("JSON", &["json", "geojson", "txt", "log"]) };
        let Some(path) = d.add_filter(t("Mọi tệp"), &["*"]).pick_file() else { return };
        self.load(ctx, path, dest);
    }

    /// Reads a file on a worker thread.
    fn load(&mut self, ctx: &egui::Context, path: std::path::PathBuf, dest: Dest) {
        self.seq += 1;
        self.open_file.start(ctx, self.seq, move || {
            let res = if dest == Dest::Editor {
                read_doc(path).map(|(s, f)| (s, Some(f)))
            } else {
                read_capped(&path).and_then(|b| decode_text(b).ok_or_else(|| t("Tệp không phải văn bản UTF-8").to_string())).map(|s| (s, None))
            };
            (dest, res)
        });
    }

    /// Saves the editor's text to its file, on a worker thread; asks where when it has none or for
    /// `as_new`. Asks too when the file was changed by something else, unless `force`.
    fn save_doc(&mut self, ctx: &egui::Context, as_new: bool, force: bool) {
        if self.input.trim().is_empty() || self.doc_job.busy() {
            return;
        }
        let (file, force) = match self.file.clone().filter(|_| !as_new) {
            Some(f) => (f, force),
            None => {
                let name = self.file.as_ref().map_or_else(|| "data.json".to_string(), |f| file_name(&f.path));
                // The file's own type first: Windows adds the first one to a name without any.
                let ext = Path::new(&name).extension().map_or_else(|| "json".to_string(), |e| e.to_string_lossy().into_owned());
                let mut d = rfd::FileDialog::new().set_title(t("Lưu tệp")).set_file_name(&name).add_filter(ext.to_uppercase(), &[ext.as_str()]).add_filter(t("Mọi tệp"), &["*"]);
                if let Some(dir) = self.file.as_ref().and_then(|f| f.path.parent()) {
                    d = d.set_directory(dir);
                }
                let Some(path) = d.save_file() else { return };
                let (enc, crlf) = self.file.as_ref().map_or((Enc::Utf8, false), |f| (f.enc, f.crlf));
                // The dialog has asked about a file that is there already.
                (DocFile { path, enc, crlf, stamp: None, hash: 0 }, true)
            }
        };
        let text = self.input.clone();
        self.doc_job.start(ctx, self.file_ver, move || write_doc(&text, file, force));
    }

    /// The file changed on disk since it was opened or saved here: write over it?
    fn conflict_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.conflict {
            return;
        }
        let Some(name) = self.file.as_ref().map(|f| file_name(&f.path)) else { return };
        let (mut write, mut save_new, mut close) = (false, false, false);
        let r = egui::Modal::new(egui::Id::NULL.with("tbj-conflict")).frame(egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18)).show(ctx, |ui| {
            ui.set_width(420.0_f32.min(ctx.content_rect().width() - 60.0).max(220.0));
            ui.label(RichText::new(t("Ghi đè tệp đã bị sửa bên ngoài?")).family(crate::theme::semibold()).size(15.0));
            ui.add_space(6.0);
            let shown = kit::elide_middle(ui, &name, ui.available_width() - 4.0, 13.0);
            ui.label(RichText::new(shown).color(p.fg));
            ui.add(egui::Label::new(RichText::new(t("Tệp đã bị chương trình khác sửa sau khi mở hoặc lưu ở đây. Ghi đè sẽ làm mất các thay đổi đó.")).color(p.fg2)).wrap());
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    write = kit::danger_btn(ui, p, "", t("Ghi đè")).clicked();
                    save_new = kit::btn(ui, p, "save", t("Lưu thành…")).clicked();
                    close = kit::btn(ui, p, "", t("Huỷ")).clicked();
                });
            });
        });
        if write || save_new || close || r.should_close() {
            self.conflict = false;
        }
        if write || save_new {
            self.save_doc(ctx, save_new, write);
        }
    }

    /// Asks where to save, then writes on a worker thread, atomically (a failed write never
    /// leaves a half-written file in place of the old one).
    fn save_as(&mut self, ctx: &egui::Context, text: Arc<String>, name: &str, ext: &str) {
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu tệp")).set_file_name(name).add_filter(ext.to_uppercase(), &[ext]).save_file() else { return };
        self.seq += 1;
        self.save_job.start(ctx, self.seq, move || match crate::theme::write_atomic(&path, &text) {
            Ok(()) => Ok(tf(format!("Đã lưu {}", path.display()))),
            Err(e) => Err(tf(format!("Không lưu được: {}", e))),
        });
    }

    /// Copies a node's value (as JSON with the indent, or minified when the indent is None).
    fn copy_value(&mut self, ctx: &egui::Context, doc: &Arc<Value>, (steps, ind): CopyReq) {
        let d = doc.clone();
        self.copy_bg(ctx, t("Đã sao chép giá trị"), move || {
            resolve(&d, &steps).map_or(String::new(), |v| match ind {
                Some(i) => value_text(v, i),
                None => to_text(v, Indent::Min),
            })
        });
    }

    /// Makes a node (or, for `list`, an array of nodes) the editor's document; the old text can be
    /// put back with "Hoàn tác".
    fn use_nodes(&mut self, ctx: &egui::Context, doc: &Arc<Value>, nodes: Arc<Vec<Vec<u32>>>, list: bool) {
        if self.action.busy() {
            return;
        }
        let (d, ind) = (doc.clone(), self.s.indent);
        self.seq += 1;
        self.action_from = (self.gen, Act::Format);
        self.detach = true;
        let lone = self.has_lone();
        self.action.start(ctx, self.seq, move || {
            let s = nodes_text(&d, &nodes, list, ind);
            let lone = lone && s.contains('\u{fffd}');
            (t("Đã đưa vào ô soạn thảo (có thể hoàn tác)").to_string(), Ok(s), lone)
        });
    }

    /// Puts the editor's cursor on a node of the document `gen` (the views' version): only when
    /// that is still the editor's text, else the place could be wrong.
    fn show_in_editor(&mut self, ctx: &egui::Context, gen: u64, steps: &[u32]) {
        match if gen == self.gen { locate(&self.input, steps) } else { None } {
            Some(off) => {
                self.jump = Some(off);
                self.big_goto = Some(line_col(&self.input, off).0.saturating_sub(1));
                self.big_mark = (gen, off);
            }
            None => kit::toast(ctx, kit::Kind::Error, t("Nội dung đã đổi hoặc đang có lỗi: không tìm được vị trí trong ô soạn thảo")),
        }
    }

    /// Copies a text made on a worker thread (it may be big): the clipboard gets it when done.
    fn copy_bg(&mut self, ctx: &egui::Context, what: &str, make: impl FnOnce() -> String + Send + 'static) {
        self.seq += 1;
        let what = what.to_string();
        let lone = self.has_lone();
        self.copy_out.start(ctx, self.seq, move || {
            let s = make();
            let lone = lone && s.contains('\u{fffd}');
            (s, what, lone)
        });
    }

    /// The document shown was read from a text with a `lone_surrogate`.
    fn has_lone(&self) -> bool {
        self.good.as_ref().is_some_and(|g| g.lone.is_some())
    }

    /// Says so when `text`, made from the document, holds the stand-in of a `lone_surrogate`.
    fn warn_lone(&self, ctx: &egui::Context, text: &str) {
        if self.has_lone() && text.contains('\u{fffd}') {
            kit::toast(ctx, kit::Kind::Error, lone_text());
        }
    }

    fn persist(&mut self, ui: &egui::Ui) {
        if self.s == self.saved || ui.input(|i| i.pointer.any_down()) {
            return;
        }
        self.saved = self.s.clone();
        // A screenshot run never writes the user's settings, nor is a broken file written over.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(t) = serde_json::to_string(&self.saved) {
            // Atomically, off the UI thread, one write at a time, newest snapshot wins.
            static SEQ: AtomicU64 = AtomicU64::new(0);
            static LOCK: Mutex<u64> = Mutex::new(0);
            let my = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
            std::thread::spawn(move || {
                newest_write(&SEQ, &LOCK, my, || {
                    let _ = crate::theme::write_atomic(&saved_path(), &t);
                });
            });
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        self.pump(&ctx);
        let m = egui::Modifiers::SHIFT | egui::Modifiers::ALT;
        let (key_act, k_open, k_save_new, k_save, k_find) = ui.input_mut(|i| {
            if self.conflict {
                return (None, false, false, false, false);
            }
            let a = if i.consume_key(m, egui::Key::F) {
                Some(Act::Format)
            } else if i.consume_key(m, egui::Key::M) {
                Some(Act::Minify)
            } else {
                None
            };
            // With Shift first: the plain one takes it too.
            let save_new = i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S);
            (a, i.consume_key(egui::Modifiers::COMMAND, egui::Key::O), save_new, i.consume_key(egui::Modifiers::COMMAND, egui::Key::S), i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        });
        if let Some(a) = key_act {
            self.run(&ctx, a);
        }
        if k_open {
            self.open(&ctx, Dest::Editor);
        }
        if k_save || k_save_new {
            self.save_doc(&ctx, k_save_new, false);
        }
        if k_find {
            self.s.view = View::Tree;
            self.find_focus = true;
        }
        if !self.conflict {
            self.drops(&ctx);
        }
        self.conflict_ui(&ctx, p);
        // No gap under the toolbar: it showed as a strip of another colour above the panes' line.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p);
        ui.spacing_mut().item_spacing.y = gap;

        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        ui.painter().rect_filled(full, 0.0, p.bg);
        ui.painter().hline(full.x_range(), full.top(), Stroke::new(1.0, p.border));
        let wide = full.width() >= 760.0;
        let (a, b, split_rect) = if wide {
            let x = (full.left() + full.width() * self.s.split).clamp(full.left() + 300.0, full.right() - 340.0);
            (
                egui::Rect::from_min_max(full.min + Vec2::new(0.0, 1.0), egui::pos2(x, full.max.y)),
                egui::Rect::from_min_max(egui::pos2(x + 3.0, full.min.y + 1.0), full.max),
                egui::Rect::from_x_y_ranges(x - 3.0..=x + 3.0, full.y_range()),
            )
        } else {
            // Each pane keeps some room; a very short window never gets an upside-down rect.
            let h = full.height().max(0.0);
            let lo = 160f32.min(h * 0.5);
            let hi = (h - 120.0).max(lo);
            let y = full.top() + (h * self.s.split_v).clamp(lo, hi);
            (
                egui::Rect::from_min_max(full.min + Vec2::new(0.0, 1.0), egui::pos2(full.max.x, y)),
                egui::Rect::from_min_max(egui::pos2(full.min.x, y + 3.0), full.max),
                egui::Rect::from_x_y_ranges(full.x_range(), y - 3.0..=y + 3.0),
            )
        };
        // The editor reaches the line between the panes: its bands stopped 3 px short of it.
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(a).id_salt("tbj-left").layout(egui::Layout::top_down(egui::Align::Min)));
        left.set_clip_rect(a);
        self.editor_ui(&mut left, p);
        let inner = b.shrink2(Vec2::new(12.0, 8.0));
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt("tbj-right").layout(egui::Layout::top_down(egui::Align::Min)));
        right.set_clip_rect(b);
        self.view_ui(&mut right, p);

        // The splitter between the editor and the views.
        let r = ui.interact(split_rect, ui.scope_id().with("tbj-split"), Sense::drag());
        let hot = r.hovered() || r.dragged();
        if hot {
            ctx.set_cursor_icon(if wide { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
        }
        if wide {
            if let (true, Some(pos)) = (r.dragged(), r.interact_pointer_pos()) {
                self.s.split = ((pos.x - full.left()) / full.width()).clamp(0.25, 0.75);
            }
            ui.painter().vline(split_rect.center().x, full.y_range(), Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
        } else {
            // The stacked layout's splitter is dragged too (it showed a resize cursor but did not move).
            if let (true, Some(pos)) = (r.dragged(), r.interact_pointer_pos()) {
                if full.height() > 0.0 {
                    self.s.split_v = ((pos.y - full.top()) / full.height()).clamp(0.2, 0.8);
                }
            }
            ui.painter().hline(full.x_range(), split_rect.center().y, Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { p.accent } else { p.border }));
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = full.shrink(8.0);
            ui.painter().rect_filled(r, 10.0, p.bg.gamma_multiply(0.92));
            ui.painter().rect_stroke(r, 10.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Thả tệp JSON (hoặc CSV) để mở"), egui::FontId::proportional(15.0), p.fg);
        }
        self.persist(ui);
    }

    /// Opens a file dropped on the page.
    fn drops(&mut self, ctx: &egui::Context) {
        let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty())) else { return };
        let dest = drop_dest(&path);
        if dest == Dest::Csv {
            self.s.view = View::Csv;
            self.s.csv_dir = CsvDir::FromCsv;
        }
        self.load(ctx, path, dest);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let mut act = None;
        let mut open = false;
        let (mut save, mut save_new) = (false, false);
        let has = !self.input.trim().is_empty();
        let busy = self.action.busy();
        let valid = self.cur().is_some_and(|c| c.doc.is_ok());
        // Why the text buttons are greyed out, on hover.
        let why = if busy { t("Đang xử lý…") } else { t("Chưa có nội dung") };
        let empty = t("Chưa có nội dung");
        // An icon-only button says its name in the tooltip.
        let tip = |name: &str, what: &str| format!("{name} — {what}");
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Rows are packed here rather than by a wrapping layout: a group of buttons inside one
            // (`add_enabled_ui`) wraps under its own first button, a column at the right edge.
            let room = ui.available_width() - 1.0;
            let (tools, short) = bar_fit(room, |tools, short| bar_width(&tools.iter().map(|x| tool_width(ui, *x, short)).collect::<Vec<_>>()));
            let sizes: Vec<(f32, bool)> = tools.iter().map(|x| (tool_width(ui, *x, short), *x == Tool::Sep)).collect();
            ui.spacing_mut().item_spacing = Vec2::splat(BAR_GAP);
            ui.spacing_mut().interact_size.y = 30.0;
            for row in pack_rows(&sizes, BAR_GAP, room) {
                ui.horizontal(|ui| {
                    for x in row.into_iter().map(|i| tools[i]) {
                        let (icon, name) = x.look();
                        let label = if short && x.file_group() { "" } else { name };
                        let button = |ui: &mut egui::Ui, on: bool, what: String, why: &str| ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)).on_hover_text(what).on_disabled_hover_text(why).clicked();
                        match x {
                            Tool::Sep => kit::tb_sep(ui, p),
                            Tool::Indent => {
                                if kit::seg(ui, p, &mut self.s.indent, &INDENTS) && valid && !busy {
                                    act = Some(Act::Format);
                                }
                            }
                            Tool::Transform => {
                                if let Some(a) = ui.add_enabled_ui(has && !busy, |ui| self.transform_menu(ui, p, why)).inner {
                                    act = Some(a);
                                }
                            }
                            Tool::Act(a) => {
                                let what = match a {
                                    Act::Format => t("Định dạng lại với thụt lề đã chọn (Shift+Alt+F)"),
                                    Act::Minify => t("Bỏ mọi khoảng trắng (Shift+Alt+M)"),
                                    Act::Sort => t("Sắp xếp khoá của mọi đối tượng theo thứ tự chữ cái"),
                                    Act::Repair => t("Sửa \"gần JSON\": chú thích, nháy đơn, khoá không nháy, dấu phẩy thừa/thiếu, True/None, ngoặc chưa đóng (có thể hoàn tác)"),
                                    Act::Escape => escape_tip(),
                                    _ => unescape_tip(),
                                };
                                if button(ui, has && !busy, what.to_string(), why) {
                                    act = Some(a);
                                }
                            }
                            Tool::Open => {
                                open |= button(ui, true, t("Mở tệp JSON (Ctrl+O)").to_string(), "");
                            }
                            Tool::Save => {
                                let what = if self.file.is_some() { t("Lưu (Ctrl+S); chuột phải: Lưu thành… (Ctrl+Shift+S)") } else { t("Lưu nội dung ô soạn thảo ra tệp (Ctrl+S)") };
                                let r = ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)).on_hover_text(what).on_disabled_hover_text(empty);
                                save |= r.clicked();
                                if has && self.file.is_some() {
                                    r.context_menu(|ui| {
                                        if ui.button(t("Lưu thành…")).clicked() {
                                            save_new = true;
                                            ui.close();
                                        }
                                    });
                                }
                            }
                            Tool::Copy => {
                                if button(ui, has, t("Sao chép toàn bộ nội dung ô soạn thảo").to_string(), empty) {
                                    copy(&ctx, self.input.clone(), t("Đã sao chép JSON"));
                                }
                            }
                            Tool::Delete => {
                                if button(ui, has, t("Xoá nội dung ô soạn thảo (có thể hoàn tác)").to_string(), empty) {
                                    self.set_input(String::new(), None);
                                }
                            }
                            // Undo keeps what it replaced, so it can be
                            // redone. Always on the bar, so it does not shift when one appears.
                            Tool::Undo => {
                                let why = if busy { why } else { t("Không có gì để hoàn tác") };
                                if button(ui, !self.undo.is_empty() && !busy, tip(name, t("Trả lại nội dung trước thao tác vừa rồi")), why) {
                                    if let Some(u) = self.undo.pop() {
                                        let cur = self.put_step(u);
                                        if !cur.text.trim().is_empty() {
                                            self.redo.push(cur);
                                        }
                                    }
                                }
                            }
                            Tool::Redo => {
                                let why = if busy { why } else { t("Không có gì để làm lại") };
                                if button(ui, !self.redo.is_empty() && !busy, tip(name, t("Đưa lại nội dung vừa hoàn tác")), why) {
                                    if let Some(r) = self.redo.pop() {
                                        let cur = self.put_step(r);
                                        self.keep(cur);
                                    }
                                }
                            }
                            // The spinner takes the place of the help icon, so nothing moves.
                            Tool::Help if busy || self.open_file.busy() || self.save_job.busy() || self.doc_job.busy() || self.copy_out.busy() => {
                                ui.add_space(4.0);
                                kit::spinner(ui, 16.0, p.accent);
                            }
                            Tool::Help => {
                                kit::icon_btn(ui, p, "info", t("Phím tắt: Shift+Alt+F định dạng · Shift+Alt+M rút gọn · Ctrl+O mở tệp · Ctrl+S lưu · Ctrl+Shift+S lưu thành tệp khác · Ctrl+F tìm trong cây · Enter / Shift+Enter kết quả tiếp / trước · trong cây: mũi tên di chuyển, ← → đóng mở, Ctrl+C sao chép giá trị"));
                            }
                        }
                    }
                });
            }
        });
        if let Some(a) = act {
            self.run(&ctx, a);
        }
        if open {
            self.open(&ctx, Dest::Editor);
        }
        if save || save_new {
            self.save_doc(&ctx, save_new, false);
        }
    }

    fn editor_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let rect = ui.max_rect();
        let bar_h = STATUS_H;
        let ed = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.max.y - bar_h));
        let bar = egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - bar_h), rect.max);
        let err = self.cur_error();
        let err_line = err.as_ref().map(|e| e.line);
        let err_off = err.as_ref().map(|e| e.offset);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(ed).id_salt("tbj-ed").layout(egui::Layout::top_down(egui::Align::Min)));
        child.set_clip_rect(ed);
        if self.too_big() && !self.force_edit {
            self.big_ui(&mut child, p, err_line, err_off);
        } else {
            self.text_ui(&mut child, p, err_line, err_off);
        }
        self.status_ui(ui, p, bar, err);
    }

    fn text_ui(&mut self, ui: &mut egui::Ui, p: &Palette, err_line: Option<usize>, err_off: Option<usize>) {
        let ed_rect = ui.max_rect();
        let font = egui::FontId::monospace(MONO);
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let n_lines = self.line_count();
        let gutter_w = 20.0 + cw * n_lines.to_string().len().max(2) as f32;
        let id = ui.make_persistent_id("tbj-editor");
        if std::mem::take(&mut self.forget_undo) {
            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                st.clear_undoer();
                st.store(ui.ctx(), id);
            }
        }
        // A paste that may replace the whole text of an open file: what was there, and the paste.
        let mut paste = None;
        if self.file.is_some() && ui.memory(|m| m.has_focus(id)) {
            let s = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(s) = e { Some(s.trim().to_string()) } else { None }));
            paste = s.filter(|_| !self.input.trim().is_empty()).map(|s| (self.input.clone(), s));
        }
        let mut jump_ci = None;
        if let Some(off) = self.jump.take() {
            let off = off.min(self.input.len());
            let mut o = off;
            while !self.input.is_char_boundary(o) {
                o -= 1;
            }
            let ci = self.input[..o].chars().count();
            let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(ci))));
            st.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            jump_ci = Some(ci);
            self.big_goto = None;
        }
        // The error's char index, for marking the exact spot (counted once per input version).
        let err_ci = err_off.map(|off| {
            if self.err_ci.0 != self.gen || self.err_ci.1 != off {
                let mut o = off.min(self.input.len());
                while !self.input.is_char_boundary(o) {
                    o -= 1;
                }
                self.err_ci = (self.gen, off, self.input[..o].chars().count());
            }
            self.err_ci.2
        });
        let mut hl = self.hl.take();
        let pal = *p;
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _w: f32| json_layout(ui, buf, &pal, &mut hl);
        let red = red(p);
        let mut changed = false;
        let mut cursor = None;
        let input = &mut self.input;
        egui::ScrollArea::both().id_salt("tbj-ed-scroll").auto_shrink(false).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let (g, _) = ui.allocate_exact_size(Vec2::new(gutter_w, (n_lines as f32 * row_h + 20.0).max(ed_rect.height())), Sense::hover());
                ui.painter().rect_filled(g, 0.0, p.bg2);
                let out = egui::TextEdit::multiline(input)
                    .id(id)
                    .font(font.clone())
                    .code_editor()
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin { left: 10, right: 12, top: 8, bottom: 8 }))
                    .hint_text(t("Dán hoặc gõ JSON vào đây…"))
                    .desired_width((ed_rect.width() - gutter_w - 14.0).max(100.0))
                    .min_size(Vec2::new(0.0, ed_rect.height()))
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .show(ui);
                changed = out.response.changed();
                if out.response.has_focus() {
                    if let Some(c) = out.cursor_range {
                        cursor = Some(c.primary.index.0);
                    }
                }
                let top = out.galley_pos.y;
                let clip = ui.clip_rect();
                // Where line `l` is laid out: a multiple of the row height drifts from the text's rows,
                // which sit on whole pixels, and the numbers were 1-2 px under their lines.
                let line_top = |l: usize| top + out.galley.rows.get(l).map_or(l as f32 * row_h, |r| r.rect().top());
                let first = ((clip.top() - top) / row_h).floor().max(0.0) as usize;
                let last = ((((clip.bottom() - top) / row_h).ceil().max(0.0)) as usize + 1).min(n_lines);
                let cur = out.cursor_range.filter(|_| out.response.has_focus()).map(|c| out.galley.layout_from_cursor(c.primary).row);
                if let Some(c) = cur {
                    let y = line_top(c);
                    ui.painter().rect_filled(egui::Rect::from_x_y_ranges(g.left()..=g.right(), y..=y + row_h), 0.0, crate::theme::bg4(p));
                }
                for l in first..last {
                    let y = line_top(l);
                    let color = if err_line == Some(l + 1) {
                        red
                    } else if cur == Some(l) {
                        p.fg
                    } else {
                        p.fg3
                    };
                    ui.painter().text(egui::pos2(g.right() - 9.0, y), egui::Align2::RIGHT_TOP, (l + 1).to_string(), font.clone(), color);
                }
                if let Some(l) = err_line.filter(|l| *l >= 1) {
                    let y = line_top(l - 1);
                    let band = egui::Rect::from_x_y_ranges(g.left()..=clip.right().max(g.right()), y..=y + row_h);
                    ui.painter().rect_filled(band, 0.0, red.gamma_multiply(0.12));
                    ui.painter().rect_filled(egui::Rect::from_x_y_ranges(g.left()..=g.left() + 3.0, y..=y + row_h), 0.0, red);
                }
                // The exact spot of the error: a tinted cell with a thick underline.
                if let Some(ci) = err_ci {
                    let r = out.galley.pos_from_cursor(egui::text::CCursor::new(ci)).translate(out.galley_pos.to_vec2());
                    let cell = egui::Rect::from_x_y_ranges(r.left()..=r.left() + cw.max(4.0), r.top()..=r.bottom());
                    ui.painter().rect_filled(cell, 2.0, red.gamma_multiply(0.28));
                    ui.painter().rect_filled(egui::Rect::from_x_y_ranges(cell.x_range(), cell.bottom() - 2.0..=cell.bottom()), 0.0, red);
                }
                if let Some(ci) = jump_ci {
                    let r = out.galley.pos_from_cursor(egui::text::CCursor::new(ci)).translate(out.galley_pos.to_vec2());
                    ui.scroll_to_rect(r.expand2(Vec2::new(gutter_w + 40.0, 3.0 * row_h)), None);
                }
            });
        });
        self.hl = hl;
        if cursor.is_some() {
            self.cursor = cursor;
        }
        if changed {
            // Typing makes a redo meaningless (it would throw the typing away).
            self.redo.clear();
            self.bump(false);
            // Another document pasted over the file's text: saving must not put it in the file
            // unasked. "Hoàn tác" gives both back; Ctrl+Z only the text.
            if let Some((old, _)) = paste.filter(|(old, s)| self.input.trim() == s && old.trim() != s) {
                let file = self.file.clone();
                if let Some(f) = &file {
                    kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã dán nội dung mới: Ctrl+S sẽ hỏi nơi lưu, không ghi vào {}", file_name(&f.path))));
                }
                self.keep(Step { text: old, file });
                self.set_file(None);
                self.forget_undo = false;
            }
        }
    }

    /// The JSONPath at the editor's cursor (worked out again only when the cursor or the text
    /// changes).
    fn cursor_path(&mut self) -> Option<String> {
        let ci = self.cursor?;
        if self.cursor_path.0 != self.gen || self.cursor_path.1 != ci {
            let off = self.input.char_indices().nth(ci).map_or(self.input.len(), |(b, _)| b);
            self.cursor_path = (self.gen, ci, path_at(&self.input, off));
        }
        Some(self.cursor_path.2.clone())
    }

    fn big_ui(&mut self, ui: &mut egui::Ui, p: &Palette, err_line: Option<usize>, err_off: Option<usize>) {
        self.hl = None;
        self.jump = None;
        self.cursor = None;
        if self.lines.0 != self.gen {
            self.lines = (self.gen, Arc::new(line_starts(&self.input)));
        }
        let mut edit = false;
        egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                icons::show(ui, "info", 15.0, p.accent);
                let note = if self.input.len() > LARGE {
                    tf(format!("Nội dung lớn ({}): chỉ xem để giữ mượt. Dán (Ctrl+V) vào đây để thay thế.", human_bytes(self.input.len())))
                } else {
                    tf(format!("Có dòng rất dài ({}): chỉ xem để giữ mượt. Bấm Định dạng để xuống dòng, hoặc dán (Ctrl+V) vào đây để thay thế.", human_bytes(self.long_line.1)))
                };
                ui.label(RichText::new(note).size(12.0).color(p.fg2));
                if ui.add(egui::Label::new(RichText::new(t("Vẫn chỉnh sửa")).size(12.0).color(p.accent)).extend().sense(Sense::click())).on_hover_text(t("Mở trong trình soạn thảo (có thể chậm)")).clicked() {
                    edit = true;
                }
            });
        });
        let goto = self.big_goto.take();
        let lines = self.lines.1.clone();
        let resp = viewer(ui, p, "tbj-big", &self.input, &lines, err_line, goto, err_off.or(Some(self.big_mark.1).filter(|_| self.big_mark.0 == self.gen)));
        if resp.clicked() {
            resp.request_focus();
        }
        // Only a paste meant for the viewer: not one going into a text field (the query box,
        // document B…) while the pointer happens to rest over the viewer.
        if resp.has_focus() || (resp.hovered() && !ui.ctx().egui_wants_keyboard_input()) {
            let pasted = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(s) = e { Some(s.clone()) } else { None }));
            if let Some(s) = pasted {
                self.set_input(s, None);
            }
        }
        if edit {
            self.force_edit = true;
        }
    }

    fn status_ui(&mut self, ui: &mut egui::Ui, p: &Palette, bar: egui::Rect, err: Option<ParseError>) {
        ui.painter().rect_filled(bar, 0.0, p.panel);
        ui.painter().hline(bar.x_range(), bar.top(), Stroke::new(1.0, p.border));
        let mut room = bar.shrink2(Vec2::new(10.0, 0.0));
        // The open file on the right, whatever the text's state.
        if let Some(f) = &self.file {
            let (name, dirty) = (file_name(&f.path), self.dirty());
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(room).id_salt("tbj-file").layout(egui::Layout::right_to_left(egui::Align::Center)));
            c.set_clip_rect(bar);
            c.spacing_mut().item_spacing.x = 5.0;
            let shown = kit::elide_middle(&c, &name, room.width() * 0.3, 12.0);
            let tip = if dirty { format!("{}\n{}", f.path.display(), t("Có thay đổi chưa lưu (Ctrl+S)")) } else { f.path.display().to_string() };
            c.add(egui::Label::new(RichText::new(shown).size(12.0).color(p.fg2)).sense(Sense::hover())).on_hover_text(tip);
            if dirty {
                c.label(RichText::new("●").size(12.0).color(p.accent));
            }
            room.max.x = c.min_rect().left() - 10.0;
            ui.painter().vline(room.max.x, bar.center().y - 7.0..=bar.center().y + 7.0, Stroke::new(1.0, p.border));
            room.max.x -= 10.0;
        }
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(room).id_salt("tbj-status").layout(egui::Layout::left_to_right(egui::Align::Center)));
        c.set_clip_rect(bar);
        c.spacing_mut().item_spacing.x = 6.0;
        let small = |s: String, col: Color32| RichText::new(s).size(12.0).color(col);
        if self.input.trim().is_empty() {
            icons::show(&mut c, "info", 14.0, p.fg3);
            c.label(small(t("Dán JSON, mở tệp hoặc dùng dữ liệu mẫu").into(), p.fg3));
        } else if self.checking() {
            kit::spinner(&mut c, 13.0, p.accent);
            c.label(small(t("Đang kiểm tra…").into(), p.fg2));
        } else if let Some(e) = err {
            let red = red(p);
            icons::show(&mut c, "alert", 14.0, red);
            // More than one value: likely JSON Lines, which can be turned into an array.
            let lines = e.kind == ErrKind::Trailing;
            let room = (c.available_width() - if lines { 200.0 } else { 70.0 }).max(40.0);
            let text = kit::elide(&c, &e.describe(), room, 12.0);
            let input = &self.input;
            c.label(small(text, red)).on_hover_ui(|ui| {
                ui.label(e.describe());
                ui.add_space(4.0);
                ui.label(RichText::new(error_snippet(input, e.offset, 60)).monospace().size(12.0));
            });
            if c.add(egui::Label::new(small(t("Đi tới").into(), p.accent).underline()).sense(Sense::click())).on_hover_text(t("Đưa con trỏ tới chỗ lỗi")).clicked() {
                self.jump = Some(e.offset);
                self.big_goto = Some(e.line.saturating_sub(1));
            }
            if lines {
                let busy = self.action.busy();
                let r = c.add_enabled(!busy, egui::Label::new(small(t("Gộp thành mảng").into(), p.accent).underline()).sense(Sense::click()));
                if r.on_hover_text(t("Nhiều giá trị nối nhau (JSON Lines / NDJSON): gộp thành một mảng JSON (có thể hoàn tác)")).clicked() {
                    let ctx = c.ctx().clone();
                    self.run(&ctx, Act::LinesToArray);
                }
            }
        } else if self.good.is_some() {
            let n = self.line_count();
            let path = self.cursor_path();
            let Some(g) = &self.good else { return };
            match g.lone {
                None => {
                    icons::show(&mut c, "ok", 14.0, kit::GREEN);
                    c.label(small(t("JSON hợp lệ").into(), p.fg));
                }
                // Valid, but what is made from it differs there.
                Some(off) => {
                    let amber = kit::warn_text(p);
                    icons::show(&mut c, "alert", 14.0, amber);
                    let r = c.add(egui::Label::new(small(t("JSON hợp lệ").into(), amber).underline()).sense(Sense::click()));
                    if r.on_hover_text(format!("{} {}", lone_text(), t("Bấm để tới chỗ đó."))).clicked() && g.gen == self.gen {
                        self.jump = Some(off);
                        self.big_goto = Some(line_col(&self.input, off).0.saturating_sub(1));
                    }
                }
            }
            let info = format!("· {} · {} · {} · {}", kind_name(&g.doc), human_bytes(self.input.len()), tf(format!("{} dòng chữ", group(n))), tf(format!("{} khoá", group(g.stats.keys))));
            // The path at the cursor sits on the right and takes up to 45% of the bar.
            let mono = egui::FontId::monospace(12.0);
            let path_w = path.as_ref().map_or(0.0, |s| {
                let w = c.fonts_mut(|f| f.layout_no_wrap(s.clone(), mono.clone(), p.fg).size().x);
                w.min(c.available_width() * 0.45) + 24.0
            });
            c.label(small(kit::elide(&c, &info, (c.available_width() - path_w).max(40.0), 12.0), p.fg3));
            if let Some(path) = path {
                c.with_layout(egui::Layout::right_to_left(egui::Align::Center), |c| {
                    let shown = kit::elide_with(&path, c.available_width() - 4.0, |s| c.fonts_mut(|f| f.layout_no_wrap(s.to_string(), mono.clone(), p.fg).size().x));
                    let r = c.add(egui::Label::new(RichText::new(shown).font(mono.clone()).color(p.fg2)).sense(Sense::click()));
                    if r.on_hover_text(format!("{path}\n{}", t("Đường dẫn tại con trỏ: bấm để sao chép"))).clicked() {
                        copy(c.ctx(), path.clone(), t("Đã sao chép đường dẫn"));
                    }
                });
            }
        }
    }

    fn view_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::ScrollArea::horizontal().id_salt("tbj-tabs").auto_shrink([false, true]).show(ui, |ui| {
            kit::tabs(ui, p, &mut self.s.view, &[(View::Tree, t("Cây")), (View::Query, t("Truy vấn")), (View::Csv, "CSV"), (View::Code, t("Sinh mã")), (View::Diff, t("So sánh")), (View::Schema, "Schema"), (View::Stats, t("Thống kê"))]);
        });
        ui.add_space(8.0);
        if self.s.view == View::Csv {
            self.csv_ui(ui, p);
            return;
        }
        let Some(g) = self.good.clone() else {
            self.no_doc(ui, p);
            return;
        };
        self.stale_note(ui, p);
        match self.s.view {
            View::Tree => self.tree_ui(ui, p, &g),
            View::Query => self.query_ui(ui, p, &g),
            View::Code => self.code_ui(ui, p, &g),
            View::Stats => self.stats_ui(ui, p, &g),
            View::Diff => self.diff_ui(ui, p, &g),
            View::Schema => self.schema_ui(ui, p, &g),
            View::Csv => {}
        }
    }

    fn no_doc(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.checking() {
            kit::loading(ui, p, t("Đang phân tích JSON…"));
            return;
        }
        let ctx = ui.ctx().clone();
        let (mut sample, mut open) = (false, false);
        let err = self.cur_error();
        let invalid = err.is_some();
        let lines = err.as_ref().is_some_and(|e| e.kind == ErrKind::Trailing);
        let (title, help) = if invalid {
            (t("JSON chưa hợp lệ"), if lines { t("Có nhiều giá trị JSON nối nhau: gộp lại thành một mảng để dùng.") } else { t("Đến chỗ lỗi để tự sửa, hoặc thử sửa tự động.") })
        } else {
            (t("Chưa có JSON"), t("Dán JSON vào ô soạn thảo, mở một tệp hoặc thử dữ liệu mẫu."))
        };
        // What is wrong is said here too, not only in the status bar.
        let help = err.as_ref().map_or(help.to_string(), |e| format!("{}\n{help}", e.describe()));
        let (mut fix, mut to_array, mut show) = (false, false, false);
        empty_state(ui, p, "braces", title, &help, |ui| {
            kit::centered_row(ui, |ui| {
                // Values one after another (JSON Lines): repairing cannot help, gathering them
                // into an array can.
                if invalid && lines {
                    to_array = kit::primary_btn(ui, p, "brackets", t("Gộp thành mảng")).on_hover_text(t("Nhiều giá trị nối nhau (JSON Lines / NDJSON): gộp thành một mảng JSON (có thể hoàn tác)")).clicked();
                } else if invalid {
                    fix = kit::primary_btn(ui, p, "zap", t("Thử sửa tự động")).on_hover_text(t("Sửa chú thích, nháy đơn, dấu phẩy, ngoặc… (có thể hoàn tác)")).clicked();
                } else {
                    sample = kit::primary_btn(ui, p, "", t("Dùng ví dụ")).clicked();
                    open = kit::btn(ui, p, "folder", t("Mở tệp…")).on_hover_text(t("Mở tệp JSON (Ctrl+O)")).clicked();
                }
                if invalid {
                    show = kit::btn(ui, p, "edit", t("Đến chỗ lỗi")).on_hover_text(t("Đưa con trỏ tới chỗ lỗi")).clicked();
                }
            });
        });
        if fix {
            self.run(&ctx, Act::Repair);
        }
        if to_array {
            self.run(&ctx, Act::LinesToArray);
        }
        if let (true, Some(e)) = (show, err) {
            self.jump = Some(e.offset);
            self.big_goto = Some(e.line.saturating_sub(1));
        }
        if sample {
            self.set_input(SAMPLE.to_string(), None);
        }
        if open {
            self.open(&ctx, Dest::Editor);
        }
    }

    /// A note when the input has an error and the views show the last version that parsed.
    fn stale_note(&self, ui: &mut egui::Ui, p: &Palette) {
        if self.cur_error().is_some() {
            ui.horizontal_wrapped(|ui| {
                icons::show(ui, "alert", 14.0, red(p));
                ui.label(RichText::new(t("JSON đang có lỗi: đang hiển thị bản hợp lệ gần nhất.")).size(12.0).color(p.fg2));
            });
            ui.add_space(4.0);
        }
    }

    // ---------- tree ----------

    fn tree_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let ctx = ui.ctx().clone();
        let doc = &g.doc;
        let key = (g.gen, self.tree.ver);
        self.tree.rows.poll();
        if !self.tree.rows.has(&key) {
            let (d, auto, tog) = (doc.clone(), self.tree.auto, self.tree.toggled.clone());
            self.tree.rows.start(&ctx, key, move || Arc::new(flatten(&d, &|s: &[u32]| (s.len() < auto) != tog.contains(s), TREE_CAP)));
        }
        let ind = self.s.indent;
        let mut copy_req: Option<CopyReq> = None;
        // A node to put the editor's cursor on.
        let mut show_req: Option<Vec<u32>> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if kit::btn(ui, p, "chevron-down", t("Mở tất cả")).clicked() {
                self.tree.set_all(true);
            }
            if kit::btn(ui, p, "collapse", t("Thu gọn")).clicked() {
                self.tree.set_all(false);
            }
            // Always there (greyed out with nothing selected) and the path cut to the room left on
            // the row: a row that grew on a click moved the tree under the second click.
            let sel = self.tree.sel.clone().filter(|s| resolve(doc, s).is_some());
            let on = sel.is_some();
            let sel = sel.unwrap_or_default();
            let why = t("Chọn một dòng trong cây trước");
            let small = ui.available_width() < 640.0;
            let label = |s: &'static str| if small { "" } else { s };
            room_for(ui, if small { 30.0 } else { 110.0 });
            let pb = ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "link", label(t("Đường dẫn")))).on_hover_text(t("Sao chép đường dẫn: JSONPath, JavaScript hoặc Python")).on_disabled_hover_text(why);
            egui::Popup::menu(&pb).show(|ui| {
                for (style, label) in [(PathStyle::JsonPath, "JSONPath"), (PathStyle::Js, "JavaScript"), (PathStyle::Python, "Python")] {
                    let s = path_styled(doc, &sel, style, "data");
                    if ui.button(format!("{label}   {}", kit::elide(ui, &s, 260.0, 12.5))).on_hover_text(s.clone()).clicked() {
                        copy(&ctx, s, t("Đã sao chép đường dẫn"));
                    }
                }
            });
            room_for(ui, if small { 30.0 } else { 90.0 });
            if ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "copy", label(t("Giá trị")))).on_hover_text(t("Sao chép giá trị")).on_disabled_hover_text(why).clicked() {
                copy_req = Some((sel.clone(), Some(ind)));
            }
            room_for(ui, 30.0);
            if ui.add_enabled(on, |ui: &mut egui::Ui| kit::btn(ui, p, "edit", "")).on_hover_text(t("Hiện trong ô soạn thảo")).on_disabled_hover_text(why).clicked() {
                show_req = Some(sel.clone());
            }
            let room = ui.available_size_before_wrap().x - 2.0;
            if on && room >= 48.0 {
                let path = path_of(doc, &sel);
                let font = egui::FontId::monospace(12.0);
                let shown = kit::elide_middle_with(&path, room, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
                ui.add(egui::Label::new(RichText::new(shown).font(font.clone()).color(p.fg2)).extend()).on_hover_text(path);
            }
        });
        ui.add_space(6.0);
        let found = self.find_ui(ui, p, g);
        ui.add_space(6.0);
        let Some(rows) = self.tree.rows.get().cloned() else {
            kit::loading(ui, p, t("Đang dựng cây…"));
            return;
        };
        // Against the version now: the search and the buttons above may just have opened or closed
        // nodes, and the row to scroll to was then looked for in the old rows and given up.
        let current = self.tree.rows.done.as_ref().is_some_and(|d| d.0 == (g.gen, self.tree.ver));
        if rows.len() >= TREE_CAP {
            ui.label(RichText::new(tf(format!("Chỉ hiện {} dòng đầu: thu gọn bớt hoặc dùng Truy vấn.", group(TREE_CAP)))).size(12.0).color(p.fg3));
        }

        // Keyboard: arrows move and open/close, Ctrl+C copies the value.
        let sel_idx = self.tree.sel.as_ref().and_then(|s| rows.iter().position(|r| **r == s[..]));
        let mut scroll_to = None;
        if current && !ctx.egui_wants_keyboard_input() && (ui.ui_contains_pointer() || sel_idx.is_some()) {
            let (up, down, lf, rt, cp, enter) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                    i.key_pressed(egui::Key::Enter),
                )
            });
            let n = rows.len();
            let mut go = |i: usize, s: &mut Option<Vec<u32>>| {
                *s = Some(rows[i].to_vec());
                scroll_to = Some(i);
            };
            match sel_idx {
                None if (up || down) && n > 0 => go(0, &mut self.tree.sel),
                Some(i) => {
                    if up && i > 0 {
                        go(i - 1, &mut self.tree.sel);
                    } else if down && i + 1 < n {
                        go(i + 1, &mut self.tree.sel);
                    } else if rt || lf || enter {
                        let s = rows[i].clone();
                        let container = resolve(doc, &s).is_some_and(|v| matches!(v, Value::Arr(a) if !a.is_empty()) || matches!(v, Value::Obj(o) if !o.is_empty()));
                        let open = self.tree.is_open(&s);
                        if container && (enter || (rt && !open) || (lf && open)) {
                            self.tree.toggle(&s);
                        } else if rt && container && open && i + 1 < n {
                            go(i + 1, &mut self.tree.sel);
                        } else if lf && !s.is_empty() {
                            let parent = &s[..s.len() - 1];
                            if let Some(pi) = rows.iter().position(|r| **r == *parent) {
                                go(pi, &mut self.tree.sel);
                            }
                        }
                    } else if cp {
                        copy_req = Some((rows[i].to_vec(), Some(ind)));
                    }
                }
                None => {}
            }
        }
        if self.tree.reveal && current {
            scroll_to = self.tree.sel.as_ref().and_then(|s| rows.iter().position(|r| **r == s[..]));
            let past = scroll_to.is_none() && rows.len() >= TREE_CAP;
            if let (true, false, Some(s)) = (past, self.tree.alone, self.tree.sel.clone()) {
                // The row is past the rows listed (a search result deep in a big document): close
                // all but the way to it and look again.
                self.tree.auto = 0;
                self.tree.toggled = (0..s.len()).map(|i| s[..i].to_vec()).collect();
                self.tree.ver += 1;
                self.tree.alone = true;
            } else {
                self.tree.reveal = false;
                self.tree.alone = false;
                if past {
                    kit::toast(&ctx, kit::Kind::Error, tf(format!("Cây chỉ hiện {} dòng đầu: nút này nằm xa hơn. Dùng Truy vấn để xem.", group(TREE_CAP))));
                }
            }
        }

        let row_h = 24.0;
        let font = egui::FontId::monospace(12.5);
        let [kc, sc, nc, lc] = syn(p);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut sa = egui::ScrollArea::both().id_salt("tbj-tree").auto_shrink(false);
        let view_h = ui.available_height();
        let mut pending_toggle = None;
        let mut pending_query = None;
        let mut use_node: Option<Vec<u32>> = None;
        if let Some(i) = scroll_to {
            let off = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::NULL.with("tbj-tree-off"))).unwrap_or(0.0);
            let y = i as f32 * row_h;
            if y < off || y + row_h > off + view_h - 16.0 {
                sa = sa.vertical_scroll_offset((y - view_h / 2.0).max(0.0));
            }
        }
        let out = sa.show_rows(ui, row_h, rows.len(), |ui, range| {
            // A deeply nested row keeps room for its text: it was pushed past the right edge, where
            // no scrolling could reach it.
            let deepest = range.clone().map(|i| rows[i].len()).max().unwrap_or(0);
            let w = ui.available_width().max(260.0 + deepest as f32 * 14.0);
            for i in range {
                let steps = &rows[i];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
                let Some(v) = resolve(doc, steps) else { continue };
                let sel = self.tree.sel.as_deref() == Some(&steps[..]);
                let hovered = ui.rect_contains_pointer(rect);
                if sel {
                    ui.painter().rect_filled(rect, 4.0, p.sel.gamma_multiply(if p.dark { 0.55 } else { 1.0 }));
                } else if hovered {
                    ui.painter().rect_filled(rect, 4.0, p.bg2);
                }
                // A search result: a mark at the left edge.
                if found.as_ref().is_some_and(|f| f.contains(&steps[..])) {
                    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 4.0), Vec2::new(3.0, row_h - 8.0)), 1.5, p.accent);
                }
                let depth = steps.len();
                let x0 = rect.left() + 6.0 + depth as f32 * 14.0;
                let len = match v {
                    Value::Arr(a) => Some(a.len()),
                    Value::Obj(o) => Some(o.len()),
                    _ => None,
                };
                let open = self.tree.is_open(steps);
                let chev = egui::Rect::from_center_size(egui::pos2(x0 + 7.0, rect.center().y), Vec2::splat(14.0));
                if len.is_some_and(|n| n > 0) {
                    icons::paint(ui, chev, if open { "chevron-down" } else { "chevron-right" }, 12.0, p.fg3);
                }
                let mut x = x0 + 18.0;
                // The value, when it is cut at the right edge: shown on hover.
                let mut cut = None;
                let room_right = rect.right().min(ui.clip_rect().right()) - 4.0;
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                // The key (object entry), index (array item) or "$" (root).
                let (label, lcol) = if depth == 0 {
                    ("$".to_string(), p.fg3)
                } else {
                    match resolve(doc, &steps[..depth - 1]) {
                        Some(Value::Obj(o)) => (o.get(steps[depth - 1] as usize).map_or(String::new(), |e| e.0.clone()), kc),
                        _ => (steps[depth - 1].to_string(), p.fg3),
                    }
                };
                let label = if label.chars().count() > 80 { format!("{}…", label.chars().take(80).collect::<String>()) } else { label };
                let gl = painter.layout_no_wrap(label, font.clone(), lcol);
                let lw = gl.size().x;
                painter.galley(egui::pos2(x, rect.center().y - gl.size().y / 2.0), gl, lcol);
                x += lw;
                painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, ": ", font.clone(), p.fg3);
                x += 14.0;
                match (v, len) {
                    (Value::Arr(_), Some(n)) | (Value::Obj(_), Some(n)) => {
                        let is_arr = matches!(v, Value::Arr(_));
                        let tag = if is_arr { format!("[{n}]") } else { format!("{{{n}}}") };
                        let gt = painter.layout_no_wrap(tag, font.clone(), p.fg2);
                        let tw = gt.size().x;
                        painter.galley(egui::pos2(x, rect.center().y - gt.size().y / 2.0), gt, p.fg2);
                        if !open || n == 0 {
                            // Short of the row's buttons, which cover the end of the text on hover.
                            let room = room_right - x - tw - 8.0 - if hovered { 52.0 } else { 0.0 };
                            painter.text(egui::pos2(x + tw + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, elide_mono(ui, &preview(v, 160), room, 11.5), egui::FontId::monospace(11.5), p.fg3);
                        }
                    }
                    _ => {
                        let col = match v {
                            Value::Str(_) => sc,
                            Value::Num(_) => nc,
                            _ => lc,
                        };
                        let text = preview(v, 300);
                        let shown = kit::elide_with(&text, (rect.right() - x - 4.0).max(0.0), |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), col).size().x));
                        if shown != text {
                            cut = Some(v);
                        }
                        painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, shown, font.clone(), col);
                    }
                }
                // Row actions on hover.
                if hovered {
                    let vis_right = rect.right().min(ui.clip_rect().right());
                    let b2 = egui::Rect::from_center_size(egui::pos2(vis_right - 16.0, rect.center().y), Vec2::splat(22.0));
                    let b1 = b2.translate(Vec2::new(-26.0, 0.0));
                    let rid = ui.scope_id().with(("tbj-row", i));
                    if row_icon(ui, p, b1, rid.with(1), "link", t("Sao chép đường dẫn")) {
                        copy(&ctx, path_of(doc, steps), t("Đã sao chép đường dẫn"));
                    }
                    if row_icon(ui, p, b2, rid.with(2), "copy", t("Sao chép giá trị")) {
                        copy_req = Some((steps.to_vec(), Some(ind)));
                    }
                }
                let on_chev = resp.interact_pointer_pos().is_some_and(|pos| pos.x < x0 + 16.0);
                if resp.clicked() {
                    self.tree.sel = Some(steps.to_vec());
                    if on_chev && len.is_some_and(|n| n > 0) {
                        pending_toggle = Some(steps.to_vec());
                    }
                }
                if resp.double_clicked() && len.is_some_and(|n| n > 0) && !on_chev {
                    pending_toggle = Some(steps.to_vec());
                }
                let resp = match cut {
                    Some(v) => resp.on_hover_ui(|ui| {
                        ui.set_max_width(480.0);
                        ui.label(RichText::new(preview(v, 1500)).font(font.clone()));
                    }),
                    None => resp,
                };
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép đường dẫn")).clicked() {
                        copy(&ctx, path_of(doc, steps), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                    if ui.button(t("Sao chép đường dẫn JavaScript")).on_hover_text("data.a[0][\"b c\"]").clicked() {
                        copy(&ctx, path_styled(doc, steps, PathStyle::Js, "data"), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                    if ui.button(t("Sao chép đường dẫn Python")).on_hover_text("data[\"a\"][0][\"b c\"]").clicked() {
                        copy(&ctx, path_styled(doc, steps, PathStyle::Python, "data"), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(t("Sao chép giá trị")).clicked() {
                        copy_req = Some((steps.to_vec(), Some(ind)));
                        ui.close();
                    }
                    if ui.button(t("Sao chép giá trị (rút gọn)")).clicked() {
                        copy_req = Some((steps.to_vec(), None));
                        ui.close();
                    }
                    if depth > 0 {
                        if let Some(Value::Obj(o)) = resolve(doc, &steps[..depth - 1]) {
                            if let Some(k) = o.get(steps[depth - 1] as usize) {
                                if ui.button(t("Sao chép khoá")).clicked() {
                                    copy(&ctx, k.0.clone(), t("Đã sao chép khoá"));
                                    ui.close();
                                }
                            }
                        }
                    }
                    ui.separator();
                    if ui.button(t("Truy vấn đường dẫn này")).clicked() {
                        pending_query = Some(path_of(doc, steps));
                        ui.close();
                    }
                    if ui.button(t("Hiện trong ô soạn thảo")).clicked() {
                        show_req = Some(steps.to_vec());
                        ui.close();
                    }
                    if depth > 0 && ui.button(t("Chỉ giữ phần này")).on_hover_text(t("Phần này thay cho nội dung ô soạn thảo (có thể hoàn tác)")).clicked() {
                        use_node = Some(steps.to_vec());
                        ui.close();
                    }
                });
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::NULL.with("tbj-tree-off"), out.state.clamped_offset().y));
        if let Some(req) = copy_req {
            self.copy_value(&ctx, doc, req);
        }
        if let Some(s) = use_node {
            self.use_nodes(&ctx, doc, Arc::new(vec![s]), false);
        }
        if let Some(s) = pending_toggle {
            self.tree.toggle(&s);
        }
        if let Some(q) = pending_query {
            self.q_text = q;
            self.s.view = View::Query;
        }
        if let Some(s) = show_req {
            self.show_in_editor(&ctx, g.gen, &s);
        }
        if !current {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// The search box over the tree: finds keys and values on a worker thread, steps through
    /// the results (Enter / Shift+Enter, ↑ ↓) revealing each one. Returns the current results,
    /// for marking their rows.
    fn find_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) -> Option<Arc<HashSet<Vec<u32>>>> {
        let ctx = ui.ctx().clone();
        let q = self.find.trim().to_string();
        let key = (g.gen, q.clone());
        self.find_res.poll();
        if !q.is_empty() && !self.find_res.has(&key) {
            // Another text starts at its first result; an edit of the document keeps the place, else
            // the tree jumped back to the first result at every pause in typing.
            if self.find_res.done.as_ref().is_none_or(|d| d.0 .1 != q) {
                self.find_at = None;
            }
            let (d, needle) = (g.doc.clone(), q.clone());
            self.find_res.start(&ctx, key.clone(), move || {
                let (v, cut) = search(&d, &needle, SEARCH_CAP);
                let set: HashSet<Vec<u32>> = v.iter().cloned().collect();
                (Arc::new(v), cut, Arc::new(set))
            });
        }
        let cur = if q.is_empty() { None } else { self.find_res.done.as_ref().filter(|d| d.0 == key).map(|d| d.1.clone()) };
        let mut step: Option<i64> = None;
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                icons::show(ui, "search", 15.0, p.fg3);
                let id = ui.make_persistent_id("tbj-find");
                // The count and the buttons sit at the right end, whatever the count's width.
                let count = cur.as_ref().map(|(v, cut, _)| if v.is_empty() { t("Không thấy").to_string() } else { format!("{} / {}{}", self.find_at.map_or(1, |i| i + 1).min(v.len()), group(v.len()), if *cut { "+" } else { "" }) });
                let count_w = count.as_ref().map_or(13.0, |c| ui.fonts_mut(|f| f.layout_no_wrap(c.clone(), egui::FontId::proportional(12.0), p.fg).size().x));
                let buttons = if cur.as_ref().is_some_and(|c| !c.0.is_empty()) { 3.0 } else { 1.0 };
                let w = (ui.available_width() - if q.is_empty() { 0.0 } else { count_w + 6.0 + buttons * 30.0 }).max(80.0);
                let r = ui.add(egui::TextEdit::singleline(&mut self.find).align(egui::Align2::LEFT_CENTER).id(id).frame(egui::Frame::NONE).hint_text(t("Tìm khoá hoặc giá trị… (Ctrl+F)")).desired_width(w));
                if std::mem::take(&mut self.find_focus) {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    step = Some(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 });
                    r.request_focus();
                }
                // egui drops the focus on Escape before the field runs: check lost_focus too.
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.find.clear();
                }
                if q.is_empty() {
                    return;
                }
                match &cur {
                    None => {
                        kit::spinner(ui, 13.0, p.accent);
                    }
                    Some((v, ..)) => {
                        ui.label(RichText::new(count.unwrap_or_default()).size(12.0).color(if v.is_empty() { red(p) } else { p.fg2 }));
                        if !v.is_empty() {
                            if kit::icon_btn(ui, p, "chevron-up", t("Kết quả trước (Shift+Enter)")).clicked() {
                                step = Some(-1);
                            }
                            if kit::icon_btn(ui, p, "chevron-down", t("Kết quả tiếp (Enter)")).clicked() {
                                step = Some(1);
                            }
                        }
                    }
                }
                if kit::icon_btn(ui, p, "x", t("Xoá ô tìm")).clicked() {
                    self.find.clear();
                }
            });
        });
        let (v, _, set) = cur?;
        if v.is_empty() {
            return None;
        }
        // The document may have fewer results after an edit.
        self.find_at = self.find_at.map(|i| i.min(v.len() - 1));
        // The first result is shown as soon as the results arrive (like a browser's find).
        let at = match (self.find_at, step) {
            (None, None) => Some(0),
            (None, Some(d)) => Some(if d > 0 { 0 } else { v.len() - 1 }),
            (Some(i), Some(d)) => Some((i as i64 + d).rem_euclid(v.len() as i64) as usize),
            (Some(_), None) => None,
        };
        if let Some(i) = at {
            self.find_at = Some(i);
            let s = v[i].clone();
            self.reveal(&s);
        }
        Some(set)
    }

    /// Selects a node in the tree, opening its ancestors, and shows the tree.
    fn reveal(&mut self, steps: &[u32]) {
        for i in 0..steps.len() {
            if !self.tree.is_open(&steps[..i]) {
                self.tree.toggle(&steps[..i]);
            }
        }
        self.tree.ver += 1;
        self.tree.sel = Some(steps.to_vec());
        self.tree.reveal = true;
        self.s.view = View::Tree;
    }

    // ---------- query ----------

    fn query_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let ctx = ui.ctx().clone();
        let doc = &g.doc;
        let typed = (g.gen, self.q_text.trim().to_string());
        self.q_next.poll();
        if !typed.1.is_empty() && !self.q_next.has(&typed) {
            let (d, q) = (doc.clone(), typed.1.clone());
            self.q_next.start(&ctx, typed.clone(), move || Arc::new(query_completions(&d, &q)));
        }
        let next = self.q_next.done.as_ref().filter(|d| d.0 == typed).map(|d| d.1.clone()).unwrap_or_default();
        let mut pick: Option<String> = None;
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                icons::show(ui, "search", 15.0, p.fg3);
                let id = ui.make_persistent_id("tbj-query");
                if std::mem::take(&mut self.q_focus) {
                    let end = egui::text::CCursor::new(self.q_text.chars().count());
                    let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                    st.store(ui.ctx(), id);
                    ui.memory_mut(|m| m.request_focus(id));
                }
                // Tab takes the first suggestion; it moves on to the next control when there is none.
                let r = ui.add(egui::TextEdit::singleline(&mut self.q_text).id(id).lock_focus(!next.is_empty()).align(egui::Align2::LEFT_CENTER).font(egui::FontId::monospace(MONO)).frame(egui::Frame::NONE).hint_text("$.books[*].title").desired_width(ui.available_width()));
                if r.has_focus() && !r.changed() && ui.input(|i| i.key_pressed(egui::Key::Tab) && !i.modifiers.any()) {
                    pick = next.first().map(|n| n.1.clone());
                }
            });
        });
        ui.add_space(6.0);
        if self.q_examples.0 != g.gen {
            self.q_examples = (g.gen, query_examples(doc));
        }
        ui.horizontal_wrapped(|ui| {
            // Rows as high as their text: at a button's height the few lines took a quarter of a low pane.
            ui.spacing_mut().interact_size.y = 18.0;
            ui.spacing_mut().item_spacing = Vec2::new(14.0, 4.0);
            ui.set_row_height(18.0);
            // Extend: an example moves to the next row whole instead of breaking at a space.
            let link = |ui: &mut egui::Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(p.accent)).extend().selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            if next.is_empty() {
                ui.label(RichText::new(t("Ví dụ:")).size(12.0).color(p.fg3));
                for ex in &self.q_examples.1 {
                    if link(ui, ex).clicked() {
                        pick = Some(ex.clone());
                    }
                }
            } else {
                ui.label(RichText::new(t("Khoá tiếp theo:")).size(12.0).color(p.fg3)).on_hover_text(t("Bấm, hoặc phím Tab để chọn khoá đầu tiên"));
                for (key, full) in next.iter() {
                    if link(ui, key).on_hover_text(full).clicked() {
                        pick = Some(full.clone());
                    }
                }
            }
        });
        if let Some(ex) = pick {
            self.q_text = ex;
            self.q_focus = true;
        }
        ui.add_space(6.0);
        let q = self.q_text.trim().to_string();
        if q.is_empty() {
            ui.label(RichText::new(t("Cú pháp: $ gốc · .khoá hoặc ['khoá'] · [0] [-1] [0:2] · [*] .* tất cả con · ..khoá tìm ở mọi cấp · [?(@.giá > 10)] lọc (==, !=, <, <=, >, >=, =~ /regex/i), ghép bằng && || ! và ngoặc")).size(12.0).color(p.fg2));
            return;
        }
        let key = (g.gen, q.clone());
        self.q_res.poll();
        if !self.q_res.has(&key) {
            let d = doc.clone();
            self.q_res.start(&ctx, key.clone(), move || query(&d, &q).map(|(h, cut)| (Arc::new(h), cut)));
        }
        let busy = self.q_res.busy();
        let Some(res) = self.q_res.get().cloned() else {
            kit::loading(ui, p, t("Đang truy vấn…"));
            return;
        };
        let hits = match res {
            Err(e) => {
                ui.horizontal_wrapped(|ui| {
                    icons::show(ui, "alert", 14.0, red(p));
                    ui.label(RichText::new(e).size(12.5).color(red(p)));
                });
                return;
            }
            Ok(h) => h,
        };
        let (hits, cut) = hits;
        if hits.is_empty() {
            ui.label(RichText::new(t("Không có nút nào khớp.")).color(p.fg2));
            return;
        }
        let ind = self.s.indent;
        let mut copy_req: Option<CopyReq> = None;
        let mut copy_all: Option<bool> = None;
        let mut use_all = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let mut n = tf(format!("{} kết quả", group(hits.len())));
            if cut {
                n.push_str(&tf(format!(" (đã cắt ở {})", group(QUERY_CAP))));
            }
            ui.set_row_height(30.0);
            ui.label(RichText::new(n).strong());
            if busy {
                kit::spinner(ui, 13.0, p.accent);
            }
            if kit::btn(ui, p, "copy", t("Sao chép giá trị")).on_hover_text(t("Mọi kết quả, dạng một mảng JSON")).clicked() {
                copy_all = Some(true);
            }
            if kit::btn(ui, p, "link", t("Sao chép đường dẫn")).clicked() {
                copy_all = Some(false);
            }
            if kit::btn(ui, p, "edit", t("Đưa vào ô soạn thảo")).on_hover_text(t("Mảng kết quả thay cho nội dung ô soạn thảo (có thể hoàn tác)")).clicked() {
                use_all = true;
            }
        });
        if use_all {
            self.use_nodes(&ctx, doc, hits.clone(), true);
        }
        // Every result's value or path: made on a worker (a big document gives a big text).
        if let Some(values) = copy_all {
            let (d, h) = (doc.clone(), hits.clone());
            if values {
                self.copy_bg(&ctx, t("Đã sao chép kết quả"), move || to_text(&Value::Arr(h.iter().filter_map(|s| resolve(&d, s).cloned()).collect()), ind));
            } else {
                self.copy_bg(&ctx, t("Đã sao chép đường dẫn"), move || h.iter().map(|s| path_of(&d, s)).collect::<Vec<_>>().join("\n"));
            }
        }
        ui.add_space(6.0);
        let row_h = 26.0;
        let [_, sc, nc, lc] = syn(p);
        // Hits come in document order, so the first ones and the last tell how long the paths are.
        let longest = hits.iter().take(PATHS_SEEN).chain(hits.last()).map(|s| path_of(doc, s).chars().count()).max().unwrap_or(0);
        let mut reveal = None;
        let mut show_req: Option<Vec<u32>> = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("tbj-hits").auto_shrink(false).show_rows(ui, row_h, hits.len(), |ui, range| {
            let w = ui.available_width();
            for i in range {
                let steps = &hits[i];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
                let Some(v) = resolve(doc, steps) else { continue };
                let hovered = ui.rect_contains_pointer(rect);
                if hovered {
                    ui.painter().rect_filled(rect, 4.0, p.bg2);
                }
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                let path = path_of(doc, steps);
                let pw = path_col(ui, longest, 30.0, w * 0.42);
                let pt = kit::elide_with(&path, pw - 12.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::monospace(12.0), p.fg).size().x));
                ui.painter().text(egui::pos2(rect.left() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER, pt, egui::FontId::monospace(12.0), p.fg2);
                let col = match v {
                    Value::Str(_) => sc,
                    Value::Num(_) => nc,
                    Value::Bool(_) | Value::Null => lc,
                    _ => p.fg,
                };
                let painter = ui.painter().with_clip_rect(egui::Rect::from_x_y_ranges(rect.left() + pw..=rect.right() - if hovered { 60.0 } else { 4.0 }, rect.y_range()));
                let shown = elide_mono(ui, &preview(v, 300), painter.clip_rect().width(), 12.5);
                painter.text(egui::pos2(rect.left() + pw, rect.center().y), egui::Align2::LEFT_CENTER, shown, egui::FontId::monospace(12.5), col);
                if hovered {
                    let b2 = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0));
                    let b1 = b2.translate(Vec2::new(-26.0, 0.0));
                    let rid = ui.scope_id().with(("tbj-hit", i));
                    if row_icon(ui, p, b1, rid.with(1), "link", t("Sao chép đường dẫn")) {
                        copy(&ctx, path.clone(), t("Đã sao chép đường dẫn"));
                    }
                    if row_icon(ui, p, b2, rid.with(2), "copy", t("Sao chép giá trị")) {
                        copy_req = Some((steps.to_vec(), Some(ind)));
                    }
                }
                let resp = resp.on_hover_ui(|ui| {
                    ui.set_max_width(480.0);
                    ui.label(RichText::new(&path).monospace().size(12.0));
                    ui.label(RichText::new(preview(v, 600)).monospace().size(12.0).color(col));
                    ui.label(RichText::new(t("Bấm để xem trong cây")).size(12.0).color(p.fg3));
                });
                if resp.clicked() && !hovered_icon(ui, rect) {
                    reveal = Some(steps.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button(t("Xem trong cây")).clicked() {
                        reveal = Some(steps.clone());
                        ui.close();
                    }
                    if ui.button(t("Hiện trong ô soạn thảo")).clicked() {
                        show_req = Some(steps.clone());
                        ui.close();
                    }
                    if ui.button(t("Sao chép đường dẫn")).clicked() {
                        copy(&ctx, path.clone(), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                });
            }
        });
        if let Some(req) = copy_req {
            self.copy_value(&ctx, doc, req);
        }
        if let Some(s) = reveal {
            self.reveal(&s);
        }
        if let Some(s) = show_req {
            self.show_in_editor(&ctx, g.gen, &s);
        }
    }

    // ---------- CSV ----------

    fn csv_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            kit::seg(ui, p, &mut self.s.csv_dir, &[(CsvDir::ToCsv, "JSON → CSV"), (CsvDir::FromCsv, "CSV → JSON")]);
            ui.add(egui::Label::new(RichText::new(t("Dấu phân cách")).size(12.0).color(p.fg2)).extend());
            if self.s.csv_dir == CsvDir::ToCsv {
                kit::seg(ui, p, &mut self.s.out_delim, &[(Delim::Comma, ","), (Delim::Semi, ";"), (Delim::Tab, "Tab")]);
            } else {
                kit::seg(ui, p, &mut self.s.in_delim, &[(Delim::Auto, t("Tự nhận")), (Delim::Comma, ","), (Delim::Semi, ";"), (Delim::Tab, "Tab")]);
            }
            let label = if self.s.csv_dir == CsvDir::ToCsv { t("Tách đối tượng lồng thành cột a.b") } else { t("Gộp cột a.b thành đối tượng lồng") };
            ui.checkbox(&mut self.s.flatten, RichText::new(label).size(12.5));
        });
        ui.add_space(8.0);
        if self.s.csv_dir == CsvDir::FromCsv {
            let mut convert = false;
            let mut open = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_enabled_ui(!self.csv_in.trim().is_empty() && !self.action.busy(), |ui| {
                    if ui.add_sized([150.0, 30.0], kit::primary(t("Chuyển sang JSON"), p)).on_hover_text(t("Kết quả thay cho nội dung ô soạn thảo (có thể hoàn tác)")).on_disabled_hover_text(if self.action.busy() { t("Đang xử lý…") } else { t("Chưa có nội dung") }).clicked() {
                        convert = true;
                    }
                });
                if kit::btn(ui, p, "folder", t("Mở tệp CSV…")).clicked() {
                    open = true;
                }
                if !self.csv_in.is_empty() && kit::btn(ui, p, "trash", t("Xoá")).clicked() {
                    self.dropped[0] = std::mem::take(&mut self.csv_in);
                }
                if put_back(ui, p, &self.csv_in, &self.dropped[0]) {
                    std::mem::swap(&mut self.csv_in, &mut self.dropped[0]);
                }
            });
            ui.add_space(6.0);
            // A big opened file is not put in a text box: laying it out would stall the page.
            if self.csv_in.len() > LARGE {
                empty_state(ui, p, "table", &tf(format!("CSV lớn ({})", human_bytes(self.csv_in.len()))), t("Đã nạp tệp, không hiện để giữ mượt. Bấm “Chuyển sang JSON”."), |_| {});
            } else {
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(2).show(ui, |ui| {
                    let size = ui.available_size();
                    egui::ScrollArea::both().id_salt("tbj-csv-in").auto_shrink(false).max_height(size.y).show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.csv_in)
                                .layouter(&mut unwrapped)
                                .font(egui::FontId::monospace(MONO))
                                .code_editor()
                                .frame(egui::Frame::NONE.inner_margin(BOX_PAD))
                                .hint_text(t("Dán CSV vào đây (dòng đầu là tiêu đề cột)…"))
                                .desired_width(f32::INFINITY)
                                .min_size(Vec2::new(size.x - 8.0, size.y - 8.0)),
                        );
                    });
                });
            }
            if convert {
                self.run(&ctx, Act::FromCsv);
            }
            if open {
                self.open(&ctx, Dest::Csv);
            }
            return;
        }
        let Some(g) = self.good.clone() else {
            self.no_doc(ui, p);
            return;
        };
        self.stale_note(ui, p);
        let delim = self.s.out_delim.ch().unwrap_or(',');
        if self.csv_srcs.0 != g.gen {
            let list = csv_sources(&g.doc);
            let auto = csv_auto(&g.doc, &list);
            self.csv_srcs = (g.gen, (list, auto));
        }
        // The chosen array, by its path (it stays chosen while the document is edited).
        let (list, auto) = &self.csv_srcs.1;
        let picked = match self.csv_src.as_deref() {
            Some("$") => list.iter().position(|x| x.0.is_empty()),
            Some(c) => list.iter().position(|x| x.1 == c).or(*auto),
            None => *auto,
        };
        let steps = picked.map_or(vec![], |i| list[i].0.clone());
        let key = (g.gen, delim, self.s.flatten, steps.clone());
        self.csv_out.poll();
        if !self.csv_out.has(&key) {
            let (d, flatten) = (g.doc.clone(), self.s.flatten);
            self.csv_out.start(&ctx, key, move || {
                to_csv(resolve(&d, &steps).unwrap_or(&d), delim, flatten).map(|(s, r, c)| {
                    let st = line_starts(&s);
                    (Arc::new(s), r, c, Arc::new(st))
                })
            });
        }
        let res = self.csv_out.get().cloned();
        let busy = self.csv_out.busy();
        let mut chosen: Option<String> = None;
        let mut save = false;
        let pick = list.iter().any(|x| !x.0.is_empty());
        let done = res.as_ref().and_then(|r| r.as_ref().ok());
        // The source, the size and the buttons share a row: a low pane showed one line of the table.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().interact_size.y = 30.0;
            ui.set_row_height(30.0);
            let room = ui.available_width();
            let roomy = !pick || room >= 680.0;
            let size = done.map(|d| tf(format!("{} dòng × {} cột", group(d.1), group(d.2))));
            let wide = |ui: &egui::Ui, s: &str, font: egui::FontId| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, p.fg).size().x);
            if pick {
                let now = picked.map_or("$", |i| list[i].1.as_str());
                let label = t("Bảng lấy từ");
                ui.add(egui::Label::new(RichText::new(label).size(12.0).color(p.fg2)).extend());
                let rest = wide(ui, label, egui::FontId::proportional(12.0)) + size.as_ref().map_or(0.0, |s| wide(ui, s, egui::FontId::proportional(13.0))) + if roomy { 230.0 } else { 68.0 } + 40.0;
                let w = (room - rest).clamp(120.0, 280.0).min((room - 4.0).max(80.0));
                let shown = kit::elide_middle_with(now, w - 40.0, |s| wide(ui, s, egui::FontId::monospace(12.5)));
                let r = egui::ComboBox::from_id_salt("tbj-csv-src").selected_text(RichText::new(shown).monospace().size(12.5)).width(w).show_ui(ui, |ui| {
                    ui.set_min_width(240.0);
                    // The whole document as one row, unless it is an array (then it is in the list).
                    if !list.iter().any(|x| x.0.is_empty()) && ui.selectable_label(now == "$", RichText::new("$").monospace()).on_hover_text(t("Cả tài liệu thành một dòng")).clicked() {
                        chosen = Some("$".into());
                    }
                    for (_, path, n) in list {
                        let text = kit::elide(ui, path, 340.0, 13.0);
                        if ui.selectable_label(now == path, format!("{text}   [{}]", group(*n))).on_hover_text(path).clicked() {
                            chosen = Some(path.clone());
                        }
                    }
                });
                r.response.on_hover_text(format!("{now}\n{}", t("Mảng mà mỗi phần tử thành một dòng CSV")));
            }
            if let (Some(d), Some(size)) = (done, size) {
                ui.add(egui::Label::new(RichText::new(size).strong()).extend());
                if kit::btn(ui, p, "copy", if roomy { t("Sao chép") } else { "" }).on_hover_text(t("Sao chép")).clicked() {
                    copy(&ctx, d.0.to_string(), t("Đã sao chép CSV"));
                    self.warn_lone(&ctx, &d.0);
                }
                if kit::btn(ui, p, "save", if roomy { t("Lưu .csv…") } else { "" }).on_hover_text(t("Lưu .csv…")).clicked() {
                    save = true;
                }
            }
            if busy && done.is_some() {
                kit::spinner(ui, 13.0, p.accent);
            }
        });
        if chosen.is_some() {
            self.csv_src = chosen;
        }
        ui.add_space(6.0);
        match res {
            None => kit::loading(ui, p, t("Đang chuyển sang CSV…")),
            Some(Err(e)) => empty_state(ui, p, "table", t("Không chuyển được sang CSV"), &e, |_| {}),
            Some(Ok((csv, _, _, starts))) => {
                if save {
                    self.save_as(&ctx, csv.clone(), "data.csv", "csv");
                    self.warn_lone(&ctx, &csv);
                }
                out_view(ui, p, "tbj-csv-out", &csv, Some(&starts), None);
            }
        }
    }

    // ---------- code ----------

    fn code_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let ctx = ui.ctx().clone();
        let langs = [(Lang::TypeScript, "TypeScript"), (Lang::Rust, "Rust (serde)"), (Lang::Go, "Go"), (Lang::Schema, "JSON Schema"), (Lang::Yaml, "YAML")];
        // Five segments do not fit a narrow pane (they were cut at its right edge): a list then.
        if ui.available_width() >= 440.0 {
            kit::seg(ui, p, &mut self.s.lang, &langs);
        } else {
            let name = langs.iter().find(|l| l.0 == self.s.lang).map_or("", |l| l.1);
            egui::ComboBox::from_id_salt("tbj-lang").selected_text(name).width(150.0).show_ui(ui, |ui| {
                for (l, n) in langs {
                    ui.selectable_value(&mut self.s.lang, l, n);
                }
            });
        }
        ui.add_space(4.0);
        let root = if self.s.lang == Lang::Yaml { String::new() } else { self.s.root.trim().to_string() };
        let key = (g.gen, self.s.lang, root);
        self.code_out.poll();
        if !self.code_out.has(&key) {
            let (d, lang, root) = (g.doc.clone(), self.s.lang, key.2.clone());
            self.code_out.start(&ctx, key, move || Arc::new(codegen(&d, lang, &root)));
        }
        let code = self.code_out.get().cloned();
        let mut save = false;
        // The type name and the buttons share a row, and the note is behind the "i": as rows of
        // their own they left a low pane four lines of code.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
            ui.set_row_height(30.0);
            // YAML is the document itself: it has no type names.
            if self.s.lang != Lang::Yaml {
                ui.add(egui::Label::new(RichText::new(t("Tên kiểu gốc")).size(12.0).color(p.fg2)).extend());
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
                    ui.set_height(28.0);
                    ui.add(egui::TextEdit::singleline(&mut self.s.root).align(egui::Align2::LEFT_CENTER).font(egui::FontId::monospace(MONO)).frame(egui::Frame::NONE).hint_text("Root").desired_width(110.0));
                });
            }
            let note = match self.s.lang {
                Lang::Rust => t("Cần serde (derive) và serde_json khi có kiểu Value."),
                Lang::TypeScript => t("Khoá thiếu ở vài phần tử mảng thành trường tuỳ chọn (?)."),
                Lang::Go => t("Khoá thiếu ở vài phần tử thành con trỏ với omitempty."),
                Lang::Schema => t("Bản nháp 2020-12; khoá có ở mọi phần tử nằm trong required."),
                Lang::Yaml => t("YAML dạng khối; chuỗi được đặt trong nháy khi có thể bị đọc thành số, true/false hoặc null."),
            };
            kit::icon_btn(ui, p, "info", note);
            let why = t("Đang sinh mã…");
            right_group(ui, "code-buttons", |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ui.add_enabled(code.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "copy", t("Sao chép mã"))).on_disabled_hover_text(why).clicked() {
                    if let Some(c) = &code {
                        copy(&ctx, c.to_string(), t("Đã sao chép mã"));
                    }
                }
                if ui.add_enabled(code.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, "save", t("Lưu…"))).on_disabled_hover_text(why).clicked() {
                    save = true;
                }
            });
        });
        ui.add_space(6.0);
        let Some(code) = code else {
            kit::loading(ui, p, t("Đang sinh mã…"));
            return;
        };
        if save {
            let (name, ext) = match self.s.lang {
                Lang::TypeScript => ("types.ts", "ts"),
                Lang::Rust => ("types.rs", "rs"),
                Lang::Go => ("types.go", "go"),
                Lang::Schema => ("schema.json", "json"),
                Lang::Yaml => ("data.yaml", "yaml"),
            };
            self.save_as(&ctx, code.clone(), name, ext);
        }
        let lang = match self.s.lang {
            Lang::TypeScript => crate::syntax::Lang::TypeScript,
            Lang::Rust => crate::syntax::Lang::Rust,
            Lang::Go => crate::syntax::Lang::Go,
            Lang::Schema => crate::syntax::Lang::Json,
            Lang::Yaml => crate::syntax::Lang::Yaml,
        };
        out_view(ui, p, "tbj-code-out", &code, None, Some((&mut self.code_hl, lang)));
    }

    // ---------- diff ----------

    fn diff_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let ctx = ui.ctx().clone();
        let (mut open, mut swap, mut clear, mut back) = (false, false, false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.set_row_height(30.0);
            ui.label(RichText::new(t("Tài liệu B")).family(crate::theme::semibold()).size(13.0));
            head_note(ui, p, "diff-head", t("so với nội dung ô soạn thảo (A)"));
            let (has_b, any_b) = (!self.diff_b.trim().is_empty(), !self.diff_b.is_empty());
            right_group(ui, "diff-head", |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if kit::btn(ui, p, "folder", t("Mở tệp…")).clicked() {
                    open = true;
                }
                if has_b && kit::btn(ui, p, "swap", t("Hoán đổi")).on_hover_text(t("Đổi chỗ A và B (có thể hoàn tác A)")).clicked() {
                    swap = true;
                }
                if any_b && kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá tài liệu B")).clicked() {
                    clear = true;
                }
                back = put_back(ui, p, &self.diff_b, &self.dropped[1]);
            });
        });
        if back {
            std::mem::swap(&mut self.diff_b, &mut self.dropped[1]);
            self.diff_gen += 1;
            self.diff_edited = None;
        }
        ui.add_space(4.0);
        let box_h = (ui.available_height() * 0.30).clamp(52.0, 240.0);
        if self.diff_b.len() > LARGE {
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    icons::show(ui, "file", 15.0, p.accent);
                    ui.label(RichText::new(tf(format!("Tài liệu B lớn ({}): đã nạp, không hiện để giữ mượt.", human_bytes(self.diff_b.len())))).size(12.5).color(p.fg2));
                });
            });
        } else {
            let mut changed = false;
            let mut hl = self.diff_hl.take();
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _w: f32| json_layout(ui, buf, p, &mut hl);
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(2).show(ui, |ui| {
                let w = ui.available_width();
                egui::ScrollArea::both().id_salt("tbj-diff-b").auto_shrink(false).max_height(box_h).min_scrolled_height(box_h).show(ui, |ui| {
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.diff_b)
                            .layouter(&mut lay)
                            .font(egui::FontId::monospace(MONO))
                            .code_editor()
                            .frame(egui::Frame::NONE.inner_margin(BOX_PAD))
                            .hint_text(t("Dán JSON thứ hai vào đây để so sánh…"))
                            .desired_width(f32::INFINITY)
                            .min_size(Vec2::new(w - 8.0, box_h - 4.0)),
                    );
                    changed = r.changed();
                });
            });
            self.diff_hl = hl;
            if changed {
                self.diff_gen += 1;
                self.diff_edited = Some(Instant::now());
            }
        }
        if open {
            self.open(&ctx, Dest::Diff);
        }
        if clear {
            self.dropped[1] = std::mem::take(&mut self.diff_b);
            self.diff_gen += 1;
            self.diff_edited = None;
        }
        if swap {
            let b = std::mem::take(&mut self.diff_b);
            self.diff_b = self.input.clone();
            self.diff_gen += 1;
            self.diff_edited = None;
            self.set_input(b, None);
            return;
        }
        ui.add_space(8.0);
        if self.diff_b.trim().is_empty() {
            empty_state(ui, p, "diff", t("So sánh hai JSON"), t("Dán hoặc mở tài liệu B: khác biệt được liệt kê theo đường dẫn, không phụ thuộc thứ tự khoá."), |_| {});
            return;
        }
        let key = (g.gen, self.diff_gen, self.diff_unordered);
        self.diff_res.poll();
        if !self.diff_res.has(&key) {
            let waited = self.diff_edited.map(|t| t.elapsed());
            let delay = Duration::from_millis(if self.diff_b.len() < 64 * 1024 { 200 } else { 500 });
            match waited {
                Some(w) if w < delay => ctx.request_repaint_after(delay - w),
                _ => {
                    let (a, b, unordered) = (g.doc.clone(), self.diff_b.clone(), self.diff_unordered);
                    self.diff_res.start(&ctx, key, move || {
                        let vb = parse(&b).map_err(|e| format!("B — {}", e.describe()))?;
                        drop(b);
                        let (items, counts) = diff_with(&a, &vb, DIFF_CAP, unordered);
                        Ok((Arc::new(items), counts))
                    });
                }
            }
        }
        let busy = self.diff_res.busy() || !self.diff_res.has(&key);
        let Some(res) = self.diff_res.get().cloned() else {
            kit::loading(ui, p, t("Đang so sánh…"));
            return;
        };
        let (items, (na, nr, nc)) = match res {
            Err(e) => {
                ui.horizontal_wrapped(|ui| {
                    icons::show(ui, "alert", 14.0, red(p));
                    ui.label(RichText::new(e).size(12.5).color(red(p)));
                });
                return;
            }
            Ok(x) => x,
        };
        let green = if p.dark { Color32::from_rgb(0x56, 0xd3, 0x64) } else { Color32::from_rgb(0x1a, 0x7f, 0x37) };
        let amber = if p.dark { Color32::from_rgb(0xe3, 0xb3, 0x41) } else { Color32::from_rgb(0x9a, 0x67, 0x00) };
        let total = na + nr + nc;
        let mut show = self.diff_show;
        let mut report = false;
        let roomy = ui.available_width() >= 700.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.set_row_height(30.0);
            if total == 0 {
                icons::show(ui, "ok", 15.0, kit::GREEN);
                ui.label(RichText::new(t("Hai tài liệu giống nhau")).strong());
            } else {
                // The filter shows the counts: apart, they took two rows and a low pane was left with
                // a single line of the list.
                let n = |name: &str, n: usize| format!("{name} {}", group(n));
                let names = [n(t("Tất cả"), total), n(t("Thêm mới"), na), n(t("Bớt"), nr), n(t("Đổi"), nc)];
                kit::seg(ui, p, &mut show, &[(DiffShow::All, names[0].as_str()), (DiffShow::Added, names[1].as_str()), (DiffShow::Removed, names[2].as_str()), (DiffShow::Changed, names[3].as_str())]);
                let label = if roomy { t("Sao chép báo cáo") } else { "" };
                if kit::btn(ui, p, "copy", label).on_hover_text(format!("{} — {}", t("Sao chép báo cáo"), t("Mỗi khác biệt một dòng: dấu, đường dẫn, giá trị cũ → mới"))).clicked() {
                    report = true;
                }
            }
            if busy {
                kit::spinner(ui, 13.0, p.accent);
            }
            let unordered = &mut self.diff_unordered;
            right_group(ui, "diff-order", |ui| {
                ui.checkbox(unordered, RichText::new(t("Bỏ qua thứ tự trong mảng")).size(12.5))
                    .on_hover_text(t("[1, 2] và [2, 1] được xem là giống nhau: phần tử chỉ được báo khi bên kia không có phần tử bằng nó"));
            });
        });
        if total == 0 {
            return;
        }
        self.diff_show = show;
        let rows: Vec<usize> = (0..items.len())
            .filter(|&i| match show {
                DiffShow::All => true,
                DiffShow::Added => items[i].kind == DiffKind::Added,
                DiffShow::Removed => items[i].kind == DiffKind::Removed,
                DiffShow::Changed => matches!(items[i].kind, DiffKind::Changed | DiffKind::Type),
            })
            .collect();
        if report {
            copy(&ctx, diff_report(rows.iter().map(|&i| &items[i])), t("Đã sao chép báo cáo"));
        }
        if items.len() < total {
            ui.label(RichText::new(tf(format!("Chỉ liệt kê {} khác biệt đầu tiên.", group(items.len())))).size(12.0).color(p.fg3));
        }
        ui.add_space(4.0);
        let row_h = 26.0;
        let longest = rows.iter().take(PATHS_SEEN).chain(rows.last()).map(|&i| items[i].path.chars().count()).max().unwrap_or(0);
        let mut reveal = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("tbj-diff").auto_shrink(false).show_rows(ui, row_h, rows.len(), |ui, range| {
            let w = ui.available_width();
            for i in range {
                let d = &items[rows[i]];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
                if ui.rect_contains_pointer(rect) {
                    ui.painter().rect_filled(rect, 4.0, p.bg2);
                }
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                let (sign, col) = match d.kind {
                    DiffKind::Added => ("+", green),
                    DiffKind::Removed => ("−", red(p)),
                    DiffKind::Changed => ("~", amber),
                    DiffKind::Type => ("≠", amber),
                };
                let badge = egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), Vec2::new(18.0, 18.0));
                ui.painter().rect_filled(badge, 4.0, col.gamma_multiply(if p.dark { 0.22 } else { 0.14 }));
                ui.painter().text(badge.center(), egui::Align2::CENTER_CENTER, sign, egui::FontId::monospace(13.0), col);
                let pw = path_col(ui, longest, 52.0, w * 0.42);
                let font = egui::FontId::monospace(12.0);
                let pt = kit::elide_with(&d.path, pw - 34.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
                ui.painter().text(egui::pos2(rect.left() + 28.0, rect.center().y), egui::Align2::LEFT_CENTER, pt, font.clone(), p.fg2);
                let val = match (&d.left, &d.right) {
                    (Some(l), Some(r)) => format!("{l}  →  {r}"),
                    (Some(l), None) => l.clone(),
                    (None, Some(r)) => r.clone(),
                    (None, None) => String::new(),
                };
                let painter = ui.painter().with_clip_rect(egui::Rect::from_x_y_ranges(rect.left() + pw..=rect.right() - 4.0, rect.y_range()));
                // The old value red, the new one green, as in the list's signs.
                let font = egui::FontId::monospace(12.5);
                let width = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x);
                let (l, r) = (d.left.as_deref().unwrap_or(""), d.right.as_deref().unwrap_or(""));
                let arrow = if d.left.is_some() && d.right.is_some() { width("  →  ") } else { 0.0 };
                let (lw, rw) = share_width(width(l), width(r), painter.clip_rect().width() - arrow - 1.0);
                let mut x = rect.left() + pw;
                x = painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, elide_mono(ui, l, lw + 0.5, 12.5), font.clone(), red(p)).right();
                if arrow > 0.0 {
                    painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, "  →  ", font.clone(), p.fg3);
                    x += arrow;
                }
                painter.text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, elide_mono(ui, r, rw + 0.5, 12.5), font, green);
                let tip = match d.kind {
                    DiffKind::Added => t("Chỉ có ở B"),
                    DiffKind::Removed => t("Chỉ có ở A"),
                    DiffKind::Changed => t("Giá trị khác"),
                    DiffKind::Type => t("Kiểu khác"),
                };
                let resp = resp.on_hover_ui(|ui| {
                    ui.set_max_width(480.0);
                    ui.label(RichText::new(format!("{tip} · {}", d.path)));
                    ui.label(RichText::new(&val).monospace().size(12.0));
                    ui.label(RichText::new(t("bấm để xem trong cây (A)")).size(12.0).color(p.fg3));
                });
                if resp.clicked() {
                    reveal = Some(d.steps.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép đường dẫn")).clicked() {
                        copy(&ctx, d.path.clone(), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                });
            }
        });
        if let Some(s) = reveal {
            self.reveal(&s);
        }
    }

    // ---------- transform menu ----------

    /// The "Transform" button: flatten / unflatten keys and sort arrays (by a key or by value).
    fn transform_menu(&mut self, ui: &mut egui::Ui, p: &Palette, why: &str) -> Option<Act> {
        let b = kit::btn(ui, p, "sliders", t("Biến đổi")).on_hover_text(t("Làm phẳng khoá a.b.c, dựng lại cấu trúc lồng, JSON Lines, sắp xếp mảng")).on_disabled_hover_text(why);
        let mut act = None;
        if std::mem::take(&mut self.demo_menu) {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&b));
        }
        egui::Popup::from_toggle_button_response(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(egui::Frame::popup(ui.style()).inner_margin(12)).show(|ui| {
            ui.set_width(340.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(t("Khoá dạng a.b.c")).family(crate::theme::semibold()));
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "collapse", t("Làm phẳng")).on_hover_text(t("{\"a\":{\"b\":[1]}} → {\"a.b.0\": 1} (có thể hoàn tác)")).clicked() {
                    act = Some(Act::Flatten);
                }
                if kit::btn(ui, p, "brackets", t("Bỏ làm phẳng")).on_hover_text(t("{\"a.b.0\": 1} → {\"a\":{\"b\":[1]}}; khoá 0..n thành mảng")).clicked() {
                    act = Some(Act::Unflatten);
                }
            });
            ui.separator();
            ui.label(RichText::new("JSON Lines (NDJSON)").family(crate::theme::semibold()));
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "brackets", t("Gộp thành mảng")).on_hover_text(t("Mỗi dòng một giá trị (hoặc nhiều JSON nối nhau) → một mảng (có thể hoàn tác)")).clicked() {
                    act = Some(Act::LinesToArray);
                }
                if kit::btn(ui, p, "collapse", t("Mảng → JSON Lines")).on_hover_text(t("Mỗi phần tử của mảng thành một dòng rút gọn (có thể hoàn tác)")).clicked() {
                    act = Some(Act::ArrayToLines);
                }
            });
            ui.separator();
            ui.label(RichText::new(t("Chuỗi chứa JSON")).family(crate::theme::semibold()));
            if kit::btn(ui, p, "brackets", t("Mở chuỗi JSON lồng"))
                .on_hover_text(t("Chuỗi có nội dung là đối tượng hoặc mảng JSON được thay bằng chính giá trị đó, ở mọi cấp (có thể hoàn tác)"))
                .clicked()
            {
                act = Some(Act::ExpandStrings);
            }
            // Here too: the toolbar drops these two when it is short of room.
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "", "Escape").on_hover_text(escape_tip()).clicked() {
                    act = Some(Act::Escape);
                }
                if kit::btn(ui, p, "", "Unescape").on_hover_text(unescape_tip()).clicked() {
                    act = Some(Act::Unescape);
                }
            });
            ui.separator();
            ui.label(RichText::new(t("Sắp xếp mảng")).family(crate::theme::semibold()));
            ui.horizontal(|ui| {
                egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, crate::theme::border2(p))).corner_radius(7).inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
                    ui.set_height(28.0);
                    let r = ui.add(egui::TextEdit::singleline(&mut self.sort_key).align(egui::Align2::LEFT_CENTER).font(egui::FontId::monospace(MONO)).frame(egui::Frame::NONE).hint_text(t("khoá, vd. price hoặc author.name")).desired_width(190.0));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        act = Some(Act::SortArrays);
                    }
                });
                kit::seg(ui, p, &mut self.sort_desc, &[(false, "A→Z"), (true, "Z→A")]);
            });
            if ui.add_sized([ui.available_width(), 30.0], kit::primary(t("Sắp xếp"), p)).clicked() {
                act = Some(Act::SortArrays);
            }
            ui.label(RichText::new(t("Có khoá: sắp các mảng đối tượng theo giá trị ở khoá đó (thiếu khoá xếp cuối). Để trống: sắp các mảng giá trị đơn. Áp dụng ở mọi cấp, có thể hoàn tác.")).size(11.5).color(p.fg3));
        });
        if act.is_some() {
            egui::Popup::close_all(ui.ctx());
        }
        act
    }

    // ---------- schema validation ----------

    fn schema_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let ctx = ui.ctx().clone();
        let (mut open, mut clear, mut gen_from_doc, mut back) = (false, false, false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            ui.set_row_height(30.0);
            ui.label(RichText::new("JSON Schema").family(crate::theme::semibold()).size(13.0));
            head_note(ui, p, "schema-head", t("kiểm tra nội dung ô soạn thảo theo schema"));
            let any = !self.schema_text.is_empty();
            right_group(ui, "schema-head", |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if kit::btn(ui, p, "folder", t("Mở tệp…")).clicked() {
                    open = true;
                }
                if kit::btn(ui, p, "zap", t("Sinh từ tài liệu")).on_hover_text(t("Tạo schema từ JSON hiện tại làm điểm bắt đầu")).clicked() {
                    gen_from_doc = true;
                }
                if any && kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá schema")).clicked() {
                    clear = true;
                }
                back = put_back(ui, p, &self.schema_text, &self.dropped[2]);
            });
        });
        if back {
            std::mem::swap(&mut self.schema_text, &mut self.dropped[2]);
            self.schema_gen += 1;
            self.schema_edited = None;
        }
        ui.add_space(4.0);
        let box_h = (ui.available_height() * 0.34).clamp(52.0, 260.0);
        if self.schema_text.len() > LARGE {
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    icons::show(ui, "file", 15.0, p.accent);
                    ui.label(RichText::new(tf(format!("Schema lớn ({}): đã nạp, không hiện để giữ mượt.", human_bytes(self.schema_text.len())))).size(12.5).color(p.fg2));
                });
            });
        } else {
            let mut changed = false;
            let mut hl = self.schema_hl.take();
            let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _w: f32| json_layout(ui, buf, p, &mut hl);
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(2).show(ui, |ui| {
                let w = ui.available_width();
                egui::ScrollArea::both().id_salt("tbj-schema-in").auto_shrink(false).max_height(box_h).min_scrolled_height(box_h).show(ui, |ui| {
                    let r = ui.add(
                        egui::TextEdit::multiline(&mut self.schema_text)
                            .font(egui::FontId::monospace(MONO))
                            .code_editor()
                            .frame(egui::Frame::NONE.inner_margin(BOX_PAD))
                            .hint_text(t("Dán JSON Schema vào đây, ví dụ {\"type\": \"object\", \"required\": [\"id\"]}…"))
                            .desired_width(f32::INFINITY)
                            .min_size(Vec2::new(w - 8.0, box_h - 4.0))
                            .layouter(&mut lay),
                    );
                    changed = r.changed();
                });
            });
            self.schema_hl = hl;
            if changed {
                self.schema_gen += 1;
                self.schema_edited = Some(Instant::now());
            }
        }
        if open {
            self.open(&ctx, Dest::Schema);
        }
        if clear {
            self.dropped[2] = std::mem::take(&mut self.schema_text);
            self.schema_gen += 1;
            self.schema_edited = None;
        }
        // Generating replaces the schema: ask first when there is one.
        if gen_from_doc && !self.schema_text.trim().is_empty() {
            self.schema_confirm = true;
            gen_from_doc = false;
        }
        if self.schema_confirm {
            let (mut yes, mut no) = (false, false);
            egui::Frame::new().fill(p.accent.gamma_multiply(0.10)).stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.5))).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(t("Thay schema hiện tại bằng schema sinh từ tài liệu?")).size(12.5));
                    if kit::btn(ui, p, "zap", t("Thay")).clicked() {
                        yes = true;
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                        no = true;
                    }
                });
            });
            if yes || no {
                self.schema_confirm = false;
            }
            gen_from_doc = yes;
        }
        if gen_from_doc && !self.schema_make.busy() {
            // Inferring the types walks the whole document: off the UI thread.
            let (d, root) = (g.doc.clone(), self.s.root.trim().to_string());
            self.seq += 1;
            self.schema_make.start(&ctx, self.seq, move || codegen(&d, Lang::Schema, &root));
        }
        if self.schema_make.busy() {
            kit::loading(ui, p, t("Đang sinh schema…"));
            return;
        }
        ui.add_space(8.0);
        if self.schema_text.trim().is_empty() {
            empty_state(
                ui,
                p,
                "check",
                t("Kiểm tra theo JSON Schema"),
                t("Dán hoặc mở một schema, hoặc bấm \"Sinh từ tài liệu\". Hỗ trợ: type, required, properties, items, enum, const, min/max, pattern, anyOf/oneOf/allOf, $ref nội bộ."),
                |_| {},
            );
            return;
        }
        let key = (g.gen, self.schema_gen);
        self.schema_res.poll();
        if !self.schema_res.has(&key) {
            let waited = self.schema_edited.map(|t| t.elapsed());
            let delay = Duration::from_millis(if self.schema_text.len() < 64 * 1024 { 200 } else { 500 });
            match waited {
                Some(w) if w < delay => ctx.request_repaint_after(delay - w),
                _ => {
                    let (doc, st) = (g.doc.clone(), self.schema_text.clone());
                    self.schema_res.start(&ctx, key, move || {
                        let schema = parse(&st).map_err(|e| format!("Schema — {}", e.describe()))?;
                        let (errs, total) = validate_schema(&doc, &schema, SCHEMA_CAP)?;
                        Ok((Arc::new(errs), total))
                    });
                }
            }
        }
        let busy = self.schema_res.busy() || !self.schema_res.has(&key);
        let Some(res) = self.schema_res.get().cloned() else {
            kit::loading(ui, p, t("Đang kiểm tra…"));
            return;
        };
        let (errs, total) = match res {
            Err(e) => {
                ui.horizontal_wrapped(|ui| {
                    icons::show(ui, "alert", 14.0, red(p));
                    ui.label(RichText::new(e).size(12.5).color(red(p)));
                });
                return;
            }
            Ok(x) => x,
        };
        let mut report = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.set_row_height(30.0);
            if total == 0 {
                icons::show(ui, "ok", 15.0, kit::GREEN);
                ui.label(RichText::new(t("Tài liệu hợp lệ theo schema")).strong());
            } else {
                icons::show(ui, "alert", 15.0, red(p));
                ui.label(RichText::new(tf(format!("{} lỗi", group(total)))).strong().color(red(p)));
                if kit::btn(ui, p, "copy", t("Sao chép báo cáo")).on_hover_text(t("Mỗi lỗi một dòng: đường dẫn và lý do")).clicked() {
                    report = true;
                }
            }
            if busy {
                kit::spinner(ui, 13.0, p.accent);
            }
        });
        if total == 0 {
            ui.add_space(4.0);
            ui.label(RichText::new(t("Từ khoá chưa hỗ trợ (format, if/then, dependent*, $ref ra ngoài…) được bỏ qua.")).size(12.0).color(p.fg3));
            return;
        }
        if report {
            let mut s = String::new();
            for e in errs.iter() {
                let _ = writeln!(s, "{}: {}", e.path, e.msg);
            }
            copy(&ctx, s, t("Đã sao chép báo cáo"));
        }
        if errs.len() < total {
            ui.label(RichText::new(tf(format!("Chỉ liệt kê {} lỗi đầu tiên.", group(errs.len())))).size(12.0).color(p.fg3));
        }
        ui.add_space(4.0);
        let row_h = 26.0;
        let longest = errs.iter().take(PATHS_SEEN).chain(errs.last()).map(|e| e.path.chars().count()).max().unwrap_or(0);
        let mut reveal = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("tbj-schema").auto_shrink(false).show_rows(ui, row_h, errs.len(), |ui, range| {
            let w = ui.available_width();
            for i in range {
                let e = &errs[i];
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
                if ui.rect_contains_pointer(rect) {
                    ui.painter().rect_filled(rect, 4.0, p.bg2);
                }
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.border.gamma_multiply(0.6)));
                icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(14.0)), "alert", 13.0, red(p));
                let pw = path_col(ui, longest, 50.0, w * 0.42);
                let font = egui::FontId::monospace(12.0);
                let pt = kit::elide_with(&e.path, pw - 30.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), p.fg).size().x));
                ui.painter().text(egui::pos2(rect.left() + 26.0, rect.center().y), egui::Align2::LEFT_CENTER, pt, font.clone(), p.fg2);
                let painter = ui.painter().with_clip_rect(egui::Rect::from_x_y_ranges(rect.left() + pw..=rect.right() - 4.0, rect.y_range()));
                painter.text(egui::pos2(rect.left() + pw, rect.center().y), egui::Align2::LEFT_CENTER, kit::elide(ui, &e.msg, painter.clip_rect().width(), 12.5), egui::FontId::proportional(12.5), p.fg);
                let resp = resp.on_hover_text(format!("{} — {}\n{}", e.path, e.msg, t("bấm để xem trong cây")));
                if resp.clicked() {
                    reveal = Some(e.steps.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button(t("Sao chép đường dẫn")).clicked() {
                        copy(&ctx, e.path.clone(), t("Đã sao chép đường dẫn"));
                        ui.close();
                    }
                });
            }
        });
        if let Some(s) = reveal {
            self.reveal(&s);
        }
    }

    // ---------- stats ----------

    fn stats_ui(&mut self, ui: &mut egui::Ui, p: &Palette, g: &Good) {
        let s = &g.stats;
        let lines = self.line_count();
        let size = self.input.len();
        let cards: Vec<(String, &str)> = vec![
            (human_bytes(size), t("Kích thước")),
            (human_bytes(g.min_len), t("Khi rút gọn")),
            (group(lines), t("Dòng")),
            (kind_name(&g.doc).to_string(), t("Kiểu gốc")),
            (group(s.depth), t("Độ sâu")),
            (group(s.keys), t("Khoá")),
            (group(s.objects), t("Đối tượng")),
            (group(s.arrays), t("Mảng")),
            (group(s.strings), t("Chuỗi")),
            (group(s.numbers), t("Số")),
            (group(s.bools), "Boolean"),
            (group(s.nulls), "Null"),
            (if g.ms < 0.1 { "< 0.1 ms".to_string() } else { format!("{:.1} ms", g.ms) }, t("Thời gian phân tích")),
        ];
        egui::ScrollArea::vertical().id_salt("tbj-stats").auto_shrink(false).show(ui, |ui| {
            // Rows of their own: cards (frames) do not wrap in a wrapping row, they ran off the edge.
            let room = ui.available_width();
            let cols = ((room + 10.0) / 140.0).floor().clamp(1.0, 5.0);
            let w = ((room - 10.0 * (cols - 1.0)) / cols).clamp(60.0, 200.0).floor();
            ui.spacing_mut().item_spacing = Vec2::splat(10.0);
            for row in cards.chunks(cols as usize) {
                ui.horizontal(|ui| {
                    for (v, label) in row {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(w, 62.0), Sense::hover());
                        ui.painter().rect(r, 8.0, p.bg2, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                        let big = egui::FontId::new(18.0, crate::theme::semibold());
                        let shown = kit::elide_with(v, w - 24.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), big.clone(), p.fg).size().x));
                        ui.painter().text(egui::pos2(r.left() + 12.0, r.top() + 22.0), egui::Align2::LEFT_CENTER, shown, big, p.fg);
                        ui.painter().text(egui::pos2(r.left() + 12.0, r.top() + 44.0), egui::Align2::LEFT_CENTER, kit::elide(ui, label, w - 24.0, 12.0), egui::FontId::proportional(12.0), p.fg2);
                    }
                });
            }
            if size > 0 && g.min_len > 0 && g.min_len < size {
                ui.add_space(12.0);
                let pct = 100.0 - g.min_len as f64 * 100.0 / size as f64;
                ui.label(RichText::new(tf(format!("Rút gọn sẽ bớt {:.0}% ({}).", pct, human_bytes(size - g.min_len)))).color(p.fg2));
            }
        });
    }
}

const BAR_GAP: f32 = 6.0;
const INDENTS: [(Indent, &str); 3] = [(Indent::Two, "2"), (Indent::Four, "4"), (Indent::Tab, "Tab")];

/// What the toolbar shows.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Act(Act),
    Indent,
    Transform,
    Sep,
    Open,
    Save,
    Copy,
    Delete,
    Undo,
    Redo,
    Help,
}

impl Tool {
    /// The button's icon and label.
    fn look(self) -> (&'static str, &'static str) {
        match self {
            Tool::Act(Act::Format) => ("brackets", t("Định dạng")),
            Tool::Act(Act::Minify) => ("collapse", t("Rút gọn")),
            Tool::Act(Act::Sort) => ("filter", t("Sắp xếp khoá")),
            Tool::Act(Act::Repair) => ("zap", t("Sửa JSON")),
            Tool::Act(Act::Escape) => ("", "Escape"),
            Tool::Act(_) => ("", "Unescape"),
            Tool::Transform => ("sliders", t("Biến đổi")),
            Tool::Open => ("folder", t("Mở tệp…")),
            Tool::Save => ("save", t("Lưu…")),
            Tool::Copy => ("copy", t("Sao chép")),
            Tool::Delete => ("trash", t("Xoá")),
            Tool::Undo => ("history", t("Hoàn tác")),
            Tool::Redo => ("arrow-right", t("Làm lại")),
            Tool::Indent | Tool::Sep | Tool::Help => ("", ""),
        }
    }

    /// The buttons whose icon says enough: they lose their label when the bar is short of room.
    fn file_group(self) -> bool {
        matches!(self, Tool::Open | Tool::Save | Tool::Copy | Tool::Delete | Tool::Undo | Tool::Redo)
    }
}

fn escape_tip() -> &'static str {
    t("Biến toàn bộ nội dung thành một chuỗi JSON (\"…\" với \\n, \\\")")
}

fn unescape_tip() -> &'static str {
    t("Lấy nội dung của một chuỗi JSON (bỏ dấu nháy và ký tự thoát)")
}

/// The width `kit` draws a toolbar item with (`kit::btn`, a 28 px `kit::seg`, `tb_sep`, `icon_btn`).
fn tool_width(ui: &egui::Ui, x: Tool, short: bool) -> f32 {
    let w = |s: &str, font: egui::FontId| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, Color32::WHITE).size().x);
    match x {
        Tool::Sep => 13.0,
        Tool::Help => 24.0,
        Tool::Indent => INDENTS.iter().map(|i| w(i.1, egui::FontId::new(12.5, crate::theme::semibold())) + 22.0).sum::<f32>() + 6.0,
        _ if short && x.file_group() => 30.0,
        _ => {
            let (icon, label) = x.look();
            w(label, egui::FontId::proportional(13.0)) + 24.0 + if icon.is_empty() { 0.0 } else { 22.0 }
        }
    }
}

/// The width of items side by side.
fn bar_width(widths: &[f32]) -> f32 {
    widths.iter().sum::<f32>() + BAR_GAP * widths.len().saturating_sub(1) as f32
}

/// What the toolbar shows in `room`, and whether the file buttons are icons only: everything with
/// labels if that fits on one row, else the file buttons without labels, else also without
/// Escape / Unescape (the Transform menu has them too). The last form may need several rows.
fn bar_fit(room: f32, width: impl Fn(&[Tool], bool) -> f32) -> (Vec<Tool>, bool) {
    let a = Tool::Act;
    let mut tools = vec![a(Act::Format), Tool::Indent, a(Act::Minify), a(Act::Sort), a(Act::Repair), Tool::Transform, Tool::Sep];
    let file = [Tool::Open, Tool::Save, Tool::Copy, Tool::Delete, Tool::Undo, Tool::Redo, Tool::Help];
    let mut full = tools.clone();
    full.extend([a(Act::Escape), a(Act::Unescape), Tool::Sep]);
    full.extend(file);
    for short in [false, true] {
        if width(&full, short) <= room {
            return (full, short);
        }
    }
    tools.extend(file);
    (tools, true)
}

/// Packs items of (width, is a separator) into rows no wider than `room`, in order. A separator
/// never starts or ends a row. An item wider than the room gets a row of its own.
fn pack_rows(items: &[(f32, bool)], gap: f32, room: f32) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = vec![];
    let mut row: Vec<usize> = vec![];
    let mut used = 0.0;
    let mut close = |row: &mut Vec<usize>| {
        while row.last().is_some_and(|&i| items[i].1) {
            row.pop();
        }
        if !row.is_empty() {
            rows.push(std::mem::take(row));
        }
    };
    for (i, (w, sep)) in items.iter().enumerate() {
        if !row.is_empty() && used + gap + w > room {
            close(&mut row);
        }
        if row.is_empty() {
            if *sep {
                continue;
            }
            used = *w;
        } else {
            used += gap + w;
        }
        row.push(i);
    }
    close(&mut row);
    rows
}

/// Starts a new row of a `horizontal_wrapped` ui when the next `w` pixels do not fit: frames and
/// groups do not wrap by themselves (only single widgets do) and ran past the right edge.
fn room_for(ui: &mut egui::Ui, w: f32) {
    if ui.available_size_before_wrap().x + 0.5 < w && ui.cursor().left() > ui.max_rect().left() + 0.5 {
        ui.end_row();
        // A new row has no height until something is in it: a frame would not be centred in it.
        ui.set_row_height(30.0);
    }
}

/// Where a dropped file goes: a table to the CSV box, anything else to the editor.
fn drop_dest(path: &std::path::Path) -> Dest {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    if matches!(ext.as_deref(), Some("csv" | "tsv")) { Dest::Csv } else { Dest::Editor }
}

/// `kit::empty_state`, or without its picture (and scrolling) where the pane is low: at the
/// minimum window size the actions were below the bottom edge.
fn empty_state(ui: &mut egui::Ui, p: &Palette, icon: &str, title: &str, help: &str, add: impl FnOnce(&mut egui::Ui)) {
    let title = RichText::new(title).size(15.0).color(p.fg);
    let h = ui.available_height();
    if h >= 280.0 {
        kit::empty_state(ui, p, icon, title, help, add);
        return;
    }
    egui::ScrollArea::vertical().id_salt("tbj-empty").auto_shrink(false).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(((h - 96.0) / 2.0).max(4.0));
            ui.label(title);
            ui.label(RichText::new(help).color(p.fg2));
            ui.add_space(8.0);
            add(ui);
        });
    });
}

/// Puts the widgets `add` makes at the right end of the current row of a `horizontal_wrapped` ui,
/// or on a row of their own when they do not fit: a right-to-left layout there drew them over the
/// labels on the left in a narrow pane. Their width is remembered from the last frame.
fn right_group(ui: &mut egui::Ui, salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    let id = right_group_id(salt);
    // What is left of this row: `available_width` is the whole row's in a wrapping layout, which put
    // the group past the right edge and stretched the pane with it.
    let room = ui.available_size_before_wrap().x;
    match ui.ctx().data(|d| d.get_temp::<f32>(id)) {
        Some(w) if w + 1.0 <= room => ui.add_space(room - w - 1.0),
        Some(_) => {
            ui.end_row();
            ui.set_row_height(30.0);
        }
        // Not measured yet: drawn on the left once, in place from the next frame.
        None => ui.ctx().request_repaint(),
    }
    // As high as its buttons from the start: a lower row put them 3 px under the labels' line.
    let h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 30.0);
    let w = ui.horizontal(add).response.rect.width();
    ui.spacing_mut().interact_size.y = h;
    ui.ctx().data_mut(|d| d.insert_temp(id, w));
}

/// Puts `new` in a text box, keeping what was in it for `put_back`.
fn replace_box(text: &mut String, dropped: &mut String, new: String) {
    let old = std::mem::replace(text, new);
    if !old.trim().is_empty() && old != *text {
        *dropped = old;
    }
}

fn right_group_id(salt: &str) -> egui::Id {
    egui::Id::NULL.with(("tbj-right-group", salt))
}

/// The grey note after a box's title, left out where it alone would push the row's right group
/// (`salt`) to a second row.
fn head_note(ui: &mut egui::Ui, p: &Palette, salt: &str, note: &str) {
    let w = ui.fonts_mut(|f| f.layout_no_wrap(note.to_string(), egui::FontId::proportional(12.0), p.fg3).size().x) + ui.spacing().item_spacing.x;
    let room = ui.available_size_before_wrap().x;
    let group = ui.ctx().data(|d| d.get_temp::<f32>(right_group_id(salt))).unwrap_or(0.0) + 2.0;
    if group > room || w + group <= room {
        ui.label(RichText::new(note).size(12.0).color(p.fg3));
    }
}

/// How many of a list's paths are measured for its first column.
const PATHS_SEEN: usize = 200;

/// The width of a list's path column: its longest path (`chars`, at 12 px monospace) and `pad`,
/// from 120 px up to `most`; the paths past that are cut with "…".
fn path_col(ui: &egui::Ui, chars: usize, pad: f32, most: f32) -> f32 {
    let cw = ui.fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(12.0), '0'));
    (chars as f32 * cw + pad).min(most).max(120.0)
}

/// Splits `room` between two texts `a` and `b` wide: both whole when they fit, else the shorter
/// whole when it takes less than half, else half each.
fn share_width(a: f32, b: f32, room: f32) -> (f32, f32) {
    let half = (room / 2.0).max(0.0);
    if a + b <= room {
        (a, b)
    } else if a <= half {
        (a, room - a)
    } else if b <= half {
        (room - b, b)
    } else {
        (half, half)
    }
}

/// The button that exchanges a box's text with the one "Xoá" or an opened file replaced (so
/// pressing it again undoes it): only its icon while the box has a text.
fn put_back(ui: &mut egui::Ui, p: &Palette, now: &str, dropped: &str) -> bool {
    if dropped.is_empty() || now == dropped {
        return false;
    }
    let (label, tip) = if now.is_empty() { (t("Hoàn tác"), t("Trả lại nội dung vừa xoá")) } else { ("", t("Đổi lại nội dung trước đó của ô này")) };
    kit::btn(ui, p, "history", label).on_hover_text(tip).clicked()
}

/// True when the pointer is over a row's action buttons (the last 60 px of the row).
fn hovered_icon(ui: &egui::Ui, rect: egui::Rect) -> bool {
    ui.ctx().pointer_interact_pos().is_some_and(|pos| pos.x > rect.right() - 60.0 && rect.contains(pos))
}

// ---- TESTS ----

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Value {
        parse(s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    #[test]
    fn toolbar_rows_and_forms() {
        let b = |w: f32| (w, false);
        let sep = (13.0, true);
        // 100 + 6 + 100 = 206 fits exactly; a separator that would end or start a row is dropped.
        assert_eq!(pack_rows(&[b(100.0), b(100.0), sep, b(50.0), b(50.0)], 6.0, 206.0), vec![vec![0, 1], vec![3, 4]]);
        assert_eq!(pack_rows(&[b(100.0), sep, b(100.0)], 6.0, 130.0), vec![vec![0], vec![2]]);
        assert_eq!(pack_rows(&[b(100.0), sep, b(50.0)], 6.0, 175.0), vec![vec![0, 1, 2]]);
        // An item wider than the room gets its own row; nothing is lost.
        assert_eq!(pack_rows(&[b(30.0), b(300.0), b(30.0)], 6.0, 100.0), vec![vec![0], vec![1], vec![2]]);
        assert!(pack_rows(&[sep], 6.0, 100.0).is_empty());

        // 10 px an item, 50 for a file button with its label: of the 17 items 6 are file buttons,
        // 11 * 10 + 6 * 50 = 410, and 170 without labels.
        let width = |x: &[Tool], short: bool| x.iter().map(|x| if x.file_group() && !short { 50.0 } else { 10.0 }).sum::<f32>();
        let has_escape = |x: &[Tool]| x.contains(&Tool::Act(Act::Escape));
        let (x, short) = bar_fit(410.0, width);
        assert!(x.len() == 17 && !short && has_escape(&x));
        let (x, short) = bar_fit(409.0, width);
        assert!(x.len() == 17 && short && has_escape(&x));
        let (x, short) = bar_fit(169.0, width);
        assert!(x.len() == 14 && short && !has_escape(&x));
    }

    #[test]
    fn boxes_keep_what_was_replaced() {
        let (mut text, mut dropped) = ("one".to_string(), String::new());
        replace_box(&mut text, &mut dropped, "two".into());
        assert_eq!((text.as_str(), dropped.as_str()), ("two", "one"));
        // The same text, or a blank one replaced, does not push the kept text out.
        replace_box(&mut text, &mut dropped, "two".into());
        assert_eq!(dropped, "one");
        text = "  ".into();
        replace_box(&mut text, &mut dropped, "three".into());
        assert_eq!((text.as_str(), dropped.as_str()), ("three", "one"));
    }

    #[test]
    fn multiples_are_exact() {
        // Every amount of whole cents, those f64 division gets wrong included.
        for (a, b, want) in [("111856.93", "0.01", true), ("0.07", "0.01", true), ("-19.99", "0.01", true), ("1e3", "0.5", true), ("0", "7", true), ("1e400", "3", false), ("6e400", "3", true), ("0.075", "0.01", false), ("7", "2", false), ("100", "8", false), ("1000", "8", true), ("12345678901234567891", "10", false)] {
            assert_eq!(is_multiple(a, b), Some(want), "{a} / {b}");
        }
        assert_eq!(is_multiple("1", "0"), None);
        let schema = r#"{"multipleOf": 0.01}"#;
        assert!((0..20_000).all(|i| errs(&format!("{}.{:02}", 111_800 + i / 100, i % 100), schema).is_empty()));
        assert_eq!(errs("111856.935", schema).len(), 1);
    }

    #[test]
    fn json_colours_follow_text_and_theme() {
        let light = crate::theme::by_id("light");
        let dark = crate::theme::by_id("dark");
        let mut hl: Laid = None;
        let first = json_job("[1]", &light, &mut hl);
        assert!(first == json_job("[1]", &light, &mut hl) && first == highlight_unwrapped("[1]", &light));
        assert_eq!(json_job("[12]", &light, &mut hl).text, "[12]");
        assert!(json_job("[12]", &dark, &mut hl) == highlight_unwrapped("[12]", &dark));
    }

    fn highlight_unwrapped(s: &str, p: &Palette) -> egui::text::LayoutJob {
        let mut job = highlight(s, p);
        job.wrap.max_width = f32::INFINITY;
        job
    }

    #[test]
    fn two_values_share_the_row() {
        assert_eq!(share_width(30.0, 40.0, 100.0), (30.0, 40.0));
        assert_eq!(share_width(30.0, 90.0, 100.0), (30.0, 70.0));
        assert_eq!(share_width(90.0, 30.0, 100.0), (70.0, 30.0));
        assert_eq!(share_width(90.0, 90.0, 100.0), (50.0, 50.0));
        assert_eq!(share_width(9.0, 9.0, -5.0), (0.0, 0.0));
    }

    #[test]
    fn nodes_become_a_document() {
        let d = p(r#"{"a":[{"b":1},{"b":2}],"c":"x"}"#);
        assert_eq!(nodes_text(&d, &[vec![0, 1]], false, Indent::Min), r#"{"b":2}"#);
        assert_eq!(nodes_text(&d, &[vec![0, 0, 0], vec![1]], true, Indent::Min), r#"[1,"x"]"#);
    }

    #[test]
    fn dropped_files_go_to_the_right_box() {
        assert!(drop_dest(std::path::Path::new("a/Bảng.CSV")) == Dest::Csv);
        assert!(drop_dest(std::path::Path::new("a.tsv")) == Dest::Csv);
        assert!(drop_dest(std::path::Path::new("a.json")) == Dest::Editor);
        assert!(drop_dest(std::path::Path::new("noext")) == Dest::Editor);
    }

    #[test]
    fn keeps_key_order_and_number_text() {
        let v = p(r#"{"z": 1, "a": 2.50, "m": 12345678901234567890123}"#);
        assert_eq!(to_text(&v, Indent::Min), r#"{"z":1,"a":2.50,"m":12345678901234567890123}"#);
    }

    #[test]
    fn formats_with_each_indent() {
        let v = p(r#"{"a":[1,{"b":null}],"c":{},"d":[]}"#);
        assert_eq!(to_text(&v, Indent::Two), "{\n  \"a\": [\n    1,\n    {\n      \"b\": null\n    }\n  ],\n  \"c\": {},\n  \"d\": []\n}");
        assert_eq!(to_text(&v, Indent::Four), "{\n    \"a\": [\n        1,\n        {\n            \"b\": null\n        }\n    ],\n    \"c\": {},\n    \"d\": []\n}");
        assert!(to_text(&v, Indent::Tab).starts_with("{\n\t\"a\": [\n\t\t1,"));
        assert_eq!(to_text(&v, Indent::Min), r#"{"a":[1,{"b":null}],"c":{},"d":[]}"#);
        // Round trip.
        assert_eq!(p(&to_text(&v, Indent::Two)), v);
    }

    #[test]
    fn strings_escape_and_unicode() {
        let v = p(r#""a\"b\\c\n\u00e9\ud83d\ude00\/""#);
        assert_eq!(v, Value::Str("a\"b\\c\né😀/".into()));
        assert_eq!(to_text(&v, Indent::Min), r#""a\"b\\c\né😀/""#);
        assert_eq!(to_text(&Value::Str("\u{1}".into()), Indent::Min), r#""\u0001""#);
        assert_eq!(p("\u{feff}[1]"), Value::Arr(vec![Value::Num("1".into())]));
    }

    #[test]
    fn half_surrogate_pairs_are_found() {
        assert_eq!(lone_surrogate(r#"{"a":"\ud800"}"#), Some(6));
        assert_eq!(lone_surrogate(r#""\uDC00""#), Some(1));
        assert_eq!(lone_surrogate(r#""\ud83d\ud83d\ude00""#), Some(1));
        assert_eq!(lone_surrogate(r#""\ud83d\ude00\ud800x""#), Some(13));
        // A pair, an escaped backslash, plain letters, U+FFFD itself.
        for s in [r#""\ud83d\ude00 \u00e9""#, r#""\\ud800""#, r#""ud800 \ufffd""#, "\"\u{fffd}é\"", ""] {
            assert_eq!(lone_surrogate(s), None, "{s}");
        }
        // Broken text never panics.
        for s in ["\\", "\\u", "\\ué", "\\é\\ud8", "\\ud800\\", "\\ud800\\ué€"] {
            let _ = lone_surrogate(s);
        }
        // JSON held in a string or a CSV cell is not opened when that would lose one.
        let src = r#"{"a":"{\"b\":\"\\ud800\"}"}"#;
        let mut v = p(src);
        assert_eq!(expand_json_strings(&mut v), 0);
        assert_eq!(to_text(&v, Indent::Min), src);
        assert_eq!(infer_cell(r#"["\ud800"]"#), Value::Str(r#"["\ud800"]"#.into()));
    }

    #[test]
    fn sorts_keys_deeply() {
        let mut v = p(r#"{"b":{"y":1,"x":2},"a":[{"d":1,"c":2}]}"#);
        sort_keys(&mut v);
        assert_eq!(to_text(&v, Indent::Min), r#"{"a":[{"c":2,"d":1}],"b":{"x":2,"y":1}}"#);
    }

    #[test]
    fn escape_unescape() {
        let s = "say \"hi\"\n\tok";
        let e = escape_string(s);
        assert_eq!(e, r#""say \"hi\"\n\tok""#);
        assert_eq!(unescape_string(&e).unwrap(), s);
        assert_eq!(unescape_string(r#"a\nb"#).unwrap(), "a\nb");
        assert!(unescape_string(r#""bad \q""#).is_err());
    }

    fn err(s: &str) -> ParseError {
        parse(s).expect_err(s)
    }

    #[test]
    fn errors_have_positions() {
        let e = err("{\n  \"a\": 1\n  \"b\": 2\n}");
        assert_eq!((e.kind, e.line, e.col), (ErrKind::ExpectCommaOrBrace, 3, 3));
        let e = err("[1, 2,]");
        assert_eq!((e.kind, e.line, e.col), (ErrKind::TrailingComma, 1, 7));
        let e = err("{\"a\" 1}");
        assert_eq!((e.kind, e.col), (ErrKind::ExpectColon, 6));
        let e = err("{'a': 1}");
        assert_eq!((e.kind, e.col), (ErrKind::ExpectKey, 2));
        let e = err("[01]");
        assert_eq!((e.kind, e.col), (ErrKind::BadNumber, 2));
        let e = err("[1.]");
        assert_eq!(e.kind, ErrKind::BadNumber);
        let e = err("{\"a\": [1, 2");
        assert_eq!((e.kind, e.offset), (ErrKind::Eof, 11));
        let e = err("\"abc");
        assert_eq!((e.kind, e.col), (ErrKind::Unterminated, 1));
        let e = err("[\"a\nb\"]");
        assert_eq!((e.kind, e.line, e.col), (ErrKind::Unterminated, 1, 4));
        let e = err("[\"\\x\"]");
        assert_eq!((e.kind, e.col), (ErrKind::BadEscape, 3));
        let e = err("[\"\\u12g4\"]");
        assert_eq!(e.kind, ErrKind::BadUnicode);
        let e = err("{} x");
        assert_eq!((e.kind, e.col), (ErrKind::Trailing, 4));
        let e = err("   ");
        assert_eq!(e.kind, ErrKind::Empty);
        let e = err("[tru]");
        assert_eq!((e.kind, e.col), (ErrKind::ExpectValue, 2));
        // Columns count chars, not bytes.
        let e = err("{\"é\": x}");
        assert_eq!((e.kind, e.col), (ErrKind::Unexpected('x'), 7));
        let deep = "[".repeat(MAX_DEPTH + 1) + &"]".repeat(MAX_DEPTH + 1);
        assert_eq!(err(&deep).kind, ErrKind::TooDeep);
        assert!(parse(&("[".repeat(MAX_DEPTH) + &"]".repeat(MAX_DEPTH))).is_ok());
        assert!(e.describe().contains("7"));
    }

    fn q(doc: &Value, query_text: &str) -> Vec<String> {
        let (hits, _) = query(doc, query_text).unwrap_or_else(|e| panic!("{query_text}: {e}"));
        hits.iter().map(|s| format!("{}={}", path_of(doc, s), to_text(resolve(doc, s).unwrap(), Indent::Min))).collect()
    }

    #[test]
    fn path_queries() {
        let d = p(r#"{"store":{"book":[{"id":1,"title":"A","price":8},{"id":2,"title":"B","price":12.5,"tags":["x"]}],"odd key":{"id":3}},"id":0}"#);
        assert_eq!(q(&d, "$.store.book[*].id"), vec!["$.store.book[0].id=1", "$.store.book[1].id=2"]);
        assert_eq!(q(&d, "..id"), vec!["$.id=0", "$.store.book[0].id=1", "$.store.book[1].id=2", "$['odd key'].id=3"].into_iter().map(|s| s.replace("$['odd key']", "$.store['odd key']")).collect::<Vec<_>>());
        assert_eq!(q(&d, "$.store.book[-1].title"), vec![r#"$.store.book[1].title="B""#]);
        assert_eq!(q(&d, "$.store.book[0:1].title"), vec![r#"$.store.book[0].title="A""#]);
        assert_eq!(q(&d, "$.store['odd key'].id"), vec!["$.store['odd key'].id=3"]);
        assert_eq!(q(&d, r#"$.store["book"][0]['id','price']"#), vec!["$.store.book[0].id=1", "$.store.book[0].price=8"]);
        assert_eq!(q(&d, "$.store.book[?(@.price > 10)].title"), vec![r#"$.store.book[1].title="B""#]);
        assert_eq!(q(&d, "$.store.book[?(@.title == 'A')].id"), vec!["$.store.book[0].id=1"]);
        assert_eq!(q(&d, "$.store.book[?(@.tags)].id"), vec!["$.store.book[1].id=2"]);
        assert_eq!(q(&d, "store.book[1].id"), vec!["$.store.book[1].id=2"]);
        assert_eq!(q(&d, "$"), vec![format!("$={}", to_text(&d, Indent::Min))]);
        assert_eq!(q(&d, "$.nope"), Vec::<String>::new());
        assert_eq!(q(&d, "$..tags[0]"), vec![r#"$.store.book[1].tags[0]="x""#]);
        assert!(query(&d, "$.store[").is_err());
        assert!(query(&d, "$.a[?(@.x > )]").is_err());
    }

    #[test]
    fn paths_and_tree_rows() {
        let d = p(r#"{"a":[{"b":1}],"c d":2,"it's":3}"#);
        assert_eq!(path_of(&d, &[0, 0, 0]), "$.a[0].b");
        assert_eq!(path_of(&d, &[1]), "$['c d']");
        assert_eq!(path_of(&d, &[2]), r"$['it\'s']");
        // Root and its children open, nothing deeper.
        let rows = flatten(&d, &|s: &[u32]| s.is_empty(), 1000);
        assert_eq!(rows.len(), 4);
        let all = flatten(&d, &|_: &[u32]| true, 1000);
        assert_eq!(all.iter().map(|r| path_of(&d, r)).collect::<Vec<_>>(), vec!["$", "$.a", "$.a[0]", "$.a[0].b", "$['c d']", r"$['it\'s']"]);
        assert_eq!(flatten(&d, &|_: &[u32]| true, 3).len(), 3);
    }

    #[test]
    fn csv_round_trip() {
        let d = p(r#"[{"id":1,"name":"Ann, B","tags":["x","y"],"addr":{"city":"HN","zip":"100"}},{"id":2,"note":"say \"hi\"","name":null}]"#);
        let (csv, rows, cols) = to_csv(&d, ',', true).unwrap();
        assert_eq!((rows, cols), (2, 6));
        assert_eq!(csv, "id,name,tags,addr.city,addr.zip,note\n1,\"Ann, B\",\"[\"\"x\"\",\"\"y\"\"]\",HN,100,\n2,,,,,\"say \"\"hi\"\"\"\n");
        let back = from_csv(&csv, None, true).unwrap();
        assert_eq!(
            to_text(&back, Indent::Min),
            r#"[{"id":1,"name":"Ann, B","tags":["x","y"],"addr":{"city":"HN","zip":100},"note":null},{"id":2,"name":null,"tags":null,"addr":{"city":null,"zip":null},"note":"say \"hi\""}]"#
        );
        let (csv2, _, _) = to_csv(&d, ';', false).unwrap();
        assert!(csv2.starts_with("id;name;tags;addr;note\n1;Ann, B;"), "{csv2}");
        assert!(to_csv(&p("3"), ',', true).is_err());
        assert_eq!(to_csv(&p("[1,\"a\"]"), ',', true).unwrap().0, "value\n1\na\n");
    }

    #[test]
    fn csv_parsing() {
        assert_eq!(detect_delim("a;b;c\n1;2;3"), ';');
        assert_eq!(detect_delim("a\tb\n"), '\t');
        assert_eq!(csv_records("a,\"b\nc\",d\r\n1,2,3\n\n", ','), vec![vec!["a", "b\nc", "d"], vec!["1", "2", "3"]]);
        let v = from_csv("n,code,flag,obj\n1.5,007,true,\"{\"\"k\"\":1}\"\n", None, false).unwrap();
        assert_eq!(to_text(&v, Indent::Min), r#"[{"n":1.5,"code":"007","flag":true,"obj":{"k":1}}]"#);
        assert!(from_csv("", None, true).is_err());
    }

    #[test]
    fn typescript_codegen() {
        let d = p(r#"{"id":1,"userName":"a","score":1.5,"tags":["x"],"first-name":null,"items":[{"sku":"a","qty":1},{"sku":"b","price":2.5}],"meta":{}}"#);
        let ts = codegen(&d, Lang::TypeScript, "Order");
        assert_eq!(
            ts,
            "export interface Order {\n  id: number;\n  userName: string;\n  score: number;\n  tags: string[];\n  \"first-name\": null;\n  items: Item[];\n  meta: Meta;\n}\n\nexport interface Item {\n  sku: string;\n  qty?: number;\n  price?: number;\n}\n\nexport interface Meta {\n}\n"
        );
        let arr = codegen(&p(r#"[{"a":1},{"a":null}]"#), Lang::TypeScript, "");
        assert_eq!(arr, "export type Root = RootItem[];\n\nexport interface RootItem {\n  a: number | null;\n}\n");
        assert_eq!(codegen(&p("[1, \"a\"]"), Lang::TypeScript, "X"), "export type X = unknown[];\n");
    }

    #[test]
    fn rust_codegen() {
        let d = p(r#"{"id":1,"userName":"a","type":"t","big":1e3,"tags":["x"],"items":[{"sku":"a"},{"sku":"b","price":2}],"any":[1,"a"],"n":null}"#);
        let rs = codegen(&d, Lang::Rust, "root");
        assert_eq!(
            rs,
            "use serde::{Deserialize, Serialize};\n\n#[derive(Debug, Clone, Serialize, Deserialize)]\npub struct Root {\n    pub id: i64,\n    #[serde(rename = \"userName\")]\n    pub user_name: String,\n    pub r#type: String,\n    pub big: f64,\n    pub tags: Vec<String>,\n    pub items: Vec<Item>,\n    pub any: Vec<serde_json::Value>,\n    pub n: serde_json::Value,\n}\n\n#[derive(Debug, Clone, Serialize, Deserialize)]\npub struct Item {\n    pub sku: String,\n    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    pub price: Option<i64>,\n}\n"
        );
        assert_eq!(snake("HTTPServer2Name"), "http_server2_name");
        assert_eq!(snake("first-name"), "first_name");
        assert_eq!(snake("1st"), "f_1st");
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("boxes"), "box");
        assert_eq!(singular("data"), "dataItem");
        assert_eq!(codegen(&p("[[1]]"), Lang::Rust, "Grid"), "use serde::{Deserialize, Serialize};\n\npub type Grid = Vec<Vec<i64>>;\n");
    }

    #[test]
    fn syntax_runs() {
        let s = "{\"k\" : \"v\\é\", \"n\": -1.5e3, \"t\": true, x é}";
        let runs = tokens(s);
        // Every run starts on a char boundary and the runs cover the text in order.
        assert!(runs.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(runs.iter().all(|r| s.is_char_boundary(r.0)));
        let kinds: Vec<(&str, Tok)> = runs.iter().enumerate().map(|(n, (a, k))| (&s[*a..runs.get(n + 1).map_or(s.len(), |r| r.0)], *k)).collect();
        assert_eq!(kinds[0], ("{", Tok::Punct));
        assert_eq!(kinds[1], ("\"k\" ", Tok::Key));
        assert!(kinds.contains(&("\"v\\é\"", Tok::Str)));
        assert!(kinds.contains(&("-1.5e3", Tok::Num)));
        assert!(kinds.contains(&("true", Tok::Lit)));
        assert_eq!(tokens("\"ab\\"), vec![(0, Tok::Str)]);
        assert_eq!(tokens(""), vec![]);
    }

    #[test]
    fn stats_and_helpers() {
        let s = stats(&p(r#"{"a":[1,"x",true,null,{"b":[]}],"c":2}"#));
        assert_eq!(s, Stats { objects: 2, arrays: 2, keys: 3, strings: 1, numbers: 2, bools: 1, nulls: 1, depth: 4 });
        assert_eq!(stats(&p("1")).depth, 0);
        assert_eq!(line_col("ab\ncé\nx", 6), (2, 3));
        assert_eq!(line_starts("a\nb\n"), vec![0, 2, 4]);
        assert_eq!(human_bytes(2048), "2.0 KB");
        assert_eq!(preview(&p(r#"{"a":[1,2,3]}"#), 100), r#"{"a": [1, 2, 3]}"#);
        assert!(preview(&p(r#"["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]"#), 10).ends_with('…'));
    }

    #[test]
    fn styled_paths() {
        let d = p(r#"{"books":[{"the title":"x","id":1}],"a-b":{"c":2}}"#);
        assert_eq!(path_styled(&d, &[0, 0, 0], PathStyle::JsonPath, "data"), "$.books[0]['the title']");
        assert_eq!(path_styled(&d, &[0, 0, 0], PathStyle::Js, "data"), r#"data.books[0]["the title"]"#);
        assert_eq!(path_styled(&d, &[0, 0, 1], PathStyle::Js, "obj"), "obj.books[0].id");
        assert_eq!(path_styled(&d, &[1, 0], PathStyle::Js, "data"), r#"data["a-b"].c"#);
        assert_eq!(path_styled(&d, &[0, 0, 1], PathStyle::Python, "data"), r#"data["books"][0]["id"]"#);
        assert_eq!(path_styled(&d, &[], PathStyle::Python, "data"), "data");
    }

    #[test]
    fn diffs() {
        let a = p(r#"{"a":1,"b":{"c":"x","d":[1,2,3]},"e":true,"n":1.0,"t":"1"}"#);
        let b = p(r#"{"t":1,"n":1,"b":{"d":[1,5],"c":"x","f":null},"e":true,"g":[]}"#);
        let (items, counts) = diff(&a, &b, 100);
        let got: Vec<(DiffKind, &str)> = items.iter().map(|d| (d.kind, d.path.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (DiffKind::Removed, "$.a"),
                (DiffKind::Changed, "$.b.d[1]"),
                (DiffKind::Removed, "$.b.d[2]"),
                (DiffKind::Added, "$.b.f"),
                (DiffKind::Type, "$.t"),
                (DiffKind::Added, "$.g"),
            ]
        );
        assert_eq!(counts, (2, 2, 2));
        let changed = &items[1];
        assert_eq!((changed.left.as_deref(), changed.right.as_deref(), changed.steps.clone()), (Some("2"), Some("5"), vec![1, 1, 1]));
        // An added key points at its parent in A.
        assert_eq!(items[3].steps, vec![1]);
        assert_eq!(diff(&a, &a, 10).1, (0, 0, 0));
        let (cut, all) = diff(&p("[1,2,3,4]"), &p("[5,6,7,8]"), 2);
        assert_eq!((cut.len(), all), (2, (0, 0, 4)));
        let rep = diff_report(items.iter());
        assert!(rep.starts_with("- $.a: 1\n~ $.b.d[1]: 2 → 5\n"), "{}", rep);
        assert!(rep.contains("+ $.g: []\n"));
    }

    fn fixed(s: &str) -> (String, Vec<Fix>) {
        repair(s, Indent::Min).unwrap_or_else(|e| panic!("{s}: {:?}", e))
    }

    #[test]
    fn repairs_almost_json() {
        assert_eq!(fixed(r#"{"a": 1}"#), (r#"{"a":1}"#.to_string(), vec![]));
        let (s, f) = fixed("// head\n{a: 'it\\'s', \"b\": [1, 2,], /* c */ c_d: True, e: None,}");
        assert_eq!(s, r#"{"a":"it's","b":[1,2],"c_d":true,"e":null}"#);
        for x in [Fix::Comments, Fix::Keys, Fix::Quotes, Fix::TrailingComma, Fix::Literals] {
            assert!(f.contains(&x), "{:?} in {:?}", x, f);
        }
        assert_eq!(fixed("[1 2 {\"a\":1 \"b\":2}]").0, r#"[1,2,{"a":1,"b":2}]"#);
        assert_eq!(fixed(r#"{"a": [1, {"b": 2"#), (r#"{"a":[1,{"b":2}]}"#.to_string(), vec![Fix::Closers]));
        assert_eq!(fixed("[+1, .5, 5., 0x1F, -Infinity, NaN, 1e-3]").0, "[1,0.5,5,31,null,null,1e-3]");
        assert_eq!(fixed("{“a”: “b”}").0, r#"{"a":"b"}"#);
        assert_eq!(fixed("{'a\"b': 'x\ny'}").0, r#"{"a\"b":"x\ny"}"#);
        assert_eq!(fixed("{\"u\": \"http://x/y\"} # py").0, r#"{"u":"http://x/y"}"#);
        assert_eq!(fixed("[1,,2]").0, "[1,2]");
        assert_eq!(fixed("{1: 'a', $id: -2}").0, r#"{"1":"a","$id":-2}"#);
        // Text that is not close to JSON still fails, with a parse error.
        assert!(repair("{\"a\" 1 2 :}", Indent::Min).is_err());
        assert!(repair("", Indent::Min).is_err());
        let pretty = repair("{a:1}", Indent::Two).unwrap().0;
        assert_eq!(pretty, "{\n  \"a\": 1\n}");
    }

    #[test]
    fn go_and_schema_codegen() {
        let d = p(r#"{"userId": 1, "user_name": "a", "homeURL": "u", "tags": ["x"], "items": [{"id": 1, "price": 2.5}, {"id": 2, "note": null}], "x": null}"#);
        let go = codegen(&d, Lang::Go, "root");
        assert!(go.contains("type Root struct {"), "{}", go);
        assert!(go.contains("\tUserID   int64    `json:\"userId\"`"), "{}", go);
        assert!(go.contains("UserName string"), "{}", go);
        assert!(go.contains("HomeURL  string"), "{}", go);
        assert!(go.contains("Tags     []string"), "{}", go);
        assert!(go.contains("Items    []Item"), "{}", go);
        assert!(go.contains("X        any"), "{}", go);
        assert!(go.contains("type Item struct {"), "{}", go);
        assert!(go.contains("Price *float64 `json:\"price,omitempty\"`"), "{}", go);
        assert!(go.contains("Note  any      `json:\"note,omitempty\"`"), "{}", go);
        assert_eq!(codegen(&p("[[1]]"), Lang::Go, "Grid"), "type Grid [][]int64\n");
        assert_eq!(go_name("first-name"), "FirstName");
        assert_eq!(go_name("APIKey"), "APIKey");
        assert_eq!(go_name("2fa"), "F2fa");

        let s = codegen(&p(r#"[{"a": 1, "b": "x"}, {"a": 2.5, "c": null}]"#), Lang::Schema, "list");
        let v = p(&s);
        let get = |path: &str| query(&v, path).map(|(h, _)| h.iter().map(|st| to_text(resolve(&v, st).unwrap(), Indent::Min)).collect::<Vec<_>>()).unwrap();
        assert_eq!(get("$['$schema']"), vec![r#""https://json-schema.org/draft/2020-12/schema""#]);
        assert_eq!(get("$.title"), vec![r#""List""#]);
        assert_eq!(get("$.type"), vec![r#""array""#]);
        assert_eq!(get("$.items.properties.a"), vec![r#"{"type":"number"}"#]);
        assert_eq!(get("$.items.properties.c"), vec![r#"{"type":"null"}"#]);
        assert_eq!(get("$.items.required"), vec![r#"["a"]"#]);
    }

    #[test]
    fn flatten_and_unflatten_keys() {
        let d = p(r#"{"a": {"b": [1, {"c": true}], "e": {}}, "x": "y", "z": []}"#);
        let f = flatten_keys(&d);
        assert_eq!(to_text(&f, Indent::Min), r#"{"a.b.0":1,"a.b.1.c":true,"a.e":{},"x":"y","z":[]}"#);
        assert_eq!(unflatten_keys(&f).unwrap(), d);
        assert_eq!(flatten_keys(&p("5")), p("5"));
        assert_eq!(to_text(&flatten_keys(&p("[[1],2]")), Indent::Min), r#"{"0.0":1,"1":2}"#);
        // Keys 0..n become an array only when complete; "01" is not an index.
        assert_eq!(to_text(&unflatten_keys(&p(r#"{"l.1": "b", "l.0": "a", "m.0": 1, "m.2": 2, "n.01": 3}"#)).unwrap(), Indent::Min), r#"{"l":["a","b"],"m":{"0":1,"2":2},"n":{"01":3}}"#);
        assert!(unflatten_keys(&p(r#"{"a": 1, "a.b": 2}"#)).is_err());
        assert!(unflatten_keys(&p(r#"{"a.b": 2, "a": 1}"#)).is_err());
        assert!(unflatten_keys(&p("[1]")).is_err());
    }

    #[test]
    fn sorts_arrays() {
        let mut d = p(r#"{"items": [{"n": "b", "p": 10}, {"n": "A", "p": 2}, {"x": 1}, {"n": "c", "p": 2.5}], "tags": ["z", "a"]}"#);
        assert_eq!(sort_arrays(&mut d, "p", false), 1);
        assert_eq!(to_text(&d, Indent::Min), r#"{"items":[{"n":"A","p":2},{"n":"c","p":2.5},{"n":"b","p":10},{"x":1}],"tags":["z","a"]}"#);
        assert_eq!(sort_arrays(&mut d, "n", true), 1);
        assert_eq!(to_text(&d, Indent::Min), r#"{"items":[{"n":"c","p":2.5},{"n":"b","p":10},{"n":"A","p":2},{"x":1}],"tags":["z","a"]}"#);
        assert_eq!(sort_arrays(&mut d, "", false), 1);
        assert!(to_text(&d, Indent::Min).ends_with(r#""tags":["a","z"]}"#));
        let mut nested = p(r#"[{"a": {"k": 3}}, {"a": {"k": 1}}]"#);
        assert_eq!(sort_arrays(&mut nested, "a.k", false), 1);
        assert_eq!(to_text(&nested, Indent::Min), r#"[{"a":{"k":1}},{"a":{"k":3}}]"#);
        let mut mixed = p(r#"[3, "b", null, 1, true]"#);
        sort_arrays(&mut mixed, "", false);
        assert_eq!(to_text(&mixed, Indent::Min), r#"[null,true,1,3,"b"]"#);
        assert_eq!(sort_arrays(&mut p("[1, 2]"), "k", false), 0);
    }

    fn errs(doc: &str, schema: &str) -> Vec<String> {
        let (v, n) = validate_schema(&p(doc), &p(schema), 100).unwrap();
        assert_eq!(v.len(), n);
        v.iter().map(|e| format!("{}: {}", e.path, e.msg)).collect()
    }

    #[test]
    fn validates_against_schema() {
        let schema = r##"{
          "type": "object",
          "required": ["id", "name"],
          "additionalProperties": false,
          "properties": {
            "id": {"type": "integer", "minimum": 1},
            "name": {"type": "string", "minLength": 2, "pattern": "^[A-Z]"},
            "role": {"enum": ["admin", "user"]},
            "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 2, "uniqueItems": true},
            "price": {"type": "number", "exclusiveMaximum": 100, "multipleOf": 0.5},
            "owner": {"$ref": "#/$defs/person"}
          },
          "$defs": {"person": {"type": "object", "required": ["email"]}}
        }"##;
        assert!(errs(r#"{"id": 1, "name": "Ann", "role": "user", "tags": ["a"], "price": 2.5, "owner": {"email": "x"}}"#, schema).is_empty());
        let e = errs(r#"{"id": 0.5, "name": "a", "role": "boss", "tags": ["a", "a", 3], "price": 100, "owner": {}, "extra": 1}"#, schema);
        let has = |needle: &str| assert!(e.iter().any(|x| x.contains(needle)), "{needle} not in {e:#?}");
        has("$.id: Sai kiểu: cần integer, đang là number");
        has("$.name: Chuỗi dài 1 ký tự, cần ít nhất 2");
        has("$.name: Không khớp pattern ^[A-Z]");
        has("$.role: Không thuộc enum");
        has("$.tags: Mảng có 3 phần tử, tối đa 2");
        has("$.tags: Phần tử [1] trùng với [0]");
        has("$.tags[2]: Sai kiểu: cần string, đang là integer");
        has("$.price: 100 phải nhỏ hơn 100");
        has("$.owner: Thiếu khoá bắt buộc “email”");
        has("$.extra: Khoá “extra” không được phép");
        assert!(errs("{}", schema).iter().any(|x| x.contains("“id”")));
        // Steps point at the node in the document.
        let (v, _) = validate_schema(&p(r#"{"a": 1, "b": [true, "x"]}"#), &p(r#"{"properties": {"b": {"items": {"type": "boolean"}}}}"#), 10).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].path.as_str(), v[0].steps.clone()), ("$.b[1]", vec![1, 1]));
        // Combinators, const, integers written as 2.0, true / false schemas.
        assert!(errs("2.0", r#"{"type": "integer"}"#).is_empty());
        assert_eq!(errs("5", r#"{"anyOf": [{"type": "string"}, {"maximum": 3}]}"#).len(), 1);
        assert!(errs("5", r#"{"anyOf": [{"type": "string"}, {"maximum": 9}]}"#).is_empty());
        assert_eq!(errs("5", r#"{"oneOf": [{"type": "number"}, {"type": "integer"}]}"#).len(), 1);
        assert_eq!(errs(r#""x""#, r#"{"not": {"type": "string"}}"#).len(), 1);
        assert_eq!(errs(r#"{"a": 1}"#, r#"{"const": {"a": 1.0}}"#).len(), 0);
        assert_eq!(errs("1", "false").len(), 1);
        assert!(errs("1", "true").is_empty());
        assert_eq!(errs("[1, 2]", r#"{"contains": {"type": "string"}}"#).len(), 1);
        assert_eq!(errs(r#"{"x-1": "a"}"#, r#"{"patternProperties": {"^x-": {"type": "integer"}}, "additionalProperties": false}"#).len(), 1);
        assert!(validate_schema(&p("1"), &p("[1]"), 10).is_err());
        // A $ref loop stops.
        assert!(!errs("1", r##"{"$ref": "#"}"##).is_empty());
    }

    #[test]
    fn newest_write_skips_stale_snapshots() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::Mutex;
        let seq = AtomicU64::new(0);
        let lock = Mutex::new(0u64);
        let a = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let b = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut wrote = Vec::new();
        // The newer one runs first; the older one, finishing later, must not overwrite it.
        assert!(super::newest_write(&seq, &lock, b, || wrote.push(b)));
        assert!(!super::newest_write(&seq, &lock, a, || wrote.push(a)));
        // An older snapshot whose newer one is still pending is skipped too.
        let c = seq.fetch_add(1, Ordering::SeqCst) + 1;
        let d = seq.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(!super::newest_write(&seq, &lock, c, || wrote.push(c)));
        assert!(super::newest_write(&seq, &lock, d, || wrote.push(d)));
        assert_eq!(wrote, vec![b, d]);
    }

    #[test]
    fn searches_keys_and_values() {
        let doc = p(r#"{"Name": "Ann", "tags": ["rust", "go"], "n": 12.5, "ok": true, "x": null, "deep": {"name": "Bob"}}"#);
        let paths = |q: &str| search(&doc, q, SEARCH_CAP).0.iter().map(|s| path_of(&doc, s)).collect::<Vec<_>>();
        // Keys and string values, ignoring case, in document order.
        assert_eq!(paths("name"), vec!["$.Name", "$.deep.name"]);
        assert_eq!(paths("ANN"), vec!["$.Name"]);
        assert_eq!(paths("ust"), vec!["$.tags[0]"]);
        // Numbers as written, literals by their word.
        assert_eq!(paths("12.5"), vec!["$.n"]);
        assert_eq!(paths("true"), vec!["$.ok"]);
        assert_eq!(paths("null"), vec!["$.x"]);
        assert!(paths("   ").is_empty());
        assert!(paths("zzz").is_empty());
        // Non-ASCII text, any case.
        let vi = p(r#"{"city": "Hà Nội"}"#);
        assert_eq!(search(&vi, "HÀ NỘI", 10).0.len(), 1);
        // A scalar root matches itself; the cap stops the list.
        assert_eq!(search(&p("\"abc\""), "b", 10).0, vec![Vec::<u32>::new()]);
        let many = p("[1, 1, 1, 1, 1]");
        assert_eq!(search(&many, "1", 3), (vec![vec![0], vec![1], vec![2]], true));
        assert_eq!(search(&many, "1", 5).1, false);
    }

    #[test]
    fn longest_lines_and_cut_previews() {
        assert_eq!(longest_line(""), 0);
        assert_eq!(longest_line("ab\ncdef\ng"), 4);
        let key = "k".repeat(10_000);
        let doc = Value::Obj(vec![(key, Value::Num("1".into()))]);
        assert!(preview(&doc, 100).len() < 200);
    }

    #[test]
    fn exact_numbers() {
        use std::cmp::Ordering::*;
        assert_eq!(num_cmp("12345678901234567890", "12345678901234567891"), Some(Less));
        assert_eq!(num_cmp("1", "1.0"), Some(Equal));
        assert_eq!(num_cmp("1e0", "10e-1"), Some(Equal));
        assert_eq!(num_cmp("-0", "0.000"), Some(Equal));
        assert_eq!(num_cmp("-2", "-10"), Some(Greater));
        assert_eq!(num_cmp("0.5", "-0.5"), Some(Greater));
        assert_eq!(num_cmp("1e400", "2e400"), Some(Less));
        assert_eq!(num_cmp("100", "99.999"), Some(Greater));
        assert_eq!(num_cmp("+.5", "5."), Some(Less));
        assert_eq!(num_cmp("1e99999999999999999999999", "1"), Some(Greater));
        assert_eq!(num_cmp("abc", "1"), None);
        assert_eq!(num_cmp("1e", "1"), None);
        assert_eq!(num_cmp(".", "1"), None);
        assert_eq!(num_cmp("1e+-5", "1"), None);
        assert!(is_integer("1.0") && is_integer("1e3") && is_integer("12345678901234567890") && is_integer("0.0"));
        assert!(!is_integer("1.5") && !is_integer("12345678901234567890.5") && !is_integer("1e-3"));
        // Big IDs that round to the same f64 are still different.
        let (items, counts) = diff(&p(r#"{"id":12345678901234567890}"#), &p(r#"{"id":12345678901234567891}"#), 10);
        assert_eq!((items.len(), counts), (1, (0, 0, 1)));
        let mut v = p("[3, 1e1, 2.50, 12345678901234567891, 12345678901234567890]");
        sort_arrays(&mut v, "", false);
        assert_eq!(to_text(&v, Indent::Min), "[2.50,3,1e1,12345678901234567890,12345678901234567891]");
        assert!(errs("12345678901234567890.5", r#"{"type":"integer"}"#).len() == 1);
        assert!(errs("1.0", r#"{"type":"integer"}"#).is_empty());
    }

    #[test]
    fn unordered_diff() {
        let a = p(r#"{"tags":["a","b","c"],"items":[{"id":1,"n":"x"},{"id":2,"n":"y"}],"nums":[1,2]}"#);
        let b = p(r#"{"tags":["c","a","b"],"items":[{"n":"y","id":2},{"id":1,"n":"z"}],"nums":[2.0,1,3]}"#);
        let (items, counts) = diff_with(&a, &b, 100, true);
        let got: Vec<(DiffKind, &str)> = items.iter().map(|d| (d.kind, d.path.as_str())).collect();
        assert_eq!(got, vec![(DiffKind::Changed, "$.items[0].n"), (DiffKind::Added, "$.nums[2]")]);
        assert_eq!(counts, (1, 0, 1));
        // In order, the same documents differ much more.
        assert!((diff(&a, &b, 100).1).2 > 3);
        // Repeated items count: [1,1] vs [1] removes one.
        let (items, _) = diff_with(&p("[1,1,2]"), &p("[2,1]"), 10, true);
        assert_eq!(items.iter().map(|d| (d.kind, d.path.as_str())).collect::<Vec<_>>(), vec![(DiffKind::Removed, "$[1]")]);
        // Nested arrays are compared as bags too.
        assert_eq!(diff_with(&p("[[1,2],[3]]"), &p("[[3],[2,1]]"), 10, true).1, (0, 0, 0));
        assert_eq!(canon(&p(r#"{"b":1.0,"a":[2,1]}"#), true), canon(&p(r#"{"a":[1,2e0],"b":1}"#), true));
    }

    #[test]
    fn filter_logic_and_regex() {
        let d = p(r#"{"b":[{"id":1,"t":"Rust in Action","p":39.5},{"id":2,"t":"Data","p":45,"x":null},{"id":3,"t":"rusty","p":10},{"id":12345678901234567891,"t":"big"}]}"#);
        let ids = |q_text: &str| -> Vec<String> { q(&d, q_text).into_iter().map(|s| s.rsplit('=').next().unwrap().to_string()).collect() };
        assert_eq!(ids("$.b[?(@.p > 20 && @.p < 40)].id"), vec!["1"]);
        assert_eq!(ids("$.b[?(@.p < 20 || @.id == 2)].id"), vec!["2", "3"]);
        assert_eq!(ids("$.b[?(!@.x)].id"), vec!["1", "3", "12345678901234567891"]);
        assert_eq!(ids("$.b[?(!(@.p > 20) && @.p)].id"), vec!["3"]);
        assert_eq!(ids("$.b[?@.t =~ /^rust/i].id"), vec!["1", "3"]);
        assert_eq!(ids("$.b[?(@.t =~ /^rust/)].id"), vec!["3"]);
        assert_eq!(ids("$.b[?(@.t =~ 'a$')].id"), vec!["2"]);
        assert_eq!(ids("$.b[?(@.id == 12345678901234567891)].t"), vec![r#""big""#]);
        assert_eq!(ids("$.b[?(@.id != 1 && @.p >= 10)].id"), vec!["2", "3"]);
        assert!(query(&d, "$.b[?(@.t =~ /(/)]").is_err());
        assert!(query(&d, "$.b[?(@.t =~ 5)]").is_err());
        assert!(query(&d, "$.b[?(@.p > 1 &&)]").is_err());
        assert!(query(&d, "$.b[?((@.p > 1)]").is_err());
        // Deep nesting is refused instead of overflowing the stack.
        assert!(query(&d, &format!("$.b[?({}@.p)]", "!".repeat(5000))).is_err());
        assert!(query(&d, &format!("$.b[?{}@.p{}]", "(".repeat(5000), ")".repeat(5000))).is_err());
        assert_eq!(ids("$.b[?(!!@.x)].id"), vec!["2"]);
        assert!(query(&d, "$.b[?(@.p > inf)]").is_err());
    }

    #[test]
    fn error_snippets() {
        assert_eq!(error_snippet("{\"a\": tru}", 6, 60), "{\"a\": tru}\n      ^");
        assert_eq!(error_snippet("[1,\n\t2,]", 7, 60), " 2,]\n   ^");
        // At the very end (a missing closer).
        assert_eq!(error_snippet("[1, 2", 5, 60), "[1, 2\n     ^");
        // A long line is cut around the spot.
        let long = format!("[{}x]", "1,".repeat(100));
        let s = error_snippet(&long, 201, 30);
        let (line, caret) = s.split_once('\n').unwrap();
        assert!(line.starts_with('…') && line.contains('x'), "{s}");
        assert_eq!(line.chars().position(|c| c == 'x'), Some(caret.len() - 1));
        // Unicode before the spot keeps the caret under it.
        let s = error_snippet("{\"é\": ?}", 7, 60);
        assert_eq!(s, "{\"é\": ?}\n      ^");
        assert_eq!(error_snippet("", 0, 10), "\n^");
    }

    #[test]
    fn repairs_escapes_and_separators() {
        // A Windows path, \x escapes, a raw control char, a line continuation.
        let (s, f) = fixed("{p: 'C:\\data\\new', x: 'A\\x41', c: 'a\u{1}b', l: 'ab\\\ncd'}");
        assert_eq!(s, r#"{"p":"C:\\data\new","x":"AA","c":"a\u0001b","l":"abcd"}"#);
        assert!(f.contains(&Fix::Escapes), "{f:?}");
        // Valid escapes are kept as they are, \u too.
        assert_eq!(fixed(r#"["a\"b\\c\/\u00e9\n"]"#), (r#"["a\"b\\c/é\n"]"#.to_string(), vec![]));
        // A lone backslash at the very end of an unclosed string.
        assert_eq!(fixed("['a\\").0, r#"["a\\"]"#);
        // Digit separators.
        assert_eq!(fixed("[1_000_000, 0x_FF, 1_5.2_5]").0, "[1000000,255,15.25]");
        assert_eq!(fixed("[_a]").0, r#"["_a"]"#);
    }

    #[test]
    fn json_lines() {
        let v = parse_stream("{\"a\":1}\n{\"a\":2}\n\n[3]\n").unwrap();
        assert_eq!(to_text(&Value::Arr(v), Indent::Min), r#"[{"a":1},{"a":2},[3]]"#);
        // Concatenated and pretty-printed documents, and scalars.
        assert_eq!(parse_stream("{\n \"a\": 1\n}{\"b\":2} 3 \"x\"").unwrap().len(), 4);
        // An error points into the whole text.
        let e = parse_stream("{\"a\":1}\n{\"a\":}\n").unwrap_err();
        assert_eq!((e.kind, e.line, e.col), (ErrKind::ExpectValue, 2, 6));
        assert_eq!(parse_stream("  \n").unwrap_err().kind, ErrKind::Empty);
        // Deep nesting is still refused per value.
        let deep = format!("{}{}\n1", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        assert_eq!(parse_stream(&deep).unwrap_err().kind, ErrKind::TooDeep);
        // Many shallow values do not add up to "too deep".
        assert_eq!(parse_stream(&"[1]\n".repeat(MAX_DEPTH * 2)).unwrap().len(), MAX_DEPTH * 2);
        assert_eq!(to_lines(&p(r#"[{"a": 1}, "x", [1, 2]]"#)).unwrap(), "{\"a\":1}\n\"x\"\n[1,2]\n");
        assert_eq!(to_lines(&p("[]")).unwrap(), "");
        assert!(to_lines(&p("{}")).is_err());
        // Round trip.
        let src = r#"[{"id":1},{"id":2,"t":"a\nb"}]"#;
        assert_eq!(to_text(&Value::Arr(parse_stream(&to_lines(&p(src)).unwrap()).unwrap()), Indent::Min), src);
    }

    #[test]
    fn paths_at_cursor() {
        let s = r#"{"books": [{"id": 1, "t": "x"}, {"id": 2, "odd key": [true, null]}], "n": 5}"#;
        let at = |needle: &str| path_at(s, s.find(needle).unwrap());
        assert_eq!(path_at(s, 0), "$");
        assert_eq!(path_at(s, 1), "$");
        // Just before a key's quote is still the object; inside it is the key.
        assert_eq!(at("\"books\""), "$");
        assert_eq!(at("books"), "$.books");
        assert_eq!(at("{\"id\": 1"), "$.books[0]");
        assert_eq!(at("1,"), "$.books[0].id");
        assert_eq!(at("\"x\""), "$.books[0].t");
        assert_eq!(at("{\"id\": 2"), "$.books[1]");
        assert_eq!(at("null"), "$.books[1]['odd key'][1]");
        assert_eq!(at("5}"), "$.n");
        assert_eq!(path_at(s, s.len()), "$");
        // Inside a key's own text, and between entries.
        assert_eq!(path_at(s, s.find("oks").unwrap()), "$.books");
        assert_eq!(path_at(r#"{"a": 1, "#, 9), "$");
        // Escaped quotes and unicode in keys; broken text does not panic.
        assert_eq!(path_at(r#"{"a\"é": [0, 1]}"#, 13), r#"$['a"é'][1]"#);
        for (i, _) in "{\"é\\".char_indices() {
            let _ = path_at("{\"é\\", i);
        }
        assert_eq!(path_at("]]}{", 4), "$");
        assert_eq!(path_at("", 10), "$");
    }

    #[test]
    fn slices_with_steps() {
        assert_eq!(slice_indices(5, None, None, 2), vec![0, 2, 4]);
        assert_eq!(slice_indices(5, None, None, -1), vec![4, 3, 2, 1, 0]);
        assert_eq!(slice_indices(5, Some(3), Some(0), -2), vec![3, 1]);
        assert_eq!(slice_indices(5, Some(-2), None, 1), vec![3, 4]);
        assert_eq!(slice_indices(5, Some(1), Some(3), 0), Vec::<usize>::new());
        assert_eq!(slice_indices(0, None, None, -1), Vec::<usize>::new());
        assert_eq!(slice_indices(3, Some(i64::MIN), Some(i64::MAX), i64::MAX), vec![0]);
        assert_eq!(slice_indices(3, Some(i64::MAX), Some(i64::MIN), i64::MIN), vec![2]);
        let d = p(r#"{"a":[10,11,12,13]}"#);
        assert_eq!(q(&d, "$.a[::2]"), vec!["$.a[0]=10", "$.a[2]=12"]);
        assert_eq!(q(&d, "$.a[::-1]").len(), 4);
        assert_eq!(q(&d, "$.a[ 1 : : -1 ]"), vec!["$.a[1]=11", "$.a[0]=10"]);
        assert_eq!(q(&d, "$.a[1:3]"), vec!["$.a[1]=11", "$.a[2]=12"]);
    }

    #[test]
    fn unique_items_is_linear_and_by_value() {
        assert_eq!(errs("[1, 1.0]", r#"{"uniqueItems": true}"#).len(), 1);
        assert!(errs(r#"[{"a": 1, "b": 2}, {"a": 1}]"#, r#"{"uniqueItems": true}"#).is_empty());
        assert_eq!(errs(r#"[{"a": 1, "b": 2}, {"b": 2, "a": 1}]"#, r#"{"uniqueItems": true}"#), vec!["$: Phần tử [1] trùng với [0] (uniqueItems)"]);
        let big = format!("[{}]", (0..200_000).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
        let t0 = std::time::Instant::now();
        assert!(errs(&big, r#"{"uniqueItems": true}"#).is_empty());
        assert!(t0.elapsed().as_secs() < 20);
    }

    #[test]
    fn locates_nodes_in_text() {
        let s = r#"{"a": [1, {"b": "x,]\"}"}], "c": {"d": null}}"#;
        assert_eq!(locate(s, &[]), Some(0));
        assert_eq!(locate(s, &[0]), Some(1));
        assert_eq!(locate(s, &[0, 1]), s.find("{\"b\""));
        assert_eq!(locate(s, &[0, 1, 0]), s.find("\"b\""));
        // The string holding ",]" and an escaped quote is skipped whole.
        assert_eq!(locate(s, &[1]), s.find("\"c\""));
        assert_eq!(locate(s, &[1, 0]), s.find("\"d\""));
        assert_eq!(locate(s, &[0, 2]), None);
        assert_eq!(locate(s, &[0, 0, 0]), None);
        assert_eq!(locate(s, &[2]), None);
        // Every node of a document, written minified, pretty and with a BOM.
        let doc = p(r#"{"k": [true, {"x y": [[], {}], "é": "ü\n"}, -1.5e3], "z": {"q": [null, "a"]}, "": 0}"#);
        let rows = flatten(&doc, &|_| true, 1000);
        assert_eq!(rows.len(), 14);
        for text in [to_text(&doc, Indent::Min), to_text(&doc, Indent::Two), format!("\u{feff} \n{}", to_text(&doc, Indent::Tab))] {
            for steps in rows.iter() {
                let off = locate(&text, steps).unwrap_or_else(|| panic!("{steps:?} in {text}"));
                let end = skip_value(text.as_bytes(), off).unwrap();
                let got = parse(&text[off..end]).unwrap();
                match steps.split_last().map(|(l, parent)| (*l, resolve(&doc, parent))) {
                    Some((l, Some(Value::Obj(o)))) => assert_eq!(got, Value::Str(o[l as usize].0.clone())),
                    _ => assert_eq!(&got, resolve(&doc, steps).unwrap()),
                }
            }
            // Cut text never panics.
            for cut in (0..=text.len()).filter(|c| text.is_char_boundary(*c)) {
                for steps in rows.iter() {
                    let _ = locate(&text[..cut], steps);
                }
            }
        }
    }

    #[test]
    fn schema_limits_are_exact_and_dup_keys_count() {
        assert_eq!(errs("9007199254740993", r#"{"maximum": 9007199254740992}"#), vec!["$: 9007199254740993 lớn hơn maximum 9007199254740992"]);
        assert!(errs("9007199254740992", r#"{"maximum": 9007199254740992}"#).is_empty());
        assert!(errs("1e2", r#"{"maximum": 100, "minimum": 100.0}"#).is_empty());
        assert_eq!(errs("0.0", r#"{"exclusiveMinimum": 0}"#), vec!["$: 0.0 phải lớn hơn 0"]);
        assert_eq!(errs("-0.5", r#"{"minimum": -0.25}"#), vec!["$: -0.5 nhỏ hơn minimum -0.25"]);
        // A repeated key does not make two different objects equal.
        assert_eq!(errs(r#"{"a": 1, "a": 1}"#, r#"{"const": {"a": 1, "b": 2}}"#).len(), 1);
        assert!(errs(r#"{"b": 2, "a": 1.0}"#, r#"{"enum": [{"a": 1, "b": 2}]}"#).is_empty());
    }

    #[test]
    fn recursive_schemas_check_deep_documents_and_ref_loops_stop() {
        let tree = r##"{"type": "object", "properties": {"c": {"$ref": "#"}}}"##;
        let deep = format!("{}{{}}{}", "{\"c\": ".repeat(40), "}".repeat(40));
        assert!(errs(&deep, tree).is_empty());
        let bad = format!("{}1{}", "{\"c\": ".repeat(40), "}".repeat(40));
        assert_eq!(errs(&bad, tree).len(), 1);
        // anyOf over a loop branches on every turn: it still ends, with one error.
        assert_eq!(errs("1", r##"{"anyOf": [{"$ref": "#"}, {"$ref": "#"}]}"##).len(), 1);
    }

    #[test]
    fn yaml_output() {
        let v = p(r#"{"name":"Ann","age":30,"tags":["a b","true",""],"addr":{"city":"Hà Nội","zip":"100000"},"list":[{"id":1,"x":null},[1,[]],{}],"k: v":"x # y","multi":"a\nb","on":"No","ctl":"\u0007"}"#);
        let want = "name: Ann\nage: 30\ntags:\n  - a b\n  - \"true\"\n  - \"\"\naddr:\n  city: Hà Nội\n  zip: \"100000\"\nlist:\n  - id: 1\n    x: null\n  - - 1\n    - []\n  - {}\n\"k: v\": \"x # y\"\nmulti: \"a\\nb\"\n\"on\": \"No\"\nctl: \"\\u0007\"\n";
        assert_eq!(to_yaml(&v), want);
        assert_eq!(to_yaml(&p("[]")), "[]\n");
        assert_eq!(to_yaml(&p("{}")), "{}\n");
        assert_eq!(to_yaml(&p(r#""x""#)), "x\n");
        assert_eq!(to_yaml(&p("-1.50")), "-1.50\n");
        assert_eq!(to_yaml(&p("[[]]")), "- []\n");
        assert_eq!(codegen(&p("[true]"), Lang::Yaml, "ignored"), "- true\n");
    }

    #[test]
    fn expands_json_held_in_strings() {
        let mut v = p(r#"{"a":"{\"b\":\"[1,2]\"}","c":"[x]","d":" {} ","e":"{not json}","f":"plain","g":5}"#);
        assert_eq!(expand_json_strings(&mut v), 3);
        assert_eq!(to_text(&v, Indent::Min), r#"{"a":{"b":[1,2]},"c":"[x]","d":{},"e":"{not json}","f":"plain","g":5}"#);
        assert_eq!(expand_json_strings(&mut v), 0);
        // Never nested past MAX_DEPTH (the result must parse again).
        let deep = |inner: &str| p(&format!("{}{}{}", "[".repeat(505), escape_string(inner), "]".repeat(505)));
        assert_eq!(expand_json_strings(&mut deep("[1]")), 1);
        assert_eq!(expand_json_strings(&mut deep("[[[[[[[[1]]]]]]]]")), 0);
    }

    #[test]
    fn repair_turns_odd_spaces_into_spaces() {
        let (s, fixes) = repair("{\u{a0}\"a\":\u{a0}1,\u{b}\"b\": 2}", Indent::Min).unwrap();
        assert_eq!(s, r#"{"a":1,"b":2}"#);
        assert!(fixes.contains(&Fix::Strays));
    }

    #[test]
    fn queries_look_past_the_cap_in_the_middle() {
        // 60 000 items: the only match is after the first 50 000.
        let mut a: Vec<Value> = (0..60_000).map(|_| p(r#"{"t":[0]}"#)).collect();
        a[59_000] = p(r#"{"t":[7]}"#);
        let doc = Value::Arr(a);
        assert_eq!(query(&doc, "$[*].t[?(@ == 7)]"), Ok((vec![vec![59_000, 0, 0]], false)));
        let (hits, cut) = query(&doc, "$[*]").unwrap();
        assert_eq!((hits.len(), cut), (QUERY_CAP, true));
        assert_eq!(query(&p(r#"{"a":{"a":1},"b":[{"a":2}]}"#), "$..a").unwrap().0, vec![vec![0], vec![0, 0], vec![1, 0, 0]]);
    }

    #[test]
    fn examples_match_the_document() {
        let doc = p(r#"{"data":{"users list":[{"id":7,"full name":"Lê Minh Anh","score":9.5,"tags":[]}]}}"#);
        let ex = query_examples(&doc);
        assert!(ex.contains(&"$.data['users list'][0]".to_string()), "{ex:?}");
        assert!(ex.contains(&"$.data['users list'][?(@.score >= 9.5)]".to_string()), "{ex:?}");
        assert!(ex.contains(&"$.data['users list'][?(@['full name'] =~ /minh/i)]".to_string()), "{ex:?}");
        assert!(ex.contains(&"$..id".to_string()), "{ex:?}");
        for e in &ex {
            assert!(!query(&doc, e).unwrap().0.is_empty(), "{e}");
        }
        assert_eq!(query_examples(&p(r#"{"a":1,"b c":2}"#)), ["$.*", "$.a", "$['b c']"]);
        assert_eq!(query_examples(&p("1")), ["$.*"]);
    }

    #[test]
    fn completes_keys() {
        let doc = p(r#"{"books":[{"id":1,"title":"x","in stock":true},{"title":"y","tint":2}],"boat":{"id":3}}"#);
        let keys = |q: &str| query_completions(&doc, q).into_iter().map(|c| c.1).collect::<Vec<_>>();
        assert_eq!(keys("$."), ["$.books", "$.boat"]);
        assert_eq!(keys("$.boa"), ["$.boat"]);
        assert_eq!(keys("$.books[*].ti"), ["$.books[*].title", "$.books[*].tint"]);
        assert_eq!(keys("$.books[*].i"), ["$.books[*].id", "$.books[*]['in stock']"]);
        assert_eq!(keys("$..tin"), ["$..tint"]);
        assert_eq!(keys("$..in"), ["$..['in stock']"]);
        assert_eq!(keys("$.books[?(@.ti"), ["$.books[?(@.title", "$.books[?(@.tint"]);
        assert_eq!(keys("$.books[?(@.id == 1 && @.in"), ["$.books[?(@.id == 1 && @['in stock']"]);
        for none in ["", "$", "$.boat", "$.books[0]", "$.nope.", "$.books[?(@.title == 'a.b", "$.books[?(@.id > 1."] {
            assert!(keys(none).is_empty(), "{none}: {:?}", keys(none));
        }
        assert!(query(&doc, "$..['in stock']").unwrap().0.len() == 1);
    }

    #[test]
    fn csv_picks_the_table() {
        let doc = p(r#"{"page":1,"tags":["a","b","c"],"data":{"items":[{"id":1},{"id":2}],"none":[]}}"#);
        let src = csv_sources(&doc);
        assert_eq!(src, vec![(vec![1], "$.tags".to_string(), 3), (vec![2, 0], "$.data.items".to_string(), 2)]);
        assert_eq!(csv_auto(&doc, &src), Some(1));
        let arr = p(r#"[{"a":1}]"#);
        assert_eq!(csv_auto(&arr, &csv_sources(&arr)), Some(0));
        let plain = p(r#"{"a":1,"t":[1]}"#);
        assert_eq!(csv_auto(&plain, &csv_sources(&plain)), None);
        // Every item with a key of its own: refused rather than filling the memory.
        let wide = Value::Arr((0..8000).map(|i| Value::Obj(vec![(format!("k{i}"), Value::Null)])).collect());
        assert!(to_csv(&wide, ',', true).is_err());
    }

    #[test]
    fn types_of_big_maps_and_mixed_items() {
        let doc = p(r#"[{"a":1,"o":{"x":1}},{"a":2.5,"b":null,"o":{"y":"s"}},{"a":null,"b":"t"}]"#);
        let ts = codegen(&doc, Lang::TypeScript, "Root");
        assert!(ts.contains("a: number | null;"), "{ts}");
        assert!(ts.contains("b?: string | null;"), "{ts}");
        assert!(ts.contains("x?: number;") && ts.contains("y?: string;"), "{ts}");
        // Linear in the number of keys (a few ms, minutes when quadratic).
        let map = Value::Obj((0..100_000).map(|i| (format!("k{i}"), p(r#"{"n":1}"#))).collect());
        let K::Obj(f) = infer(&map).k else { panic!() };
        assert_eq!(f.len(), 100_000);
    }

    #[test]
    fn reads_utf16_files() {
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain("{\"á\":1}".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode_text(le.clone()).as_deref(), Some("{\"á\":1}"));
        assert_eq!(decode_text(le[..le.len() - 1].to_vec()), None);
        assert_eq!(decode_text(b"\xef\xbb\xbf[]".to_vec()).as_deref(), Some("[]"));
        assert_eq!(decode_text(vec![b'"', 0xe9, b'"']), None);
        assert_eq!(decode_text(vec![]).as_deref(), Some(""));
    }

    #[test]
    fn a_saved_file_keeps_its_encoding_and_line_ends() {
        let dir = std::env::temp_dir().join(format!("devsuite-json-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        let wide = |s: &str, f: fn(u16) -> [u8; 2]| s.encode_utf16().flat_map(f).collect::<Vec<u8>>();
        let (from, to) = ("{\r\n\"a\": \"Hà\"\r\n}\r\n", "{\r\n\"a\": \"Nội 😀\"\r\n}\r\n");
        let files = [
            (from.as_bytes().to_vec(), to.as_bytes().to_vec()),
            (format!("\u{feff}{from}").into_bytes(), format!("\u{feff}{to}").into_bytes()),
            (wide(&format!("\u{feff}{from}"), u16::to_le_bytes), wide(&format!("\u{feff}{to}"), u16::to_le_bytes)),
            (wide(&format!("\u{feff}{from}"), u16::to_be_bytes), wide(&format!("\u{feff}{to}"), u16::to_be_bytes)),
            (b"[1,\n2]".to_vec(), to.replace("\r\n", "\n").into_bytes()),
        ];
        for (was, want) in files {
            std::fs::write(&path, &was).unwrap();
            let (text, f) = read_doc(path.clone()).unwrap();
            assert!(!text.contains('\r') && !text.contains('\u{feff}'));
            assert_eq!(f.hash, hash_of(&text));
            let Wrote::Done(f) = write_doc("{\n\"a\": \"Nội 😀\"\n}\n", f, false) else { panic!("not written") };
            assert_eq!(std::fs::read(&path).unwrap(), want);
            assert_eq!(f.stamp, stamp_of(&path));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_changed_by_others_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("devsuite-json-conflict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        std::fs::write(&path, "[1]").unwrap();
        let (_, f) = read_doc(path.clone()).unwrap();
        // Another length each time: the stamp differs even on a coarse clock.
        for other in [&b"[1, 2]"[..], b"\xff\xfe\x00"] {
            std::fs::write(&path, other).unwrap();
            assert!(matches!(write_doc("[3]", f.clone(), false), Wrote::Conflict));
            assert_eq!(std::fs::read(&path).unwrap(), other);
        }
        let Wrote::Done(f) = write_doc("[3]", f, true) else { panic!("not written") };
        assert_eq!(std::fs::read(&path).unwrap(), b"[3]");
        // As it was written here, or deleted: nothing to lose.
        assert!(matches!(write_doc("[3]\n", f.clone(), false), Wrote::Done(_)));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(write_doc("[4]", f, false), Wrote::Done(_)));
        assert_eq!(std::fs::read(&path).unwrap(), b"[4]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_lines_show_the_marked_place() {
        let s = "é".repeat(5000);
        assert_eq!(line_window(&s, 4000, None), (0, 4000));
        // 40 bytes before the mark, on a char boundary, 4000 bytes long.
        assert_eq!(line_window(&s, 4000, Some(8001)), (7960, 10_000));
        assert_eq!(line_window(&s, 4000, Some(50)), (0, 4000));
        assert_eq!(line_window("short", 4000, Some(70)), (0, 5));
        assert_eq!(line_window(&s, 4000, Some(99_999)), (9960, 10_000));
    }
}
