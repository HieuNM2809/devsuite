//! Toolbox page "Văn bản": a text utility with an input and an output pane that update live.
//!
//! Tools: case conversion (UPPER … CONSTANT_CASE, dot.case, swap case), Vietnamese tools (remove
//! accents, slugify, NFC / NFD, TCVN3 (ABC) and VNI-Windows → Unicode, old / new tone placement
//! "hòa" ↔ "hoà"), line tools (sort, reverse, dedupe / unique / count duplicates with an
//! ignore-case option, trim, prefix / suffix, numbering, shuffle, word wrap at N columns, reverse
//! text), counts (with word frequencies and the longest line), find & replace (plain or regex, or keep / drop the matching lines, with match counts),
//! columns (CSV / TSV aware: convert a table and pick columns, split fields into lines, join lines
//! with quotes), escape / unescape for JSON, SQL and regex strings, comparing two lists (only in
//! A, only in B, in both) and a lorem ipsum generator (Latin and Vietnamese). Numbering takes a
//! format ({n}, {a}, {i}, zero padding).
//!
//! Lengths (wrap width, sort by length, longest line, aligned columns) count visible characters
//! (grapheme clusters, shared with the Unicode page), so decomposed accents and emoji line up.
//!
//! All transformations live in `ops` as pure functions with unit tests; the page only wires them
//! to the panes. Inputs over `BIG` bytes are transformed on a worker thread.

use eframe::egui::{self, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::mpsc;

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;

/// Above this many bytes of input the transformation runs off the UI thread.
const BIG: usize = 256 * 1024;
/// Below this width the panes stack and the category switch becomes a drop-down.
const NARROW: f32 = 640.0;
/// Height of the status bar.
const BAR_H: f32 = 24.0;

// ---- ops begin
pub mod ops {
    //! The transformations, pure and UI-free.

    use std::cmp::Ordering;

    // ---------- case conversion ----------

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
    pub enum Case {
        Upper,
        Lower,
        Title,
        Sentence,
        Camel,
        Pascal,
        Snake,
        Kebab,
        Constant,
        /// hELLO wORLD: every letter's case flipped.
        Swap,
        /// dot.case, for config keys and package names.
        Dot,
    }

    pub fn convert_case(s: &str, case: Case) -> String {
        match case {
            Case::Upper => s.to_uppercase(),
            Case::Lower => s.to_lowercase(),
            Case::Title => title_case(s),
            Case::Sentence => sentence_case(s),
            Case::Swap => {
                let mut out = String::with_capacity(s.len());
                for c in s.chars() {
                    if c.is_uppercase() {
                        out.extend(c.to_lowercase());
                    } else if c.is_lowercase() {
                        out.extend(c.to_uppercase());
                    } else {
                        out.push(c);
                    }
                }
                out
            }
            // Identifier styles work line by line, so a list of names converts name by name.
            _ => map_lines(s, |l| identifier(l, case)),
        }
    }

    /// Applies `f` to every line, keeping the line breaks (`\r\n` included) as they were.
    fn map_lines(s: &str, mut f: impl FnMut(&str) -> String) -> String {
        let mut out = String::with_capacity(s.len());
        for piece in s.split_inclusive('\n') {
            let (body, end) = split_eol(piece);
            out.push_str(&f(body));
            out.push_str(end);
        }
        out
    }

    fn split_eol(piece: &str) -> (&str, &str) {
        if let Some(b) = piece.strip_suffix("\r\n") {
            (b, "\r\n")
        } else if let Some(b) = piece.strip_suffix('\n') {
            (b, "\n")
        } else {
            (piece, "")
        }
    }

    fn word_char(c: char) -> bool {
        c.is_alphanumeric() || c == '\'' || c == '’' || is_mark(c)
    }

    fn capitalize(w: &str) -> String {
        let mut cs = w.chars();
        match cs.next() {
            Some(f) => f.to_uppercase().chain(cs.as_str().to_lowercase().chars()).collect(),
            None => String::new(),
        }
    }

    /// "xin CHÀO thế giới" → "Xin Chào Thế Giới".
    pub fn title_case(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut start = true;
        for c in s.chars() {
            if word_char(c) {
                if start && c.is_alphanumeric() {
                    out.extend(c.to_uppercase());
                    start = false;
                } else {
                    out.extend(c.to_lowercase());
                }
            } else {
                out.push(c);
                start = true;
            }
        }
        out
    }

    /// Whether a sentence ends at `c` with `next` after it: "." inside "example.com", "3.5" or
    /// "a?b=1" does not end one.
    fn ends_sentence(c: char, next: Option<char>) -> bool {
        matches!(c, '.' | '!' | '?' | '…') && next.is_none_or(|n| n.is_whitespace() || matches!(n, '.' | '!' | '?' | '…' | '"' | '\'' | '”' | '’' | '»' | ')' | ']'))
    }

    /// Lower case, with a capital at the start of the text, of each line and after . ! ? …
    pub fn sentence_case(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut cap = true;
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if cap && c.is_alphabetic() {
                out.extend(c.to_uppercase());
                cap = false;
            } else {
                out.extend(c.to_lowercase());
                if c == '\n' || ends_sentence(c, it.peek().copied()) {
                    cap = true;
                } else if c.is_alphanumeric() {
                    cap = false;
                }
            }
        }
        out
    }

    /// Splits an identifier or a phrase into words: at anything not a letter or digit, between a
    /// lower-case and an upper-case letter ("fooBar"), and at the end of an acronym ("XMLHttp").
    pub fn split_words(s: &str) -> Vec<String> {
        let cs: Vec<char> = s.chars().collect();
        let mut words = Vec::new();
        let mut cur = String::new();
        for (i, &c) in cs.iter().enumerate() {
            if !(c.is_alphanumeric() || is_mark(c)) {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                continue;
            }
            if !cur.is_empty() && c.is_uppercase() {
                // The letter before, past any combining marks (decomposed "caféBar").
                let prev = cs[..i].iter().rev().copied().find(|&x| !is_mark(x)).unwrap_or(' ');
                let next_lower = cs.get(i + 1).is_some_and(|n| n.is_lowercase());
                if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                    words.push(std::mem::take(&mut cur));
                }
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        words
    }

    fn identifier(line: &str, case: Case) -> String {
        let words = split_words(line);
        match case {
            Case::Camel => words.iter().enumerate().map(|(i, w)| if i == 0 { w.to_lowercase() } else { capitalize(w) }).collect(),
            Case::Pascal => words.iter().map(|w| capitalize(w)).collect(),
            Case::Snake => words.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("_"),
            Case::Kebab => words.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("-"),
            Case::Constant => words.iter().map(|w| w.to_uppercase()).collect::<Vec<_>>().join("_"),
            Case::Dot => words.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("."),
            _ => line.to_string(),
        }
    }

    // ---------- Vietnamese ----------

    /// Each row: a vowel with no tone, then grave, acute, hook above, tilde, dot below.
    const ROWS: [&str; 12] = ["aàáảãạ", "ăằắẳẵặ", "âầấẩẫậ", "eèéẻẽẹ", "êềếểễệ", "iìíỉĩị", "oòóỏõọ", "ôồốổỗộ", "ơờớởỡợ", "uùúủũụ", "ưừứửữự", "yỳýỷỹỵ"];
    /// The plain letter and the modifier of each row of `ROWS`.
    const ROW_BASE: [(char, Option<char>); 12] = [
        ('a', None),
        ('a', Some(BREVE)),
        ('a', Some(CIRC)),
        ('e', None),
        ('e', Some(CIRC)),
        ('i', None),
        ('o', None),
        ('o', Some(CIRC)),
        ('o', Some(HORN)),
        ('u', None),
        ('u', Some(HORN)),
        ('y', None),
    ];
    pub const GRAVE: char = '\u{300}';
    pub const ACUTE: char = '\u{301}';
    pub const HOOK: char = '\u{309}';
    pub const TILDE: char = '\u{303}';
    pub const DOT: char = '\u{323}';
    pub const CIRC: char = '\u{302}';
    pub const BREVE: char = '\u{306}';
    pub const HORN: char = '\u{31B}';
    /// The tones in the column order of `ROWS` (column 0 has none).
    const TONES: [char; 5] = [GRAVE, ACUTE, HOOK, TILDE, DOT];

    pub fn is_mark(c: char) -> bool {
        ('\u{300}'..='\u{36F}').contains(&c)
    }

    /// A Vietnamese vowel split into (plain letter in its case, modifier, tone).
    fn split_vowel(c: char) -> Option<(char, Option<char>, Option<char>)> {
        let lower = if c.is_uppercase() { c.to_lowercase().next()? } else { c };
        for (r, row) in ROWS.iter().enumerate() {
            if let Some(col) = row.chars().position(|x| x == lower) {
                let (base, m) = ROW_BASE[r];
                let base = if c.is_uppercase() { base.to_ascii_uppercase() } else { base };
                return Some((base, m, if col == 0 { None } else { Some(TONES[col - 1]) }));
            }
        }
        None
    }

    /// The precomposed letter for a plain vowel, a modifier and a tone, if Vietnamese has it.
    fn join_vowel(base: char, m: Option<char>, tone: Option<char>) -> Option<char> {
        let lower = base.to_ascii_lowercase();
        let r = ROW_BASE.iter().position(|&(b, mm)| b == lower && mm == m)?;
        let col = match tone {
            None => 0,
            Some(t) => TONES.iter().position(|&x| x == t)? + 1,
        };
        let c = ROWS[r].chars().nth(col)?;
        Some(if base.is_ascii_uppercase() { c.to_uppercase().next().unwrap_or(c) } else { c })
    }

    /// Decomposed form (NFD): "ệ" → "e" + U+0323 + U+0302, marks in canonical order. Shared with
    /// the Unicode page, so every precomposed Latin letter decomposes (it used to be only the
    /// Vietnamese vowels: "ñ" or "ü" stayed precomposed in "NFD").
    pub fn to_nfd(s: &str) -> String {
        crate::tb_unicode::to_nfd(s)
    }

    /// Precomposed form (NFC), also from the "composite" form old Windows keyboards typed (a
    /// precomposed "ê" followed by a combining tone). Every Latin letter, not only Vietnamese.
    pub fn to_nfc(s: &str) -> String {
        crate::tb_unicode::to_nfc(s)
    }

    /// The number of visible characters (grapheme clusters): "ệ" is one whether it is stored
    /// precomposed or as e + two marks, and so is "👍🏽".
    pub fn glen(s: &str) -> usize {
        // ASCII (the common case) needs no table: one char each, a CRLF counting once.
        if s.is_ascii() { s.len() - s.matches("\r\n").count() } else { crate::tb_unicode::grapheme_count(s) }
    }

    /// The visible characters of the text in reverse order, each kept whole: reversing the code
    /// points of a decomposed "Việt 👍🏽" would move the accents and the skin tone onto other
    /// characters; this gives "👍🏽 tệiV".
    pub fn reverse_graphemes(s: &str) -> String {
        let spans: Vec<std::ops::Range<usize>> = crate::tb_unicode::graphemes(s).collect();
        let mut out = String::with_capacity(s.len());
        for r in spans.into_iter().rev() {
            out.push_str(&s[r]);
        }
        out
    }

    /// Where the tone mark of a syllable ending in "oa", "oe" or "uy" sits: on the first vowel
    /// in the old style ("hòa, khỏe, thủy"), on the second in the new style ("hoà, khoẻ, thuỷ").
    /// Syllables with a final consonant ("hoàn") and "qu" + y ("quý") are the same in both
    /// styles and stay as they are. The text comes back in NFC.
    pub fn tone_style(s: &str, new: bool) -> String {
        let cs: Vec<char> = to_nfc(s).chars().collect();
        let mut out: Vec<char> = Vec::with_capacity(cs.len());
        let mut i = 0;
        while i < cs.len() {
            if !cs[i].is_alphabetic() {
                out.push(cs[i]);
                i += 1;
                continue;
            }
            let start = i;
            while i < cs.len() && cs[i].is_alphabetic() {
                i += 1;
            }
            let mut w: Vec<char> = cs[start..i].to_vec();
            move_tone(&mut w, new);
            out.extend(w);
        }
        out.into_iter().collect()
    }

    /// `tone_style` for one word.
    fn move_tone(w: &mut [char], new: bool) {
        let n = w.len();
        if n < 2 {
            return;
        }
        let (Some((ba, None, ta)), Some((bb, None, tb))) = (split_vowel(w[n - 2]), split_vowel(w[n - 1])) else { return };
        let pair = (ba.to_ascii_lowercase(), bb.to_ascii_lowercase());
        if !matches!(pair, ('o', 'a') | ('o', 'e') | ('u', 'y')) {
            return;
        }
        // The vowel cluster must be exactly the pair, and in "quy" the u belongs to the q.
        if let Some(&before) = n.checked_sub(3).and_then(|k| w.get(k)) {
            if split_vowel(before).is_some() || (pair.1 == 'y' && matches!(before, 'q' | 'Q')) {
                return;
            }
        }
        let (ta, tb) = match (ta, tb, new) {
            (Some(t), None, true) => (None, Some(t)),
            (None, Some(t), false) => (Some(t), None),
            _ => return,
        };
        if let (Some(a), Some(b)) = (join_vowel(ba, None, ta), join_vowel(bb, None, tb)) {
            w[n - 2] = a;
            w[n - 1] = b;
        }
    }

    /// Accented Latin letters of other languages, folded to ASCII by `remove_accents`.
    const FOLD: &[(&str, &str)] = &[
        ("äåāą", "a"),
        ("ÄÅĀĄ", "A"),
        ("çćč", "c"),
        ("ÇĆČ", "C"),
        ("ëēęě", "e"),
        ("ËĒĘĚ", "E"),
        ("îïī", "i"),
        ("ÎÏĪ", "I"),
        ("ñńň", "n"),
        ("ÑŃŇ", "N"),
        ("öøō", "o"),
        ("ÖØŌ", "O"),
        ("ûüūů", "u"),
        ("ÛÜŪŮ", "U"),
        ("ÿ", "y"),
        ("Ÿ", "Y"),
        ("śš", "s"),
        ("ŚŠ", "S"),
        ("źżž", "z"),
        ("ŹŻŽ", "Z"),
        ("ł", "l"),
        ("Ł", "L"),
        ("ß", "ss"),
        ("æ", "ae"),
        ("Æ", "AE"),
        ("œ", "oe"),
        ("Œ", "OE"),
    ];

    /// "Tiếng Việt, Đà Nẵng" → "Tieng Viet, Da Nang".
    pub fn remove_accents(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in to_nfd(s).chars() {
            match c {
                'đ' => out.push('d'),
                'Đ' => out.push('D'),
                c if is_mark(c) => {}
                c if c.is_ascii() => out.push(c),
                c => match FOLD.iter().find(|(from, _)| from.contains(c)) {
                    Some((_, to)) => out.push_str(to),
                    None => out.push(c),
                },
            }
        }
        out
    }

    /// "Xin chào thế giới!" → "xin-chao-the-gioi", line by line.
    pub fn slugify(s: &str) -> String {
        map_lines(s, slug_line)
    }

    pub fn slug_line(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in remove_accents(s).chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
        while out.ends_with('-') {
            out.pop();
        }
        out
    }

    /// TCVN3 (ABC, the ".Vn" fonts) as its bytes read in Latin-1, and the Unicode of each.
    const TCVN3: &[(char, char)] = &[
        ('\u{B5}', 'à'), ('\u{B6}', 'ả'), ('\u{B7}', 'ã'), ('\u{B8}', 'á'), ('\u{B9}', 'ạ'),
        ('\u{A8}', 'ă'), ('\u{BB}', 'ằ'), ('\u{BC}', 'ẳ'), ('\u{BD}', 'ẵ'), ('\u{BE}', 'ắ'), ('\u{C6}', 'ặ'),
        ('\u{A9}', 'â'), ('\u{C7}', 'ầ'), ('\u{C8}', 'ẩ'), ('\u{C9}', 'ẫ'), ('\u{CA}', 'ấ'), ('\u{CB}', 'ậ'),
        ('\u{AE}', 'đ'),
        ('\u{CC}', 'è'), ('\u{CE}', 'ẻ'), ('\u{CF}', 'ẽ'), ('\u{D0}', 'é'), ('\u{D1}', 'ẹ'),
        ('\u{AA}', 'ê'), ('\u{D2}', 'ề'), ('\u{D3}', 'ể'), ('\u{D4}', 'ễ'), ('\u{D5}', 'ế'), ('\u{D6}', 'ệ'),
        ('\u{D7}', 'ì'), ('\u{D8}', 'ỉ'), ('\u{DC}', 'ĩ'), ('\u{DD}', 'í'), ('\u{DE}', 'ị'),
        ('\u{DF}', 'ò'), ('\u{E1}', 'ỏ'), ('\u{E2}', 'õ'), ('\u{E3}', 'ó'), ('\u{E4}', 'ọ'),
        ('\u{AB}', 'ô'), ('\u{E5}', 'ồ'), ('\u{E6}', 'ổ'), ('\u{E7}', 'ỗ'), ('\u{E8}', 'ố'), ('\u{E9}', 'ộ'),
        ('\u{AC}', 'ơ'), ('\u{EA}', 'ờ'), ('\u{EB}', 'ở'), ('\u{EC}', 'ỡ'), ('\u{ED}', 'ớ'), ('\u{EE}', 'ợ'),
        ('\u{EF}', 'ù'), ('\u{F1}', 'ủ'), ('\u{F2}', 'ũ'), ('\u{F3}', 'ú'), ('\u{F4}', 'ụ'),
        ('\u{AD}', 'ư'), ('\u{F5}', 'ừ'), ('\u{F6}', 'ử'), ('\u{F7}', 'ữ'), ('\u{F8}', 'ứ'), ('\u{F9}', 'ự'),
        ('\u{FA}', 'ỳ'), ('\u{FB}', 'ỷ'), ('\u{FC}', 'ỹ'), ('\u{FD}', 'ý'), ('\u{FE}', 'ỵ'),
        ('\u{A1}', 'Ă'), ('\u{A2}', 'Â'), ('\u{A3}', 'Ê'), ('\u{A4}', 'Ô'), ('\u{A5}', 'Ơ'), ('\u{A6}', 'Ư'), ('\u{A7}', 'Đ'),
    ];

    /// Text typed in a TCVN3 (ABC) font and pasted as Latin-1: "TiÕng ViÖt" → "Tiếng Việt".
    pub fn tcvn3_to_unicode(s: &str) -> String {
        s.chars().map(|c| TCVN3.iter().find(|x| x.0 == c).map_or(c, |x| x.1)).collect()
    }

    /// VNI-Windows: the second byte after a vowel, read in Latin-1, as (modifier, tone).
    fn vni_mark(c: char) -> Option<(Option<char>, Option<char>)> {
        let lower = c.to_lowercase().next().unwrap_or(c);
        Some(match lower {
            'ù' => (None, Some(ACUTE)),
            'ø' => (None, Some(GRAVE)),
            'û' => (None, Some(HOOK)),
            'õ' => (None, Some(TILDE)),
            'ï' => (None, Some(DOT)),
            'â' => (Some(CIRC), None),
            'á' => (Some(CIRC), Some(ACUTE)),
            'à' => (Some(CIRC), Some(GRAVE)),
            'å' => (Some(CIRC), Some(HOOK)),
            'ã' => (Some(CIRC), Some(TILDE)),
            'ä' => (Some(CIRC), Some(DOT)),
            'ê' => (Some(BREVE), None),
            'é' => (Some(BREVE), Some(ACUTE)),
            'è' => (Some(BREVE), Some(GRAVE)),
            'ú' => (Some(BREVE), Some(HOOK)),
            'ü' => (Some(BREVE), Some(TILDE)),
            'ë' => (Some(BREVE), Some(DOT)),
            _ => return None,
        })
    }

    /// A VNI-Windows vowel byte as (plain letter, modifier): "ô" is ơ and "ö" is ư.
    fn vni_base(c: char) -> Option<(char, Option<char>)> {
        match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'A' | 'E' | 'I' | 'O' | 'U' | 'Y' => Some((c, None)),
            'ô' => Some(('o', Some(HORN))),
            'Ô' => Some(('O', Some(HORN))),
            'ö' => Some(('u', Some(HORN))),
            'Ö' => Some(('U', Some(HORN))),
            _ => None,
        }
    }

    /// Text typed in a VNI-Windows font and pasted as Latin-1: "Tieáng Vieät" → "Tiếng Việt".
    pub fn vni_to_unicode(s: &str) -> String {
        let cs: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        while i < cs.len() {
            let c = cs[i];
            if let (Some((b, m0)), Some(next)) = (vni_base(c), cs.get(i + 1)) {
                if let Some((m1, tone)) = vni_mark(*next) {
                    let m = match (m0, m1) {
                        (Some(_), Some(_)) => None,
                        (a, b2) => Some(a.or(b2)),
                    };
                    if let Some(v) = m.and_then(|m| join_vowel(b, m, tone)) {
                        out.push(v);
                        i += 2;
                        continue;
                    }
                }
            }
            out.push(match c {
                'ô' => 'ơ',
                'Ô' => 'Ơ',
                'ö' => 'ư',
                'Ö' => 'Ư',
                'ñ' => 'đ',
                'Ñ' => 'Đ',
                'æ' => 'ỉ',
                'Æ' => 'Ỉ',
                'ó' => 'ĩ',
                'Ó' => 'Ĩ',
                'ò' => 'ị',
                'Ò' => 'Ị',
                'î' => 'ỵ',
                'Î' => 'Ỵ',
                c => c,
            });
            i += 1;
        }
        out
    }

    // ---------- collation and sorting ----------

    /// A Vietnamese-aware sort key: letters in alphabet order (a < ă < â < b, d < đ, o < ô < ơ),
    /// case and tones only breaking ties.
    fn coll_key(s: &str) -> (Vec<u32>, Vec<u32>) {
        // Decomposed letters (a list copied from macOS) sort as the precomposed ones: their marks
        // used to count as letters after "z".
        let nfc = if s.chars().any(is_mark) { std::borrow::Cow::Owned(to_nfc(s)) } else { std::borrow::Cow::Borrowed(s) };
        let s: &str = &nfc;
        let mut prim = Vec::with_capacity(s.len());
        let mut sec = Vec::with_capacity(s.len());
        for c in s.chars() {
            let lower = c.to_lowercase().next().unwrap_or(c);
            let (w, tone) = if lower == 'đ' {
                ('d' as u32 * 4 + 1, 0)
            } else if let Some((b, m, t)) = split_vowel(lower) {
                let mr = match m {
                    Some(BREVE) => 1,
                    Some(CIRC) => 2,
                    Some(HORN) => 3,
                    _ => 0,
                };
                (b as u32 * 4 + mr, t.map_or(0, |t| TONES.iter().position(|&x| x == t).unwrap_or(0) as u32 + 1))
            } else if lower.is_ascii() {
                // Same key as the fold below gives, without a string per char: sorting a list
                // of plain lines allocated twice per char per comparison.
                (lower as u32 * 4, 0)
            } else {
                let folded = remove_accents(&lower.to_string());
                let f = folded.chars().next().unwrap_or(lower);
                (f as u32 * 4, if f == lower { 0 } else { 9 })
            };
            prim.push(w);
            sec.push(tone * 2 + u32::from(c.is_uppercase()));
        }
        (prim, sec)
    }

    pub fn coll_cmp(a: &str, b: &str) -> Ordering {
        let (pa, sa) = coll_key(a);
        let (pb, sb) = coll_key(b);
        pa.cmp(&pb).then_with(|| sa.cmp(&sb)).then_with(|| a.cmp(b))
    }

    /// Sorts in `coll_cmp` order, each line's key made once: comparing with `coll_cmp` rebuilt
    /// both keys on every comparison and froze the page on a few thousand lines.
    pub fn sort_coll(v: &mut [String]) {
        v.sort_by_cached_key(|l| {
            let (p, s) = coll_key(l);
            (p, s, l.clone())
        });
    }

    /// Natural order: digit runs compare as numbers ("file2" < "file10").
    pub fn natural_cmp(a: &str, b: &str) -> Ordering {
        let ca = chunks(a);
        let cb = chunks(b);
        for (x, y) in ca.iter().zip(cb.iter()) {
            let o = match (x, y) {
                (Chunk::Num(x), Chunk::Num(y)) => {
                    let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                    tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty)).then_with(|| x.len().cmp(&y.len()))
                }
                (Chunk::Num(_), Chunk::Text(_)) => Ordering::Less,
                (Chunk::Text(_), Chunk::Num(_)) => Ordering::Greater,
                (Chunk::Text(x), Chunk::Text(y)) => {
                    let (px, _) = coll_key(x);
                    let (py, _) = coll_key(y);
                    px.cmp(&py)
                }
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        ca.len().cmp(&cb.len()).then_with(|| coll_cmp(a, b))
    }

    enum Chunk<'a> {
        Num(&'a str),
        Text(&'a str),
    }

    fn chunks(s: &str) -> Vec<Chunk<'_>> {
        let mut v = Vec::new();
        let mut start = 0;
        let mut digit: Option<bool> = None;
        for (i, c) in s.char_indices() {
            let d = c.is_ascii_digit();
            if digit.is_some_and(|x| x != d) {
                let part = &s[start..i];
                v.push(if digit == Some(true) { Chunk::Num(part) } else { Chunk::Text(part) });
                start = i;
            }
            digit = Some(d);
        }
        if start < s.len() {
            let part = &s[start..];
            v.push(if digit == Some(true) { Chunk::Num(part) } else { Chunk::Text(part) });
        }
        v
    }

    // ---------- line tools ----------

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
    pub enum Lines {
        SortAz,
        SortZa,
        Natural,
        ByLength,
        Reverse,
        Dedupe,
        RemoveEmpty,
        Trim,
        Affix,
        Number,
        Shuffle,
        /// Only the lines that occur exactly once.
        Unique,
        /// Each distinct line once, with how many times it occurs, most frequent first.
        CountDup,
        /// Word wrap at `LineOpts::width` columns.
        Wrap,
        /// Runs of spaces and tabs inside a line become one space; the ends are trimmed.
        Squeeze,
        /// The characters of each line in reverse order, accents and emoji kept whole.
        ReverseText,
    }

    /// The lines of a text, without their line breaks; whether it ended with a line break; and
    /// the line break it uses.
    fn lines_of(s: &str) -> (Vec<&str>, bool, &'static str) {
        let end = s.ends_with('\n');
        (s.lines().collect(), end, eol_of(s))
    }

    /// The line break of a text: `\r\n` when its first line break is one (Windows), else `\n`.
    pub fn eol_of(s: &str) -> &'static str {
        match s.find('\n') {
            Some(i) if i > 0 && s.as_bytes()[i - 1] == b'\r' => "\r\n",
            _ => "\n",
        }
    }

    fn join(lines: Vec<String>, end: bool, eol: &str) -> String {
        let mut out = lines.join(eol);
        if end && !out.is_empty() {
            out.push_str(eol);
        }
        out
    }

    pub struct LineOpts<'a> {
        pub prefix: &'a str,
        pub suffix: &'a str,
        pub start: i64,
        pub seed: u64,
        /// Dedupe, Unique and CountDup compare lines ignoring case and the spaces around them.
        pub loose: bool,
        /// The wrap width in characters (at least 1).
        pub width: usize,
        /// The numbering format (see `number_lines`).
        pub num_fmt: &'a str,
        pub num_zero: bool,
        pub num_skip_empty: bool,
    }

    /// The key two lines are compared by when looking for duplicates. Loose keys also see a
    /// precomposed (NFC) and a decomposed (NFD) spelling as one: a list copied from macOS or a
    /// file name and the same list typed on Windows look alike but differ code point by code
    /// point.
    fn dup_key(l: &str, loose: bool) -> String {
        if !loose {
            return l.to_string();
        }
        let k = l.trim();
        if k.is_ascii() { k.to_lowercase() } else { to_nfc(k).to_lowercase() }
    }

    /// A word as a counting key: lower case, and precomposed when it has accents.
    fn word_key(w: &str) -> String {
        if w.is_ascii() { w.to_lowercase() } else { to_nfc(w).to_lowercase() }
    }

    /// Word-wraps one line at `width` visible characters: breaks at spaces (not at no-break
    /// spaces), cuts words longer than the width between whole characters (a decomposed "ệ" or
    /// an emoji is never split across lines), keeps the line's leading indentation on every piece.
    pub fn wrap_line(line: &str, width: usize) -> Vec<String> {
        let width = width.max(1);
        let body = line.trim_start();
        let indent: String = line[..line.len() - body.len()].to_string();
        let room = width.saturating_sub(glen(&indent)).max(1);
        if glen(body) <= room {
            return vec![line.trim_end().to_string()];
        }
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut cur_n = 0;
        let breakable = |c: char| c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}');
        for word in body.split(breakable).filter(|w| !w.is_empty()) {
            let mut w = word;
            let mut wn = glen(w);
            // A word longer than the room is cut into pieces of `room` visible characters.
            while wn > room {
                if cur_n > 0 {
                    out.push(std::mem::take(&mut cur));
                    cur_n = 0;
                }
                let cut = crate::tb_unicode::graphemes(w).nth(room - 1).map_or(w.len(), |r| r.end);
                out.push(w[..cut].to_string());
                w = &w[cut..];
                wn -= room;
            }
            if w.is_empty() {
                continue;
            }
            let need = if cur_n == 0 { wn } else { cur_n + 1 + wn };
            if need > room {
                out.push(std::mem::take(&mut cur));
                cur_n = 0;
            }
            if cur_n > 0 {
                cur.push(' ');
                cur_n += 1;
            }
            cur.push_str(w);
            cur_n += wn;
        }
        if cur_n > 0 {
            out.push(cur);
        }
        out.into_iter().map(|l| format!("{indent}{l}")).collect()
    }

    pub fn line_tool(s: &str, op: Lines, o: &LineOpts) -> String {
        let (lines, end, eol) = lines_of(s);
        let mut v: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        match op {
            Lines::Unique => {
                let mut n: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                for l in &v {
                    *n.entry(dup_key(l, o.loose)).or_default() += 1;
                }
                v.retain(|l| n.get(&dup_key(l, o.loose)) == Some(&1));
            }
            Lines::CountDup => {
                // First spelling of each line, its count, and where it first appeared.
                let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                let mut rows: Vec<(String, usize)> = Vec::new();
                for l in &v {
                    match seen.get(&dup_key(l, o.loose)) {
                        Some(&i) => rows[i].1 += 1,
                        None => {
                            seen.insert(dup_key(l, o.loose), rows.len());
                            rows.push((l.clone(), 1));
                        }
                    }
                }
                rows.sort_by(|a, b| b.1.cmp(&a.1));
                let width = rows.first().map_or(1, |r| r.1.to_string().len());
                v = rows.into_iter().map(|(l, n)| format!("{n:>width$}\t{l}")).collect();
            }
            Lines::Wrap => v = v.iter().flat_map(|l| wrap_line(l, o.width)).collect(),
            Lines::SortAz => sort_coll(&mut v),
            // Equal keys are equal lines, so reversing the A → Z order is the Z → A order.
            Lines::SortZa => {
                sort_coll(&mut v);
                v.reverse();
            }
            Lines::Natural => v.sort_by(|a, b| natural_cmp(a, b)),
            // By visible characters: a decomposed "Việt" is as long as a precomposed one.
            Lines::ByLength => v.sort_by_cached_key(|l| {
                let (p, s) = coll_key(l);
                (glen(l), p, s, l.clone())
            }),
            Lines::ReverseText => v = v.iter().map(|l| reverse_graphemes(l)).collect(),
            Lines::Reverse => v.reverse(),
            Lines::Dedupe => {
                let mut seen = std::collections::HashSet::new();
                v.retain(|l| seen.insert(dup_key(l, o.loose)));
            }
            Lines::RemoveEmpty => v.retain(|l| !l.trim().is_empty()),
            Lines::Trim => v = v.iter().map(|l| l.trim().to_string()).collect(),
            Lines::Squeeze => v = v.iter().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect(),
            Lines::Affix => v = v.iter().map(|l| format!("{}{l}{}", o.prefix, o.suffix)).collect(),
            Lines::Number => v = number_lines(&v, o.start, o.num_fmt, o.num_zero, o.num_skip_empty),
            Lines::Shuffle => shuffle(&mut v, o.seed),
        }
        join(v, end, eol)
    }

    /// A small xorshift64* generator: enough for shuffling and lorem ipsum, and repeatable.
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Self {
            Rng(seed ^ 0x9E37_79B9_7F4A_7C15 | 1)
        }
        pub fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        /// A number in 0..n (n > 0).
        pub fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Fisher–Yates with a fixed seed: the same seed gives the same order.
    pub fn shuffle<T>(v: &mut [T], seed: u64) {
        let mut r = Rng::new(seed);
        for i in (1..v.len()).rev() {
            let j = r.below(i + 1);
            v.swap(i, j);
        }
    }

    // ---------- counts ----------

    #[derive(Default, Clone, Copy, PartialEq, Debug)]
    pub struct Stats {
        pub chars: usize,
        /// Visible characters (grapheme clusters): fewer than `chars` for decomposed accents and
        /// emoji sequences.
        pub graphemes: usize,
        pub chars_no_space: usize,
        pub words: usize,
        pub lines: usize,
        pub paragraphs: usize,
        pub sentences: usize,
        pub bytes: usize,
        /// Reading time at 200 words a minute, in seconds.
        pub reading_secs: u64,
        /// Speaking time at 130 words a minute, in seconds.
        pub speaking_secs: u64,
    }

    pub fn stats(s: &str) -> Stats {
        let words = s.split_whitespace().filter(|w| w.chars().any(|c| c.is_alphanumeric())).count();
        let mut paragraphs = 0;
        let mut in_para = false;
        for l in s.lines() {
            if l.trim().is_empty() {
                in_para = false;
            } else if !in_para {
                in_para = true;
                paragraphs += 1;
            }
        }
        let mut sentences = 0;
        let mut open = false;
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if ends_sentence(c, it.peek().copied()) {
                if open {
                    sentences += 1;
                }
                open = false;
            } else if c.is_alphanumeric() {
                open = true;
            }
        }
        if open {
            sentences += 1;
        }
        Stats {
            chars: s.chars().count(),
            graphemes: glen(s),
            chars_no_space: s.chars().filter(|c| !c.is_whitespace()).count(),
            words,
            lines: if s.is_empty() { 0 } else { s.lines().count().max(1) },
            paragraphs,
            sentences,
            bytes: s.len(),
            reading_secs: (words as u64 * 60).div_ceil(200),
            speaking_secs: (words as u64 * 60).div_ceil(130),
        }
    }

    /// The text of a file: UTF-8 (a BOM dropped) or UTF-16 with a BOM; other bytes are read as
    /// UTF-8 with the invalid ones replaced (true when that happened).
    pub fn decode_text(b: &[u8]) -> (String, bool) {
        if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            return decode_text(rest);
        }
        let utf16 = |rest: &[u8], le: bool| -> (String, bool) {
            let units: Vec<u16> = rest.chunks(2).map(|c| if c.len() == 2 { if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) } } else { 0xFFFD }).collect();
            let lossy = rest.len() % 2 == 1 || char::decode_utf16(units.iter().copied()).any(|r| r.is_err());
            (char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect(), lossy)
        };
        if let Some(rest) = b.strip_prefix(&[0xFF, 0xFE]) {
            return utf16(rest, true);
        }
        if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
            return utf16(rest, false);
        }
        match std::str::from_utf8(b) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (String::from_utf8_lossy(b).into_owned(), true),
        }
    }

    /// "45 giây", "3 phút", "1 phút 20 giây".
    pub fn duration_vi(secs: u64) -> String {
        match (secs / 60, secs % 60) {
            (0, s) => format!("{s} giây"),
            (m, 0) => format!("{m} phút"),
            (m, s) => format!("{m} phút {s} giây"),
        }
    }

    // ---------- find & replace ----------

    pub struct Find<'a> {
        pub find: &'a str,
        pub replace: &'a str,
        pub regex: bool,
        pub ignore_case: bool,
        pub whole_word: bool,
    }

    /// What one run of the find tool gives.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct Scan {
        pub text: String,
        /// The matches, and the lines they start on.
        pub matches: usize,
        pub lines: usize,
        /// The lines left by the two line filters.
        pub kept: usize,
        /// The byte ranges of the first `MARK_MAX` non-empty matches, to mark them in the input.
        pub marks: Vec<std::ops::Range<usize>>,
    }

    /// Only so many matches are marked in the input.
    pub const MARK_MAX: usize = 2000;

    impl Scan {
        fn mark(&mut self, r: std::ops::Range<usize>) {
            if !r.is_empty() && self.marks.len() < MARK_MAX {
                self.marks.push(r);
            }
        }
    }

    /// The find tool: the output, the counts and the marks from ONE pass of the pattern, which can
    /// be slow on a long text. A replacement may use $1 / ${name} and \n, \t, \r, \\ in regex
    /// mode and is taken literally in plain mode. The line filters look at each line by itself.
    pub fn find_scan(s: &str, f: &Find, mode: FindMode) -> Result<Scan, String> {
        let mut out = Scan::default();
        if f.find.is_empty() {
            if mode != FindMode::Extract {
                out.text = s.to_string();
                out.kept = s.lines().count();
            }
            return Ok(out);
        }
        let re = find_regex(f)?;
        match mode {
            FindMode::KeepLines | FindMode::DropLines => {
                let mut at = 0;
                let mut kept: Vec<String> = Vec::new();
                for piece in s.split_inclusive('\n') {
                    let (body, _) = split_eol(piece);
                    let before = out.matches;
                    for m in re.find_iter(body) {
                        out.matches += 1;
                        out.mark(at + m.start()..at + m.end());
                    }
                    let hit = out.matches > before;
                    out.lines += usize::from(hit);
                    if hit == (mode == FindMode::KeepLines) {
                        kept.push(body.to_string());
                    }
                    at += piece.len();
                }
                out.kept = kept.len();
                out.text = join(kept, s.ends_with('\n'), eol_of(s));
            }
            FindMode::Replace | FindMode::Extract => {
                let extract = mode == FindMode::Extract;
                let template = if f.regex { unescape_replacement(f.replace) } else { f.replace.to_string() };
                let eol = eol_of(s);
                // The end of the last match copied, how far line breaks are counted, and the line.
                let (mut end, mut scanned, mut line, mut last) = (0usize, 0usize, 0usize, None);
                let mut visit = |out: &mut Scan, m: regex::Match| {
                    out.matches += 1;
                    line += s.as_bytes()[scanned..m.start()].iter().filter(|&&b| b == b'\n').count();
                    scanned = m.start();
                    if last != Some(line) {
                        out.lines += 1;
                        last = Some(line);
                    }
                    out.mark(m.range());
                };
                if extract {
                    for m in re.find_iter(s).filter(|m| !m.is_empty()) {
                        if out.matches > 0 {
                            out.text.push_str(eol);
                        }
                        out.text.push_str(m.as_str());
                        visit(&mut out, m);
                    }
                } else if f.regex {
                    for c in re.captures_iter(s) {
                        let Some(m) = c.get(0) else { continue };
                        out.text.push_str(&s[end..m.start()]);
                        c.expand(&template, &mut out.text);
                        end = m.end();
                        visit(&mut out, m);
                    }
                    out.text.push_str(&s[end..]);
                } else {
                    for m in re.find_iter(s) {
                        out.text.push_str(&s[end..m.start()]);
                        out.text.push_str(&template);
                        end = m.end();
                        visit(&mut out, m);
                    }
                    out.text.push_str(&s[end..]);
                }
            }
        }
        Ok(out)
    }

    /// References in a regex replacement to groups the pattern does not have: "$2_$1" reads a group
    /// named "2_" and silently drops its text.
    pub fn replacement_warnings(f: &Find) -> Vec<String> {
        if !f.regex || f.find.is_empty() || !f.replace.contains('$') {
            return Vec::new();
        }
        let Ok(re) = find_regex(f) else { return Vec::new() };
        let names: Vec<Option<String>> = re.capture_names().skip(1).map(|n| n.map(str::to_string)).collect();
        crate::tb_regex::engine::template_warnings(&unescape_replacement(f.replace), names.len(), &names)
    }

    #[cfg(test)]
    pub fn find_replace(s: &str, f: &Find) -> Result<(String, usize), String> {
        find_scan(s, f, FindMode::Replace).map(|r| (r.text, r.matches))
    }

    #[cfg(test)]
    fn extract_matches(s: &str, f: &Find) -> Result<(String, usize), String> {
        find_scan(s, f, FindMode::Extract).map(|r| (r.text, r.matches))
    }

    #[cfg(test)]
    fn match_counts(s: &str, f: &Find) -> Result<(usize, usize), String> {
        find_scan(s, f, FindMode::Replace).map(|r| (r.matches, r.lines))
    }

    #[cfg(test)]
    fn filter_lines(s: &str, f: &Find, keep: bool) -> Result<(String, usize), String> {
        find_scan(s, f, if keep { FindMode::KeepLines } else { FindMode::DropLines }).map(|r| (r.text, r.kept))
    }

    /// The escapes of a regex replacement: the one-line box has no other way to give a line break
    /// or a tab. Any other backslash stays.
    fn unescape_replacement(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            let e = match (c, it.peek()) {
                ('\\', Some('n')) => '\n',
                ('\\', Some('t')) => '\t',
                ('\\', Some('r')) => '\r',
                ('\\', Some('\\')) => '\\',
                _ => {
                    out.push(c);
                    continue;
                }
            };
            out.push(e);
            it.next();
        }
        out
    }

    fn find_regex(f: &Find) -> Result<regex::Regex, String> {
        let mut pat = if f.regex { f.find.to_string() } else { regex::escape(f.find) };
        if f.whole_word {
            // Half boundaries: no word character just outside the match. "\b" also asked for one just
            // inside, so "C++" or "$100" was never found.
            pat = format!(r"\b{{start-half}}(?:{pat})\b{{end-half}}");
        }
        // crlf: "$" also matches before the "\r\n" of a Windows file (it matched on its last line only).
        regex::RegexBuilder::new(&pat).case_insensitive(f.ignore_case).multi_line(true).crlf(true).size_limit(1 << 23).build().map_err(|e| e.to_string())
    }

    /// What the find tool does with the matches.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum FindMode {
        #[default]
        Replace,
        /// Keep only the lines with a match (like grep).
        KeepLines,
        /// Drop the lines with a match (like grep -v).
        DropLines,
        /// Every match on a line of its own (like grep -o): pull the e-mails or links out of a text.
        Extract,
    }

    /// Ready-made patterns for the find tool: (label, regex).
    pub const PRESETS: [(&str, &str); 6] = [
        ("Email", r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+"),
        ("URL", r#"\b(?:https?|ftp)://[^\s<>"'()]+[^\s<>"'().,;:!?]"#),
        ("Số", r"-?\d+(?:[.,]\d+)*"),
        ("IPv4", r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b"),
        ("SĐT", r"(?:\+84|\b0)(?:[ .-]?\d){9}\b"),
        ("Ngày", r"\b(?:\d{1,2}[/.-]\d{1,2}[/.-]\d{4}|\d{4}-\d{2}-\d{2})\b"),
    ];

    /// The lines of `s`, each once in first-seen order, and how many are left.
    pub fn unique_lines(s: &str) -> (String, usize) {
        let mut seen = std::collections::HashSet::new();
        let v: Vec<&str> = s.lines().filter(|l| seen.insert(*l)).collect();
        (v.join(eol_of(s)), v.len())
    }

    // ---------- more counts ----------

    /// The most frequent words (lower-cased, at least two letters), most frequent first; ties in
    /// alphabetical order.
    pub fn top_words(s: &str, n: usize) -> Vec<(String, usize)> {
        let mut m: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for w in s.split(|c: char| !(c.is_alphanumeric() || is_mark(c) || c == '\'' || c == '’')) {
            let w = w.trim_matches(|c| c == '\'' || c == '’');
            if w.chars().count() >= 2 && w.chars().any(char::is_alphabetic) {
                // NFC and NFD spellings of a word count as the same word.
                *m.entry(word_key(w)).or_default() += 1;
            }
        }
        let mut v: Vec<(String, usize)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| coll_cmp(&a.0, &b.0)));
        v.truncate(n);
        v
    }

    /// The longest line: its 1-based number and its length in visible characters (0, 0 for no
    /// text).
    pub fn longest_line(s: &str) -> (usize, usize) {
        s.lines().enumerate().map(|(i, l)| (i + 1, glen(l))).fold((0, 0), |best, x| if x.1 > best.1 { x } else { best })
    }

    /// Distinct words (case and NFC / NFD ignored) and the average word length in visible
    /// characters. Combining marks belong to the word: trimming them as punctuation cut the
    /// accent off a decomposed "café", which then counted as "cafe".
    pub fn word_shape(s: &str) -> (usize, f64) {
        let words: Vec<&str> = s.split_whitespace().map(|w| w.trim_matches(|c: char| !(c.is_alphanumeric() || is_mark(c)))).filter(|w| w.chars().any(char::is_alphanumeric)).collect();
        let distinct: std::collections::HashSet<String> = words.iter().map(|w| word_key(w)).collect();
        let avg = if words.is_empty() { 0.0 } else { words.iter().map(|w| glen(w)).sum::<usize>() as f64 / words.len() as f64 };
        (distinct.len(), avg)
    }

    // ---------- numbering ----------

    /// "a", "b", … "z", "aa", "ab" (bijective base 26) for n ≥ 1.
    pub fn letters(n: i64) -> Option<String> {
        if n < 1 {
            return None;
        }
        let mut n = n;
        let mut out = Vec::new();
        while n > 0 {
            n -= 1;
            out.push((b'a' + (n % 26) as u8) as char);
            n /= 26;
        }
        Some(out.iter().rev().collect())
    }

    /// Lower-case Roman numerals for 1 to 3999.
    pub fn roman(n: i64) -> Option<String> {
        if !(1..=3999).contains(&n) {
            return None;
        }
        let table = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
        let mut n = n;
        let mut out = String::new();
        for (v, s) in table {
            while n >= v {
                out.push_str(s);
                n -= v;
            }
        }
        Some(out)
    }

    /// Numbers lines with a format: `{n}` the number (right-aligned, or zero-padded with `zero`),
    /// `{a}` / `{A}` a letter, `{i}` / `{I}` a Roman numeral, `{line}` the line (after the
    /// format when absent). Empty lines are left unnumbered with `skip_empty`.
    pub fn number_lines(lines: &[String], start: i64, fmt: &str, zero: bool, skip_empty: bool) -> Vec<String> {
        let fmt = if fmt.is_empty() { "{n}. " } else { fmt };
        let counted = if skip_empty { lines.iter().filter(|l| !l.trim().is_empty()).count() } else { lines.len() };
        let last = start.saturating_add(counted.saturating_sub(1) as i64);
        let width = start.to_string().len().max(last.to_string().len());
        let mut k = start;
        lines
            .iter()
            .map(|l| {
                if skip_empty && l.trim().is_empty() {
                    return l.clone();
                }
                let n = if zero && k >= 0 { format!("{k:0width$}") } else { format!("{k:>width$}") };
                let a = letters(k).unwrap_or_else(|| k.to_string());
                let i = roman(k).unwrap_or_else(|| k.to_string());
                let head = fmt.replace("{n}", &n).replace("{a}", &a).replace("{A}", &a.to_uppercase()).replace("{i}", &i).replace("{I}", &i.to_uppercase());
                k = k.saturating_add(1);
                if head.contains("{line}") { head.replace("{line}", l) } else { format!("{head}{l}") }
            })
            .collect()
    }

    // ---------- columns: CSV / TSV split and join ----------

    /// The separator of a table.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum Delim {
        /// Guessed from the first line.
        #[default]
        Auto,
        Comma,
        Tab,
        Semicolon,
        Pipe,
        /// Runs of spaces or tabs, without quoting.
        Spaces,
    }

    impl Delim {
        fn ch(self) -> char {
            match self {
                Delim::Tab => '\t',
                Delim::Semicolon => ';',
                Delim::Pipe => '|',
                Delim::Spaces => ' ',
                Delim::Auto | Delim::Comma => ',',
            }
        }
    }

    /// The separator of the first non-empty line: the most frequent of tab, comma, semicolon and
    /// pipe outside quotes; runs of spaces when there is none.
    pub fn sniff_delim(s: &str) -> Delim {
        let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        let mut n = [0usize; 4];
        let mut quoted = false;
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                '\t' if !quoted => n[0] += 1,
                ',' if !quoted => n[1] += 1,
                ';' if !quoted => n[2] += 1,
                '|' if !quoted => n[3] += 1,
                _ => {}
            }
        }
        let best = (0..4).fold(0, |b, i| if n[i] > n[b] { i } else { b });
        if n[best] == 0 {
            return if line.trim().contains(char::is_whitespace) { Delim::Spaces } else { Delim::Comma };
        }
        [Delim::Tab, Delim::Comma, Delim::Semicolon, Delim::Pipe][best]
    }

    /// Reads delimited text with RFC 4180 quoting ("a,b", "say ""hi""", line breaks inside
    /// quotes). Blank lines are skipped.
    pub fn parse_table(s: &str, d: Delim) -> Vec<Vec<String>> {
        let d = if d == Delim::Auto { sniff_delim(s) } else { d };
        if d == Delim::Pipe {
            if let Some(rows) = parse_markdown(s) {
                return rows;
            }
        }
        if d == Delim::Spaces {
            return s.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split_whitespace().map(str::to_string).collect()).collect();
        }
        let sep = d.ch();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut row: Vec<String> = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut it = s.chars().peekable();
        let end_row = |row: &mut Vec<String>, rows: &mut Vec<Vec<String>>| {
            let r = std::mem::take(row);
            if !(r.len() == 1 && r[0].trim().is_empty()) {
                rows.push(r);
            }
        };
        while let Some(c) = it.next() {
            if quoted {
                if c == '"' {
                    if it.peek() == Some(&'"') {
                        field.push('"');
                        it.next();
                    } else {
                        quoted = false;
                    }
                } else {
                    field.push(c);
                }
                continue;
            }
            match c {
                '"' if field.is_empty() => quoted = true,
                '\r' if it.peek() == Some(&'\n') => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    end_row(&mut row, &mut rows);
                }
                c if c == sep => row.push(std::mem::take(&mut field)),
                c => field.push(c),
            }
        }
        if !field.is_empty() || !row.is_empty() {
            row.push(field);
            end_row(&mut row, &mut rows);
        }
        rows
    }

    /// A Markdown table (its second line is "|---|:--:|"): the cells without the outer pipes, the
    /// line of dashes left out, "\|" read as a pipe. `None` for any other text.
    fn parse_markdown(s: &str) -> Option<Vec<Vec<String>>> {
        let cells = |l: &str| -> Vec<String> {
            let l = l.trim();
            let l = l.strip_prefix('|').unwrap_or(l);
            let mut out = Vec::new();
            let mut cur = String::new();
            let mut it = l.chars().peekable();
            while let Some(c) = it.next() {
                match c {
                    '\\' if it.peek() == Some(&'|') => {
                        cur.push('|');
                        it.next();
                    }
                    '|' => out.push(std::mem::take(&mut cur).trim().to_string()),
                    c => cur.push(c),
                }
            }
            // What follows the closing pipe is not a cell.
            if !cur.trim().is_empty() {
                out.push(cur.trim().to_string());
            }
            out
        };
        let mut lines = s.lines().filter(|l| !l.trim().is_empty());
        let (head, rule) = (lines.next()?, lines.next()?);
        let is_rule = |c: &String| c.contains('-') && c.trim_start_matches(':').trim_end_matches(':').chars().all(|x| x == '-');
        let marks = cells(rule);
        if !rule.contains('|') || marks.is_empty() || !marks.iter().all(is_rule) {
            return None;
        }
        Some(std::iter::once(head).chain(lines).map(cells).collect())
    }

    /// One field, quoted when it holds the separator, a quote or a line break.
    pub fn write_field(f: &str, sep: char) -> String {
        if f.contains(sep) || f.contains('"') || f.contains('\n') || f.contains('\r') {
            format!("\"{}\"", f.replace('"', "\"\""))
        } else {
            f.to_string()
        }
    }

    /// How a table is written out.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum TableOut {
        #[default]
        Csv,
        Tsv,
        Semicolon,
        Pipe,
        /// Columns padded with spaces to line up.
        Aligned,
        /// A Markdown table, the first row as the header.
        Markdown,
    }

    /// Short rows are filled up with empty cells in tables of at most this many cells: one line of
    /// 20,000 commas over 5,000 short lines asked for 100 million.
    const FILL_MAX: usize = 2_000_000;
    /// The widest a column is padded to, and about how many characters a padded table may hold.
    const PAD_MAX: usize = 200;
    const PAD_TOTAL: usize = 8_000_000;

    pub fn write_table(rows: &[Vec<String>], out: TableOut) -> String {
        let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
        let cell = |r: &Vec<String>, i: usize| r.get(i).cloned().unwrap_or_default();
        match out {
            TableOut::Csv | TableOut::Tsv | TableOut::Semicolon | TableOut::Pipe => {
                let sep = match out {
                    TableOut::Tsv => '\t',
                    TableOut::Semicolon => ';',
                    TableOut::Pipe => '|',
                    _ => ',',
                };
                rows.iter().map(|r| r.iter().map(|f| write_field(f, sep)).collect::<Vec<_>>().join(&sep.to_string())).collect::<Vec<_>>().join("\n")
            }
            TableOut::Aligned | TableOut::Markdown => {
                let md = out == TableOut::Markdown;
                let text = |r: &Vec<String>, i: usize| {
                    let c = cell(r, i).replace(['\r', '\n'], " ");
                    if md { c.replace('|', "\\|") } else { c }
                };
                // Padded by visible characters: `{:<w$}` pads by code points, so a decomposed
                // "Việt" or an emoji put the next column out of line.
                let least = if md { 3 } else { 0 };
                let mut widths: Vec<usize> = vec![least; ncols];
                let mut held = 0;
                for r in rows {
                    for (i, w) in widths.iter_mut().enumerate().take(r.len()) {
                        let n = glen(&text(r, i));
                        held += n;
                        *w = (*w).max(n);
                    }
                }
                // A longer cell runs over its column: every row was padded to the longest one, and
                // one 20 KB cell among 5,000 short rows made 100 MB of spaces.
                let mut cap = PAD_MAX;
                let total = widths.iter().map(|w| (*w).min(cap)).sum::<usize>().saturating_mul(rows.len());
                let budget = PAD_TOTAL.max(held.saturating_mul(8));
                if total > budget {
                    cap = (budget / (rows.len() * ncols).max(1)).clamp(3, PAD_MAX);
                }
                for w in &mut widths {
                    *w = (*w).min(cap);
                }
                let full = rows.len().saturating_mul(ncols) <= FILL_MAX;
                let line = |r: &Vec<String>| {
                    let cells: Vec<String> = (0..if full { ncols } else { r.len() })
                        .map(|i| {
                            let c = text(r, i);
                            let pad = widths[i].saturating_sub(glen(&c));
                            c + &" ".repeat(pad)
                        })
                        .collect();
                    if md { format!("| {} |", cells.join(" | ")) } else { cells.join("  ").trim_end().to_string() }
                };
                let mut out: Vec<String> = Vec::with_capacity(rows.len() + 1);
                for (k, r) in rows.iter().enumerate() {
                    out.push(line(r));
                    if md && k == 0 {
                        out.push(format!("|{}|", widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("|")));
                    }
                }
                out.join("\n")
            }
        }
    }

    /// Column numbers from 1: "1,3-5", "2-" (to the last), "" (all). 0-based indices, or the part
    /// that could not be read.
    pub fn parse_cols(spec: &str, ncols: usize) -> Result<Vec<usize>, String> {
        if spec.trim().is_empty() {
            return Ok((0..ncols).collect());
        }
        let num = |p: &str, whole: &str| -> Result<usize, String> { p.trim().parse::<usize>().ok().filter(|n| (1..=10_000).contains(n)).ok_or_else(|| whole.trim().to_string()) };
        let mut out = Vec::new();
        for part in spec.split(',').filter(|p| !p.trim().is_empty()) {
            match part.split_once('-') {
                Some((a, b)) => {
                    let a = if a.trim().is_empty() { 1 } else { num(a, part)? };
                    let b = if b.trim().is_empty() { ncols.max(a) } else { num(b, part)? };
                    if a > b {
                        return Err(part.trim().to_string());
                    }
                    // A range past the last column stops there: "1-9999" on a 3-column table
                    // used to make 9999 empty columns per row (and run out of memory on a big
                    // table). A single column past the end still gives an empty column.
                    let b = b.min(ncols.max(a));
                    out.extend(a - 1..b);
                }
                None => out.push(num(part, part)? - 1),
            }
        }
        Ok(out)
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum ColMode {
        /// Read a table and write it with another separator, keeping some columns.
        #[default]
        Convert,
        /// Every field on its own line.
        Split,
        /// All lines on one line.
        Join,
    }

    /// The quote put around each item when joining.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum Quote {
        #[default]
        None,
        Single,
        Double,
        Backtick,
    }

    pub struct ColOpts<'a> {
        pub mode: ColMode,
        pub from: Delim,
        pub to: TableOut,
        pub cols: &'a str,
        /// The join separator; `\t` and `\n` stand for a tab and a line break.
        pub sep: &'a str,
        pub quote: Quote,
        /// Wrap the joined list in parentheses (an SQL IN list).
        pub paren: bool,
        pub trim: bool,
        pub skip_empty: bool,
    }

    /// The output, and (rows, columns) for a table or (items, 0) for split and join; or the
    /// column spec part that could not be read.
    pub fn columns_tool(s: &str, o: &ColOpts) -> Result<(String, usize, usize), String> {
        let tidy = |f: String| if o.trim { f.trim().to_string() } else { f };
        match o.mode {
            ColMode::Convert => {
                let rows = parse_table(s, o.from);
                let ncols = rows.iter().map(Vec::len).max().unwrap_or(0);
                let pick = parse_cols(o.cols, ncols)?;
                let full = rows.len().saturating_mul(pick.len()) <= FILL_MAX;
                // In a huge table only the cells missing at the END are left out: without the ones
                // before, the later values moved to another column.
                let count = |r: &Vec<String>| if full { pick.len() } else { pick.iter().rposition(|&i| i < r.len()).map_or(0, |k| k + 1) };
                let rows: Vec<Vec<String>> = rows.into_iter().map(|r| pick[..count(&r)].iter().map(|&i| tidy(r.get(i).cloned().unwrap_or_default())).collect()).collect();
                Ok((write_table(&rows, o.to), rows.len(), pick.len()))
            }
            ColMode::Split => {
                let items: Vec<String> = parse_table(s, o.from).into_iter().flatten().map(tidy).filter(|f| !(o.skip_empty && f.is_empty())).collect();
                let n = items.len();
                Ok((items.join("\n"), n, 0))
            }
            ColMode::Join => {
                let items: Vec<String> = s.lines().map(|l| tidy(l.to_string())).filter(|l| !(o.skip_empty && l.trim().is_empty())).collect();
                let q = |x: &str| match o.quote {
                    Quote::None => x.to_string(),
                    Quote::Single => format!("'{}'", x.replace('\'', "''")),
                    Quote::Double => format!("\"{}\"", x.replace('"', "\"\"")),
                    Quote::Backtick => format!("`{}`", x.replace('`', "``")),
                };
                let sep = o.sep.replace("\\t", "\t").replace("\\n", "\n");
                let body = items.iter().map(|x| q(x)).collect::<Vec<_>>().join(&sep);
                let n = items.len();
                Ok((if o.paren { format!("({body})") } else { body }, n, 0))
            }
        }
    }

    // ---------- escape / unescape ----------

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum EscLang {
        /// The inside of a JSON string.
        #[default]
        Json,
        /// The inside of an SQL string literal ('…').
        Sql,
        /// A literal text inside a regular expression.
        Regex,
    }

    pub fn escape(s: &str, lang: EscLang) -> String {
        match lang {
            EscLang::Json => {
                let mut out = String::with_capacity(s.len() + 8);
                for c in s.chars() {
                    match c {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\n"),
                        '\r' => out.push_str("\\r"),
                        '\t' => out.push_str("\\t"),
                        '\u{8}' => out.push_str("\\b"),
                        '\u{c}' => out.push_str("\\f"),
                        c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
                        c => out.push(c),
                    }
                }
                out
            }
            EscLang::Sql => s.replace('\'', "''"),
            EscLang::Regex => regex::escape(s),
        }
    }

    /// The text an escaped string stands for; surrounding quotes are dropped. On error, the
    /// character position (from 1) and the sequence that is not valid.
    pub fn unescape(s: &str, lang: EscLang) -> Result<String, (usize, String)> {
        let strip = |s: &str, q: char| -> String {
            let t = s.trim();
            if t.len() >= 2 && t.starts_with(q) && t.ends_with(q) { t[1..t.len() - 1].to_string() } else { s.to_string() }
        };
        match lang {
            EscLang::Sql => Ok(strip(s, '\'').replace("''", "'")),
            EscLang::Regex => {
                let cs: Vec<char> = s.chars().collect();
                let mut out = String::with_capacity(s.len());
                let mut i = 0;
                while i < cs.len() {
                    if cs[i] == '\\' {
                        match cs.get(i + 1) {
                            None => return Err((i + 1, "\\".into())),
                            // \d, \w, \n … are classes or escapes of their own: kept.
                            Some(&n) if n.is_alphanumeric() => {
                                out.push('\\');
                                out.push(n);
                            }
                            Some(&n) => out.push(n),
                        }
                        i += 2;
                    } else {
                        out.push(cs[i]);
                        i += 1;
                    }
                }
                Ok(out)
            }
            EscLang::Json => {
                let body = strip(s, '"');
                let cs: Vec<char> = body.chars().collect();
                let mut out = String::with_capacity(body.len());
                let mut i = 0;
                let hex4 = |i: usize| -> Option<u32> {
                    let h: String = cs.get(i..i + 4)?.iter().collect();
                    if h.chars().all(|c| c.is_ascii_hexdigit()) { u32::from_str_radix(&h, 16).ok() } else { None }
                };
                while i < cs.len() {
                    if cs[i] != '\\' {
                        out.push(cs[i]);
                        i += 1;
                        continue;
                    }
                    let bad = |len: usize| (i + 1, cs[i..(i + len).min(cs.len())].iter().collect::<String>());
                    let Some(&e) = cs.get(i + 1) else { return Err(bad(1)) };
                    match e {
                        '"' | '\\' | '/' => out.push(e),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'u' => {
                            let hi = hex4(i + 2).ok_or_else(|| bad(6))?;
                            let mut used = 6;
                            let c = if (0xD800..0xDC00).contains(&hi) {
                                // A surrogate pair: the low half must follow.
                                let lo = (cs.get(i + 6) == Some(&'\\') && cs.get(i + 7) == Some(&'u')).then(|| hex4(i + 8)).flatten().filter(|lo| (0xDC00..0xE000).contains(lo)).ok_or_else(|| bad(6))?;
                                used = 12;
                                char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))
                            } else {
                                char::from_u32(hi)
                            };
                            out.push(c.ok_or_else(|| bad(6))?);
                            i += used;
                            continue;
                        }
                        _ => return Err(bad(2)),
                    }
                    i += 2;
                }
                Ok(out)
            }
        }
    }

    // ---------- compare two lists ----------

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
    pub enum CmpOut {
        #[default]
        OnlyA,
        OnlyB,
        Both,
        /// Everything, each item once.
        Union,
    }

    /// How many distinct items each side has and how they overlap.
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct CmpStats {
        pub a: usize,
        pub b: usize,
        pub only_a: usize,
        pub only_b: usize,
        pub both: usize,
    }

    /// Compares two lists of lines (blank lines ignored, each item once, first spelling kept):
    /// the chosen part in the order of A (then B), and the counts.
    pub fn compare_lists(a: &str, b: &str, loose: bool, out: CmpOut) -> (String, CmpStats) {
        let items = |s: &str| {
            let mut seen = std::collections::HashSet::new();
            s.lines().filter(|l| !l.trim().is_empty()).filter(|l| seen.insert(dup_key(l, loose))).map(str::to_string).collect::<Vec<String>>()
        };
        let (va, vb) = (items(a), items(b));
        let ka: std::collections::HashSet<String> = va.iter().map(|l| dup_key(l, loose)).collect();
        let kb: std::collections::HashSet<String> = vb.iter().map(|l| dup_key(l, loose)).collect();
        let only_a: Vec<&String> = va.iter().filter(|l| !kb.contains(&dup_key(l, loose))).collect();
        let only_b: Vec<&String> = vb.iter().filter(|l| !ka.contains(&dup_key(l, loose))).collect();
        let both: Vec<&String> = va.iter().filter(|l| kb.contains(&dup_key(l, loose))).collect();
        let st = CmpStats { a: va.len(), b: vb.len(), only_a: only_a.len(), only_b: only_b.len(), both: both.len() };
        let pick: Vec<&String> = match out {
            CmpOut::OnlyA => only_a,
            CmpOut::OnlyB => only_b,
            CmpOut::Both => both,
            CmpOut::Union => va.iter().chain(only_b).collect(),
        };
        (pick.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"), st)
    }

    // ---------- lorem ipsum ----------

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
    pub enum LoremLang {
        Latin,
        Vietnamese,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
    pub enum LoremUnit {
        Paragraphs,
        Sentences,
        Words,
    }

    const LATIN: &[&str] = &[
        "lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit", "sed", "do", "eiusmod", "tempor", "incididunt", "ut", "labore", "et", "dolore",
        "magna", "aliqua", "enim", "ad", "minim", "veniam", "quis", "nostrud", "exercitation", "ullamco", "laboris", "nisi", "aliquip", "ex", "ea", "commodo",
        "consequat", "duis", "aute", "irure", "in", "reprehenderit", "voluptate", "velit", "esse", "cillum", "fugiat", "nulla", "pariatur", "excepteur", "sint",
        "occaecat", "cupidatat", "non", "proident", "sunt", "culpa", "qui", "officia", "deserunt", "mollit", "anim", "id", "est", "laborum", "praesent", "viverra",
        "tellus", "mauris", "pretium", "faucibus", "integer", "vitae", "justo", "eget", "felis", "porta", "lacus", "vel", "augue", "laoreet", "rutrum",
    ];

    const VIET: &[&str] = &[
        "trời", "xanh", "mây", "trắng", "nắng", "vàng", "trên", "cánh", "đồng", "lúa", "chín", "con", "đường", "làng", "quê", "hương", "gió", "thổi", "nhẹ", "qua",
        "hàng", "tre", "bên", "dòng", "sông", "chảy", "mãi", "về", "biển", "những", "ngôi", "nhà", "mái", "ngói", "đỏ", "khói", "bếp", "chiều", "bay", "lên", "tiếng",
        "chim", "hót", "líu", "lo", "buổi", "sáng", "sớm", "người", "nông", "dân", "cần", "mẫn", "làm", "việc", "mùa", "thu", "lá", "rơi", "phố", "cổ", "yên", "bình",
        "học", "trò", "đến", "trường", "thầy", "cô", "giáo", "kể", "chuyện", "ngày", "xưa", "bát", "phở", "nóng", "hổi", "ly", "cà", "phê", "đậm", "đà", "góc",
        "nhỏ", "thân", "quen", "giữa", "lòng", "thành", "phố", "nhộn", "nhịp", "ánh", "đèn", "lung", "linh", "đêm", "khuya", "hoa", "sen", "thơm", "ngát", "ao",
    ];

    pub fn lorem(lang: LoremLang, unit: LoremUnit, count: usize, seed: u64, classic_start: bool) -> String {
        let words = if lang == LoremLang::Latin { LATIN } else { VIET };
        let mut r = Rng::new(seed);
        let count = count.clamp(1, 10_000);
        let mut first = classic_start;
        let mut sentence = |r: &mut Rng| -> String {
            let n = 6 + r.below(10);
            let mut ws: Vec<&str> = (0..n).map(|_| words[r.below(words.len())]).collect();
            if first {
                first = false;
                let lead: &[&str] = if lang == LoremLang::Latin { &["lorem", "ipsum", "dolor", "sit", "amet"] } else { &["trời", "xanh", "mây", "trắng"] };
                ws.splice(0..lead.len().min(ws.len()), lead.iter().copied());
            }
            let mut s = String::new();
            for (i, w) in ws.iter().enumerate() {
                if i > 0 {
                    s.push_str(if i > 2 && i + 2 < ws.len() && r.below(9) == 0 { ", " } else { " " });
                }
                s.push_str(w);
            }
            let mut s = capitalize_first(&s);
            s.push('.');
            s
        };
        match unit {
            LoremUnit::Words => {
                let mut ws: Vec<String> = (0..count).map(|_| words[r.below(words.len())].to_string()).collect();
                if classic_start {
                    let lead: &[&str] = if lang == LoremLang::Latin { &["lorem", "ipsum", "dolor", "sit", "amet"] } else { &["trời", "xanh", "mây", "trắng"] };
                    for (i, w) in lead.iter().enumerate().take(ws.len()) {
                        ws[i] = w.to_string();
                    }
                }
                capitalize_first(&ws.join(" "))
            }
            LoremUnit::Sentences => (0..count).map(|_| sentence(&mut r)).collect::<Vec<_>>().join(" "),
            LoremUnit::Paragraphs => (0..count)
                .map(|_| {
                    let n = 3 + r.below(4);
                    (0..n).map(|_| sentence(&mut r)).collect::<Vec<_>>().join(" ")
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
        }
    }

    fn capitalize_first(s: &str) -> String {
        let mut cs = s.chars();
        match cs.next() {
            Some(f) => f.to_uppercase().chain(cs).collect(),
            None => String::new(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn upper_lower_vietnamese() {
            assert_eq!(convert_case("Tiếng Việt đẹp", Case::Upper), "TIẾNG VIỆT ĐẸP");
            assert_eq!(convert_case("TIẾNG VIỆT ĐẸP", Case::Lower), "tiếng việt đẹp");
        }

        #[test]
        fn title_and_sentence() {
            assert_eq!(convert_case("xin CHÀO thế giới", Case::Title), "Xin Chào Thế Giới");
            assert_eq!(convert_case("it's a dog's life", Case::Title), "It's A Dog's Life");
            assert_eq!(convert_case("HELLO WORLD. how ARE you? fine!\nnew line", Case::Sentence), "Hello world. How are you? Fine!\nNew line");
            assert_eq!(convert_case("1. mục một", Case::Sentence), "1. Mục một");
        }

        #[test]
        fn word_splitting() {
            assert_eq!(split_words("XMLHttpRequest"), vec!["XML", "Http", "Request"]);
            assert_eq!(split_words("helloWorld foo_bar-baz"), vec!["hello", "World", "foo", "bar", "baz"]);
            assert_eq!(split_words("version2Update"), vec!["version2", "Update"]);
            assert_eq!(split_words("  "), Vec::<String>::new());
        }

        #[test]
        fn identifier_cases() {
            let s = "hello big_world-ID";
            assert_eq!(convert_case(s, Case::Camel), "helloBigWorldId");
            assert_eq!(convert_case(s, Case::Pascal), "HelloBigWorldId");
            assert_eq!(convert_case(s, Case::Snake), "hello_big_world_id");
            assert_eq!(convert_case(s, Case::Kebab), "hello-big-world-id");
            assert_eq!(convert_case(s, Case::Constant), "HELLO_BIG_WORLD_ID");
            assert_eq!(convert_case("userId", Case::Snake), "user_id");
            assert_eq!(convert_case("parseHTTPResponse", Case::Kebab), "parse-http-response");
            assert_eq!(convert_case("MAX_VALUE", Case::Camel), "maxValue");
            // Line by line, with line breaks kept.
            assert_eq!(convert_case("first name\r\nlast name\n", Case::Camel), "firstName\r\nlastName\n");
            assert_eq!(convert_case("tên khách hàng", Case::Pascal), "TênKháchHàng");
        }

        #[test]
        fn accents_removed() {
            assert_eq!(remove_accents("Tiếng Việt"), "Tieng Viet");
            assert_eq!(remove_accents("Đà Nẵng, đường Điện Biên Phủ"), "Da Nang, duong Dien Bien Phu");
            assert_eq!(remove_accents("ăâêôơư ĂÂÊÔƠƯ đĐ"), "aaeoou AAEOOU dD");
            assert_eq!(remove_accents("Thuở ấy, Hà Nội mùa thu ỷ ỹ ỵ"), "Thuo ay, Ha Noi mua thu y y y");
            assert_eq!(remove_accents("Crème brûlée, Ålesund, Straße"), "Creme brulee, Alesund, Strasse");
            // Decomposed input loses its marks too.
            assert_eq!(remove_accents("Vie\u{323}\u{302}t"), "Viet");
            assert_eq!(remove_accents("abc 123 !?"), "abc 123 !?");
        }

        #[test]
        fn every_vietnamese_vowel_loses_its_accent() {
            for (r, row) in ROWS.iter().enumerate() {
                let base = ROW_BASE[r].0.to_string();
                for c in row.chars() {
                    assert_eq!(remove_accents(&c.to_string()), base, "{c}");
                    let up: String = c.to_uppercase().collect();
                    assert_eq!(remove_accents(&up), base.to_uppercase(), "{up}");
                }
            }
        }

        #[test]
        fn slugs() {
            assert_eq!(slugify("Xin chào thế giới"), "xin-chao-the-gioi");
            assert_eq!(slugify("  Đường   số 1 -- Quận Bình Thạnh!  "), "duong-so-1-quan-binh-thanh");
            assert_eq!(slugify("Tiêu đề A\nTiêu đề B"), "tieu-de-a\ntieu-de-b");
            assert_eq!(slugify("!!!"), "");
        }

        #[test]
        fn nfd_and_nfc() {
            assert_eq!(to_nfd("ệ"), "e\u{323}\u{302}");
            assert_eq!(to_nfd("ế"), "e\u{302}\u{301}");
            assert_eq!(to_nfd("ự"), "u\u{31B}\u{323}");
            assert_eq!(to_nfd("Ở"), "O\u{31B}\u{309}");
            assert_eq!(to_nfd("đ"), "đ");
            assert_eq!(to_nfc("e\u{323}\u{302}"), "ệ");
            // Marks in a non-canonical order and the old "composite" form both compose.
            assert_eq!(to_nfc("e\u{302}\u{323}"), "ệ");
            assert_eq!(to_nfc("ê\u{301}"), "ế");
            assert_eq!(to_nfc("Tie\u{302}\u{301}ng Vie\u{323}\u{302}t"), "Tiếng Việt");
            // Other Latin letters compose and decompose too (real NFC / NFD).
            assert_eq!(to_nfc("i\u{302}"), "î");
            assert_eq!(to_nfc("n\u{303}"), "ñ");
            assert_eq!(to_nfd("ü"), "u\u{308}");
            // Scripts without composition pass through.
            assert_eq!(to_nfc("日本 x\u{301}"), "日本 x\u{301}");
        }

        #[test]
        fn nfd_nfc_round_trip_every_letter() {
            for row in ROWS {
                for c in row.chars() {
                    for c in [c, c.to_uppercase().next().unwrap()] {
                        let d = to_nfd(&c.to_string());
                        assert_eq!(to_nfc(&d), c.to_string(), "{c}");
                    }
                }
            }
        }

        #[test]
        fn tcvn3() {
            assert_eq!(tcvn3_to_unicode("TiÕng ViÖt"), "Tiếng Việt");
            assert_eq!(tcvn3_to_unicode("§¹i häc Quèc gia"), "Đại học Quốc gia");
            assert_eq!(tcvn3_to_unicode("Hµ Néi"), "Hà Nội");
            // Every entry gives a different letter.
            let mut seen = std::collections::HashSet::new();
            assert!(TCVN3.iter().all(|x| seen.insert(x.1)));
        }

        #[test]
        fn vni() {
            assert_eq!(vni_to_unicode("Tieáng Vieät"), "Tiếng Việt");
            assert_eq!(vni_to_unicode("Ñaïi hoïc Quoác gia"), "Đại học Quốc gia");
            assert_eq!(vni_to_unicode("Thaønh phoá Hoà Chí Minh"), "Thành phố Hồ Chí Minh");
            assert_eq!(vni_to_unicode("ngöôøi Vieät"), "người Việt");
            assert_eq!(vni_to_unicode("Ñaø Naüng"), "Đà Nẵng");
            assert_eq!(vni_to_unicode("VIEÄT NAM"), "VIỆT NAM");
            assert_eq!(vni_to_unicode("tæ leä, kyõ thuaät, ò"), "tỉ lệ, kỹ thuật, ị");
            assert_eq!(vni_to_unicode("lî, LÎ"), "lỵ, LỴ");
            assert_eq!(vni_to_unicode("hello"), "hello");
        }

        #[test]
        fn vietnamese_collation() {
            let mut v = vec!["đ", "d", "e", "ă", "b", "â", "a", "ơ", "ô", "o"];
            v.sort_by(|a, b| coll_cmp(a, b));
            assert_eq!(v, vec!["a", "ă", "â", "b", "d", "đ", "e", "o", "ô", "ơ"]);
            assert_eq!(coll_cmp("Bình", "bình"), Ordering::Greater);
            assert_eq!(coll_cmp("an", "Anh"), Ordering::Less);
        }

        #[test]
        fn natural_sort() {
            let mut v = vec!["file10.txt", "file2.txt", "File1.txt", "file02.txt", "a", "10", "9"];
            v.sort_by(|a, b| natural_cmp(a, b));
            assert_eq!(v, vec!["9", "10", "a", "File1.txt", "file2.txt", "file02.txt", "file10.txt"]);
            let mut w = vec!["Chương 12", "Chương 3", "Chương 1"];
            w.sort_by(|a, b| natural_cmp(a, b));
            assert_eq!(w, vec!["Chương 1", "Chương 3", "Chương 12"]);
        }

        fn lo() -> LineOpts<'static> {
            LineOpts { prefix: "- ", suffix: ";", start: 1, seed: 7, loose: false, width: 10, num_fmt: "{n}. ", num_zero: false, num_skip_empty: false }
        }

        #[test]
        fn unique_count_and_loose_dedupe() {
            let s = "Táo\ncam\n táo \nCam\ncam\nnho\n";
            assert_eq!(line_tool(s, Lines::Unique, &lo()), "Táo\n táo \nCam\nnho\n");
            let loose = LineOpts { loose: true, ..lo() };
            assert_eq!(line_tool(s, Lines::Unique, &loose), "nho\n");
            assert_eq!(line_tool(s, Lines::Dedupe, &loose), "Táo\ncam\nnho\n");
            assert_eq!(line_tool(s, Lines::Dedupe, &lo()), "Táo\ncam\n táo \nCam\nnho\n");
            assert_eq!(line_tool(s, Lines::CountDup, &loose), "3\tcam\n2\tTáo\n1\tnho\n");
            assert_eq!(line_tool(s, Lines::CountDup, &lo()), "2\tcam\n1\tTáo\n1\t táo \n1\tCam\n1\tnho\n");
            let many: String = (0..12).map(|_| "x\n").collect::<String>() + "y\n";
            assert_eq!(line_tool(&many, Lines::CountDup, &lo()), "12\tx\n 1\ty\n");
            assert_eq!(line_tool("", Lines::CountDup, &lo()), "");
        }

        #[test]
        fn wrapping() {
            assert_eq!(wrap_line("xin chào thế giới đẹp", 10), vec!["xin chào", "thế giới", "đẹp"]);
            assert_eq!(wrap_line("ngắn", 10), vec!["ngắn"]);
            assert_eq!(wrap_line("", 10), vec![""]);
            // Long words are cut; the indentation is kept on every piece.
            assert_eq!(wrap_line("abcdefghijkl mn", 5), vec!["abcde", "fghij", "kl mn"]);
            assert_eq!(wrap_line("    một hai ba bốn", 12), vec!["    một hai", "    ba bốn"]);
            assert_eq!(wrap_line("a b", 0), vec!["a", "b"]);
            let o = LineOpts { width: 8, ..lo() };
            assert_eq!(line_tool("one two three\n\nfour\n", Lines::Wrap, &o), "one two\nthree\n\nfour\n");
            assert!(line_tool(&"từ ".repeat(200), Lines::Wrap, &LineOpts { width: 40, ..lo() }).lines().all(|l| l.chars().count() <= 40));
        }

        #[test]
        fn line_filters_and_match_counts() {
            let s = "error: a\nok\nERROR b error\n";
            let f = Find { ignore_case: true, ..fr("error", "") };
            assert_eq!(match_counts(s, &f).unwrap(), (3, 2));
            assert_eq!(filter_lines(s, &f, true).unwrap(), ("error: a\nERROR b error\n".into(), 2));
            assert_eq!(filter_lines(s, &f, false).unwrap(), ("ok\n".into(), 1));
            let re = Find { regex: true, ..fr(r"^\w+$", "") };
            assert_eq!(filter_lines(s, &re, true).unwrap().0, "ok\n");
            assert_eq!(match_counts(s, &fr("", "")).unwrap(), (0, 0));
            assert!(filter_lines(s, &Find { regex: true, ..fr("(", "") }, true).is_err());
        }

        #[test]
        fn word_frequencies_and_shapes() {
            let s = "Hà Nội, hà nội và Huế. Huế đẹp; a a a! It's it's";
            let top = top_words(s, 3);
            assert_eq!(top[0], ("hà".to_string(), 2));
            assert!(top.iter().all(|w| w.0 != "a"));
            assert!(top_words(s, 10).contains(&("it's".to_string(), 2)));
            assert_eq!(top_words("", 5), vec![]);
            assert_eq!(longest_line("ab\nabcd\nabc"), (2, 4));
            assert_eq!(longest_line(""), (0, 0));
            assert_eq!(longest_line("ệệệ\nabc"), (1, 3));
            let (distinct, avg) = word_shape("Mèo mèo chó!");
            assert_eq!(distinct, 2);
            assert!((avg - 3.0).abs() < 1e-9);
            assert_eq!(word_shape("  "), (0, 0.0));
        }

        #[test]
        fn line_tools() {
            let s = "chuối\nan\n\nBưởi\nan\n";
            assert_eq!(line_tool(s, Lines::SortAz, &lo()), "\nan\nan\nBưởi\nchuối\n");
            assert_eq!(line_tool(s, Lines::SortZa, &lo()), "chuối\nBưởi\nan\nan\n\n");
            assert_eq!(line_tool(s, Lines::Reverse, &lo()), "an\nBưởi\n\nan\nchuối\n");
            assert_eq!(line_tool(s, Lines::Dedupe, &lo()), "chuối\nan\n\nBưởi\n");
            assert_eq!(line_tool(s, Lines::RemoveEmpty, &lo()), "chuối\nan\nBưởi\nan\n");
            assert_eq!(line_tool("  a  \n\tb", Lines::Trim, &lo()), "a\nb");
            assert_eq!(line_tool("a\nb", Lines::Affix, &lo()), "- a;\n- b;");
            assert_eq!(line_tool("ccc\na\nbb", Lines::ByLength, &lo()), "a\nbb\nccc");
            assert_eq!(line_tool("x10\nx9", Lines::Natural, &lo()), "x9\nx10");
            assert_eq!(line_tool("", Lines::SortAz, &lo()), "");
            // Windows line breaks stay Windows line breaks.
            assert_eq!(line_tool("a\r\nb\r\n", Lines::Reverse, &lo()), "b\r\na\r\n");
            assert_eq!(line_tool("b\r\na", Lines::SortAz, &lo()), "a\r\nb");
            assert_eq!(line_tool("  a   b\t\tc  \n x ", Lines::Squeeze, &lo()), "a b c\nx");
        }

        #[test]
        fn line_breaks_and_file_text() {
            assert_eq!(eol_of("a\r\nb\nc"), "\r\n");
            assert_eq!(eol_of("a\nb\r\n"), "\n");
            assert_eq!(eol_of("\n"), "\n");
            assert_eq!(eol_of("abc"), "\n");
            let f = Find { find: "b", replace: "", regex: false, ignore_case: false, whole_word: false };
            assert_eq!(filter_lines("a\r\nb\r\nc\r\n", &f, false).unwrap(), ("a\r\nc\r\n".to_string(), 2));
            assert_eq!(decode_text(b"\xEF\xBB\xBFXin ch\xC3\xA0o"), ("Xin chào".to_string(), false));
            assert_eq!(decode_text(b"\xFF\xFEa\x00\xE0\x00"), ("aà".to_string(), false));
            assert_eq!(decode_text(b"\xFE\xFF\x00a\x00\xE0"), ("aà".to_string(), false));
            assert_eq!(decode_text(b"a\xFFb"), ("a\u{FFFD}b".to_string(), true));
            assert_eq!(decode_text(b"\xFF\xFEa\x00b"), ("a\u{FFFD}".to_string(), true));
            assert_eq!(decode_text(b""), (String::new(), false));
        }

        #[test]
        fn numbering() {
            let ten: String = (0..10).map(|i| format!("l{i}\n")).collect();
            let out = line_tool(&ten, Lines::Number, &lo());
            assert!(out.starts_with(" 1. l0\n 2. l1\n"));
            assert!(out.ends_with("10. l9\n"));
            let o = LineOpts { start: 0, ..lo() };
            assert_eq!(line_tool("a\nb", Lines::Number, &o), "0. a\n1. b");
        }

        #[test]
        fn shuffle_is_a_repeatable_permutation() {
            let s: String = (0..50).map(|i| format!("{i}\n")).collect();
            let a = line_tool(&s, Lines::Shuffle, &lo());
            assert_eq!(a, line_tool(&s, Lines::Shuffle, &lo()));
            assert_ne!(a, s);
            let mut x: Vec<&str> = a.lines().collect();
            x.sort_by(|a, b| natural_cmp(a, b));
            assert_eq!(x.join("\n") + "\n", s);
            let b = line_tool(&s, Lines::Shuffle, &LineOpts { seed: 8, ..lo() });
            assert_ne!(a, b);
        }

        #[test]
        fn counts() {
            let s = "Xin chào thế giới. Đây là câu hai!\n\nĐoạn mới";
            let st = stats(s);
            assert_eq!(st.words, 10);
            assert_eq!(st.lines, 3);
            assert_eq!(st.paragraphs, 2);
            assert_eq!(st.sentences, 3);
            assert_eq!(st.chars, s.chars().count());
            assert_eq!(st.bytes, s.len());
            assert!(st.bytes > st.chars);
            assert_eq!(st.chars_no_space, s.chars().filter(|c| !c.is_whitespace()).count());
            assert_eq!(st.reading_secs, 3);
            assert_eq!(stats(""), Stats::default());
            assert_eq!(stats("ệ").bytes, 3);
            assert_eq!(stats("a - b").words, 2);
            assert_eq!(stats(&"từ ".repeat(400)).reading_secs, 120);
        }

        #[test]
        fn durations() {
            assert_eq!(duration_vi(45), "45 giây");
            assert_eq!(duration_vi(180), "3 phút");
            assert_eq!(duration_vi(80), "1 phút 20 giây");
        }

        #[test]
        fn dots_inside_words_end_no_sentence() {
            assert_eq!(convert_case("Xem EXAMPLE.com?a=1 bản 3.5b. RỒI thử", Case::Sentence), "Xem example.com?a=1 bản 3.5b. Rồi thử");
            assert_eq!(convert_case("\"đi!\" anh nói... rồi", Case::Sentence), "\"Đi!\" Anh nói... Rồi");
            assert_eq!(stats("Xem example.com bản 3.5. Xong...").sentences, 2);
        }

        #[test]
        fn regex_replacement_escapes_and_crlf() {
            let re = |a: &'static str, b: &'static str| Find { regex: true, ..fr(a, b) };
            assert_eq!(find_replace("a, b", &re(", ", r"\n")).unwrap().0, "a\nb");
            assert_eq!(find_replace("a b", &re("(a) (b)", r"$2\t$1\\n\d")).unwrap().0, "b\ta\\n\\d");
            // Plain mode stays literal.
            assert_eq!(find_replace("a, b", &fr(", ", r"\n")).unwrap().0, "a\\nb");
            assert_eq!(find_replace("x;\r\ny;\r\n", &re(";$", "")).unwrap(), ("x\r\ny\r\n".into(), 2));
            assert_eq!(unique_lines("b\r\na\r\nb"), ("b\r\na".to_string(), 2));
            assert_eq!(unique_lines(""), (String::new(), 0));
        }

        fn fr<'a>(find: &'a str, replace: &'a str) -> Find<'a> {
            Find { find, replace, regex: false, ignore_case: false, whole_word: false }
        }

        #[test]
        fn find_and_replace() {
            assert_eq!(find_replace("a.b.c", &fr(".", "-")).unwrap(), ("a-b-c".into(), 2));
            assert_eq!(find_replace("cost $5", &fr("5", "$1")).unwrap(), ("cost $$1".into(), 1));
            assert_eq!(find_replace("Hà Nội, hà nội", &Find { ignore_case: true, ..fr("hà nội", "HN") }).unwrap(), ("HN, HN".into(), 2));
            assert_eq!(find_replace("cat catalog cat", &Find { whole_word: true, ..fr("cat", "dog") }).unwrap(), ("dog catalog dog".into(), 2));
            let re = Find { regex: true, ..fr(r"(\d{4})-(\d{2})-(\d{2})", "$3/$2/$1") };
            assert_eq!(find_replace("ngày 2026-12-12", &re).unwrap(), ("ngày 12/12/2026".into(), 1));
            let anchors = Find { regex: true, ..fr("^", "> ") };
            assert_eq!(find_replace("a\nb", &anchors).unwrap().0, "> a\n> b");
            assert!(find_replace("x", &Find { regex: true, ..fr("(", "") }).is_err());
            assert_eq!(find_replace("x", &fr("", "y")).unwrap(), ("x".into(), 0));
        }

        #[test]
        fn lorem_ipsum() {
            let w = lorem(LoremLang::Latin, LoremUnit::Words, 12, 1, true);
            assert_eq!(w.split(' ').count(), 12);
            assert!(w.starts_with("Lorem ipsum dolor sit amet"));
            let p = lorem(LoremLang::Vietnamese, LoremUnit::Paragraphs, 3, 5, false);
            assert_eq!(p.split("\n\n").count(), 3);
            assert!(p.chars().any(|c| "ờớạđư".contains(c)));
            let s = lorem(LoremLang::Latin, LoremUnit::Sentences, 4, 9, false);
            assert_eq!(s.matches('.').count(), 4);
            assert!(s.chars().next().unwrap().is_uppercase());
            assert_eq!(lorem(LoremLang::Latin, LoremUnit::Sentences, 4, 9, false), s);
            assert_ne!(lorem(LoremLang::Latin, LoremUnit::Sentences, 4, 10, false), s);
        }

        fn strings(v: &[&str]) -> Vec<String> {
            v.iter().map(|s| s.to_string()).collect()
        }

        #[test]
        fn numbering_formats() {
            let v = strings(&["a", "", "b"]);
            assert_eq!(number_lines(&v, 1, "{n}) ", false, false), strings(&["1) a", "2) ", "3) b"]));
            assert_eq!(number_lines(&v, 1, "[{n}] ", false, true), strings(&["[1] a", "", "[2] b"]));
            assert_eq!(number_lines(&v, 1, "{a}. ", false, true), strings(&["a. a", "", "b. b"]));
            assert_eq!(number_lines(&v, 4, "{I}. ", false, false), strings(&["IV. a", "V. ", "VI. b"]));
            assert_eq!(number_lines(&v, 1, "{line} #{n}", false, true), strings(&["a #1", "", "b #2"]));
            let ten: Vec<String> = (0..10).map(|i| i.to_string()).collect();
            assert_eq!(number_lines(&ten, 1, "{n}. ", true, false)[0], "01. 0");
            assert_eq!(number_lines(&ten, 1, "", false, false)[0], " 1. 0");
            assert_eq!(letters(26).as_deref(), Some("z"));
            assert_eq!(letters(27).as_deref(), Some("aa"));
            assert_eq!(letters(0), None);
            assert_eq!(roman(1994).as_deref(), Some("mcmxciv"));
            assert_eq!(roman(0), None);
            // Out of range: the plain number.
            assert_eq!(number_lines(&strings(&["x"]), 0, "{a}-{i} ", false, false), strings(&["0-0 x"]));
        }

        #[test]
        fn tables_are_read_with_quotes() {
            let s = "name,note\n\"Lê, Văn\",\"nói \"\"chào\"\"\"\nx,\"hai\ndòng\"\r\n\n";
            assert_eq!(parse_table(s, Delim::Comma), vec![strings(&["name", "note"]), strings(&["Lê, Văn", "nói \"chào\""]), strings(&["x", "hai\ndòng"])]);
            assert_eq!(parse_table(s, Delim::Auto), parse_table(s, Delim::Comma));
            assert_eq!(sniff_delim("a\tb\tc"), Delim::Tab);
            assert_eq!(sniff_delim("a;b;c,d"), Delim::Semicolon);
            assert_eq!(sniff_delim("\"a;b\",c"), Delim::Comma);
            assert_eq!(sniff_delim("a  b   c"), Delim::Spaces);
            assert_eq!(sniff_delim("abc"), Delim::Comma);
            assert_eq!(parse_table("a   b\n c d ", Delim::Spaces), vec![strings(&["a", "b"]), strings(&["c", "d"])]);
            assert_eq!(parse_table("a,,b", Delim::Comma), vec![strings(&["a", "", "b"])]);
            assert_eq!(parse_table("", Delim::Comma), Vec::<Vec<String>>::new());
        }

        #[test]
        fn tables_are_written() {
            let rows = vec![strings(&["id", "tên"]), strings(&["1", "a,b"]), strings(&["22"])];
            assert_eq!(write_table(&rows, TableOut::Csv), "id,tên\n1,\"a,b\"\n22");
            assert_eq!(write_table(&rows, TableOut::Tsv), "id\ttên\n1\ta,b\n22");
            assert_eq!(write_table(&rows, TableOut::Aligned), "id  tên\n1   a,b\n22");
            assert_eq!(write_table(&rows, TableOut::Markdown), "| id  | tên |\n|-----|-----|\n| 1   | a,b |\n| 22  |     |");
            assert_eq!(write_field("say \"hi\"", ','), "\"say \"\"hi\"\"\"");
            // What is written is read back.
            assert_eq!(parse_table(&write_table(&rows, TableOut::Csv), Delim::Comma), rows);
        }

        #[test]
        fn markdown_tables_are_read_back() {
            let rows = vec![strings(&["id", "tên"]), strings(&["1", "a|b"]), strings(&["22", ""])];
            let md = write_table(&rows, TableOut::Markdown);
            assert_eq!(parse_table(&md, Delim::Auto), rows);
            assert_eq!(parse_table("a | b\n:-- | --:\n1 | 2\n", Delim::Pipe), vec![strings(&["a", "b"]), strings(&["1", "2"])]);
            // No line of dashes: plain pipe-separated text.
            assert_eq!(parse_table("a|b\n1|2", Delim::Auto), vec![strings(&["a", "b"]), strings(&["1", "2"])]);
        }

        #[test]
        fn decomposed_letters_sort_with_the_precomposed() {
            let (a, d) = (to_nfd("ấm"), to_nfd("đá"));
            assert_eq!(line_tool(&format!("zô\n{d}\nbà\n{a}"), Lines::SortAz, &lo()), format!("{a}\nbà\n{d}\nzô"));
        }

        #[test]
        fn one_scan_gives_text_counts_and_marks() {
            let marks = |s: &str, f: &Find, m: FindMode| find_scan(s, f, m).unwrap().marks;
            assert_eq!(marks("đa đá đa", &fr("đa", ""), FindMode::Replace), vec![0..3, 9..12]);
            assert!(marks("abc", &Find { regex: true, ..fr("x*", "") }, FindMode::Replace).is_empty());
            assert_eq!(marks(&"a".repeat(MARK_MAX + 5), &fr("a", ""), FindMode::Extract).len(), MARK_MAX);
            // The filters' marks are places in the whole text, line breaks counted.
            let r = find_scan("x\r\nab a\r\nb", &fr("a", ""), FindMode::KeepLines).unwrap();
            assert_eq!(r, Scan { text: "ab a".into(), matches: 2, lines: 1, kept: 1, marks: vec![3..4, 6..7] });
            // Empty matches replace as the regex crate's replace_all does.
            let e = Find { regex: true, ..fr("x*", "-") };
            assert_eq!(find_scan("abc", &e, FindMode::Replace).unwrap().text, "-a-b-c-");
        }

        #[test]
        fn unknown_groups_are_warned_about() {
            let re = |b: &'static str| Find { regex: true, ..fr(r"(\d+)-(\w+)", b) };
            assert_eq!(find_replace("12-ab", &re("${2}_${1}")).unwrap().0, "ab_12");
            assert!(replacement_warnings(&re("${2}_${1}")).is_empty());
            assert!(replacement_warnings(&re("$2-$1")).is_empty());
            assert_eq!(find_replace("12-ab", &re("$2_$1")).unwrap().0, "12");
            assert_eq!(replacement_warnings(&re("$2_$1")).len(), 1);
            assert_eq!(replacement_warnings(&re("$3")).len(), 1);
            // Plain mode takes "$" literally.
            assert!(replacement_warnings(&fr("a", "$9")).is_empty());
        }

        #[test]
        fn one_long_cell_does_not_blow_up_a_table() {
            let mut rows = vec![strings(&["a", "b"]); 5000];
            rows[0][0] = "x".repeat(20_000);
            for out in [TableOut::Aligned, TableOut::Markdown] {
                let t = write_table(&rows, out);
                assert!(t.len() < 2_000_000, "{}", t.len());
                assert!(t.contains(&"x".repeat(20_000)));
            }
            // Many columns: the padding is limited as a whole too, and no cell is lost.
            let mut wide = vec![vec!["c".to_string(); 400]; 2000];
            wide[0] = vec!["y".repeat(200); 400];
            let t = write_table(&wide, TableOut::Aligned);
            assert!(t.len() < 16_000_000, "{}", t.len());
            assert_eq!(t.matches('c').count(), 1999 * 400);
            // One very long row does not fill up all the short ones.
            let sparse = format!("{}\n{}", ",".repeat(20_000), "a,b\n".repeat(5000));
            for to in [TableOut::Csv, TableOut::Aligned, TableOut::Markdown] {
                let (t, rows, cols) = columns_tool(&sparse, &ColOpts { to, ..co() }).unwrap();
                assert_eq!((rows, cols), (5001, 20_001));
                assert!(t.len() < 1_000_000, "{}", t.len());
            }
        }

        #[test]
        fn big_ragged_tables_keep_their_columns() {
            // 1001 rows of 2000 picked columns: over FILL_MAX. The short rows only have column 1.
            let s = format!("{}\n{}", ",".repeat(1999), "x\n".repeat(1000));
            let o = ColOpts { from: Delim::Comma, to: TableOut::Csv, cols: "3,1-1999", ..co() };
            let (t, rows, cols) = columns_tool(&s, &o).unwrap();
            assert_eq!((rows, cols), (1001, 2000));
            assert!(rows * cols > FILL_MAX);
            assert_eq!(t.lines().nth(1), Some(",x"));
            assert_eq!(t.lines().nth(1000), Some(",x"));
        }

        #[test]
        fn whole_words_may_start_or_end_with_a_symbol() {
            let n = |s: &str, find: &'static str| find_replace(s, &Find { whole_word: true, ..fr(find, "") }).unwrap().1;
            assert_eq!(n("C++ is fast, C++", "C++"), 2);
            assert_eq!(n("C++x", "C++"), 0);
            assert_eq!(n("pay $100 now, $1000", "$100"), 1);
            assert_eq!(n("open .env, #tag", ".env"), 1);
            assert_eq!(n("open .env, #tag", "#tag"), 1);
            assert_eq!(n("đa đan", "đa"), 1);
            let re = Find { whole_word: true, regex: true, ..fr(r"\$\d+", "") };
            assert_eq!(find_replace("a $5 b", &re).unwrap().1, 1);
        }

        #[test]
        fn column_specs() {
            assert_eq!(parse_cols("", 3), Ok(vec![0, 1, 2]));
            assert_eq!(parse_cols("1,3-4", 5), Ok(vec![0, 2, 3]));
            assert_eq!(parse_cols("2-", 4), Ok(vec![1, 2, 3]));
            assert_eq!(parse_cols("3,1", 4), Ok(vec![2, 0]));
            assert_eq!(parse_cols("0", 4), Err("0".into()));
            assert_eq!(parse_cols("x, 2", 4), Err("x".into()));
            assert_eq!(parse_cols("4-2", 4), Err("4-2".into()));
        }

        fn co() -> ColOpts<'static> {
            ColOpts { mode: ColMode::Convert, from: Delim::Auto, to: TableOut::Tsv, cols: "", sep: ", ", quote: Quote::None, paren: false, trim: true, skip_empty: true }
        }

        #[test]
        fn column_tool_modes() {
            let csv = "a, b ,c\n1,2,3\n";
            assert_eq!(columns_tool(csv, &co()), Ok(("a\tb\tc\n1\t2\t3".into(), 2, 3)));
            assert_eq!(columns_tool(csv, &ColOpts { cols: "3,1", ..co() }).unwrap().0, "c\ta\n3\t1");
            assert_eq!(columns_tool(csv, &ColOpts { cols: "9", ..co() }).unwrap().0, "\n");
            assert!(columns_tool(csv, &ColOpts { cols: "x", ..co() }).is_err());
            assert_eq!(columns_tool("a,b,,c", &ColOpts { mode: ColMode::Split, ..co() }), Ok(("a\nb\nc".into(), 3, 0)));
            let list = "táo\n O'Neil \n\ncam\n";
            let join = ColOpts { mode: ColMode::Join, quote: Quote::Single, paren: true, ..co() };
            assert_eq!(columns_tool(list, &join), Ok(("('táo', 'O''Neil', 'cam')".into(), 3, 0)));
            let tabbed = ColOpts { mode: ColMode::Join, sep: "\\t", ..co() };
            assert_eq!(columns_tool("a\nb", &tabbed).unwrap().0, "a\tb");
            let dq = ColOpts { mode: ColMode::Join, quote: Quote::Double, sep: ",", ..co() };
            assert_eq!(columns_tool("x\"y\nz", &dq).unwrap().0, "\"x\"\"y\",\"z\"");
        }

        #[test]
        fn escapes_round_trip() {
            let s = "Tiếng \"Việt\"\n\ttab \\ end\u{1}";
            for lang in [EscLang::Json, EscLang::Sql, EscLang::Regex] {
                assert_eq!(unescape(&escape(s, lang), lang).as_deref(), Ok(s), "{lang:?}");
            }
            assert_eq!(escape("a\"b\n", EscLang::Json), "a\\\"b\\n");
            assert_eq!(escape("\u{1}", EscLang::Json), "\\u0001");
            assert_eq!(escape("O'Neil", EscLang::Sql), "O''Neil");
            assert_eq!(escape("1.5*(x)", EscLang::Regex), "1\\.5\\*\\(x\\)");
        }

        #[test]
        fn unescape_details() {
            assert_eq!(unescape("\"a\\u00e9\\/b\"", EscLang::Json).as_deref(), Ok("aé/b"));
            assert_eq!(unescape("\\ud83d\\ude00", EscLang::Json).as_deref(), Ok("😀"));
            assert_eq!(unescape("x\\q", EscLang::Json), Err((2, "\\q".into())));
            assert_eq!(unescape("\\u12", EscLang::Json), Err((1, "\\u12".into())));
            assert_eq!(unescape("\\ud83d", EscLang::Json), Err((1, "\\ud83d".into())));
            assert_eq!(unescape("end\\", EscLang::Json), Err((4, "\\".into())));
            assert_eq!(unescape("'O''Neil'", EscLang::Sql).as_deref(), Ok("O'Neil"));
            assert_eq!(unescape("\\d+\\.\\d+", EscLang::Regex).as_deref(), Ok("\\d+.\\d+"));
            assert_eq!(unescape("a\\", EscLang::Regex), Err((2, "\\".into())));
        }

        #[test]
        fn lists_are_compared() {
            let a = "táo\ncam\nTáo\nnho\n\n";
            let b = "cam \nchuối\nNHO\n";
            let (only_a, st) = compare_lists(a, b, false, CmpOut::OnlyA);
            assert_eq!(only_a, "táo\ncam\nTáo\nnho");
            assert_eq!(st, CmpStats { a: 4, b: 3, only_a: 4, only_b: 3, both: 0 });
            let (only_a, st) = compare_lists(a, b, true, CmpOut::OnlyA);
            assert_eq!(only_a, "táo");
            assert_eq!(st, CmpStats { a: 3, b: 3, only_a: 1, only_b: 1, both: 2 });
            assert_eq!(compare_lists(a, b, true, CmpOut::OnlyB).0, "chuối");
            assert_eq!(compare_lists(a, b, true, CmpOut::Both).0, "cam\nnho");
            assert_eq!(compare_lists(a, b, true, CmpOut::Union).0, "táo\ncam\nnho\nchuối");
            assert_eq!(compare_lists("", "", true, CmpOut::Union), (String::new(), CmpStats::default()));
        }

        #[test]
        fn tone_placement_old_and_new() {
            let old = "Hòa bình, khỏe mạnh, thủy thủ, ủy ban, quý, HÒA, hoàn toàn, khuya, tòa";
            let new = "Hoà bình, khoẻ mạnh, thuỷ thủ, uỷ ban, quý, HOÀ, hoàn toàn, khuya, toà";
            assert_eq!(tone_style(old, true), new);
            assert_eq!(tone_style(new, false), old);
            // Already in the asked style, or nothing to move: unchanged.
            assert_eq!(tone_style(new, true), new);
            assert_eq!(tone_style("Huy, hoa, Quỳnh, quỳ, 123 oa", false), "Huy, hoa, Quỳnh, quỳ, 123 oa");
            // Decomposed input comes back precomposed.
            assert_eq!(tone_style(&to_nfd("thủy"), true), "thuỷ");
            assert_eq!(tone_style("", true), "");
        }

        #[test]
        fn visible_character_lengths() {
            let nfd = to_nfd("Việt");
            assert_eq!(glen(&nfd), 4);
            assert_eq!(glen("a\r\nb"), 3);
            assert_eq!(glen("👍🏽!"), 2);
            assert_eq!(stats(&nfd).graphemes, 4);
            assert!(stats(&nfd).chars > 4);
            // Sorting by length and the longest line see a decomposed word as its letters.
            assert_eq!(line_tool(&format!("abcde\n{nfd}"), Lines::ByLength, &lo()), format!("{nfd}\nabcde"));
            assert_eq!(longest_line(&format!("{nfd}\nabc")), (1, 4));
            // Aligned columns line up under decomposed letters.
            let t = write_table(&[vec![nfd.clone(), "x".into()], vec!["ab".into(), "y".into()]], TableOut::Aligned);
            assert_eq!(t, format!("{nfd}  x\nab    y"));
        }

        #[test]
        fn wrapping_keeps_characters_whole() {
            let w = to_nfd("ệệệệ");
            let parts = wrap_line(&w, 3);
            assert_eq!(parts.len(), 2);
            assert_eq!(glen(&parts[0]), 3);
            assert_eq!(parts.concat(), w);
            assert!(parts.iter().all(|p| !p.starts_with(is_mark)));
            assert_eq!(wrap_line("👍🏽👍🏽👍🏽", 2), vec!["👍🏽👍🏽", "👍🏽"]);
            // A no-break space does not break.
            assert_eq!(wrap_line("10\u{A0}000 đồng là", 9), vec!["10\u{A0}000", "đồng là"]);
        }

        #[test]
        fn reversing_text_keeps_characters_whole() {
            let s = format!("{} 👍🏽", to_nfd("Việt"));
            let r = reverse_graphemes(&s);
            assert_eq!(to_nfc(&r), "👍🏽 tệiV");
            assert_eq!(reverse_graphemes(&r), s);
            assert_eq!(line_tool("abc\r\nxy\r\n", Lines::ReverseText, &lo()), "cba\r\nyx\r\n");
            assert_eq!(reverse_graphemes(""), "");
        }

        #[test]
        fn more_cases() {
            assert_eq!(convert_case("Xin Chào ĐẸP", Case::Swap), "xIN cHÀO đẹp");
            assert_eq!(convert_case("userProfile ID", Case::Dot), "user.profile.id");
            assert_eq!(convert_case("a\nB c", Case::Dot), "a\nb.c");
            // A word boundary after a decomposed accent is still seen.
            assert_eq!(split_words(&to_nfd("caféBar")), vec![to_nfd("café"), "Bar".to_string()]);
        }

        #[test]
        fn match_counts_follow_the_replacement() {
            let f = Find { regex: true, ..fr(r"a\nb", "") };
            assert_eq!(match_counts("a\nb\na\nb", &f).unwrap(), (2, 2));
            assert_eq!(find_replace("a\nb\na\nb", &f).unwrap().1, 2);
            assert_eq!(match_counts("x x\nx", &fr("x", "")).unwrap(), (3, 2));
        }

        #[test]
        fn column_ranges_stop_at_the_last_column() {
            assert_eq!(parse_cols("1-9999", 3), Ok(vec![0, 1, 2]));
            assert_eq!(parse_cols("2-10000", 2), Ok(vec![1]));
            // A range starting past the end, or a single column past it, stays one empty column.
            assert_eq!(parse_cols("5-9", 3), Ok(vec![4]));
            assert_eq!(parse_cols("5", 3), Ok(vec![4]));
            let big = ColOpts { cols: "1-10000", ..co() };
            assert_eq!(columns_tool("a,b\nc,d", &big), Ok(("a\tb\nc\td".into(), 2, 2)));
        }

        fn preset(label: &str) -> &'static str {
            PRESETS.iter().find(|p| p.0 == label).unwrap().1
        }

        #[test]
        fn matches_are_extracted() {
            let re = |pat: &'static str| Find { regex: true, ..fr(pat, "") };
            let s = "Liên hệ: an.nguyen+cv@mail.example.vn, (xem https://vd.vn/a?b=1).\r\nGọi 090 123 4567 hoặc +84912345678; IP 192.168.1.10, không phải 999.1.1.1.\r\n";
            assert_eq!(extract_matches(s, &re(preset("Email"))).unwrap(), ("an.nguyen+cv@mail.example.vn".into(), 1));
            assert_eq!(extract_matches(s, &re(preset("URL"))).unwrap().0, "https://vd.vn/a?b=1");
            assert_eq!(extract_matches(s, &re(preset("SĐT"))).unwrap(), ("090 123 4567\r\n+84912345678".into(), 2));
            assert_eq!(extract_matches(s, &re(preset("IPv4"))).unwrap().0, "192.168.1.10");
            assert_eq!(extract_matches("ngày 05/12/2026 và 2026-12-15, 3.5", &re(preset("Ngày"))).unwrap().0, "05/12/2026\n2026-12-15");
            assert_eq!(extract_matches("giá -1.200,50 và 7", &re(preset("Số"))).unwrap().0, "-1.200,50\n7");
            // Empty matches are skipped; nothing to find gives nothing.
            assert_eq!(extract_matches("abc", &re("x*")).unwrap(), (String::new(), 0));
            assert_eq!(extract_matches("abc", &fr("", "")).unwrap(), (String::new(), 0));
            assert!(extract_matches("abc", &re("(")).is_err());
            for (_, pat) in PRESETS {
                assert!(regex::Regex::new(pat).is_ok(), "{pat}");
            }
        }

        #[test]
        fn cached_key_sorts_match_the_comparison() {
            let words = ["Đà", "da", "Da", "đá", "ă", "â", "a", "b", "Ñu", "nu", "Zeta", "zeta", "", "10", "2", "ê", "e", "K", "\u{212A}", "ô", "ơ", "o", "Ü", "u", "x y", "x"];
            let mut v: Vec<String> = Vec::new();
            for (i, a) in words.iter().enumerate() {
                for b in words.iter().skip(i % 5).step_by(5) {
                    v.push(format!("{a}{b}"));
                }
            }
            let mut want = v.clone();
            want.sort_by(|a, b| coll_cmp(a, b));
            let mut got = v.clone();
            sort_coll(&mut got);
            assert_eq!(got, want);
            let s = v.join("\n");
            want.reverse();
            assert_eq!(line_tool(&s, Lines::SortZa, &lo()), want.join("\n"));
            let mut by_len = v.clone();
            by_len.sort_by(|a, b| glen(a).cmp(&glen(b)).then_with(|| coll_cmp(a, b)));
            assert_eq!(line_tool(&s, Lines::ByLength, &lo()), by_len.join("\n"));
        }

        #[test]
        fn loose_keys_ignore_the_normalization_form() {
            let (nfc, nfd) = ("Việt Nam", to_nfd("Việt Nam"));
            // Loose: precomposed and decomposed spellings are the same line; strict: they differ.
            assert_eq!(line_tool(&format!("{nfc}\n{nfd} \n"), Lines::Dedupe, &LineOpts { loose: true, ..lo() }), format!("{nfc}\n"));
            assert_eq!(line_tool(&format!("{nfc}\n{nfd}"), Lines::Dedupe, &lo()), format!("{nfc}\n{nfd}"));
            let (out, st) = compare_lists(&format!("{nfd}\nHuế"), "việt nam", true, CmpOut::OnlyA);
            assert_eq!((out.as_str(), st.both), ("Huế", 1));
        }

        #[test]
        fn word_counts_keep_decomposed_accents() {
            let nfd = to_nfd("café");
            // The trailing accent is part of the word, and both spellings are one distinct word.
            let (distinct, avg) = word_shape(&format!("café {nfd} cafe"));
            assert_eq!(distinct, 2);
            assert!((avg - 4.0).abs() < 1e-9);
            assert_eq!(top_words(&format!("Café {nfd}"), 5), vec![("café".to_string(), 2)]);
            // Punctuation is still trimmed; a lone mark or symbol is not a word.
            assert_eq!(word_shape("(xin) \u{301} -- chào!").0, 2);
        }
    }
}
// ---- ops end

use ops::{Case, LoremLang, LoremUnit};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
enum Cat {
    Case,
    Viet,
    Lines,
    Find,
    Lorem,
    Stats,
    /// CSV / TSV: convert a table, split fields into lines, join lines.
    Columns,
    /// Escape or unescape for JSON, SQL and regex strings.
    Escape,
    /// Two lists: only in A, only in B, in both.
    Compare,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
enum Viet {
    NoAccent,
    Slug,
    Nfc,
    Nfd,
    Tcvn3,
    Vni,
    /// Tone on the second vowel of oa / oe / uy: hoà, khoẻ, thuỷ.
    ToneNew,
    /// Tone on the first vowel: hòa, khỏe, thủy.
    ToneOld,
}

/// Everything that decides the output besides the input text; also what is saved between runs.
#[derive(Clone, PartialEq, Hash, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Opts {
    cat: Cat,
    case: Case,
    viet: Viet,
    lines: ops::Lines,
    prefix: String,
    suffix: String,
    start: i64,
    shuffle_seed: u64,
    find: String,
    replace: String,
    regex: bool,
    ignore_case: bool,
    whole_word: bool,
    lorem_lang: LoremLang,
    lorem_unit: LoremUnit,
    lorem_count: u32,
    lorem_classic: bool,
    lorem_seed: u64,
    /// Duplicate line tools ignore case and surrounding spaces.
    line_loose: bool,
    wrap_width: u32,
    find_mode: ops::FindMode,
    /// Extracted matches are listed once each.
    find_unique: bool,
    /// Numbering format ({n}, {a}, {A}, {i}, {I}, {line}), zero padding, empty lines skipped.
    num_fmt: String,
    num_zero: bool,
    num_skip_empty: bool,
    col_mode: ops::ColMode,
    col_from: ops::Delim,
    col_to: ops::TableOut,
    col_spec: String,
    join_sep: String,
    join_quote: ops::Quote,
    join_paren: bool,
    col_trim: bool,
    col_skip_empty: bool,
    esc_lang: ops::EscLang,
    /// Unescape instead of escape.
    esc_back: bool,
    cmp_out: ops::CmpOut,
    cmp_loose: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            cat: Cat::Case,
            case: Case::Upper,
            viet: Viet::NoAccent,
            lines: ops::Lines::SortAz,
            prefix: String::new(),
            suffix: String::new(),
            start: 1,
            shuffle_seed: 1,
            find: String::new(),
            replace: String::new(),
            regex: false,
            ignore_case: true,
            whole_word: false,
            lorem_lang: LoremLang::Vietnamese,
            lorem_unit: LoremUnit::Paragraphs,
            lorem_count: 3,
            lorem_classic: true,
            lorem_seed: 1,
            line_loose: false,
            wrap_width: 80,
            find_mode: ops::FindMode::Replace,
            find_unique: false,
            num_fmt: "{n}. ".into(),
            num_zero: false,
            num_skip_empty: false,
            col_mode: ops::ColMode::Convert,
            col_from: ops::Delim::Auto,
            col_to: ops::TableOut::Aligned,
            col_spec: String::new(),
            join_sep: ", ".into(),
            join_quote: ops::Quote::None,
            join_paren: false,
            col_trim: true,
            col_skip_empty: true,
            esc_lang: ops::EscLang::Json,
            esc_back: false,
            cmp_out: ops::CmpOut::OnlyA,
            cmp_loose: true,
        }
    }
}

/// The result of one run: the output, and a note or an error for the status line.
#[derive(Default, Clone)]
struct Outcome {
    text: String,
    note: Option<String>,
    error: Option<String>,
    /// The find tool's matches, to mark them in the input.
    marks: Vec<std::ops::Range<usize>>,
    /// What is probably wrong with the replacement (all of it, one per line).
    warn: Option<String>,
}

/// Runs the chosen tool on the input (and on list B for the list comparison).
fn run(o: &Opts, input: &str, list_b: &str) -> Outcome {
    let text = match o.cat {
        Cat::Case => ops::convert_case(input, o.case),
        Cat::Viet => match o.viet {
            Viet::NoAccent => ops::remove_accents(input),
            Viet::Slug => ops::slugify(input),
            Viet::Nfc => ops::to_nfc(input),
            // Every script; `ops::to_nfd` is Latin only, for removing accents.
            Viet::Nfd => crate::tb_unicode::to_nfd_all(input),
            Viet::Tcvn3 => ops::tcvn3_to_unicode(input),
            Viet::Vni => ops::vni_to_unicode(input),
            Viet::ToneNew => ops::tone_style(input, true),
            Viet::ToneOld => ops::tone_style(input, false),
        },
        Cat::Lines => {
            let lo = ops::LineOpts {
                prefix: &o.prefix,
                suffix: &o.suffix,
                start: o.start,
                seed: o.shuffle_seed,
                loose: o.line_loose,
                width: o.wrap_width.clamp(1, 10_000) as usize,
                num_fmt: &o.num_fmt,
                num_zero: o.num_zero,
                num_skip_empty: o.num_skip_empty,
            };
            ops::line_tool(input, o.lines, &lo)
        }
        Cat::Find => {
            let f = ops::Find { find: &o.find, replace: &o.replace, regex: o.regex, ignore_case: o.ignore_case, whole_word: o.whole_word };
            let r = match ops::find_scan(input, &f, o.find_mode) {
                Ok(r) => r,
                Err(e) => return Outcome { error: Some(first_line(&e)), ..Outcome::default() },
            };
            let (text, left) = match o.find_mode {
                ops::FindMode::Replace => (r.text, None),
                ops::FindMode::KeepLines | ops::FindMode::DropLines => (r.text, Some(r.kept)),
                // One line per match: the count of lines left is the number of matches shown.
                ops::FindMode::Extract if o.find_unique => {
                    let (text, k) = ops::unique_lines(&r.text);
                    (text, Some(k))
                }
                ops::FindMode::Extract => (r.text, None),
            };
            let note = (!o.find.is_empty()).then(|| match left {
                None => tf(format!("{} chỗ khớp trên {} dòng", r.matches, r.lines)),
                Some(k) => tf(format!("{} chỗ khớp trên {} dòng · còn {} dòng", r.matches, r.lines, k)),
            });
            let warns = if o.find_mode == ops::FindMode::Replace { ops::replacement_warnings(&f) } else { Vec::new() };
            let marks = if input.len() <= MARK_BYTES { r.marks } else { Vec::new() };
            return Outcome { text, note, error: None, marks, warn: (!warns.is_empty()).then(|| warns.join("\n")) };
        }
        Cat::Lorem => ops::lorem(o.lorem_lang, o.lorem_unit, o.lorem_count as usize, o.lorem_seed, o.lorem_classic),
        Cat::Stats => String::new(),
        Cat::Columns => {
            let co = ops::ColOpts {
                mode: o.col_mode,
                from: o.col_from,
                to: o.col_to,
                cols: &o.col_spec,
                sep: &o.join_sep,
                quote: o.join_quote,
                paren: o.join_paren,
                trim: o.col_trim,
                skip_empty: o.col_skip_empty,
            };
            return match ops::columns_tool(input, &co) {
                Ok((text, n, cols)) => {
                    let note = if input.is_empty() {
                        None
                    } else if o.col_mode == ops::ColMode::Convert {
                        Some(tf(format!("{n} dòng × {cols} cột")))
                    } else {
                        Some(tf(format!("{n} mục")))
                    };
                    Outcome { text, note, ..Outcome::default() }
                }
                Err(part) => Outcome { error: Some(tf(format!("Cột \"{part}\" không hợp lệ: dùng số từ 1, ví dụ 1,3-5 hoặc 2-"))), ..Outcome::default() },
            };
        }
        Cat::Escape => {
            if !o.esc_back {
                ops::escape(input, o.esc_lang)
            } else {
                return match ops::unescape(input, o.esc_lang) {
                    Ok(text) => Outcome { text, ..Outcome::default() },
                    Err((pos, seq)) => Outcome { error: Some(tf(format!("Chuỗi thoát \"{seq}\" ở vị trí {pos} không hợp lệ"))), ..Outcome::default() },
                };
            }
        }
        Cat::Compare => {
            let (text, st) = ops::compare_lists(input, list_b, o.cmp_loose, o.cmp_out);
            let note = (st.a + st.b > 0).then(|| tf(format!("A: {} · B: {} · chỉ A: {} · chỉ B: {} · cả hai: {}", st.a, st.b, st.only_a, st.only_b, st.both)));
            return Outcome { text, note, ..Outcome::default() };
        }
    };
    Outcome { text, ..Outcome::default() }
}

/// The regex crate's errors span several lines with a caret; the last line says what is wrong.
fn first_line(e: &str) -> String {
    e.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(e).trim().trim_start_matches("error: ").to_string()
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-text.json")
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

fn load_opts() -> Opts {
    if cfg!(test) {
        return Opts::default();
    }
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn save_opts(o: &Opts) {
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(t) = serde_json::to_string(o) {
        let _ = crate::theme::write_atomic(&saved_path(), &t);
    }
}

const SAMPLE: &str = "Xin chào thế giới! Đây là công cụ xử lý văn bản.\nTiếng Việt có dấu: Đà Nẵng, Huế, Hà Nội.\nchương 10\nchương 2\nchương 1\nuserProfileId\nMAX_RETRY_COUNT\n";

/// The sample for the chosen tool, and list B for the comparison: the general one has no table to
/// convert, no e-mail to extract and nothing to unescape.
fn sample(o: &Opts) -> (&'static str, &'static str) {
    let a = match o.cat {
        Cat::Compare => return ("Hà Nội\nHuế\nĐà Nẵng\nCần Thơ\n", "huế\nCần Thơ\nĐà Lạt\n"),
        Cat::Viet if o.viet == Viet::Tcvn3 => "Céng hßa x· héi chñ nghÜa ViÖt Nam\n",
        Cat::Viet if o.viet == Viet::Vni => "Coäng hoøa xaõ hoäi chuû nghóa Vieät Nam\n",
        Cat::Viet if o.viet == Viet::ToneOld => "Hoà bình, sức khoẻ, thuỷ triều, quý khách\n",
        Cat::Viet if o.viet == Viet::ToneNew => "Hòa bình, sức khỏe, thủy triều, quý khách\n",
        Cat::Columns if o.col_mode == ops::ColMode::Join => "Hà Nội\nHuế\nĐà Nẵng\nCần Thơ\n",
        Cat::Columns => "Mã,Họ tên,Thành phố,Số tiền\n1,Nguyễn Văn An,Hà Nội,1200000\n2,\"Trần, Thị Bình\",Đà Nẵng,85000\n3,Lê Cường,Cần Thơ,430500\n",
        Cat::Find => "Liên hệ: an.nguyen@example.vn, 0901 234 567\nHỗ trợ: hotro@example.com hoặc https://example.com/lien-he\nGửi lại cho an.nguyen@example.vn trước 24/12/2026\nMáy chủ 192.168.1.10, phiên bản 3.5\n",
        Cat::Escape => match (o.esc_lang, o.esc_back) {
            (_, false) => "Cô ấy nói: \"Xin chào!\"\nĐường dẫn: C:\\Temp\\new\nO'Brien (100%)\n",
            (ops::EscLang::Json, true) => r#""Xin ch\u00e0o\n\"th\u1ebf gi\u1edbi\" \ud83d\ude00""#,
            (ops::EscLang::Sql, true) => "'O''Brien nói ''xin chào'''",
            (ops::EscLang::Regex, true) => r"3\.5 \+ 1\.5 = 5 \(\d+\)",
        },
        _ => SAMPLE,
    };
    (a, "")
}

pub struct State {
    input: String,
    /// Bumped on every change of `input`.
    gen: u64,
    opts: Opts,
    /// What `out` was computed from: (input gen, options).
    done: Option<(u64, Opts)>,
    out: Outcome,
    /// The counts of `out.text`.
    out_stats: ops::Stats,
    /// A run on the worker thread: what it was started for, and where its result comes.
    job: Option<((u64, Opts), mpsc::Receiver<Done>)>,
    /// The options as last saved.
    saved: Opts,
    /// The counts of the input, for the input generation they were taken at.
    in_stats: (u64, ops::Stats),
    /// The Stats tab's word frequencies and shapes, for the input generation they were taken at.
    in_extra: Option<(u64, Extra)>,
    /// The output pane's count line, taken whenever the output changes.
    out_info: String,
    /// The second list of the list comparison (a change bumps `gen` too).
    list_b: String,
    /// When the options first differed from the saved ones (saving waits a moment, so typing a
    /// pattern does not write the file on every key).
    save_at: Option<f64>,
    /// The name of the file dropped into the input, while the input came from it.
    file_name: Option<String>,
    /// The input and list B before the last change made by a button (clear, sample, swap, a
    /// dropped file): those replace the text outside the editor, so its own Ctrl+Z cannot.
    undo: Option<(String, String)>,
    /// List B's count line, for the input generation it was taken at.
    b_info: (u64, String),
}

/// Matches are marked in the input up to this many bytes of text: the marks are laid out with the
/// text on the UI thread.
const MARK_BYTES: usize = 64 * 1024;
/// A regex runs on the worker from this many bytes: some patterns take time quadratic in the text.
const REGEX_BIG: usize = 8 * 1024;
/// Only this much of a text is put in an editor, which lays all of it out: 20 MB froze the page.
const SHOW_MAX: usize = 512 * 1024;

/// Files bigger than this are not loaded into the input.
const MAX_FILE: u64 = 20 * 1024 * 1024;

/// The start of a text file, for a page that puts it in an editor (Regex, Unicode).
pub(crate) struct TextHead {
    pub name: String,
    pub text: String,
    /// Places that could not be decoded, shown as U+FFFD.
    pub bad: usize,
    /// The file starts with a UTF-8 byte order mark (not in `text`).
    pub bom: bool,
    /// The file is longer than what was read: its size.
    pub cut: Option<u64>,
}

/// Reads at most `max` bytes of the text file at `path`.
pub(crate) fn read_text_head(path: &std::path::Path, max: usize) -> Result<TextHead, String> {
    use std::io::Read;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let fail = |e: std::io::Error| tf(format!("Không đọc được {name}: {e}"));
    let meta = std::fs::metadata(path).map_err(fail)?;
    if !meta.is_file() {
        return Err(t("Hãy chọn một tệp, không phải thư mục").to_string());
    }
    let mut b = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(max as u64 + 1).read_to_end(&mut b)).map_err(fail)?;
    let cut = (b.len() > max).then(|| meta.len().max(b.len() as u64));
    let (text, bad, bom) = text_head(&b, max);
    Ok(TextHead { name, text, bad, bom, cut })
}

/// The first `max` bytes of `b` as text (UTF-8, or UTF-16 with a byte order mark), the places that
/// could not be decoded, and whether a UTF-8 byte order mark was dropped. What is cut ends with a
/// whole line, or between two characters when the last line is a very long one.
fn text_head(b: &[u8], max: usize) -> (String, usize, bool) {
    let cut = b.len() > max;
    let b = &b[..b.len().min(max)];
    let utf16 = |rest: &[u8], le: bool| {
        let mut u: Vec<u16> = rest.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        let odd = rest.len() % 2 == 1 && !cut;
        if cut {
            let line = u.iter().rposition(|&x| x == 10).filter(|i| *i >= u.len() / 2);
            match line {
                Some(i) => u.truncate(i + 1),
                None if u.last().is_some_and(|x| (0xD800..0xDC00).contains(x)) => drop(u.pop()),
                None => {}
            }
        }
        let mut bad = usize::from(odd);
        let mut s: String = char::decode_utf16(u)
            .map(|r| {
                r.unwrap_or_else(|_| {
                    bad += 1;
                    '\u{FFFD}'
                })
            })
            .collect();
        if odd {
            s.push('\u{FFFD}');
        }
        (s, bad, false)
    };
    match b {
        [0xFF, 0xFE, rest @ ..] => return utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => return utf16(rest, false),
        _ => {}
    }
    let (mut b, bom) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).map_or((b, false), |r| (r, true));
    if cut {
        if let Some(i) = b.iter().rposition(|&c| c == b'\n').filter(|i| *i >= b.len() / 2) {
            b = &b[..=i];
        } else if let Some(i) = b.iter().rposition(|c| c & 0xC0 != 0x80) {
            // The last character may have lost its end.
            if std::str::from_utf8(&b[i..]).is_err_and(|e| e.error_len().is_none()) {
                b = &b[..i];
            }
        }
    }
    let bad = b.utf8_chunks().filter(|c| !c.invalid().is_empty()).count();
    (String::from_utf8_lossy(b).into_owned(), bad, bom)
}

/// A file dragged over the page `area`: `hint` is painted while it hovers; the file once dropped.
pub(crate) fn dropped_text_file(ui: &egui::Ui, p: &Palette, area: egui::Rect, hint: &str) -> Option<std::path::PathBuf> {
    let (hovering, dropped, pos) = ui.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.first().map(|f| f.path().to_path_buf()), i.pointer.latest_pos()));
    if !pos.is_none_or(|q| area.contains(q)) {
        return None;
    }
    if hovering {
        let r = area.shrink(6.0);
        ui.painter().rect_filled(r, 10.0, p.bg.gamma_multiply(0.92));
        ui.painter().rect(r, 10.0, kit::accent_bg(p), Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, hint, egui::FontId::proportional(15.0), p.accent);
    }
    dropped.filter(|f| !f.as_os_str().is_empty())
}

/// The counts the Stats tab adds to `ops::Stats`.
#[derive(Clone, Default)]
struct Extra {
    top: Vec<(String, usize)>,
    /// (line number, characters).
    longest: (usize, usize),
    distinct: usize,
    avg_word: f64,
}

fn extra_of(s: &str) -> Extra {
    let (distinct, avg_word) = ops::word_shape(s);
    Extra { top: ops::top_words(s, 10), longest: ops::longest_line(s), distinct, avg_word }
}

/// What a worker run gives back: the output and its counts, and for a big input the input's
/// counts too (taken there, not on the UI thread on every key press).
struct Done {
    out: Outcome,
    out_stats: ops::Stats,
    in_stats: Option<ops::Stats>,
    extra: Option<Extra>,
}

/// The worker's run: the tool (none on the Stats tab), then the counts asked for.
fn run_big(o: &Opts, input: &str, list_b: &str, want_stats: bool, want_extra: bool) -> Done {
    let out = if o.cat == Cat::Stats { Outcome::default() } else { run(o, input, list_b) };
    let out_stats = ops::stats(&out.text);
    Done { out, out_stats, in_stats: want_stats.then(|| ops::stats(input)), extra: want_extra.then(|| extra_of(input)) }
}

impl Default for State {
    fn default() -> Self {
        let opts = load_opts();
        // DEVSUITE_NATIVE_TEXT_DEMO (screenshot runs only): start with the chosen tool's sample.
        let demo = !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() && std::env::var_os("DEVSUITE_NATIVE_TEXT_DEMO").is_some();
        let (input, list_b) = if demo { sample(&opts) } else { ("", "") };
        let (input, list_b) = (input.to_string(), list_b.to_string());
        State {
            input,
            gen: 1,
            saved: opts.clone(),
            opts,
            done: None,
            out: Outcome::default(),
            out_stats: ops::Stats::default(),
            job: None,
            in_stats: (0, ops::Stats::default()),
            in_extra: None,
            out_info: String::new(),
            list_b,
            save_at: None,
            file_name: None,
            undo: None,
            b_info: (0, String::new()),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // Options changed in the last moment before closing (still waiting out the save delay)
        // are written now instead of being lost.
        if self.opts != self.saved {
            save_opts(&self.opts);
        }
    }
}

impl State {
    fn set_out(&mut self, out: Outcome) {
        let st = ops::stats(&out.text);
        self.set_out_counted(out, st);
    }

    fn set_out_counted(&mut self, out: Outcome, st: ops::Stats) {
        self.out_info = count_line(&st);
        self.out_stats = st;
        self.out = out;
    }

    /// The input is big enough that its counts and the tools run on a worker.
    fn big(&self) -> bool {
        self.input.len() + self.list_b.len() >= BIG
    }

    /// The input's counts (and the Stats tab's extras) are behind the input.
    fn counts_stale(&self) -> bool {
        self.in_stats.0 != self.gen || (self.opts.cat == Cat::Stats && self.in_extra.as_ref().is_none_or(|e| e.0 != self.gen))
    }

    fn set_input(&mut self, s: String) {
        self.input = s;
        self.gen += 1;
        self.file_name = None;
    }

    /// Puts in the chosen tool's sample; list B is only touched when it is on screen.
    fn insert_sample(&mut self) {
        let (a, b) = sample(&self.opts);
        self.remember();
        self.set_input(a.to_string());
        if self.opts.cat == Cat::Compare {
            self.list_b = b.to_string();
        }
    }

    /// Keeps the texts for undo before a button replaces them (nothing to keep when both are
    /// empty).
    fn remember(&mut self) {
        if !(self.input.is_empty() && self.list_b.is_empty()) {
            self.undo = Some((self.input.clone(), self.list_b.clone()));
        }
    }

    /// Brings back the texts kept by `remember`; the current ones are kept in their place, so a
    /// second click redoes and nothing is lost.
    fn undo(&mut self) {
        let Some((a, b)) = self.undo.take() else { return };
        self.remember();
        self.set_input(a);
        self.list_b = b;
    }

    /// The tool runs on the worker: a big text, or a regex on more than a little.
    fn slow(&self) -> bool {
        self.big() || (self.opts.cat == Cat::Find && self.opts.regex && !self.opts.find.is_empty() && self.input.len() > REGEX_BIG)
    }

    /// Saves the options once they have stayed changed for a moment.
    fn persist(&mut self, ctx: &egui::Context) {
        if self.opts == self.saved {
            self.save_at = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let at = *self.save_at.get_or_insert(now);
        if now - at >= 0.8 {
            save_opts(&self.opts);
            self.saved = self.opts.clone();
            self.save_at = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(850));
        }
    }

    /// A text file dropped on the page becomes the input (list A when comparing).
    fn dropped_file(&mut self, ctx: &egui::Context) {
        let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty())) else { return };
        self.open_file(ctx, &path);
    }

    fn pick_file(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().set_title(t("Mở tệp văn bản")).pick_file() {
            self.open_file(ctx, &path);
        }
    }

    /// Writes the output to a file picked in a dialog.
    fn save_output(&mut self, ctx: &egui::Context) {
        // As in `copy_output`: never the output of the text before.
        self.refresh(ctx);
        if self.job.is_some() {
            return kit::toast(ctx, kit::Kind::Info, t("Đang xử lý, chưa lưu được: thử lại khi xong"));
        }
        let nothing = if self.opts.cat == Cat::Stats { self.input.is_empty() } else { self.out.text.is_empty() };
        if nothing {
            return kit::toast(ctx, kit::Kind::Info, t("Không có gì để lưu"));
        }
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu kết quả ra tệp")).set_file_name("result.txt").save_file() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match crate::theme::write_atomic(&path, &self.output_text()) {
            Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {name}"))),
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được: {e}"))),
        }
    }

    fn open_file(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_FILE {
            kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp {name} quá lớn ({} MB, tối đa 20 MB)", size / (1024 * 1024))));
            return;
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                let (text, lossy) = ops::decode_text(&bytes);
                if text.contains('\0') {
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Tệp {name} không phải văn bản")));
                    return;
                }
                self.remember();
                self.set_input(text);
                self.file_name = Some(name.clone());
                if lossy {
                    kit::toast(ctx, kit::Kind::Info, tf(format!("Đã mở {name}; một số byte không phải UTF-8 đã được thay bằng �")));
                } else {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã mở {name}")));
                }
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được {name}: {e}"))),
        }
    }

    /// Recomputes the output when the input or an option changed: here for small inputs, on a
    /// worker thread for big ones (the old output stays until the new one arrives).
    fn refresh(&mut self, ctx: &egui::Context) {
        let big = self.big();
        // A small input is counted here; a big one on the worker with its output (counting 20 MB
        // on the UI thread on every key press froze the page).
        if !big {
            if self.in_stats.0 != self.gen {
                self.in_stats = (self.gen, ops::stats(&self.input));
            }
            if self.opts.cat == Cat::Stats && self.in_extra.as_ref().is_none_or(|e| e.0 != self.gen) {
                self.in_extra = Some((self.gen, extra_of(&self.input)));
            }
        }
        if let Some((key, rx)) = &self.job {
            let g = key.0;
            match rx.try_recv() {
                Ok(d) => {
                    self.done = Some(key.clone());
                    self.job = None;
                    if let Some(st) = d.in_stats {
                        self.in_stats = (g, st);
                    }
                    if let Some(x) = d.extra {
                        self.in_extra = Some((g, x));
                    }
                    self.set_out_counted(d.out, d.out_stats);
                }
                // The worker died without an answer: say so for this key instead of starting a
                // new worker on every frame (its counts are marked done too, as empty).
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.done = Some(key.clone());
                    self.job = None;
                    if self.in_stats.0 != g {
                        self.in_stats = (g, ops::Stats::default());
                    }
                    if self.opts.cat == Cat::Stats && self.in_extra.as_ref().is_none_or(|e| e.0 != g) {
                        self.in_extra = Some((g, Extra::default()));
                    }
                    self.set_out(Outcome { error: Some(t("Không xử lý được văn bản này").to_string()), ..Outcome::default() });
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let key = (self.gen, self.opts.clone());
        // One worker at a time: while one runs (even for older text) the next run waits for it,
        // so typing into a big text does not start a thread per key press. Its end repaints.
        // Quick work does not wait: a slow regex kept every other tool from showing anything.
        if self.job.is_some() {
            if self.slow() {
                return;
            }
            self.job = None;
        }
        let stale = big && self.counts_stale();
        if self.done.as_ref() == Some(&key) && !stale {
            return;
        }
        if !big && self.opts.cat == Cat::Stats {
            self.done = Some(key);
            self.set_out(Outcome::default());
            return;
        }
        if !self.slow() || (self.opts.cat == Cat::Lorem && !stale) {
            let out = run(&self.opts, &self.input, &self.list_b);
            self.set_out(out);
            self.done = Some(key);
            self.job = None;
        } else {
            let (tx, rx) = mpsc::channel();
            let want_stats = self.in_stats.0 != self.gen;
            let want_extra = self.opts.cat == Cat::Stats && self.in_extra.as_ref().is_none_or(|e| e.0 != self.gen);
            let (o, input, b, ctx) = (self.opts.clone(), self.input.clone(), self.list_b.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(run_big(&o, &input, &b, want_stats, want_extra));
                ctx.request_repaint();
            });
            self.job = Some((key, rx));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        // Kept from before the toolbar: a control wider than the page must not widen the panes too.
        let page_w = ui.available_width();
        let narrow = page_w < NARROW;
        self.shortcuts(&ctx);
        let bar = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.toolbar(ui, p, narrow);
        });
        // The frame's own rect: the page's can be the whole window.
        let r = bar.response.rect;
        ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.border));
        self.refresh(&ctx);
        self.persist(&ctx);
        self.dropped_file(&ctx);

        // The status bar is an 18 px row in a frame with 3 px margins; the spacing egui adds
        // between the body and the bar counts too (the bar's text was cut at the window's edge).
        let gap = ui.spacing().item_spacing.y;
        let avail = ui.available_size();
        let body = egui::vec2(page_w, (avail.y - BAR_H - gap).max(120.0));
        let body_rect = ui
            .allocate_ui_with_layout(body, egui::Layout::top_down(egui::Align::Min), |ui| {
                // 5 px above and below: with the spacing around the body that makes 10 on every side.
                egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 5)).show(ui, |ui| {
                    let size = ui.available_size();
                    self.panes(ui, p, size, narrow);
                });
            })
            .response
            .rect;
        // A file dragged over the page: say what dropping it does.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = body_rect.shrink(6.0);
            ui.painter().rect(r, 10.0, kit::accent_bg(p).gamma_multiply(0.92), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, t("Thả tệp văn bản để mở làm đầu vào"), egui::FontId::proportional(15.0), p.accent);
        }
        ui.scope(|ui| {
            ui.set_max_width(page_w);
            ui.spacing_mut().interact_size.y = BAR_H - 6.0;
            self.status(ui, p);
        });
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let copy = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C);
        let swap = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S);
        if ctx.input_mut(|i| i.consume_shortcut(&copy)) {
            self.copy_output(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&swap)) {
            self.swap();
        }
        // After the ones with Shift, which these would match too.
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O))) {
            self.pick_file(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S))) {
            self.save_output(ctx);
        }
    }

    fn output_text(&self) -> String {
        if self.opts.cat == Cat::Stats {
            stats_report(&self.in_stats.1, self.in_extra.as_ref().filter(|e| e.0 == self.gen).map(|e| &e.1))
        } else {
            self.out.text.clone()
        }
    }

    fn copy_output(&mut self, ctx: &egui::Context) {
        // The keys come before this frame's refresh, and a worker leaves the previous output in
        // place while it runs: that one was copied as if it were the new result.
        self.refresh(ctx);
        if self.job.is_some() {
            kit::toast(ctx, kit::Kind::Info, t("Đang xử lý, chưa sao chép được: thử lại khi xong"));
            return;
        }
        let s = self.output_text();
        if s.is_empty() {
            kit::toast(ctx, kit::Kind::Info, t("Không có gì để sao chép"));
        } else {
            ctx.copy_text(s);
            kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
        }
    }

    /// The output becomes the input, so tools can be chained.
    fn swap(&mut self) {
        // Ctrl+Shift+S works even when the button is disabled: an empty output (an invalid
        // regex, nothing in common) used to replace the input with nothing.
        if self.opts.cat == Cat::Stats || self.job.is_some() || self.out.text.is_empty() || self.out.error.is_some() {
            return;
        }
        self.remember();
        let out = std::mem::take(&mut self.out.text);
        let old = std::mem::replace(&mut self.input, out);
        // The counts swap with the texts (no recount of a big text on the UI thread).
        let old_stats = if self.in_stats.0 == self.gen { self.in_stats.1 } else { ops::stats(&old) };
        self.file_name = None;
        self.gen += 1;
        self.in_stats = (self.gen, self.out_stats);
        self.out.text = old;
        self.out_stats = old_stats;
        self.out_info = count_line(&old_stats);
        self.done = None;
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        let cats = [
            (Cat::Case, t("Chữ hoa/thường")),
            (Cat::Viet, t("Tiếng Việt")),
            (Cat::Lines, t("Các dòng")),
            (Cat::Find, t("Tìm & thay")),
            (Cat::Columns, t("Cột / CSV")),
            (Cat::Escape, t("Thoát chuỗi")),
            (Cat::Compare, t("So sánh danh sách")),
            (Cat::Lorem, t("Lorem ipsum")),
            (Cat::Stats, t("Thống kê")),
        ];
        ui.spacing_mut().interact_size.y = 30.0;
        // Nine tools only fit in a row on a wide window.
        if narrow || ui.available_width() < 1000.0 {
            let cur = cats.iter().find(|c| c.0 == self.opts.cat).map_or("", |c| c.1);
            egui::ComboBox::from_id_salt("tb-text-cat").selected_text(cur).width(ui.available_width().min(260.0)).show_ui(ui, |ui| {
                for (c, l) in cats {
                    ui.selectable_value(&mut self.opts.cat, c, l);
                }
            });
        } else {
            kit::seg(ui, p, &mut self.opts.cat, &cats);
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            match self.opts.cat {
                Cat::Case => {
                    for (c, l) in [
                        (Case::Upper, t("CHỮ HOA")),
                        (Case::Lower, t("chữ thường")),
                        (Case::Title, t("Viết Hoa Từ")),
                        (Case::Sentence, t("Viết hoa câu")),
                        (Case::Camel, "camelCase"),
                        (Case::Pascal, "PascalCase"),
                        (Case::Snake, "snake_case"),
                        (Case::Kebab, "kebab-case"),
                        (Case::Constant, "CONSTANT_CASE"),
                        (Case::Dot, "dot.case"),
                        (Case::Swap, t("đẢO hOA/tHƯỜNG")),
                    ] {
                        if chip(ui, p, l, self.opts.case == c).clicked() {
                            self.opts.case = c;
                        }
                    }
                }
                Cat::Viet => {
                    for (v, l, tip) in [
                        (Viet::NoAccent, t("Bỏ dấu"), t("Tiếng Việt → Tieng Viet (cả đ/Đ)")),
                        (Viet::Slug, t("Slug"), t("Xin chào thế giới → xin-chao-the-gioi, từng dòng")),
                        (Viet::Nfc, t("Dựng sẵn (NFC)"), t("Ghép chữ và dấu thành một ký tự dựng sẵn")),
                        (Viet::Nfd, t("Tổ hợp (NFD)"), t("Tách chữ thành ký tự gốc và dấu tổ hợp")),
                        (Viet::Tcvn3, t("TCVN3 → Unicode"), t("Văn bản gõ bằng phông .Vn (ABC), ví dụ \"TiÕng ViÖt\"")),
                        (Viet::Vni, t("VNI → Unicode"), t("Văn bản gõ bằng phông VNI-Windows, ví dụ \"Tieáng Vieät\"")),
                        (Viet::ToneNew, t("Dấu kiểu mới (hoà)"), t("Đặt dấu thanh ở nguyên âm sau của oa, oe, uy: hoà, khoẻ, thuỷ. Kết quả ở dạng NFC")),
                        (Viet::ToneOld, t("Dấu kiểu cũ (hòa)"), t("Đặt dấu thanh ở nguyên âm trước của oa, oe, uy: hòa, khỏe, thủy. Kết quả ở dạng NFC")),
                    ] {
                        if chip(ui, p, l, self.opts.viet == v).on_hover_text(tip).clicked() {
                            self.opts.viet = v;
                        }
                    }
                }
                Cat::Lines => self.lines_bar(ui, p),
                Cat::Find => self.find_bar(ui, p),
                Cat::Lorem => self.lorem_bar(ui, p),
                Cat::Columns => self.columns_bar(ui, p),
                Cat::Escape => self.escape_bar(ui, p),
                Cat::Compare => self.compare_bar(ui, p),
                Cat::Stats => {
                    lbl(ui, p, t("Số liệu của văn bản đầu vào, cập nhật khi gõ."));
                }
            }
        });
    }

    fn lines_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use ops::Lines as L;
        for (v, l) in [
            (L::SortAz, t("A → Z")),
            (L::SortZa, t("Z → A")),
            (L::Natural, t("Tự nhiên")),
            (L::ByLength, t("Theo độ dài")),
            (L::Reverse, t("Đảo ngược")),
            (L::Dedupe, t("Bỏ trùng")),
            (L::RemoveEmpty, t("Bỏ dòng trống")),
            (L::Trim, t("Cắt khoảng trắng")),
            (L::Squeeze, t("Gộp khoảng trắng")),
            (L::Affix, t("Tiền tố/hậu tố")),
            (L::Number, t("Đánh số")),
            (L::Shuffle, t("Xáo trộn")),
            (L::Unique, t("Chỉ dòng không trùng")),
            (L::CountDup, t("Đếm lần xuất hiện")),
            (L::Wrap, t("Ngắt dòng")),
            (L::ReverseText, t("Đảo chữ")),
        ] {
            let tip = match v {
                L::Unique => t("Chỉ giữ những dòng xuất hiện đúng một lần"),
                L::CountDup => t("Mỗi dòng một lần kèm số lần xuất hiện, nhiều nhất trước"),
                L::Wrap => t("Ngắt dòng dài ở N ký tự, giữ thụt đầu dòng"),
                L::Squeeze => t("Nhiều dấu cách hoặc tab liền nhau thành một dấu cách; cắt hai đầu dòng"),
                L::ReverseText => t("Viết ngược từng dòng, giữ nguyên chữ có dấu và emoji"),
                L::ByLength => t("Sắp theo số ký tự hiển thị, ngắn trước"),
                _ => "",
            };
            let r = chip(ui, p, l, self.opts.lines == v);
            let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
            if r.clicked() {
                self.opts.lines = v;
            }
        }
        if matches!(self.opts.lines, L::Dedupe | L::Unique | L::CountDup) {
            next_row(ui);
            check(ui, &mut self.opts.line_loose, t("Không phân biệt hoa/thường và khoảng trắng đầu/cuối")).on_hover_text(t("Chữ dựng sẵn (NFC) và tổ hợp (NFD) cũng coi là một"));
        }
        match self.opts.lines {
            L::Wrap => {
                next_row(ui);
                lbl(ui, p, t("Độ rộng"));
                ui.add_sized([70.0, 30.0], egui::DragValue::new(&mut self.opts.wrap_width).range(1..=10_000).speed(0.3));
                lbl(ui, p, t("ký tự"));
                for w in [40u32, 72, 80, 100, 120] {
                    if chip(ui, p, &w.to_string(), self.opts.wrap_width == w).clicked() {
                        self.opts.wrap_width = w;
                    }
                }
            }
            L::Affix => {
                next_row(ui);
                lbl(ui, p, t("Tiền tố"));
                field(ui, &mut self.opts.prefix, 140.0, "- ");
                lbl(ui, p, t("Hậu tố"));
                field(ui, &mut self.opts.suffix, 140.0, ",");
            }
            L::Number => {
                next_row(ui);
                lbl(ui, p, t("Bắt đầu từ"));
                ui.add_sized([70.0, 30.0], egui::DragValue::new(&mut self.opts.start).range(-1_000_000..=1_000_000).speed(0.2));
                lbl(ui, p, t("Mẫu số"));
                field(ui, &mut self.opts.num_fmt, 110.0, "{n}. ").on_hover_text(t("{n} số · {a} {A} chữ cái · {i} {I} số La Mã · {line} vị trí của dòng (mặc định ở sau)"));
                for (f, l) in [("{n}. ", "1."), ("{n}) ", "1)"), ("[{n}] ", "[1]"), ("#{n} ", "#1"), ("{a}) ", "a)"), ("{I}. ", "I."), ("{n}\t", "1 Tab")] {
                    if chip(ui, p, l, self.opts.num_fmt == f).on_hover_text(f).clicked() {
                        self.opts.num_fmt = f.into();
                    }
                }
                check(ui, &mut self.opts.num_zero, t("Thêm số 0 (01, 02…)"));
                check(ui, &mut self.opts.num_skip_empty, t("Không đánh số dòng trống"));
            }
            L::Shuffle => {
                next_row(ui);
                if kit::btn(ui, p, "refresh", t("Xáo lại")).clicked() {
                    self.opts.shuffle_seed = self.opts.shuffle_seed.wrapping_add(0x9E37_79B9);
                }
            }
            _ => {}
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        // The replacement only shows while it is used. Both fields share the row when they fit next
        // to their labels, else each has its own: a field that did not fit used to drop under its label.
        let replacing = self.opts.find_mode == ops::FindMode::Replace;
        let (find_w, repl_w) = (text_w(ui, t("Tìm")), text_w(ui, t("Thay bằng")));
        let avail = ui.available_width();
        let one_row = avail - find_w - repl_w - 3.0 * 6.0 >= 280.0;
        let w = if !replacing {
            (avail - find_w - 7.0).clamp(80.0, 560.0)
        } else if one_row {
            ((avail - find_w - repl_w - 3.0 * 6.0) / 2.0 - 1.0).min(280.0)
        } else {
            (avail - repl_w - 7.0).clamp(80.0, 280.0)
        };
        lbl(ui, p, t("Tìm"));
        field(ui, &mut self.opts.find, w, if self.opts.regex { r"(\d+)-(\w+)" } else { t("Chuỗi cần tìm") });
        if replacing {
            if !one_row {
                next_row(ui);
            }
            lbl(ui, p, t("Thay bằng"));
            field(ui, &mut self.opts.replace, w, if self.opts.regex { "${2}_${1}" } else { t("Để trống: xoá chỗ khớp") });
            if let Some(w) = &self.out.warn {
                next_row(ui);
                let col = if p.dark { egui::Color32::from_rgb(0xe3, 0xb3, 0x41) } else { egui::Color32::from_rgb(0x9a, 0x67, 0x00) };
                crate::icons::show(ui, "alert", 14.0, col);
                let first = w.lines().next().unwrap_or_default();
                let shown = kit::elide(ui, first, (ui.available_size_before_wrap().x - 8.0).max(60.0), 12.0);
                ui.label(RichText::new(shown).size(12.0).color(col)).on_hover_text(w);
            }
        }
        next_row(ui);
        kit::seg(
            ui,
            p,
            &mut self.opts.find_mode,
            &[
                (ops::FindMode::Replace, t("Thay thế")),
                (ops::FindMode::KeepLines, t("Giữ dòng khớp")),
                (ops::FindMode::DropLines, t("Bỏ dòng khớp")),
                (ops::FindMode::Extract, t("Trích chỗ khớp")),
            ],
        );
        check(ui, &mut self.opts.regex, t("Biểu thức chính quy")).on_hover_text(t("Cú pháp Rust regex; trong chuỗi thay dùng $1, ${tên}, \\n (xuống dòng), \\t (tab)"));
        check(ui, &mut self.opts.ignore_case, t("Không phân biệt hoa/thường"));
        check(ui, &mut self.opts.whole_word, t("Chỉ khớp nguyên từ"));
        if self.opts.find_mode == ops::FindMode::Extract {
            check(ui, &mut self.opts.find_unique, t("Bỏ trùng")).on_hover_text(t("Mỗi kết quả giống nhau chỉ hiện một lần"));
        }
        next_row(ui);
        // Ready-made patterns: a click puts the regex in the find box (and turns regex on).
        lbl(ui, p, t("Mẫu tìm sẵn")).on_hover_text(t("Chọn \"Trích chỗ khớp\" để lấy riêng từng email, liên kết, số điện thoại… mỗi cái một dòng"));
        for (label, pat) in ops::PRESETS {
            let on = self.opts.regex && self.opts.find == pat;
            if chip(ui, p, t(label), on).on_hover_text(pat).clicked() {
                self.opts.find = pat.to_string();
                self.opts.regex = true;
                self.opts.whole_word = false;
            }
        }
    }

    fn columns_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use ops::{ColMode, Delim, Quote, TableOut};
        kit::seg(ui, p, &mut self.opts.col_mode, &[(ColMode::Convert, t("Đổi định dạng bảng")), (ColMode::Split, t("Tách thành dòng")), (ColMode::Join, t("Nối các dòng"))]);
        next_row(ui);
        let delims = [(Delim::Auto, t("Tự nhận")), (Delim::Comma, t("Dấu phẩy ,")), (Delim::Tab, t("Tab")), (Delim::Semicolon, t("Chấm phẩy ;")), (Delim::Pipe, t("Gạch đứng |")), (Delim::Spaces, t("Khoảng trắng"))];
        let delim_combo = |ui: &mut egui::Ui, id: &str, v: &mut Delim| {
            let cur = delims.iter().find(|d| d.0 == *v).map_or("", |d| d.1);
            egui::ComboBox::from_id_salt(id).selected_text(cur).width(120.0).show_ui(ui, |ui| {
                for (d, l) in delims {
                    ui.selectable_value(v, d, l);
                }
            });
        };
        match self.opts.col_mode {
            ColMode::Convert => {
                lbl(ui, p, t("Từ"));
                delim_combo(ui, "tb-text-col-from", &mut self.opts.col_from);
                lbl(ui, p, t("Sang"));
                let outs = [(TableOut::Csv, "CSV"), (TableOut::Tsv, "TSV"), (TableOut::Semicolon, t("Chấm phẩy ;")), (TableOut::Pipe, t("Gạch đứng |")), (TableOut::Aligned, t("Cột thẳng hàng")), (TableOut::Markdown, "Markdown")];
                let cur = outs.iter().find(|d| d.0 == self.opts.col_to).map_or("", |d| d.1);
                egui::ComboBox::from_id_salt("tb-text-col-to").selected_text(cur).width(130.0).show_ui(ui, |ui| {
                    for (d, l) in outs {
                        ui.selectable_value(&mut self.opts.col_to, d, l);
                    }
                });
                lbl(ui, p, t("Cột"));
                field(ui, &mut self.opts.col_spec, 90.0, t("tất cả")).on_hover_text(t("Số thứ tự cột, từ 1: 1,3-5 hoặc 2- (để trống: tất cả). Có thể đổi thứ tự: 3,1"));
                check(ui, &mut self.opts.col_trim, t("Cắt khoảng trắng"));
            }
            ColMode::Split => {
                lbl(ui, p, t("Tách theo"));
                delim_combo(ui, "tb-text-col-split", &mut self.opts.col_from);
                check(ui, &mut self.opts.col_trim, t("Cắt khoảng trắng"));
                check(ui, &mut self.opts.col_skip_empty, t("Bỏ mục trống"));
            }
            ColMode::Join => {
                lbl(ui, p, t("Ngăn cách"));
                field(ui, &mut self.opts.join_sep, 70.0, ", ").on_hover_text(t("\\t là tab, \\n là xuống dòng"));
                for sep in [", ", ",", ";", " | ", "\\t"] {
                    let label = if sep == "\\t" { "Tab".to_string() } else { format!("\"{sep}\"") };
                    if chip(ui, p, &label, self.opts.join_sep == sep).clicked() {
                        self.opts.join_sep = sep.into();
                    }
                }
                next_row(ui);
                lbl(ui, p, t("Bao mỗi mục"));
                kit::seg(ui, p, &mut self.opts.join_quote, &[(Quote::None, t("Không")), (Quote::Single, "'…'"), (Quote::Double, "\"…\""), (Quote::Backtick, "`…`")]);
                check(ui, &mut self.opts.join_paren, t("Bọc trong ( )")).on_hover_text(t("Ví dụ danh sách IN của SQL: ('a', 'b')"));
                check(ui, &mut self.opts.col_trim, t("Cắt khoảng trắng"));
                check(ui, &mut self.opts.col_skip_empty, t("Bỏ dòng trống"));
            }
        }
    }

    fn escape_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use ops::EscLang;
        kit::seg(ui, p, &mut self.opts.esc_lang, &[(EscLang::Json, "JSON"), (EscLang::Sql, "SQL"), (EscLang::Regex, "Regex")]);
        kit::seg(ui, p, &mut self.opts.esc_back, &[(false, t("Thoát (escape)")), (true, t("Bỏ thoát (unescape)"))]);
        let tip = match (self.opts.esc_lang, self.opts.esc_back) {
            (EscLang::Json, false) => t("Nội dung của chuỗi JSON: \" \\ xuống dòng, tab và ký tự điều khiển"),
            (EscLang::Json, true) => t("Đọc \\n, \\t, \\uXXXX…; bỏ dấu \" bao ngoài nếu có"),
            (EscLang::Sql, false) => t("Chuỗi SQL: ' thành ''"),
            (EscLang::Sql, true) => t("'' thành '; bỏ dấu ' bao ngoài nếu có"),
            (EscLang::Regex, false) => t("Tìm đúng nguyên văn: thêm \\ trước . * + ? ( ) [ ] { } | ^ $"),
            (EscLang::Regex, true) => t("Bỏ \\ trước ký tự đặc biệt; giữ \\d, \\w…"),
        };
        // On its own row when it does not fit after the switches, instead of breaking in two with
        // the second half back at the left edge.
        let tw = ui.fonts_mut(|f| f.layout_no_wrap(tip.to_string(), egui::FontId::proportional(12.0), p.fg3).size().x);
        if tw > ui.available_size_before_wrap().x {
            ui.end_row();
        }
        ui.label(RichText::new(tip).size(12.0).color(p.fg3));
    }

    fn compare_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        use ops::CmpOut;
        kit::seg(ui, p, &mut self.opts.cmp_out, &[(CmpOut::OnlyA, t("Chỉ có trong A")), (CmpOut::OnlyB, t("Chỉ có trong B")), (CmpOut::Both, t("Có trong cả hai")), (CmpOut::Union, t("Gộp, không trùng"))]);
        check(ui, &mut self.opts.cmp_loose, t("Không phân biệt hoa/thường và khoảng trắng đầu/cuối")).on_hover_text(t("Chữ dựng sẵn (NFC) và tổ hợp (NFD) cũng coi là một"));
    }

    fn lorem_bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        kit::seg(ui, p, &mut self.opts.lorem_lang, &[(LoremLang::Vietnamese, t("Tiếng Việt")), (LoremLang::Latin, t("Latin"))]);
        kit::seg(ui, p, &mut self.opts.lorem_unit, &[(LoremUnit::Paragraphs, t("Đoạn")), (LoremUnit::Sentences, t("Câu")), (LoremUnit::Words, t("Từ đơn"))]);
        ui.add_sized([60.0, 30.0], egui::DragValue::new(&mut self.opts.lorem_count).range(1..=1000).speed(0.2));
        check(ui, &mut self.opts.lorem_classic, t("Mở đầu kinh điển"));
        // The button's icon and padding are about 50 px.
        let w = text_w(ui, t("Tạo lại")) + 50.0;
        set_off(ui, w);
        if kit::btn(ui, p, "refresh", t("Tạo lại")).clicked() {
            self.opts.lorem_seed = self.opts.lorem_seed.wrapping_add(0x9E37_79B9);
        }
    }

    fn panes(&mut self, ui: &mut egui::Ui, p: &Palette, size: Vec2, narrow: bool) {
        let gap = 10.0;
        let show_input = self.opts.cat != Cat::Lorem;
        if !show_input {
            self.output_pane(ui, p, size);
            return;
        }
        if narrow {
            // The counts need more room than the text they are taken of. At least 60 px each: with
            // 90 the status bar was pushed off a short window.
            let share = if self.opts.cat == Cat::Stats { 0.35 } else { 0.5 };
            let h_in = ((size.y - gap) * share).max(60.0);
            let h_out = (size.y - gap - h_in).max(60.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = gap;
                self.input_pane(ui, p, egui::vec2(size.x, h_in), narrow);
                self.output_pane(ui, p, egui::vec2(size.x, h_out));
            });
        } else {
            let w = ((size.x - gap) / 2.0).max(120.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.input_pane(ui, p, egui::vec2(w, size.y), narrow);
                self.output_pane(ui, p, egui::vec2(w, size.y));
            });
        }
    }

    fn input_pane(&mut self, ui: &mut egui::Ui, p: &Palette, size: Vec2, narrow: bool) {
        let compare = self.opts.cat == Cat::Compare;
        let gap = 10.0;
        // Above the result the two lists sit side by side: one over the other showed 3 lines each.
        if compare && narrow && size.x >= 480.0 {
            let half = egui::vec2((size.x - gap) / 2.0, size.y);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.input_a(ui, p, half, true);
                self.list_b_pane(ui, p, half);
            });
            return;
        }
        let size = if compare { egui::vec2(size.x, ((size.y - gap) / 2.0).max(60.0)) } else { size };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = gap;
            self.input_a(ui, p, size, compare);
            if compare {
                self.list_b_pane(ui, p, size);
            }
        });
    }

    /// List B of the comparison, under the input (list A) or beside it.
    fn list_b_pane(&mut self, ui: &mut egui::Ui, p: &Palette, size: Vec2) {
        pane(ui, p, p.bg, size, "tb-text-b", |ui| {
            let mut clear = false;
            let mut swap = false;
            if self.b_info.0 != self.gen {
                self.b_info = (self.gen, count_text(self.list_b.chars().count(), self.list_b.lines().count()));
            }
            let info = self.b_info.1.clone();
            pane_head(ui, p, t("Danh sách B"), &info, 2, |ui| {
                clear = ui.add_enabled(!self.list_b.is_empty(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "trash", t("Xoá danh sách B"))).clicked();
                swap = kit::icon_btn(ui, p, "swap", t("Đổi chỗ A và B")).clicked();
            });
            if clear {
                self.remember();
                self.list_b.clear();
                self.gen += 1;
            }
            if swap {
                self.remember();
                std::mem::swap(&mut self.input, &mut self.list_b);
                self.file_name = None;
                self.gen += 1;
            }
            let id = egui::Id::NULL.with("tb-text-edit-b");
            if big_paste(ui.ctx(), id, &mut self.list_b) {
                self.gen += 1;
            }
            if editor(ui, p, &mut self.list_b, Some(id), true, &[], t("Mỗi dòng một mục…")).changed() {
                self.gen += 1;
                ui.ctx().request_repaint();
            }
        });
    }

    fn input_a(&mut self, ui: &mut egui::Ui, p: &Palette, size: Vec2, compare: bool) {
        pane(ui, p, p.bg, size, "tb-text-in", |ui| {
            let mut sample = false;
            let mut clear = false;
            let mut undo = false;
            let mut open = false;
            let counts = count_line(&self.in_stats.1);
            let info = match &self.file_name {
                Some(n) if counts.is_empty() => n.clone(),
                Some(n) => format!("{n} · {counts}"),
                None => counts,
            };
            let n_btn = if self.undo.is_some() { 4 } else { 3 };
            pane_head(ui, p, if compare { t("Danh sách A") } else { t("Đầu vào") }, &info, n_btn, |ui| {
                clear = ui.add_enabled(!self.input.is_empty(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "trash", t("Xoá đầu vào (có thể hoàn tác)"))).clicked();
                sample = kit::icon_btn(ui, p, "text", t("Chèn văn bản mẫu")).clicked();
                open = kit::icon_btn(ui, p, "folder", t("Mở tệp văn bản (Ctrl+O)")).clicked();
                if self.undo.is_some() {
                    undo = kit::icon_btn(ui, p, "history", t("Hoàn tác: trả lại văn bản trước lần xoá, chèn mẫu, mở tệp hoặc dùng kết quả gần nhất (bấm lần nữa để làm lại)")).clicked();
                }
            });
            if clear {
                self.remember();
                self.set_input(String::new());
            }
            if sample {
                self.insert_sample();
            }
            if undo {
                self.undo();
            }
            if open {
                self.pick_file(ui.ctx());
            }
            let fresh = self.opts.cat == Cat::Find && self.done.as_ref().is_some_and(|d| d.0 == self.gen && d.1.cat == Cat::Find);
            let marks = if fresh { &self.out.marks[..] } else { &[] };
            let id = egui::Id::NULL.with("tb-text-edit-a");
            if big_paste(ui.ctx(), id, &mut self.input) {
                self.gen += 1;
            }
            let resp = editor(ui, p, &mut self.input, Some(id), true, marks, t("Gõ hoặc dán văn bản vào đây (Ctrl+V), hoặc kéo thả một tệp văn bản…"));
            if resp.changed() {
                self.gen += 1;
                ui.ctx().request_repaint();
            }
        });
    }

    fn output_pane(&mut self, ui: &mut egui::Ui, p: &Palette, size: Vec2) {
        pane(ui, p, p.bg2, size, "tb-text-out", |ui| {
            let stats = self.opts.cat == Cat::Stats;
            let title = if stats { t("Thống kê") } else { t("Kết quả") };
            let info = if stats { String::new() } else { self.out_info.clone() };
            let mut copy = false;
            let mut swap = false;
            let can_swap = !stats && self.job.is_none() && !self.out.text.is_empty();
            let mut save = false;
            let can_copy = if stats { !self.input.is_empty() } else { !self.out.text.is_empty() };
            pane_head(ui, p, title, &info, if stats { 3 } else { 4 }, |ui| {
                kit::icon_btn(ui, p, "keyboard", t("Phím tắt:\nCtrl+O  mở tệp văn bản\nCtrl+S  lưu kết quả ra tệp\nCtrl+Shift+C  sao chép kết quả\nCtrl+Shift+S  dùng kết quả làm đầu vào"));
                // Disabled with the reason on hover while there is no result.
                copy = ui.add_enabled(can_copy && self.job.is_none(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", if can_copy { t("Sao chép kết quả (Ctrl+Shift+C)") } else { t("Không có gì để sao chép") })).clicked();
                save = ui.add_enabled(can_copy && self.job.is_none(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "save", if can_copy { t("Lưu kết quả ra tệp (Ctrl+S)") } else { t("Không có gì để lưu") })).clicked();
                if !stats {
                    swap = ui.add_enabled(can_swap, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "swap", t("Dùng kết quả làm đầu vào (Ctrl+Shift+S)"))).clicked();
                }
            });
            if copy {
                self.copy_output(ui.ctx());
            }
            if save {
                self.save_output(ui.ctx());
            }
            if swap {
                self.swap();
            }
            if stats && self.job.is_some() && self.in_extra.as_ref().is_none_or(|e| e.0 != self.gen) {
                kit::loading(ui, p, t("Đang xử lý…"));
            } else if stats {
                let extra = self.in_extra.as_ref().map(|e| e.1.clone()).unwrap_or_default();
                stats_grid(ui, p, &self.in_stats.1, &extra);
            } else if self.job.is_some() && self.out.text.is_empty() {
                kit::loading(ui, p, t("Đang xử lý…"));
            } else if let Some(e) = &self.out.error {
                let title = match self.opts.cat {
                    Cat::Escape => t("Không bỏ thoát được"),
                    Cat::Columns => t("Danh sách cột không hợp lệ"),
                    Cat::Find => t("Biểu thức chính quy không hợp lệ"),
                    _ => t("Không xử lý được văn bản này"),
                };
                empty(ui, p, "alert", title, e, "");
            } else if self.opts.cat == Cat::Compare && self.input.trim().is_empty() && self.list_b.trim().is_empty() {
                if empty(ui, p, "diff", t("Chưa có danh sách"), t("Dán danh sách vào ô A và ô B, mỗi dòng một mục."), t("Thử văn bản mẫu")) {
                    self.insert_sample();
                }
            } else if self.input.is_empty() && !matches!(self.opts.cat, Cat::Lorem | Cat::Compare) {
                if empty(ui, p, "text", t("Chưa có văn bản"), t("Nhập hoặc dán văn bản vào ô Đầu vào: kết quả hiện ở đây ngay khi gõ."), t("Thử văn bản mẫu")) {
                    self.insert_sample();
                }
            } else if self.out.text.is_empty() && self.job.is_none() {
                // A tool that rightly gives nothing used to leave a blank pane, as if it had failed.
                let (title, help) = match (self.opts.cat, self.opts.find_mode) {
                    (Cat::Find, ops::FindMode::Extract | ops::FindMode::KeepLines) => (t("Không có chỗ khớp nào"), if self.opts.find.is_empty() { t("Nhập chuỗi cần tìm hoặc chọn một mẫu có sẵn.") } else { "" }),
                    (Cat::Compare, _) => (t("Không có mục nào"), t("Không có mục nào thuộc phần đang chọn.")),
                    _ => (t("Kết quả trống"), t("Công cụ này không giữ lại gì từ đầu vào.")),
                };
                empty(ui, p, "search", title, help, "");
            } else {
                let mut s = self.out.text.as_str();
                // A table's lines are not wrapped: the columns lined up by the tool fell apart. Not
                // for a huge one, which would be laid out twice.
                let wrap = self.opts.cat != Cat::Columns || self.opts.col_mode != ops::ColMode::Convert || s.len() > BIG;
                editor(ui, p, &mut s, None, wrap, &[], "");
            }
        });
    }

    fn status(&self, ui: &mut egui::Ui, p: &Palette) {
        // The lorem tool has no input: the bar counted the text hidden behind it.
        let st = if self.opts.cat == Cat::Lorem { self.out_stats } else { self.in_stats.1 };
        let mut left = vec![tf(format!("{} ký tự", st.chars))];
        // Decomposed accents or emoji sequences: the visible count differs from the code points.
        if st.graphemes != st.chars {
            left.push(tf(format!("{} ký tự hiển thị", st.graphemes)));
        }
        left.extend([
            tf(format!("{} từ", st.words)),
            tf(format!("{} dòng chữ", st.lines)),
            tf(format!("{} byte UTF-8", st.bytes)),
        ]);
        // In a narrow split pane there was only room for "Đ…".
        if st.words > 0 && ui.available_width() >= 480.0 {
            left.push(tf(format!("Đọc ~{}", duration(st.reading_secs))));
        }
        let mut right = Vec::new();
        if self.job.is_some() {
            right.push(t("Đang xử lý…").to_string());
        }
        if let Some(n) = &self.out.note {
            right.push(n.clone());
        }
        if let Some(e) = &self.out.error {
            // The right side never shrinks by itself: a long error ran over the whole bar.
            right.push(kit::elide(ui, e, ui.available_width() * 0.5, 11.5));
        }
        kit::status_bar(ui, p, &left, &right);
    }
}

/// A reading or speaking time in the UI's language. Not through `tf`: other pages' "5 giây" and
/// "10 giây" have translations of their own, so it read "5 seconds" beside "9 sec".
fn duration(secs: u64) -> String {
    if !crate::i18n::english() {
        return ops::duration_vi(secs);
    }
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} sec"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} sec"),
    }
}

/// "12 ký tự · 3 dòng" for a pane header.
fn count_line(st: &ops::Stats) -> String {
    count_text(st.chars, st.lines)
}

fn count_text(chars: usize, lines: usize) -> String {
    if chars == 0 {
        return String::new();
    }
    tf(format!("{chars} ký tự · {lines} dòng"))
}

fn stats_report(st: &ops::Stats, extra: Option<&Extra>) -> String {
    let mut out = vec![
        tf(format!("Ký tự: {}", st.chars)),
        tf(format!("Ký tự hiển thị: {}", st.graphemes)),
        tf(format!("Ký tự (không khoảng trắng): {}", st.chars_no_space)),
        tf(format!("Từ: {}", st.words)),
        tf(format!("Câu: {}", st.sentences)),
        tf(format!("Dòng: {}", st.lines)),
        tf(format!("Đoạn: {}", st.paragraphs)),
        tf(format!("Byte (UTF-8): {}", st.bytes)),
        tf(format!("Thời gian đọc: {}", duration(st.reading_secs))),
        tf(format!("Thời gian nói: {}", duration(st.speaking_secs))),
    ];
    if let Some(x) = extra {
        out.push(tf(format!("Từ khác nhau: {}", x.distinct)));
        out.push(tf(format!("Độ dài từ trung bình: {:.1}", x.avg_word)));
        out.push(tf(format!("Dòng dài nhất: dòng {} ({} ký tự)", x.longest.0, x.longest.1)));
        if !x.top.is_empty() {
            out.push(tf(format!("Từ dùng nhiều nhất: {}", x.top.iter().map(|(w, n)| format!("{w} ({n})")).collect::<Vec<_>>().join(", "))));
        }
    }
    out.join("\n")
}

/// The counts as cards that flow into as many columns as fit.
fn stats_grid(ui: &mut egui::Ui, p: &Palette, st: &ops::Stats, x: &Extra) {
    let longest_label = if x.longest.0 > 0 { tf(format!("Dòng dài nhất (dòng {})", x.longest.0)) } else { t("Dòng dài nhất").to_string() };
    let avg = if x.distinct == 0 { "0".to_string() } else { format!("{:.1}", x.avg_word) };
    let mut cards = vec![
        (st.chars.to_string(), t("Ký tự")),
        (st.graphemes.to_string(), t("Ký tự hiển thị")),
        (st.chars_no_space.to_string(), t("Không khoảng trắng")),
        (st.words.to_string(), t("Số từ")),
        (x.distinct.to_string(), t("Từ khác nhau")),
        (st.sentences.to_string(), t("Câu")),
        (st.lines.to_string(), t("Các dòng")),
        (st.paragraphs.to_string(), t("Đoạn")),
        (st.bytes.to_string(), t("Byte UTF-8")),
        (duration(st.reading_secs), t("Thời gian đọc")),
        (duration(st.speaking_secs), t("Thời gian nói")),
        (avg, t("Độ dài từ trung bình")),
        (tf(format!("{} ký tự", x.longest.1)), longest_label.as_str()),
    ];
    // The same number twice says nothing (as in the status bar); twelve cards also fill their rows.
    if st.graphemes == st.chars {
        cards.remove(1);
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // The gaps are added by hand: with egui's spacing on top, rows were 18 px apart and
        // columns 8.
        ui.spacing_mut().item_spacing.y = 0.0;
        let w = ui.available_width();
        let cols = ((w + 8.0) / 160.0).floor().clamp(1.0, 4.0) as usize;
        for row in cards.chunks(cols) {
            // A last row with fewer cards is as wide as the others.
            let cw = (w - 8.0 * (row.len() as f32 - 1.0)) / row.len() as f32;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (v, l) in row {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(cw, 64.0), Sense::hover());
                    ui.painter().rect(r, 8.0, p.bg, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                    // A long value ("12 phút 30 giây", a big byte count) shrinks to fit its card
                    // instead of running into the next one; a long label is cut with "…".
                    let room = (cw - 24.0).max(20.0);
                    let natural = ui.fonts_mut(|f| f.layout_no_wrap(v.clone(), egui::FontId::new(20.0, crate::theme::bold()), p.fg).size().x);
                    let size = if natural > room { (20.0 * room / natural).max(12.0) } else { 20.0 };
                    let painter = ui.painter().with_clip_rect(r.shrink(1.0));
                    painter.text(r.left_top() + egui::vec2(12.0, 10.0), egui::Align2::LEFT_TOP, v, egui::FontId::new(size, crate::theme::bold()), p.fg);
                    let label = kit::elide(ui, l, room, 12.0);
                    painter.text(r.left_bottom() + egui::vec2(12.0, -10.0), egui::Align2::LEFT_BOTTOM, label, egui::FontId::proportional(12.0), p.fg2);
                }
            });
            ui.add_space(8.0);
        }
        if !x.top.is_empty() {
            ui.label(RichText::new(t("Từ dùng nhiều nhất")).size(13.0).family(crate::theme::semibold()).color(p.fg));
            ui.add_space(4.0);
            let most = x.top.first().map_or(1, |t| t.1).max(1);
            let max = most as f32;
            // The counts end at the cards' right edge, in a column as wide as the biggest one.
            let nw = ui.fonts_mut(|f| f.layout_no_wrap(most.to_string(), egui::FontId::proportional(12.0), p.fg2).size().x).ceil().max(16.0);
            for (word, n) in &x.top {
                ui.horizontal(|ui| {
                    ui.set_min_height(24.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let lw = (w * 0.3).clamp(80.0, 200.0);
                    ui.allocate_ui_with_layout(egui::vec2(lw, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_min_width(lw);
                        ui.add(egui::Label::new(RichText::new(word).monospace().color(p.fg)).truncate());
                    });
                    let bw = (ui.available_width() - nw - 8.0).max(20.0);
                    let (r, _) = ui.allocate_exact_size(egui::vec2(bw, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 4.0, p.bg3);
                    let fill = egui::Rect::from_min_size(r.min, egui::vec2((r.width() * *n as f32 / max).max(4.0), r.height()));
                    ui.painter().rect_filled(fill, 4.0, p.accent);
                    let (nr, _) = ui.allocate_exact_size(egui::vec2(nw, 22.0), Sense::hover());
                    ui.painter().text(nr.right_center(), egui::Align2::RIGHT_CENTER, n.to_string(), egui::FontId::proportional(12.0), p.fg2);
                });
            }
            ui.add_space(8.0);
        }
        ui.label(RichText::new(t("Thời gian đọc tính 200 từ/phút, thời gian nói 130 từ/phút.")).size(11.5).color(p.fg3));
        ui.label(RichText::new(t("Từ dùng nhiều nhất: từ có từ 2 chữ cái, không phân biệt hoa/thường.")).size(11.5).color(p.fg3));
    });
}

/// A rounded pane of `size` with a frame; the body fills it.
fn pane(ui: &mut egui::Ui, p: &Palette, fill: egui::Color32, size: Vec2, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    // Not the gap between panes, which the parent sets as its spacing: the text started lower in
    // the stacked input panes than in the result.
    child.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
    add(&mut child);
}

/// A pane's header: title, a faint count, and `n_btn` icon buttons on the right.
fn pane_head(ui: &mut egui::Ui, p: &Palette, title: &str, info: &str, n_btn: usize, buttons: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.label(RichText::new(title).size(13.0).family(crate::theme::semibold()).color(p.fg));
        if !info.is_empty() {
            // Room left by the 24 px icon buttons (4 px apart): a fixed 70 px let a long file
            // name run under the third button.
            let room = (ui.available_width() - n_btn as f32 * 28.0 - 8.0).max(0.0);
            let shown = kit::elide(ui, info, room, 11.5);
            let r = ui.label(RichText::new(&shown).size(11.5).color(p.fg3));
            if shown != info {
                r.on_hover_text(info);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            buttons(ui);
        });
    });
    ui.add_space(4.0);
}

/// A multi-line editor filling the rest of the pane, scrolling inside it (sideways too without
/// `wrap`), with a tint behind the byte ranges in `marks`.
///
/// Of a text over `SHOW_MAX` only the start is shown, read-only, with a line saying so.
fn editor(ui: &mut egui::Ui, p: &Palette, text: &mut dyn egui::TextBuffer, id: Option<egui::Id>, wrap: bool, marks: &[std::ops::Range<usize>], hint: &str) -> egui::Response {
    if text.as_str().len() > SHOW_MAX {
        ui.label(RichText::new(t("Văn bản lớn: chỉ hiện phần đầu, không sửa được. Công cụ, sao chép và lưu vẫn dùng toàn bộ.")).size(12.0).color(p.fg2));
        let mut head = shown_part(text.as_str());
        let resp = editor_box(ui, p, &mut head, id, true, &[], hint);
        copy_whole(ui.ctx(), head, text.as_str());
        return resp;
    }
    editor_box(ui, p, text, id, wrap, marks, hint)
}

/// A paste too long for the input editor `id` goes straight into `text`: the editor would lay all
/// of it out first, which froze the page. Not into a text shown in part, which is read-only.
fn big_paste(ctx: &egui::Context, id: egui::Id, text: &mut String) -> bool {
    text.len() <= SHOW_MAX && crate::tb_encode::take_big_paste(ctx, id, text)
}

/// Select all and copy in a partly shown text (`head` of `full`) copies the full text: the editor
/// only knows the part it was given.
fn copy_whole(ctx: &egui::Context, head: &str, full: &str) {
    ctx.output_mut(|o| {
        for c in &mut o.commands {
            if let egui::OutputCommand::CopyText(s) = c {
                if s == head {
                    *s = full.to_string();
                }
            }
        }
    });
}

/// The start of a text, at most `SHOW_MAX` bytes, cut between characters.
fn shown_part(s: &str) -> &str {
    let mut n = s.len().min(SHOW_MAX);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

fn editor_box(ui: &mut egui::Ui, p: &Palette, text: &mut dyn egui::TextBuffer, id: Option<egui::Id>, wrap: bool, marks: &[std::ops::Range<usize>], hint: &str) -> egui::Response {
    let h = ui.available_height();
    let mut resp = None;
    // As wide as its longest line, the box has nothing to wrap.
    let wide = if wrap { 0.0 } else { ui.fonts_mut(|f| f.layout_no_wrap(text.as_str().to_string(), egui::FontId::monospace(13.0), p.fg).size().x) + 2.0 };
    let area = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
    area.id_salt(("tb-text-scroll", id.is_some())).max_height(h).auto_shrink([false, false]).show(ui, |ui| {
        let rows = ((h - 8.0) / 18.0).floor().max(3.0) as usize;
        let mut te = egui::TextEdit::multiline(text).desired_width(f32::INFINITY).min_size(egui::vec2(wide, 0.0)).desired_rows(rows).frame(egui::Frame::NONE).text_color(p.fg).font(egui::FontId::monospace(13.0));
        if let Some(id) = id {
            te = te.id(id);
        }
        if !hint.is_empty() {
            te = te.hint_text(RichText::new(hint).color(p.fg3));
        }
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, w: f32| {
            let mut job = marked_job(buf.as_str(), marks, p.fg, kit::accent_bg(p));
            job.wrap.max_width = w;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        if !marks.is_empty() {
            te = te.layouter(&mut layouter);
        }
        resp = Some(ui.add(te));
    });
    resp.unwrap_or_else(|| ui.label(""))
}

/// The text with `tint` behind the `marks`. They may be one key press behind the text: a range that
/// no longer falls on whole characters is left out.
fn marked_job(text: &str, marks: &[std::ops::Range<usize>], fg: egui::Color32, tint: egui::Color32) -> egui::text::LayoutJob {
    let plain = egui::TextFormat::simple(egui::FontId::monospace(13.0), fg);
    let marked = egui::TextFormat { background: tint, ..plain.clone() };
    let mut job = egui::text::LayoutJob::default();
    let mut at = 0;
    for m in marks {
        if m.start < at {
            continue;
        }
        let (Some(before), Some(hit)) = (text.get(at..m.start), text.get(m.clone())) else { continue };
        if !before.is_empty() {
            job.append(before, 0.0, plain.clone());
        }
        job.append(hit, 0.0, marked.clone());
        at = m.end;
    }
    // Also for an empty text, which needs a section for the height of its cursor.
    if at < text.len() || at == 0 {
        job.append(&text[at..], 0.0, plain);
    }
    job
}

/// Starts the next row of a toolbar at the height of its controls: after `end_row` egui gives a
/// row no height, so its first label sat at the top of the row instead of level with the boxes.
fn next_row(ui: &mut egui::Ui) {
    ui.end_row();
    ui.set_row_height(30.0);
}

/// The width of a toolbar label.
fn text_w(ui: &egui::Ui, text: &str) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), egui::Color32::WHITE).size().x)
}

/// A toolbar label as tall as the controls (30 px), so it is level with them wherever the row wraps.
fn lbl(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), p.fg2));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(g.size().x, 30.0), Sense::hover());
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, p.fg2);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    resp
}

/// A toolbar checkbox, set off from the control before it (its box touched the previous label).
fn check(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let w = ui.spacing().icon_width + ui.spacing().icon_spacing + text_w(ui, label) + 4.0;
    set_off(ui, w);
    ui.checkbox(on, label)
}

/// 8 px more before a control `w` wide, or the next row when it does not fit: a space added at the
/// end of a full row made the whole page wider than its window.
fn set_off(ui: &mut egui::Ui, w: f32) {
    if ui.cursor().left() <= ui.max_rect().left() + 1.0 {
        return;
    }
    if ui.available_size_before_wrap().x < w + 8.0 {
        next_row(ui);
    } else {
        ui.add_space(8.0);
    }
}

/// The free space above an empty state's text in a pane `h` high (`None`: room for the full one
/// with its icon).
fn empty_pad(h: f32, text_h: f32) -> Option<f32> {
    if h >= 290.0 { None } else { Some(((h - text_h) / 2.0).max(0.0)) }
}

/// An empty or error state; true when its button (none when `action` is empty) is clicked. In a
/// short pane the icon is left out and the text is centred: `kit::empty_state` needs about 290 px
/// and was cut in the stacked layout.
fn empty(ui: &mut egui::Ui, p: &Palette, icon: &str, title: &str, help: &str, action: &str) -> bool {
    let mut clicked = false;
    let h = ui.available_height();
    let help_h = ui.fonts_mut(|f| f.layout(help.to_string(), egui::FontId::proportional(13.0), p.fg2, ui.available_width()).size().y);
    let gap = 6.0;
    let text_h = 20.0 + gap + help_h;
    let with_btn = !action.is_empty() && h >= text_h + gap + 30.0;
    match empty_pad(h, if with_btn { text_h + gap + 30.0 } else { text_h }) {
        None => kit::empty_state(ui, p, icon, RichText::new(title).size(15.0).color(p.fg), help, |ui| {
            clicked = !action.is_empty() && kit::btn(ui, p, icon, action).clicked();
        }),
        Some(pad) => {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = gap;
                // add_space takes no spacing of its own.
                ui.add_space(pad);
                ui.label(RichText::new(title).size(14.0).family(crate::theme::semibold()).color(p.fg));
                ui.label(RichText::new(help).size(13.0).color(p.fg2));
                clicked = with_btn && kit::btn(ui, p, icon, action).clicked();
            });
        }
    }
    clicked
}

/// A one-line text field with a hint, 30 px tall.
fn field(ui: &mut egui::Ui, text: &mut String, width: f32, hint: &str) -> egui::Response {
    ui.add_sized(egui::vec2(width, 30.0), egui::TextEdit::singleline(text).hint_text(hint).align(egui::Align2::LEFT_CENTER))
}

/// A selectable chip for picking one tool among many: wraps with the row, 30 px tall.
fn chip(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool) -> egui::Response {
    let font = egui::FontId::new(12.5, if on { crate::theme::semibold() } else { egui::FontFamily::Proportional });
    let tw = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.fg).size().x);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 22.0, 30.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    let (fill, stroke, fg) = if on {
        (kit::accent_bg(p), p.accent, p.accent)
    } else {
        (kit::mix(p.bg2, p.bg3, h), kit::mix(p.border, p.accent, h * 0.6), kit::mix(p.fg2, p.fg, h))
    };
    ui.painter().rect(rect, 15.0, fill, Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 15.0, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run3(o: &Opts, input: &str) -> Outcome {
        run(o, input, "")
    }

    #[test]
    fn run_dispatches_every_tool() {
        let mut o = Opts::default();
        o.cat = Cat::Viet;
        o.viet = Viet::Slug;
        assert_eq!(run3(&o, "Xin chào thế giới").text, "xin-chao-the-gioi");
        o.viet = Viet::Tcvn3;
        assert_eq!(run3(&o, "TiÕng ViÖt").text, "Tiếng Việt");
        o.cat = Cat::Case;
        o.case = Case::Constant;
        assert_eq!(run3(&o, "max retry").text, "MAX_RETRY");
        o.cat = Cat::Lines;
        o.lines = ops::Lines::Natural;
        assert_eq!(run3(&o, "a10\na2").text, "a2\na10");
        o.cat = Cat::Find;
        o.find = "a".into();
        o.replace = "b".into();
        let r = run3(&o, "aAa");
        assert_eq!(r.text, "bbb");
        assert!(r.note.is_some());
        o.find_mode = ops::FindMode::KeepLines;
        let r = run3(&o, "a1\nb2\nA3\n");
        assert_eq!(r.text, "a1\nA3\n");
        assert!(r.note.as_deref().is_some_and(|n| n.contains('2')));
        o.find_mode = ops::FindMode::DropLines;
        assert_eq!(run3(&o, "a1\nb2\nA3\n").text, "b2\n");
        o.regex = true;
        o.find = "[".into();
        assert!(run3(&o, "x").error.is_some());
        o.cat = Cat::Lines;
        o.lines = ops::Lines::Wrap;
        o.wrap_width = 5;
        assert_eq!(run3(&o, "aaa bbb").text, "aaa\nbbb");
        o.wrap_width = 0;
        assert_eq!(run3(&o, "ab").text, "a\nb");
        o.lines = ops::Lines::Unique;
        o.line_loose = true;
        assert_eq!(run3(&o, "X\nx \ny").text, "y");
        o.cat = Cat::Lorem;
        assert!(!run3(&o, "").text.is_empty());
    }

    #[test]
    fn run_dispatches_the_new_tools() {
        let mut o = Opts::default();
        o.cat = Cat::Compare;
        let r = run(&o, "a\nb\nc", "B\nd");
        assert_eq!(r.text, "a\nc");
        assert!(r.note.as_deref().is_some_and(|n| n.contains('3')));
        o.cmp_out = ops::CmpOut::OnlyB;
        assert_eq!(run(&o, "a\nb", "B\nd").text, "d");
        o.cat = Cat::Escape;
        assert_eq!(run3(&o, "a\"b").text, "a\\\"b");
        o.esc_back = true;
        assert_eq!(run3(&o, "\"a\\nb\"").text, "a\nb");
        assert!(run3(&o, "\\x").error.is_some());
        o.cat = Cat::Columns;
        o.col_to = ops::TableOut::Csv;
        o.col_spec = "2".into();
        assert_eq!(run3(&o, "a;b\nc;d").text, "b\nd");
        o.col_spec = "z".into();
        assert!(run3(&o, "a;b").error.is_some());
        o.col_mode = ops::ColMode::Join;
        o.join_quote = ops::Quote::Single;
        assert_eq!(run3(&o, "x\ny").text, "'x', 'y'");
        o.cat = Cat::Lines;
        o.lines = ops::Lines::Number;
        o.num_fmt = "{a}) ".into();
        assert_eq!(run3(&o, "x\ny").text, "a) x\nb) y");
    }

    #[test]
    fn options_round_trip_through_json() {
        let mut o = Opts::default();
        o.cat = Cat::Find;
        o.find = "x".into();
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
        // Missing fields fall back to the defaults.
        let partial: Opts = serde_json::from_str(r#"{"cat":"Lines"}"#).unwrap();
        assert_eq!(partial.cat, Cat::Lines);
        assert_eq!(partial.start, 1);
    }

    #[test]
    fn swap_chains_tools() {
        let mut s = State::default();
        s.set_input("abc".into());
        s.opts.cat = Cat::Case;
        s.opts.case = Case::Upper;
        let ctx = egui::Context::default();
        s.refresh(&ctx);
        assert_eq!(s.out.text, "ABC");
        assert_eq!(s.in_stats.1.chars, 3);
        assert!(!s.out_info.is_empty());
        s.swap();
        assert_eq!(s.input, "ABC");
        s.opts.case = Case::Kebab;
        s.refresh(&ctx);
        assert_eq!(s.out.text, "abc");
        // The text before the swap comes back with undo, and a second undo redoes.
        s.undo();
        assert_eq!(s.input, "abc");
        s.undo();
        assert_eq!(s.input, "ABC");
    }

    #[test]
    fn swap_keeps_the_input_when_there_is_no_output() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        s.set_input("x".into());
        s.opts.cat = Cat::Find;
        s.opts.regex = true;
        s.opts.find = "[".into();
        s.refresh(&ctx);
        assert!(s.out.error.is_some());
        s.swap();
        assert_eq!(s.input, "x");
        // Nothing in common: an empty output is not swapped in either.
        s.opts.cat = Cat::Compare;
        s.opts.cmp_out = ops::CmpOut::Both;
        s.list_b = "y".into();
        s.gen += 1;
        s.refresh(&ctx);
        assert_eq!((s.out.text.as_str(), s.out.error.is_none()), ("", true));
        s.swap();
        assert_eq!(s.input, "x");
        assert!(s.undo.is_none());
    }

    #[test]
    fn undo_brings_back_both_lists() {
        let mut s = State::default();
        // Nothing to keep: no undo.
        s.remember();
        assert!(s.undo.is_none());
        s.set_input("a\nb".into());
        s.list_b = "b".into();
        s.remember();
        s.set_input(String::new());
        s.list_b.clear();
        s.undo();
        assert_eq!((s.input.as_str(), s.list_b.as_str()), ("a\nb", "b"));
        // Both were empty before the undo: nothing to redo.
        assert!(s.undo.is_none());
    }

    /// Refreshes until the worker (if any) has answered.
    fn settle(s: &mut State, ctx: &egui::Context) {
        s.refresh(ctx);
        for _ in 0..1000 {
            if s.job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.refresh(ctx);
        }
        panic!("the worker did not answer");
    }

    #[test]
    fn big_input_is_counted_on_the_worker() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        s.opts.cat = Cat::Case;
        s.opts.case = Case::Upper;
        let text = "ab cd\n".repeat(BIG / 6 + 10);
        s.set_input(text.clone());
        s.refresh(&ctx);
        // Not counted on the UI thread: the worker brings the counts with the output.
        assert!(s.job.is_some());
        settle(&mut s, &ctx);
        assert_eq!(s.in_stats.0, s.gen);
        assert_eq!(s.in_stats.1.words, ops::stats(&text).words);
        assert_eq!(s.out.text, text.to_uppercase());
        assert_eq!(s.out_stats, ops::stats(&s.out.text));
        // The Stats tab gets its extras from the worker too.
        s.opts.cat = Cat::Stats;
        settle(&mut s, &ctx);
        assert!(s.in_extra.as_ref().is_some_and(|e| e.0 == s.gen && e.1.distinct == 2));
        // Swapping swaps the counts as well.
        s.opts.cat = Cat::Case;
        s.opts.case = Case::Upper;
        settle(&mut s, &ctx);
        s.swap();
        assert_eq!(s.in_stats, (s.gen, ops::stats(&text.to_uppercase())));
        settle(&mut s, &ctx);
        assert_eq!(s.out.text, text.to_uppercase());
        // Back to a small text: counted right away.
        s.set_input("x y".into());
        s.refresh(&ctx);
        assert!(s.job.is_none());
        assert_eq!(s.in_stats, (s.gen, ops::stats("x y")));
    }

    #[test]
    fn nfd_takes_every_script_apart() {
        let nfd = Opts { cat: Cat::Viet, viet: Viet::Nfd, ..Opts::default() };
        assert_eq!(run3(&nfd, "ệ 한 が").text, "e\u{323}\u{302} \u{1112}\u{1161}\u{11AB} \u{304B}\u{3099}");
        // Removing accents leaves Korean and kana whole.
        assert_eq!(ops::remove_accents("ệ 한 が"), "e 한 が");
    }

    #[test]
    fn find_extracts_matches() {
        let mut o = Opts::default();
        o.cat = Cat::Find;
        o.find_mode = ops::FindMode::Extract;
        o.regex = true;
        o.find = ops::PRESETS[0].1.to_string();
        let r = run3(&o, "a@b.vn, x\nc@d.com");
        assert_eq!(r.text, "a@b.vn\nc@d.com");
        assert!(r.note.as_deref().is_some_and(|n| n.contains('2')));
    }

    #[test]
    fn extracted_matches_can_be_listed_once() {
        let mut o = Opts { cat: Cat::Find, find_mode: ops::FindMode::Extract, regex: true, find: ops::PRESETS[0].1.to_string(), ..Opts::default() };
        let (text, _) = sample(&o);
        assert_eq!(run3(&o, text).text, "an.nguyen@example.vn\nhotro@example.com\nan.nguyen@example.vn");
        o.find_unique = true;
        assert_eq!(run3(&o, text).text, "an.nguyen@example.vn\nhotro@example.com");
    }

    #[test]
    fn samples_suit_their_tools() {
        let mut o = Opts { cat: Cat::Viet, viet: Viet::Tcvn3, ..Opts::default() };
        assert_eq!(run3(&o, sample(&o).0).text, "Cộng hòa xã hội chủ nghĩa Việt Nam\n");
        o.viet = Viet::Vni;
        assert_eq!(run3(&o, sample(&o).0).text, "Cộng hòa xã hội chủ nghĩa Việt Nam\n");
        o.cat = Cat::Escape;
        o.esc_back = true;
        assert_eq!(run3(&o, sample(&o).0).text, "Xin chào\n\"thế giới\" 😀");
        o.esc_lang = ops::EscLang::Sql;
        assert_eq!(run3(&o, sample(&o).0).text, "O'Brien nói 'xin chào'");
        o.esc_lang = ops::EscLang::Regex;
        assert_eq!(run3(&o, sample(&o).0).text, "3.5 + 1.5 = 5 (\\d+)");
        // The sample button keeps the old texts for undo, and leaves a hidden list B alone.
        let mut s = State::default();
        s.set_input("x".into());
        s.list_b = "y".into();
        s.insert_sample();
        assert_eq!((s.input.as_str(), s.list_b.as_str()), (SAMPLE, "y"));
        s.opts.cat = Cat::Compare;
        s.insert_sample();
        assert!(s.list_b.contains("Đà Lạt"));
        s.undo();
        assert_eq!((s.input.as_str(), s.list_b.as_str()), (SAMPLE, "y"));
    }

    #[test]
    fn short_panes_get_the_compact_empty_state() {
        assert_eq!(empty_pad(600.0, 80.0), None);
        assert_eq!(empty_pad(120.0, 80.0), Some(20.0));
        assert_eq!(empty_pad(60.0, 80.0), Some(0.0));
    }

    #[test]
    fn regexes_on_long_text_run_on_the_worker() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        s.opts.cat = Cat::Find;
        s.opts.find = "đa".into();
        s.set_input("đa x đa".into());
        s.refresh(&ctx);
        assert_eq!(s.out.marks, vec![0..3, 6..9]);
        let text = "a1 ".repeat(REGEX_BIG);
        s.opts.find = r"\d".into();
        s.opts.replace = "$1".into();
        s.opts.regex = true;
        s.set_input(text.clone());
        s.refresh(&ctx);
        assert!(s.job.is_some());
        settle(&mut s, &ctx);
        assert_eq!(s.out.text, text.replace('1', ""));
        assert_eq!(s.out.marks.len(), ops::MARK_MAX);
        assert!(s.out.warn.is_some());
        // Plain text stays on the UI thread.
        s.opts.regex = false;
        s.refresh(&ctx);
        assert!(s.job.is_none() && s.out.warn.is_none());
        // A regex still running does not hold up a quick tool, and its answer is not shown later.
        s.opts.regex = true;
        s.refresh(&ctx);
        assert!(s.job.is_some());
        s.opts.cat = Cat::Case;
        s.opts.case = Case::Upper;
        s.refresh(&ctx);
        assert!(s.job.is_none());
        assert_eq!(s.out.text, text.to_uppercase());
    }

    #[test]
    fn a_huge_text_is_shown_in_part() {
        assert_eq!(shown_part("abc"), "abc");
        // "ệ" is 3 bytes and SHOW_MAX is not a multiple of 3.
        let big = "ệ".repeat(SHOW_MAX / 3 + 10);
        assert_eq!(shown_part(&big).len(), SHOW_MAX - SHOW_MAX % 3);
    }

    fn copied(o: &egui::PlatformOutput) -> Vec<String> {
        o.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(s) = c { Some(s.clone()) } else { None }).collect()
    }

    #[test]
    fn select_all_and_copy_takes_the_hidden_part_too() {
        let ctx = egui::Context::default();
        let p = crate::theme::by_id("dark");
        let full = "ab cd ef\n".repeat(SHOW_MAX / 9 + 100);
        let key = |key: egui::Key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        let frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                let mut s = full.as_str();
                editor(ui, &p, &mut s, Some(egui::Id::NULL.with("test")), true, &[], "").request_focus();
            });
            out.textures_delta.clear();
            copied(&out.platform_output)
        };
        assert!(frame(vec![]).is_empty());
        let got = frame(vec![key(egui::Key::A), egui::Event::Copy]);
        assert!(got.last().is_some_and(|s| *s == full));
        // A smaller selection is copied as it is.
        copy_whole(&ctx, "ab", "abc");
        ctx.copy_text("b".into());
        copy_whole(&ctx, "ab", "abc");
        assert_eq!(ctx.output(copied).last().map(String::as_str), Some("b"));
    }

    #[test]
    fn a_running_worker_leaves_nothing_to_copy() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        s.opts.cat = Cat::Case;
        s.opts.case = Case::Upper;
        s.set_input("ab ".repeat(BIG / 3 + 1));
        // A worker that has not answered yet, with the output of an older text still there.
        s.out.text = "old".into();
        let (tx, rx) = mpsc::channel();
        s.job = Some(((s.gen, s.opts.clone()), rx));
        s.copy_output(&ctx);
        assert!(ctx.output(copied).is_empty());
        drop(tx);
        // A small text changed just before the keys: its new result is copied, not the old one.
        s.job = None;
        s.set_input("xy".into());
        s.copy_output(&ctx);
        assert_eq!(ctx.output(copied), vec!["XY".to_string()]);
    }

    #[test]
    fn marked_text_is_laid_out_whole() {
        let c = egui::Color32::WHITE;
        for text in ["đa x đa", "", "ab", "ééééé"] {
            // Ranges past the end or inside a character are skipped, the text stays whole.
            assert_eq!(marked_job(text, &[0..3, 6..9, 40..50], c, c).text, text);
        }
        assert_eq!(marked_job("đa x đa", &[0..3, 6..9], c, egui::Color32::RED).sections.len(), 3);
    }

    #[test]
    fn the_start_of_a_file_is_read() {
        assert_eq!(text_head(b"abc", 10), ("abc".into(), 0, false));
        assert_eq!(text_head(b"\xEF\xBB\xBFabc", 10), ("abc".into(), 0, true));
        assert_eq!(text_head(b"a\xFFb\xFFc", 10), ("a\u{FFFD}b\u{FFFD}c".into(), 2, false));
        // Cut: at the last whole line, or before a character that lost its end ("ộ" is 3 bytes).
        assert_eq!(text_head(b"ab\ncd\nef", 7), ("ab\ncd\n".into(), 0, false));
        assert_eq!(text_head("aaộ".as_bytes(), 4), ("aa".into(), 0, false));
        assert_eq!(text_head("aaộb".as_bytes(), 5), ("aaộ".into(), 0, false));
        // A line break near the start does not throw the long line after it away.
        assert_eq!(text_head(b"a\nbbbbbbbb", 8), ("a\nbbbbbb".into(), 0, false));
        let le = |s: &str| [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>();
        assert_eq!(text_head(&le("Việt"), 100), ("Việt".into(), 0, false));
        // 2 + 2 bytes and half of the emoji's pair.
        assert_eq!(text_head(&le("a😀"), 6), ("a".into(), 0, false));
        assert_eq!(text_head(&[0xFF, 0xFE, b'a', 0, b'b'], 100), ("a\u{FFFD}".into(), 1, false));
    }

    #[test]
    fn regex_errors_are_one_line() {
        let e = ops::find_replace("x", &ops::Find { find: "(", replace: "", regex: true, ignore_case: false, whole_word: false }).unwrap_err();
        assert!(!first_line(&e).contains('\n'));
        assert!(!first_line(&e).is_empty());
    }
}
