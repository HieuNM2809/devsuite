//! Vietnamese typing engine: turns the keys of one word (Telex or VNI) into Vietnamese text.
//!
//! The word is always rebuilt from all its keys, so undoing a mark (typing it twice), editing
//! with Backspace and restoring an English word are the same operation: render the keys again
//! and send only the difference. Pure code, no Windows: `vietkey` feeds it from the keyboard.

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize, Default)]
pub enum Method {
    #[default]
    Telex,
    Vni,
}

#[derive(Clone, Copy, Debug)]
pub struct Opts {
    pub method: Method,
    /// Modern tone place: hoà, thuý (not hòa, thúy).
    pub modern: bool,
    /// Words that cannot be Vietnamese are shown as typed (English words stay intact).
    pub spell: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { method: Method::Telex, modern: true, spell: true }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    None,
    Hat,
    Breve,
    Horn,
    Bar,
}

#[derive(Clone, Copy, Debug)]
struct L {
    /// Base letter, lower case (or the literal character for anything else).
    c: char,
    up: bool,
    m: Mark,
}

#[derive(Clone, Default, Debug)]
struct Word {
    ls: Vec<L>,
    /// 0 none, 1 sắc, 2 huyền, 3 hỏi, 4 ngã, 5 nặng.
    tone: u8,
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// The letter with its mark, lower case, no tone.
fn base(l: &L) -> char {
    match (l.c, l.m) {
        ('a', Mark::Hat) => 'â',
        ('a', Mark::Breve) => 'ă',
        ('e', Mark::Hat) => 'ê',
        ('o', Mark::Hat) => 'ô',
        ('o', Mark::Horn) => 'ơ',
        ('u', Mark::Horn) => 'ư',
        ('d', Mark::Bar) => 'đ',
        (c, _) => c,
    }
}

/// The toned forms of each vowel: none, sắc, huyền, hỏi, ngã, nặng.
fn toned(v: char, tone: u8) -> char {
    const T: &[(char, [char; 6])] = &[
        ('a', ['a', 'á', 'à', 'ả', 'ã', 'ạ']),
        ('ă', ['ă', 'ắ', 'ằ', 'ẳ', 'ẵ', 'ặ']),
        ('â', ['â', 'ấ', 'ầ', 'ẩ', 'ẫ', 'ậ']),
        ('e', ['e', 'é', 'è', 'ẻ', 'ẽ', 'ẹ']),
        ('ê', ['ê', 'ế', 'ề', 'ể', 'ễ', 'ệ']),
        ('i', ['i', 'í', 'ì', 'ỉ', 'ĩ', 'ị']),
        ('o', ['o', 'ó', 'ò', 'ỏ', 'õ', 'ọ']),
        ('ô', ['ô', 'ố', 'ồ', 'ổ', 'ỗ', 'ộ']),
        ('ơ', ['ơ', 'ớ', 'ờ', 'ở', 'ỡ', 'ợ']),
        ('u', ['u', 'ú', 'ù', 'ủ', 'ũ', 'ụ']),
        ('ư', ['ư', 'ứ', 'ừ', 'ử', 'ữ', 'ự']),
        ('y', ['y', 'ý', 'ỳ', 'ỷ', 'ỹ', 'ỵ']),
    ];
    T.iter().find(|x| x.0 == v).map(|x| x.1[tone as usize % 6]).unwrap_or(v)
}

impl Word {
    /// Where the vowels of the syllable are: [start, end). "qu" and "gi" before a vowel count
    /// as consonants.
    fn vowels(&self) -> (usize, usize) {
        let ls = &self.ls;
        let mut s = 0;
        while s < ls.len() && !is_vowel(ls[s].c) {
            s += 1;
        }
        if s >= ls.len() {
            return (ls.len(), ls.len());
        }
        let mut e = s;
        while e < ls.len() && is_vowel(ls[e].c) {
            e += 1;
        }
        if s > 0 && e - s > 1 {
            let prev = ls[s - 1].c;
            if (prev == 'q' && ls[s].c == 'u') || (prev == 'g' && ls[s].c == 'i' && s == 1) {
                s += 1;
            }
        }
        (s, e)
    }

    fn has_vowel(&self) -> bool {
        self.ls.iter().any(|l| is_vowel(l.c))
    }

    /// Index of the letter that carries the tone.
    fn tone_at(&self, modern: bool) -> Option<usize> {
        let (s, e) = self.vowels();
        if s >= e {
            return None;
        }
        if let Some(i) = (s..e).rev().find(|&i| matches!(self.ls[i].m, Mark::Hat | Mark::Breve | Mark::Horn)) {
            return Some(i);
        }
        match e - s {
            1 => Some(s),
            3 => Some(s + 1),
            _ => {
                if e < self.ls.len() {
                    return Some(s + 1);
                }
                let pair: String = [self.ls[s].c, self.ls[s + 1].c].iter().collect();
                if modern && matches!(pair.as_str(), "oa" | "oe" | "uy") {
                    Some(s + 1)
                } else {
                    Some(s)
                }
            }
        }
    }

    fn text(&self, modern: bool) -> String {
        let at = if self.tone > 0 { self.tone_at(modern) } else { None };
        self.ls
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let c = if Some(i) == at { toned(self.shown(i), self.tone) } else { self.shown(i) };
                if l.up {
                    c.to_uppercase().next().unwrap_or(c)
                } else {
                    c
                }
            })
            .collect()
    }

    /// The letters without tone, lower case, for the spelling check.
    fn plain(&self) -> String {
        (0..self.ls.len()).map(|i| self.shown(i)).collect()
    }

    /// The letter at `i` as shown. "ươ" that ends a word after a consonant is written "uơ"
    /// (thuở, huơ, khuơ): no word ends in "ươ", and one more letter (ng, i, u, c…) brings the
    /// horn on the u back (thương, người).
    fn shown(&self, i: usize) -> char {
        let l = &self.ls[i];
        let n = self.ls.len();
        if l.c == 'u' && l.m == Mark::Horn && i > 0 && i + 2 == n && !is_vowel(self.ls[i - 1].c) && self.ls[i + 1].c == 'o' && self.ls[i + 1].m == Mark::Horn {
            return 'u';
        }
        base(l)
    }
}

const INITIALS: &[&str] = &["ngh", "ng", "gh", "gi", "qu", "ch", "kh", "nh", "ph", "th", "tr", "b", "c", "d", "đ", "g", "h", "k", "l", "m", "n", "p", "q", "r", "s", "t", "v", "x"];
const FINALS: &[&str] = &["", "c", "ch", "m", "n", "ng", "nh", "p", "t"];
/// Vowel groups of whole syllables, and the ones met while a word is still being typed.
const VOWELS: &[&str] = &[
    "a", "ă", "â", "e", "ê", "i", "o", "ô", "ơ", "u", "ư", "y", "ai", "ao", "au", "ay", "âu", "ây", "eo", "êu", "ia", "iê", "iu", "oa", "oă", "oe", "oi", "ôi", "ơi", "oo", "ua", "uâ", "uê",
    "ui", "uô", "uơ", "ươ", "ưa", "ưi", "ưu", "uy", "yê", "iêu", "oai", "oay", "oeo", "uây", "uôi", "ươi", "ươu", "uya", "uyê", "uyu", "yêu", "ie", "uo", "ye", "uye", "ieu", "yeu", "uoi", "ưo",
    "ươu", "uou", "aa", "ee", "uyu",
];

/// Could these letters be (the start of) a Vietnamese syllable? `tone` matters only for the
/// stop endings c, ch, p, t, which take sắc or nặng.
fn valid(plain: &str, tone: u8) -> bool {
    let chars: Vec<char> = plain.chars().collect();
    let n = chars.len();
    // Initial consonant: the longest that fits and leaves a vowel after it (or the word ends).
    let mut start = 0;
    for ini in INITIALS {
        let ic: Vec<char> = ini.chars().collect();
        if n >= ic.len() && chars[..ic.len()] == ic[..] {
            let rest_vowel = chars.get(ic.len()).is_some_and(|c| "aăâeêioôơuưy".contains(*c));
            if (*ini == "gi" || *ini == "qu") && !rest_vowel && n > ic.len() {
                continue;
            }
            start = ic.len();
            break;
        }
    }
    if start == 0 && n > 0 && !"aăâeêioôơuưy".contains(chars[0]) {
        return false;
    }
    let mut v = start;
    while v < n && "aăâeêioôơuưy".contains(chars[v]) {
        v += 1;
    }
    let group: String = chars[start..v].iter().collect();
    let fin: String = chars[v..].iter().collect();
    if !group.is_empty() && !VOWELS.contains(&group.as_str()) {
        return false;
    }
    if group.is_empty() && !fin.is_empty() && start < n {
        return false;
    }
    if !FINALS.contains(&fin.as_str()) {
        return false;
    }
    if matches!(fin.as_str(), "c" | "ch" | "p" | "t") && !matches!(tone, 0 | 1 | 5) {
        return false;
    }
    true
}

/// The text for the keys of one word.
pub fn render(keys: &[char], o: &Opts) -> String {
    let mut w = Word::default();
    let mut changed = false;
    let mut undone = false;
    for &k in keys {
        let before = w.ls.len();
        let r = apply(&mut w, k, o);
        changed |= r;
        // A mark or tone typed twice: the user asked for the plain letters, keep them.
        undone = r && w.ls.len() > before;
    }
    let out = w.text(o.modern);
    if o.spell && changed && !undone && !valid(&w.plain(), w.tone) {
        return keys.iter().collect();
    }
    out
}

fn lit(w: &mut Word, k: char) {
    let lower = k.to_lowercase().next().unwrap_or(k);
    w.ls.push(L { c: lower, up: k.is_uppercase(), m: Mark::None });
}

/// Applies one key; true when it changed letters instead of adding one.
fn apply(w: &mut Word, k: char, o: &Opts) -> bool {
    let lk = k.to_ascii_lowercase();
    let tone = match (o.method, lk) {
        (Method::Telex, 's') => Some(1),
        (Method::Telex, 'f') => Some(2),
        (Method::Telex, 'r') => Some(3),
        (Method::Telex, 'x') => Some(4),
        (Method::Telex, 'j') => Some(5),
        (Method::Telex, 'z') | (Method::Vni, '0') => Some(0),
        (Method::Vni, d @ '1'..='5') => Some(d as u8 - b'0'),
        _ => None,
    };
    if let Some(t) = tone {
        if w.has_vowel() {
            if t == 0 {
                if w.tone != 0 {
                    w.tone = 0;
                    return true;
                }
            } else if w.tone == t {
                // Typed twice: take the tone off and keep the key.
                w.tone = 0;
                lit(w, k);
                return true;
            } else {
                let mut c = w.clone();
                c.tone = t;
                if !o.spell || valid(&c.plain(), t) {
                    w.tone = t;
                    return true;
                }
            }
        }
        lit(w, k);
        return false;
    }
    let mark: Option<(Mark, &[char])> = match (o.method, lk) {
        (Method::Telex, 'a') => Some((Mark::Hat, &['a'])),
        (Method::Telex, 'e') => Some((Mark::Hat, &['e'])),
        (Method::Telex, 'o') => Some((Mark::Hat, &['o'])),
        (Method::Telex, 'w') | (Method::Vni, '7') => Some((Mark::Horn, &['u', 'o', 'a'])),
        (Method::Vni, '6') => Some((Mark::Hat, &['a', 'e', 'o'])),
        (Method::Vni, '8') => Some((Mark::Breve, &['a'])),
        (Method::Telex, 'd') | (Method::Vni, '9') => Some((Mark::Bar, &['d'])),
        _ => None,
    };
    let Some((mark, targets)) = mark else {
        lit(w, k);
        return false;
    };
    if mark == Mark::Bar {
        if let Some(first) = w.ls.first_mut().filter(|l| l.c == 'd') {
            if first.m == Mark::Bar {
                first.m = Mark::None;
                lit(w, k);
            } else {
                first.m = Mark::Bar;
            }
            return true;
        }
        lit(w, k);
        return false;
    }
    let (s, e) = w.vowels();
    // Telex a/e/o only mark a vowel typed before them (aa → â); a fresh one is a new letter.
    if mark == Mark::Horn {
        // uo → ươ together; otherwise the last u, o or a (a takes a breve).
        let uo = (s..e.saturating_sub(1)).find(|&i| w.ls[i].c == 'u' && w.ls[i + 1].c == 'o');
        if let Some(i) = uo {
            if w.ls[i].m == Mark::Horn && w.ls[i + 1].m == Mark::Horn {
                w.ls[i].m = Mark::None;
                w.ls[i + 1].m = Mark::None;
                lit(w, k);
                return true;
            }
            let mut c = w.clone();
            c.ls[i].m = Mark::Horn;
            c.ls[i + 1].m = Mark::Horn;
            if !o.spell || valid(&c.plain(), c.tone) {
                *w = c;
                return true;
            }
        }
        if let Some(i) = (s..e).rev().find(|&i| targets.contains(&w.ls[i].c)) {
            let want = if w.ls[i].c == 'a' { Mark::Breve } else { Mark::Horn };
            if w.ls[i].m == want {
                w.ls[i].m = Mark::None;
                lit(w, k);
                return true;
            }
            let mut c = w.clone();
            c.ls[i].m = want;
            if !o.spell || valid(&c.plain(), c.tone) {
                *w = c;
                return true;
            }
        }
        // Telex: w on its own is ư.
        if o.method == Method::Telex && s >= e {
            let mut c = w.clone();
            c.ls.push(L { c: 'u', up: k.is_uppercase(), m: Mark::Horn });
            if !o.spell || valid(&c.plain(), c.tone) {
                *w = c;
                return true;
            }
        }
        lit(w, k);
        return false;
    }
    if let Some(i) = (s..e).rev().find(|&i| targets.contains(&w.ls[i].c)) {
        if w.ls[i].m == mark {
            w.ls[i].m = Mark::None;
            lit(w, k);
            return true;
        }
        let mut c = w.clone();
        c.ls[i].m = mark;
        if !o.spell || valid(&c.plain(), c.tone) {
            *w = c;
            return true;
        }
    }
    lit(w, k);
    false
}

/// One word being typed: its keys and what is on screen for it.
#[derive(Default)]
pub struct Typer {
    keys: Vec<char>,
    shown: String,
    /// The word on screen can no longer be built from keys (an English word after a Backspace):
    /// letters go through as they are until the word ends.
    frozen: bool,
}

/// What to do on screen: delete `back` characters, then type `text`.
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub back: usize,
    pub text: String,
}

impl Typer {
    pub fn reset(&mut self) {
        self.keys.clear();
        self.shown.clear();
        self.frozen = false;
    }

    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// A letter (or a VNI digit). None: let the key through as it is.
    pub fn key(&mut self, k: char, o: &Opts) -> Option<Edit> {
        if self.keys.len() >= 24 {
            self.reset();
        }
        if self.frozen {
            self.shown.push(k);
            return None;
        }
        self.keys.push(k);
        let new = render(&self.keys, o);
        let mut plain = self.shown.clone();
        plain.push(k);
        if new == plain {
            self.shown = new;
            return None;
        }
        let e = diff(&self.shown, &new);
        self.shown = new;
        Some(e)
    }

    /// Backspace went through: drop keys until the word matches what is left on screen.
    pub fn backspace(&mut self, o: &Opts) {
        let mut left: Vec<char> = self.shown.chars().collect();
        if left.pop().is_none() {
            self.reset();
            return;
        }
        let left: String = left.into_iter().collect();
        if left.is_empty() {
            self.reset();
            return;
        }
        if self.frozen {
            self.shown = left;
            return;
        }
        let mut keys = self.keys.clone();
        while keys.pop().is_some() {
            if render(&keys, o) == left {
                self.keys = keys;
                self.shown = left;
                return;
            }
        }
        // No shorter key list gives what is left ("được" → "đượ"): build the keys from the text,
        // so the next letter or tone still works on this word.
        let keys = keys_for(&left, o.method);
        let same = |a: &str, b: &str| a.replace('ư', "u") == b.replace('ư', "u");
        if same(&render(&keys, o), &left) {
            self.keys = keys;
        } else {
            // Not a word the keys can give ("book" → "boo"): leave it alone until it ends.
            self.keys.clear();
            self.frozen = true;
        }
        self.shown = left;
    }
}

/// Keys that type `text` in the given method: each letter, its mark key, and the tone last.
fn keys_for(text: &str, method: Method) -> Vec<char> {
    let mut keys = vec![];
    let mut tone = 0u8;
    for c in text.chars() {
        let up = c.is_uppercase();
        let lc = c.to_lowercase().next().unwrap_or(c);
        // Take the tone off.
        let mut v = lc;
        'find: for cand in ['a', 'ă', 'â', 'e', 'ê', 'i', 'o', 'ô', 'ơ', 'u', 'ư', 'y'] {
            for t in 1..=5u8 {
                if toned(cand, t) == lc {
                    v = cand;
                    tone = t;
                    break 'find;
                }
            }
        }
        let (b, mark) = match v {
            'â' => ('a', Some(Mark::Hat)),
            'ê' => ('e', Some(Mark::Hat)),
            'ô' => ('o', Some(Mark::Hat)),
            'ă' => ('a', Some(Mark::Breve)),
            'ơ' => ('o', Some(Mark::Horn)),
            'ư' => ('u', Some(Mark::Horn)),
            'đ' => ('d', Some(Mark::Bar)),
            other => (other, None),
        };
        keys.push(if up { b.to_ascii_uppercase() } else { b });
        if let Some(m) = mark {
            keys.push(match (method, m) {
                (Method::Telex, Mark::Hat | Mark::Bar) => b,
                (Method::Telex, _) => 'w',
                (Method::Vni, Mark::Hat) => '6',
                (Method::Vni, Mark::Horn) => '7',
                (Method::Vni, Mark::Breve) => '8',
                (Method::Vni, _) => '9',
            });
        }
    }
    if tone > 0 {
        keys.push(match method {
            Method::Telex => ['s', 'f', 'r', 'x', 'j'][tone as usize - 1],
            Method::Vni => (b'0' + tone) as char,
        });
    }
    keys
}

/// The edit that turns `old` into `new`: keep the common start, delete the rest, type the new end.
pub fn diff(old: &str, new: &str) -> Edit {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    Edit { back: a.len() - same, text: b[same..].iter().collect() }
}

/// Text conversions (for the converter in the tab).
pub fn strip_marks(s: &str) -> String {
    s.chars()
        .map(|c| {
            let lower = c.to_lowercase().next().unwrap_or(c);
            let plain = match lower {
                'á' | 'à' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
                'é' | 'è' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => 'e',
                'í' | 'ì' | 'ỉ' | 'ĩ' | 'ị' => 'i',
                'ó' | 'ò' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o',
                'ú' | 'ù' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => 'u',
                'ý' | 'ỳ' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
                'đ' => 'd',
                _ => return c,
            };
            if c.is_uppercase() {
                plain.to_ascii_uppercase()
            } else {
                plain
            }
        })
        .collect()
}

pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphabetic() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(keys: &str) -> String {
        render(&keys.chars().collect::<Vec<_>>(), &Opts::default())
    }

    fn vni(keys: &str) -> String {
        render(&keys.chars().collect::<Vec<_>>(), &Opts { method: Method::Vni, ..Default::default() })
    }

    #[test]
    fn telex_more_words() {
        let mut bad = vec![];
        for (k, want) in [
            ("vieetj", "việt"),
            ("tieesng", "tiếng"),
            ("nguwowfi", "người"),
            ("dduowcj", "được"),
            ("dduocwj", "được"),
            ("huwowngs", "hướng"),
            ("truwowngf", "trường"),
            ("truowngf", "trường"),
            ("nhuwng", "nhưng"),
            ("cuar", "của"),
            ("ddaau", "đâu"),
            ("nuwowcs", "nước"),
            ("giowf", "giờ"),
            ("quyeets", "quyết"),
            ("khoer", "khoẻ"),
            ("tuooir", "tuổi"),
            ("mooix", "mỗi"),
            ("lamf", "làm"),
            ("thees", "thế"),
            ("nhieeuf", "nhiều"),
            ("cungx", "cũng"),
            ("VIEEJT", "VIỆT"),
            ("vieejtz", "viêt"),
            ("hoir", "hỏi"),
            ("ngayf", "ngày"),
            ("tooi", "tôi"),
            ("bajn", "bạn"),
            ("xin", "xin"),
            ("chaof", "chào"),
            ("cuoois", "cuối"),
            ("muoons", "muốn"),
            ("ruwowuj", "rượu"),
            ("khuyeenx", "khuyễn"),
            ("oong", "ông"),
            ("aanh", "ânh"),
            ("ddoongf", "đồng"),
            ("thuowr", "thuở"),
            ("hufw", "hừ"),
            ("huow", "huơ"),
            ("khuowr", "khuở"),
            ("thuowng", "thương"),
            ("huowng", "hương"),
            ("muowif", "mười"),
            ("google", "google"),
            ("text", "text"),
            ("file", "file"),
        ] {
            let got = t(k);
            if got != want {
                bad.push(format!("{k} -> {got} (want {want})"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn vni_more_words() {
        let mut bad = vec![];
        for (k, want) in [("vie65t", "việt"), ("vie6t5", "việt"), ("d9u7o7c5", "được"), ("d9uo7c5", "được"), ("tie61ng", "tiếng"), ("nguo7i2", "người"), ("kho6ng", "không")] {
            let got = vni(k);
            if got != want {
                bad.push(format!("{k} -> {got} (want {want})"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn telex_words() {
        for (k, want) in [
            ("vieejt", "việt"),
            ("tieengs", "tiếng"),
            ("nguwowif", "người"),
            ("dduwowcj", "được"),
            ("hoaf", "hoà"),
            ("thuys", "thuý"),
            ("quas", "quá"),
            ("gif", "gì"),
            ("giaf", "già"),
            ("muwa", "mưa"),
            ("khoong", "không"),
            ("Vieejt", "Việt"),
            ("DDaay", "Đây"),
            ("w", "ư"),
            ("tw", "tư"),
            ("aws", "ắ"),
            ("chuyeenj", "chuyện"),
            ("khuyr", "khuỷ"),
            ("toans", "toán"),
            ("nawng", "năng"),
            ("ddi", "đi"),
            ("uoow", "ươ"),
        ] {
            assert_eq!(t(k), want, "keys {k}");
        }
    }

    #[test]
    fn telex_undo_and_english() {
        assert_eq!(t("ass"), "as");
        assert_eq!(t("aaa"), "aa");
        assert_eq!(t("ddd"), "dd");
        assert_eq!(t("class"), "class");
        assert_eq!(t("windows"), "windows");
        assert_eq!(t("string"), "string");
        assert_eq!(t("hoafz"), "hoa");
        assert_eq!(t("issue"), "issue");
    }

    #[test]
    fn classic_tone_place() {
        let o = Opts { modern: false, ..Default::default() };
        assert_eq!(render(&"hoaf".chars().collect::<Vec<_>>(), &o), "hòa");
        assert_eq!(render(&"thuys".chars().collect::<Vec<_>>(), &o), "thúy");
    }

    #[test]
    fn vni_words() {
        assert_eq!(vni("vie65t"), "việt");
        assert_eq!(vni("d9u7o7c5"), "được");
        assert_eq!(vni("a8"), "ă");
        assert_eq!(vni("a11"), "a1");
        assert_eq!(vni("2024"), "2024");
    }

    #[test]
    fn typer_sends_only_changes() {
        let o = Opts::default();
        let mut ty = Typer::default();
        assert_eq!(ty.key('v', &o), None);
        assert_eq!(ty.key('i', &o), None);
        assert_eq!(ty.key('e', &o), None);
        assert_eq!(ty.key('e', &o), Some(Edit { back: 1, text: "ê".into() }));
        assert_eq!(ty.key('j', &o), Some(Edit { back: 1, text: "ệ".into() }));
        assert_eq!(ty.key('t', &o), None);
        assert_eq!(ty.shown(), "việt");
        ty.backspace(&o);
        assert_eq!(ty.shown(), "việ");
        assert_eq!(ty.key('t', &o), None);
        assert_eq!(ty.shown(), "việt");
    }

    /// A screen the typer edits, as the hook does it.
    struct Screen {
        ty: Typer,
        text: String,
        o: Opts,
    }

    impl Screen {
        fn new(o: Opts) -> Self {
            Self { ty: Typer::default(), text: String::new(), o }
        }
        fn keys(&mut self, keys: &str) -> &str {
            for k in keys.chars() {
                if k == '<' {
                    self.text.pop();
                    self.ty.backspace(&self.o);
                    continue;
                }
                match self.ty.key(k, &self.o) {
                    None => self.text.push(k),
                    Some(e) => {
                        for _ in 0..e.back {
                            self.text.pop();
                        }
                        self.text.push_str(&e.text);
                    }
                }
                assert_eq!(self.ty.shown(), self.text, "after {k}");
            }
            &self.text
        }
    }

    #[test]
    fn backspace_keeps_the_word() {
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("dduowcj"), "được");
        // "<" is Backspace.
        assert_eq!(s.keys("<"), "đượ");
        assert_eq!(s.keys("c"), "được");
        assert_eq!(s.keys("<<<"), "đ");
        assert_eq!(s.keys("i"), "đi");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("vieetj<"), "việ");
        // The tone can still be changed after a Backspace.
        assert_eq!(s.keys("s"), "viế");
        assert_eq!(s.keys("t"), "viết");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("nguwowif<<"), "ngư");
        assert_eq!(s.keys("af"), "ngừa");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("Tieengs<<<"), "Ti");
        assert_eq!(s.keys("nhs"), "Tính");
        // English words stay as typed through a Backspace.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("book<ts"), "boots");
        // Deleting the whole word starts a new one.
        assert_eq!(s.keys("<<<<<vieejt"), "việt");
        let mut s = Screen::new(Opts { method: Method::Vni, ..Default::default() });
        assert_eq!(s.keys("d9u7o7c5<"), "đượ");
        assert_eq!(s.keys("c"), "được");
        assert_eq!(s.keys("<1c"), "đước");
    }

    #[test]
    fn conversions() {
        assert_eq!(strip_marks("Tiếng Việt Đẹp"), "Tieng Viet Dep");
        assert_eq!(title_case("xin chào việt nam"), "Xin Chào Việt Nam");
    }
}
