//! Vietnamese typing engine: turns the keys of one word (Telex or VNI) into Vietnamese text.
//! Also: abbreviations that follow the case typed, a whole-text simulation of the keyboard hook,
//! and VIQR text both ways.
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
    /// The first letter of a sentence is typed as a capital (after . ! ? and a blank, or a new
    /// line). Off by default.
    pub auto_cap: bool,
    /// A word that ends (Space, punctuation) and is not a Vietnamese word goes back to the keys
    /// as typed: "keep" (kêp) and "two" (tưo) are restored. Needs `spell`.
    pub restore: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { method: Method::Telex, modern: true, spell: true, auto_cap: false, restore: true }
    }
}

/// Where the caret is in a sentence, for the capital at its start.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sentence {
    /// A new sentence starts here: the next letter is a capital.
    Start,
    /// In the middle of a sentence (or not known: after a click nothing is capitalised).
    #[default]
    Mid,
    /// Just after . ! or ?: a blank or a new line starts the next sentence ("a.vn", "3.5" do not).
    Stop,
}

/// The state after the character `c` was typed (letters and digits give `Mid`).
pub fn next_sentence(s: Sentence, c: char) -> Sentence {
    match c {
        '.' | '!' | '?' | '…' => Sentence::Stop,
        '\n' | '\r' => Sentence::Start,
        c if c.is_whitespace() => {
            if s == Sentence::Stop {
                Sentence::Start
            } else {
                s
            }
        }
        // A closing quote or bracket after the full stop: still the end of the sentence.
        '"' | '\'' | ')' | ']' | '”' | '’' | '»' if s == Sentence::Stop => Sentence::Stop,
        _ => Sentence::Mid,
    }
}

/// `s` with its first character in capitals.
pub fn capitalize_first(s: &str) -> String {
    let mut it = s.chars();
    match it.next() {
        Some(f) => f.to_uppercase().chain(it).collect(),
        None => String::new(),
    }
}

/// The abbreviation for a word that ended. `capped`: its first letter was made a capital at the
/// start of a sentence, so the abbreviation typed in lower case is looked up too, and its text
/// then starts with a capital ("vn" at the start of a sentence gives "Việt Nam").
pub fn expand_word(word: &str, capped: bool, expand: impl Fn(&str) -> Option<String>) -> Option<String> {
    if let Some(t) = expand(word) {
        return Some(t);
    }
    if !capped {
        return None;
    }
    let mut it = word.chars();
    let first: String = it.next()?.to_lowercase().collect();
    expand(&format!("{first}{}", it.as_str())).map(|t| capitalize_first(&t))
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
    /// On ư: typed as a lone w (Telex). On ơ: its horn came by itself with the letter after "ưo"
    /// (no key was typed for it yet). On a đ inside an abbreviation: typed as "dd" (Telex).
    w: bool,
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
/// Every rhyme (vowels and final consonant) a syllable can have. After "qu" the u belongs to the
/// initial, so "y…" and "ôc" are here for quý, quýt, quỳnh, quốc.
const RHYMES: &[&str] = &[
    "a", "ac", "ach", "ai", "am", "an", "ang", "anh", "ao", "ap", "at", "au", "ay", "ăc", "ăm", "ăn", "ăng", "ăp", "ăt", "âc", "âm", "ân", "âng", "âp", "ât", "âu", "ây",
    "e", "ec", "em", "en", "eng", "eo", "ep", "et", "ê", "êch", "êm", "ên", "ênh", "êp", "êt", "êu",
    "i", "ia", "ich", "im", "in", "inh", "ip", "it", "iu", "iêc", "iêm", "iên", "iêng", "iêp", "iêt", "iêu",
    "o", "oc", "oi", "om", "on", "ong", "op", "ot", "oa", "oac", "oach", "oai", "oam", "oan", "oang", "oanh", "oao", "oap", "oat", "oay", "oăc", "oăm", "oăn", "oăng", "oăt", "oe", "oem", "oen", "oeo", "oet", "oong", "ooc",
    "ô", "ôc", "ôi", "ôm", "ôn", "ông", "ôp", "ôt", "ơ", "ơi", "ơm", "ơn", "ơp", "ơt",
    "u", "ua", "uc", "ui", "um", "un", "ung", "up", "ut", "uy", "uya", "uych", "uyn", "uynh", "uyp", "uyt", "uyu", "uyên", "uyêt", "uân", "uât", "uâng", "uây", "uê", "uêch", "uênh", "uêu", "uơ", "uôc", "uôi", "uôm", "uôn", "uông", "uôt",
    "ư", "ưa", "ưc", "ưi", "ưm", "ưn", "ưng", "ưt", "ưu", "ươc", "ươi", "ươm", "ươn", "ương", "ươp", "ươt", "ươu",
    "y", "ych", "yn", "ynh", "yt", "yêm", "yên", "yêng", "yêt", "yêu",
];

/// Words of place names every form and address has that no rhyme above gives: Đắk / Đăk / Đak
/// (Lắk, Nông, Tô, Đoa), Lắk / Lăk, Krông (Pắc, Nô). Listed whole, so that "hawk" stays "hawk".
const PLACES: &[&str] = &["đăk", "đak", "lăk", "krông"];

/// Are these letters (the start of) one of `PLACES`? The arguments are those of `check`.
fn place_ok(chars: &[char], tone: u8, strict: bool, whole: bool) -> bool {
    PLACES.iter().any(|p| {
        let pc: Vec<char> = p.chars().collect();
        // A tone only on a finished one that ends in k (the start of it is an ordinary syllable).
        let tone_ok = tone == 0 || (matches!(tone, 1 | 5) && pc.last() == Some(&'k') && chars.len() == pc.len());
        let same = |a: char, b: char| a == b || (!strict && (unmarked(b) == a || (b == 'đ' && a == 'd')));
        tone_ok && chars.len() <= pc.len() && (!whole || chars.len() == pc.len()) && chars.iter().zip(&pc).all(|(&a, &b)| same(a, b))
    })
}

/// An abbreviation of consonants that starts with đ, as everyone writes in chats and notes:
/// đc, đt, đk, đv, ĐHQG. Not before r, l, n, s, p, d…: DDR, DDL, DDNS, DDP stay as typed.
/// Also one with a đ further on: sđt, QĐ, NĐ, HĐND, HĐLĐ. HDD, TDD, BDD (and RDD, MDD) typed in
/// Telex are the English ones.
fn bar_abbrev(w: &Word) -> bool {
    if w.ls.first().is_some_and(|l| l.m != Mark::Bar) {
        let Some(at) = w.ls.iter().position(|l| l.m == Mark::Bar) else { return false };
        let english = at == 1 && w.ls.len() == 2 && w.ls[1].w && matches!(w.ls[0].c, 'h' | 't' | 'b' | 'r' | 'm');
        return w.tone == 0 && w.ls.len() <= 6 && !english && w.ls.iter().all(|l| l.c.is_ascii_lowercase() && !is_vowel(l.c)) && !w.ls[at..].iter().any(|l| matches!(l.c, 'r' | 'f' | 'j' | 'w' | 'x' | 'z'));
    }
    w.tone == 0
        && (2..=5).contains(&w.ls.len())
        && w.ls[0].c == 'd'
        && w.ls[0].m == Mark::Bar
        && matches!(w.ls[1].c, 'b' | 'c' | 'g' | 'h' | 'k' | 'q' | 't' | 'v')
        && w.ls[1..].iter().all(|l| l.c.is_ascii_lowercase() && !is_vowel(l.c))
}

fn unmarked(c: char) -> char {
    match c {
        'ă' | 'â' => 'a',
        'ê' => 'e',
        'ô' | 'ơ' => 'o',
        'ư' => 'u',
        c => c,
    }
}

/// Is `rest` (the letters after the initial) the start of a rhyme? Not `strict`: a plain vowel
/// may still get its mark ("duoc" → "dươc"), so it also stands for its marked forms.
fn rhyme_ok(rest: &[char], strict: bool, whole: bool) -> bool {
    RHYMES.iter().any(|r| {
        let mut rc = r.chars();
        rest.iter().all(|&p| rc.next().is_some_and(|x| x == p || (!strict && unmarked(x) == p))) && (!whole || rc.next().is_none())
    })
}

/// Could these letters be (the start of) a Vietnamese syllable? `tone` matters for the stop
/// endings c, ch, p, t, which take sắc or nặng only. `strict`: as written, no mark missing.
/// `whole`: a finished syllable, not the start of one.
fn check(plain: &str, tone: u8, strict: bool, whole: bool) -> bool {
    let mut chars: Vec<char> = plain.chars().collect();
    let n = chars.len();
    // "ưo" at the end is "ươ" on its way (the o gets its horn with the next letter).
    if n >= 2 && chars[n - 2] == 'ư' && chars[n - 1] == 'o' {
        chars[n - 1] = 'ơ';
    }
    if tone > 1 && tone < 5 && matches!(chars.last(), Some('c' | 'p' | 't')) {
        return false;
    }
    if tone > 1 && tone < 5 && n >= 2 && chars[n - 2..] == ['c', 'h'] {
        return false;
    }
    if whole && tone == 0 && matches!(chars.last(), Some('c' | 'p' | 't' | 'h')) && n >= 2 && (chars[n - 1] != 'h' || chars[n - 2] == 'c') {
        return false;
    }
    if place_ok(&chars, tone, strict, whole) {
        return true;
    }
    let vowel = |c: char| "aăâeêioôơuưy".contains(c);
    for ini in INITIALS.iter().chain(&[""]) {
        let ic: Vec<char> = ini.chars().collect();
        if n < ic.len() || chars[..ic.len()] != ic[..] {
            continue;
        }
        let rest = &chars[ic.len()..];
        if rest.is_empty() {
            // Consonants only: no tone yet, but "gi" is a whole word (gì).
            if (tone == 0 && !whole) || *ini == "gi" {
                return true;
            }
            continue;
        }
        if !vowel(rest[0]) || (*ini == "q") || (*ini == "qu" && rest[0] == 'u') {
            continue;
        }
        if rhyme_ok(rest, strict, whole) {
            return true;
        }
        // "giêng", "giết": the i of "gi" is also the i of "iê".
        if *ini == "gi" && rest[0] == 'ê' {
            let mut r = vec!['i'];
            r.extend_from_slice(rest);
            if rhyme_ok(&r, strict, whole) {
                return true;
            }
        }
    }
    false
}

/// Loose check used while keys are applied: marks may still be missing.
fn valid(plain: &str, tone: u8) -> bool {
    check(plain, tone, false, false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Did {
    /// The key became a letter.
    Letter,
    /// The key put a mark or tone on the word.
    Change,
    /// The key was typed twice: the mark came off and the key stayed as a letter.
    Undo,
}

/// The text for the keys of one word.
pub fn render(keys: &[char], o: &Opts) -> String {
    build(keys, o).0
}

/// The keys as typed, when the word they make ends here and is not a Vietnamese word: a mark or
/// tone was put on it while it was being typed, but as a whole it is no syllable ("keep" shows
/// "kêp", "two" shows "tưo"). None when the word is fine, was shown as typed anyway, or a key was
/// typed twice to take a mark off (that undo was on purpose: "ass" stays "as").
#[cfg(test)]
fn restore_word(keys: &[char], o: &Opts) -> Option<String> {
    build(keys, o).1.then(|| keys.iter().collect())
}

/// Letters that sound like a syllable but are never written together, so the word is an English one
/// ("more" is shown "moẻ", "does" "doé", "ghost" "ghót", "gets" "gét"): c, g and ng do not stand
/// before i, e, ê, y (k, gh, ngh do), gh and ngh stand only there, and "oe" follows few consonants
/// (hoè, khoẻ, loé, nhoè, toé, xoè…). k before a is fine: Bắc Kạn, Hồng Kông.
fn misspelt(plain: &str) -> bool {
    let at = plain.find(|c| "aăâeêioôơuưy".contains(c)).unwrap_or(plain.len());
    let (ini, rest) = plain.split_at(at);
    let front = rest.starts_with(['i', 'e', 'ê', 'y']);
    match ini {
        "g" if rest.starts_with('i') => false,
        "c" | "g" | "ng" if front => true,
        "gh" | "ngh" => !front,
        "b" | "c" | "d" | "g" | "m" | "n" | "p" | "ph" | "th" | "v" => rest.starts_with("oe"),
        _ => false,
    }
}

/// The text for the keys, whether the word is restored if it ends here, and whether it is written
/// as no Vietnamese word is (see `misspelt`).
fn build(keys: &[char], o: &Opts) -> (String, bool, bool) {
    let mut w = Word::default();
    // What to show when the word is not Vietnamese: the keys as typed.
    let mut raw: Vec<char> = vec![];
    let mut changed = false;
    // The word so far is on screen as Vietnamese, so a repeated key is an undo the user sees.
    let mut seen = true;
    // A tone undo (index in `raw`, key) that the next key may confirm.
    let mut pending: Option<(usize, char)> = None;
    // A key was typed twice to take its mark off.
    let mut undone = false;
    let mut last = None;
    // An undone tone key (index in `raw`) dropped if the word is that long: "tesst" is "test".
    let mut cut: Option<(usize, usize)> = None;
    for &k in keys {
        let lk = k.to_ascii_lowercase();
        // The same key right after itself is an undo on purpose ("ass"); further on it may be just
        // the next letter of an English word ("lists", "deeper", "refuses").
        let twice = last.replace(lk) == Some(lk);
        let did = apply(&mut w, k, o, seen);
        raw.push(k);
        match did {
            Did::Undo => {
                undone |= twice;
                if o.method == Method::Telex && matches!(lk, 's' | 'f' | 'r' | 'x' | 'j') {
                    // English doubles these letters (issue, error, offset): keep both keys
                    // unless the same key comes once more ("asss" → "ass").
                    pending = Some((raw.len() - 1, lk));
                } else {
                    // No English word has "aaa" or starts with "dd": the undo is on purpose.
                    if twice {
                        raw.pop();
                    }
                    pending = None;
                }
            }
            Did::Letter => {
                if let Some((i, c)) = pending.take() {
                    if c == lk {
                        undone = true;
                        raw.remove(i);
                    } else if single_before(c, lk) {
                        cut = Some((i, raw.len()));
                    }
                }
            }
            Did::Change => pending = None,
        }
        // "ưo" before another letter is always "ươ" (dduwocj, nguwoif).
        let n = w.ls.len();
        if n >= 3 && w.ls[n - 3].c == 'u' && w.ls[n - 3].m == Mark::Horn && w.ls[n - 2].c == 'o' && w.ls[n - 2].m == Mark::None && w.ls[n - 1].c.is_ascii_lowercase() && w.ls[n - 1].c != 'o' {
            w.ls[n - 2].m = Mark::Horn;
            w.ls[n - 2].w = true;
        }
        changed |= did != Did::Letter;
        seen = !o.spell || !changed || did == Did::Undo || check(&w.plain(), w.tone, true, false) || bar_abbrev(&w);
    }
    if !seen {
        // "www" typed blind stays "www".
        if keys.len() >= 3 && keys.iter().all(|k| k.eq_ignore_ascii_case(&'w')) {
            return (keys.iter().collect(), false, false);
        }
        if let Some((i, _)) = cut.filter(|&(_, n)| n == raw.len()) {
            raw.remove(i);
        }
        return (raw.iter().collect(), false, false);
    }
    // Consonants only ("đ" for đồng) are left alone: no word to judge yet.
    let judged = o.spell && o.restore && changed && !undone && w.has_vowel();
    let plain = w.plain();
    (w.text(o.modern), judged && !check(&plain, w.tone, true, true), judged && misspelt(&plain))
}

/// No English word ends in the letter `tone` twice and then `end` ("sst", "rrk", "fft", "xxt"):
/// the second one was typed to take the tone off ("tesst" is "test", "parrt" "part").
fn single_before(tone: char, end: char) -> bool {
    match tone {
        's' => matches!(end, 't' | 'k' | 'p' | 'm'),
        'r' => matches!(end, 't' | 'k' | 'p' | 'm' | 'n' | 'd' | 'c' | 'l'),
        'f' | 'x' => end == 't',
        _ => false,
    }
}

fn lit(w: &mut Word, k: char) {
    let lower = k.to_lowercase().next().unwrap_or(k);
    w.ls.push(L { c: lower, up: k.is_uppercase(), m: Mark::None, w: false });
}

/// Telex: a hat typed after a final c, ch, p or t waits for the tone, or "data" would turn into
/// "dât"; the tone then settles it: "vietej" is việt, "motoj" một. Always with j, which ends no
/// English word; with s only after two vowels ("vietes", "xuatas"), as "photos" and "datas" are
/// words too.
fn late_hat(w: &Word, tone: u8) -> Option<Word> {
    let v = w.ls.last().filter(|l| matches!(l.c, 'a' | 'e' | 'o') && l.m == Mark::None)?.c;
    let (s, e) = w.vowels();
    if w.tone != 0 || e + 1 >= w.ls.len() || !(tone == 5 || (tone == 1 && e - s >= 2)) {
        return None;
    }
    // "pieces", "nieces" (but "chieces" is chiếc).
    if tone == 1 && v == 'e' && w.ls[w.ls.len() - 2].c == 'c' && s == 1 && matches!(w.ls[0].c, 'p' | 'n') {
        return None;
    }
    let i = (s..e).rev().find(|&i| w.ls[i].c == v && w.ls[i].m == Mark::None)?;
    let mut c = w.clone();
    c.ls.pop();
    c.ls[i].m = Mark::Hat;
    c.tone = tone;
    check(&c.plain(), tone, true, true).then_some(c)
}

/// Applies one key. `seen`: the word is on screen as Vietnamese; if it is not (an English word
/// shown as typed), a repeated key is a letter, not an undo ("cases", "uses").
fn apply(w: &mut Word, k: char, o: &Opts, seen: bool) -> Did {
    let lk = k.to_ascii_lowercase();
    let ok = |c: &Word| !o.spell || valid(&c.plain(), c.tone);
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
                if w.tone != 0 && seen {
                    w.tone = 0;
                    return Did::Change;
                }
            } else if w.tone == t {
                if seen {
                    // Typed twice: take the tone off and keep the key.
                    w.tone = 0;
                    lit(w, k);
                    return Did::Undo;
                }
            } else if w.tone == 0 || seen {
                // (A word shown as typed has no tone to replace: "texts" is not "tét".)
                if o.method == Method::Telex && o.spell {
                    if let Some(c) = late_hat(w, t) {
                        *w = c;
                        return Did::Change;
                    }
                }
                let mut c = w.clone();
                c.tone = t;
                if ok(&c) {
                    w.tone = t;
                    return Did::Change;
                }
            }
        }
        lit(w, k);
        return Did::Letter;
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
        return Did::Letter;
    };
    if mark == Mark::Bar {
        if w.ls.first().is_some_and(|l| l.c == 'd') {
            if w.ls[0].m == Mark::Bar {
                // In "đtd" (ĐTDĐ) the d is a letter: no one takes the bar off that late.
                if seen && !bar_abbrev(w) {
                    w.ls[0].m = Mark::None;
                    lit(w, k);
                    return Did::Undo;
                }
            } else {
                let mut c = w.clone();
                c.ls[0].m = Mark::Bar;
                if ok(&c) || (o.method == Method::Vni && bar_abbrev(&c)) {
                    *w = c;
                    return Did::Change;
                }
            }
        }
        // A đ inside an abbreviation of consonants (sđt, HĐND).
        if let Some(i) = w.ls.len().checked_sub(1).filter(|&i| i > 0 && w.ls[i].c == 'd' && w.ls[0].c != 'd' && !w.has_vowel()) {
            if w.ls[i].m == Mark::Bar {
                if seen {
                    w.ls[i].m = Mark::None;
                    lit(w, k);
                    return Did::Undo;
                }
            } else {
                let mut c = w.clone();
                c.ls[i].m = Mark::Bar;
                c.ls[i].w = o.method == Method::Telex;
                // "hdd" is on its way to "HĐND": marked now, shown as typed until then.
                let mut longer = c.clone();
                longer.ls.push(L { c: 'c', up: false, m: Mark::None, w: false });
                if bar_abbrev(&c) || bar_abbrev(&longer) {
                    *w = c;
                    return Did::Change;
                }
            }
        }
        lit(w, k);
        return Did::Letter;
    }
    let (s, e) = w.vowels();
    // Telex a/e/o only mark a vowel typed before them (aa → â); a fresh one is a new letter.
    if mark == Mark::Horn {
        // Telex: a lone w that became ư, typed again, is w ("ww" → "w").
        if o.method == Method::Telex && seen && e == w.ls.len() && e - s == 1 && w.ls[s].c == 'u' && w.ls[s].m == Mark::Horn && w.ls[s].w {
            // The w keeps the capital of the first key: "Ww" is "W" (as "Aaa" is "Aa").
            let up = w.ls.pop().is_some_and(|l| l.up);
            lit(w, k);
            if let Some(l) = w.ls.last_mut() {
                l.up |= up;
            }
            return Did::Undo;
        }
        // uo → ươ together; otherwise the last u, o or a (a takes a breve).
        let uo = (s..e.saturating_sub(1)).find(|&i| w.ls[i].c == 'u' && w.ls[i + 1].c == 'o');
        if let Some(i) = uo {
            if w.ls[i].m == Mark::Horn && w.ls[i + 1].m == Mark::Horn {
                if seen && w.ls[i + 1].w {
                    // "dduwocw": the w of the ơ, typed late. The horn is there already.
                    w.ls[i + 1].w = false;
                    return Did::Change;
                }
                if seen {
                    w.ls[i].m = Mark::None;
                    w.ls[i + 1].m = Mark::None;
                    lit(w, k);
                    return Did::Undo;
                }
                lit(w, k);
                return Did::Letter;
            }
            let mut c = w.clone();
            c.ls[i].m = Mark::Horn;
            c.ls[i + 1].m = Mark::Horn;
            if ok(&c) {
                *w = c;
                return Did::Change;
            }
        }
        // The last one that gives a word: "muaw" is mưa (not "muă"), "luuw" is lưu.
        for i in (s..e).rev().filter(|&i| targets.contains(&w.ls[i].c)) {
            let want = if w.ls[i].c == 'a' { Mark::Breve } else { Mark::Horn };
            if w.ls[i].m == want {
                if seen {
                    w.ls[i].m = Mark::None;
                    lit(w, k);
                    return Did::Undo;
                }
                lit(w, k);
                return Did::Letter;
            }
            if w.ls[i].m != Mark::None {
                continue;
            }
            let mut c = w.clone();
            c.ls[i].m = want;
            if ok(&c) {
                *w = c;
                return Did::Change;
            }
        }
        // Telex: w on its own is ư, also right after "gi" whose i belongs to the consonant
        // ("giwx" is giữ, "giwax" giữa).
        let gi = w.ls.len() == 2 && w.ls[0].c == 'g' && w.ls[1].c == 'i' && w.ls[1].m == Mark::None;
        if o.method == Method::Telex && (s >= e || gi) {
            let mut c = w.clone();
            c.ls.push(L { c: 'u', up: k.is_uppercase(), m: Mark::Horn, w: true });
            if ok(&c) {
                *w = c;
                return Did::Change;
            }
        }
        lit(w, k);
        return Did::Letter;
    }
    if let Some(i) = (s..e).rev().find(|&i| targets.contains(&w.ls[i].c)) {
        if w.ls[i].m == mark {
            if seen {
                w.ls[i].m = Mark::None;
                lit(w, k);
                return Did::Undo;
            }
        } else {
            let mut c = w.clone();
            c.ls[i].m = mark;
            // Telex: a vowel typed again after other letters must finish a word ("vietje" is
            // việt), or "data" would turn into "dât".
            let far = o.method == Method::Telex && i + 1 < w.ls.len();
            if ok(&c) && (!far || !o.spell || check(&c.plain(), c.tone, true, true)) {
                *w = c;
                return Did::Change;
            }
        }
    }
    lit(w, k);
    Did::Letter
}

/// One word being typed: its keys and what is on screen for it.
#[derive(Default)]
pub struct Typer {
    keys: Vec<char>,
    shown: String,
    /// The word on screen can no longer be built from keys (an English word after a Backspace):
    /// letters go through as they are until the word ends.
    frozen: bool,
    /// A Backspace changed the word: its keys may not be the ones typed any more, so it is not
    /// restored when it ends.
    edited: bool,
    /// The keys were made up from the text after a Backspace (not the keys typed).
    rebuilt: bool,
    /// The word before the one Space just typed: a Backspace right after takes it up again.
    before: Option<Box<Typer>>,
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
        self.edited = false;
        self.rebuilt = false;
        self.before = None;
    }

    /// One Space was typed after the word, which stays on screen as it is: a new word starts, but
    /// a Backspace now gives the old one back ("viet", Space, Backspace, "ej" → "việt").
    pub fn space(&mut self) {
        let mut old = std::mem::take(self);
        old.before = None;
        if !old.shown.is_empty() {
            self.before = Some(Box::new(old));
        }
    }

    /// The word ends here and its keys are one of the words the user keeps as typed ("test", "err",
    /// "nginx"; any case): the edit that puts the keys back.
    pub fn finish_kept(&self, keep: &[String]) -> Option<Edit> {
        let raw = self.typed()?;
        let kept = raw != self.shown && keep.iter().any(|w| w.eq_ignore_ascii_case(&raw));
        kept.then(|| diff(&self.shown, &raw))
    }

    /// `finish_kept` for a digit that is no mark key (Telex, the numpad), which ends the word here
    /// though not on screen: "test1" is kept when the list has "test", or a word that starts
    /// "test1". The other words stay as shown ("as1" → "á1").
    pub fn finish_kept_at_digit(&self, keep: &[String], digit: char) -> Option<Edit> {
        let raw = self.typed()?;
        let fits = |w: &String| w.get(..raw.len()).is_some_and(|s| s.eq_ignore_ascii_case(&raw)) && w[raw.len()..].chars().next().is_none_or(|c| c == digit);
        (raw != self.shown && keep.iter().any(fits)).then(|| diff(&self.shown, &raw))
    }

    /// The keys of the word as typed ("pwd" while "pưd" is shown), for an abbreviation whose
    /// letters are also mark keys. None when they are not known (a long word, or keys made up
    /// after a Backspace).
    pub fn typed(&self) -> Option<String> {
        (!self.frozen && !self.rebuilt && !self.keys.is_empty()).then(|| self.keys.iter().collect())
    }

    /// The word ends here (Space, punctuation): the edit that puts back the keys as typed when
    /// what is shown is not a Vietnamese word (see `restore_word` and `misspelt`). The caller then
    /// resets.
    pub fn finish(&self, o: &Opts) -> Option<Edit> {
        if self.frozen || self.edited || self.keys.is_empty() {
            return None;
        }
        let (_, restore, odd) = build(&self.keys, o);
        if !restore && !odd {
            return None;
        }
        let raw: String = self.keys.iter().collect();
        (raw != self.shown).then(|| diff(&self.shown, &raw))
    }

    pub fn shown(&self) -> &str {
        &self.shown
    }

    /// A letter (or a VNI digit). None: let the key through as it is.
    pub fn key(&mut self, k: char, o: &Opts) -> Option<Edit> {
        self.before = None;
        if self.keys.len() >= 24 {
            // Too long to be a word: letters go through as typed until it ends.
            self.keys.clear();
            self.frozen = true;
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

    /// Backspace went through: drop keys until the word matches what is left on screen. True when
    /// it took the Space after a word away and that word is typed on (see `space`).
    pub fn backspace(&mut self, o: &Opts) -> bool {
        if let Some(old) = self.before.take() {
            *self = *old;
            return true;
        }
        self.cut(o);
        false
    }

    fn cut(&mut self, o: &Opts) {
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
        self.edited = true;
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
        // The keys may give "uơ" for a shown "ươ" (any case), or the tone on the other vowel
        // ("hòa" with the classic setting for a shown "hoà" that lost its n): the next key is
        // diffed against what is shown, so these still edit the word right.
        let norm = |s: &str| retone(&s.replace('ư', "u").replace('Ư', "U"), true);
        let same = |a: &str, b: &str| norm(a) == norm(b);
        if same(&render(&keys, o), &left) {
            self.keys = keys;
            self.rebuilt = true;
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

/// A combining mark (U+0300–U+036F): what decomposed text (macOS file names, some web pages)
/// writes after the letter.
fn is_combining(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The shape a Vietnamese combining mark gives (circumflex, breve, horn).
fn combining_shape(c: char) -> Option<Mark> {
    match c {
        '\u{302}' => Some(Mark::Hat),
        '\u{306}' => Some(Mark::Breve),
        '\u{31b}' => Some(Mark::Horn),
        _ => None,
    }
}

/// The tone (1–5) a combining mark gives; U+0340/U+0341 are the old tone forms of grave/acute.
fn combining_tone(c: char) -> Option<u8> {
    match c {
        '\u{301}' | '\u{341}' => Some(1),
        '\u{300}' | '\u{340}' => Some(2),
        '\u{309}' => Some(3),
        '\u{303}' => Some(4),
        '\u{323}' => Some(5),
        _ => None,
    }
}

/// Decomposed Vietnamese → one character per letter ("Vie\u{302}\u{323}t" → "Việt"), the form
/// every app searches and compares in. Marks in either order, on a plain or a half-built letter
/// ("ê" + U+0301) are taken; anything else is left as it is.
pub fn compose(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let Some((b, mut m, mut t)) = split_letter(c).filter(|x| x.1 != Mark::Bar) else {
            out.push(c);
            continue;
        };
        let start = i;
        while let Some(&n) = chars.get(i) {
            if let Some(sh) = combining_shape(n).filter(|&sh| m == Mark::None && shape_fits(b, sh)) {
                m = sh;
            } else if let Some(tn) = combining_tone(n).filter(|_| t == 0) {
                t = tn;
            } else {
                break;
            }
            i += 1;
        }
        if i == start {
            out.push(c);
            continue;
        }
        let v = toned(base(&L { c: b, up: false, m, w: false }), t);
        if c.is_uppercase() {
            out.extend(v.to_uppercase());
        } else {
            out.push(v);
        }
    }
    out
}

/// Vietnamese letters → the plain letter and combining marks, in Unicode's canonical order (NFD):
/// "Việt" → "Vie\u{323}\u{302}t". đ has no decomposition and stays.
pub fn decompose(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for c in compose(s).chars() {
        let Some((b, m, t)) = split_letter(c).filter(|x| x.1 != Mark::Bar && (x.1 != Mark::None || x.2 > 0)) else {
            out.push(c);
            continue;
        };
        out.push(if c.is_uppercase() { b.to_ascii_uppercase() } else { b });
        let shape = match m {
            Mark::Hat => Some('\u{302}'),
            Mark::Breve => Some('\u{306}'),
            Mark::Horn => Some('\u{31b}'),
            _ => None,
        };
        let tone = (t > 0).then(|| ['\u{301}', '\u{300}', '\u{309}', '\u{303}', '\u{323}'][t as usize - 1]);
        // Canonical order goes by combining class: horn 216, dot below 220, the others 230.
        if tone == Some('\u{323}') && matches!(m, Mark::Hat | Mark::Breve) {
            out.extend(tone);
            out.extend(shape);
        } else {
            out.extend(shape);
            out.extend(tone);
        }
    }
    out
}

/// Text conversions (for the converter in the tab). Decomposed marks go too.
pub fn strip_marks(s: &str) -> String {
    s.chars()
        .filter(|&c| !is_combining(c))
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

/// The abbreviation for `word`, if there is one. The exact key first; with `follow_case` a word
/// typed with a capital or in capitals also finds its lower-case key and the text follows it:
/// "Vn" gives "Việt Nam", "VN" gives "VIỆT NAM". Mixed case ("vN") is not an abbreviation.
pub fn expand_abbrev(word: &str, list: &[(String, String)], follow_case: bool) -> Option<String> {
    if word.is_empty() {
        return None;
    }
    if let Some((_, v)) = list.iter().find(|(k, _)| !k.is_empty() && k == word) {
        return Some(v.clone());
    }
    if !follow_case {
        return None;
    }
    let lower = word.to_lowercase();
    if lower == word {
        return None;
    }
    let (_, v) = list.iter().find(|(k, _)| !k.is_empty() && *k == lower)?;
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    let all_up = letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase());
    if all_up {
        return Some(v.to_uppercase());
    }
    let mut it = word.chars();
    let first_up = it.next().is_some_and(char::is_uppercase);
    if first_up && it.all(|c| !c.is_uppercase()) {
        let mut out = String::with_capacity(v.len());
        let mut vc = v.chars();
        if let Some(f) = vc.next() {
            out.extend(f.to_uppercase());
        }
        out.extend(vc);
        return Some(out);
    }
    None
}

/// The abbreviation for the word being typed: the word as shown; else the keys as typed, so that
/// one whose letters are also mark keys still expands ("sw" shows "sư", "as" shows "á"); else
/// the keys with every mark applied, for one written with marks that is no syllable ("đl" is
/// shown "ddl" by the spelling check).
pub fn expand_typed(ty: &Typer, o: &Opts, capped: bool, expand: impl Fn(&str) -> Option<String>) -> Option<String> {
    if let Some(t) = expand_word(ty.shown(), capped, &expand) {
        return Some(t);
    }
    let keys = ty.typed()?;
    if keys != ty.shown() {
        if let Some(t) = expand_word(&keys, capped, &expand) {
            return Some(t);
        }
    }
    let marked = render(&keys.chars().collect::<Vec<_>>(), &Opts { spell: false, ..*o });
    if marked != ty.shown() && marked != keys {
        return expand_word(&marked, capped, &expand);
    }
    None
}

/// What the input method puts on screen for `input` typed key by key, as the keyboard hook does
/// it: letters (and VNI digits) build the word, any other character ends it and may expand an
/// abbreviation first (not one stuck to a character before it, as in "a.vn"). The word still
/// being typed at the end is not expanded.
///
/// With `o.auto_cap` the text starts a sentence, and so does each . ! ? followed by a blank.
#[cfg(test)]
pub fn simulate(input: &str, o: &Opts, expand: impl Fn(&str) -> Option<String>) -> String {
    simulate_kept(input, o, &[], expand)
}

/// `simulate` with the words that always stay as typed (see `Typer::finish_kept`).
pub fn simulate_kept(input: &str, o: &Opts, keep: &[String], expand: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    let mut ty = Typer::default();
    let mut glued = false;
    let mut sent = Sentence::Start;
    // The first letter of this word was made a capital.
    let mut capped = false;
    for c in input.chars() {
        let word_key = c.is_ascii_alphabetic() || (o.method == Method::Vni && c.is_ascii_digit());
        if word_key {
            let first = ty.shown().is_empty();
            let k = if o.auto_cap && first && sent == Sentence::Start && c.is_ascii_lowercase() { c.to_ascii_uppercase() } else { c };
            if first {
                capped = k != c;
            }
            sent = Sentence::Mid;
            match ty.key(k, o) {
                None => out.push(k),
                Some(e) => {
                    for _ in 0..e.back {
                        out.pop();
                    }
                    out.push_str(&e.text);
                }
            }
            continue;
        }
        // A digit glues ("ko1", "vn2024" are names or codes, not abbreviations).
        let mut expanded = false;
        if !glued && !c.is_ascii_digit() {
            if let Some(text) = expand_typed(&ty, o, capped, &expand) {
                for _ in 0..ty.shown().chars().count() {
                    out.pop();
                }
                out.push_str(&text);
                expanded = true;
            }
        }
        // A word that is not Vietnamese goes back to its keys. A digit does not end the word for
        // the hook, so it restores only the words to keep.
        if !expanded {
            let edit = if c.is_ascii_digit() { ty.finish_kept_at_digit(keep, c) } else { ty.finish_kept(keep).or_else(|| ty.finish(o)) };
            if let Some(e) = edit {
                for _ in 0..e.back {
                    out.pop();
                }
                out.push_str(&e.text);
            }
        }
        glued = !c.is_whitespace();
        sent = next_sentence(sent, c);
        capped = false;
        ty.reset();
        out.push(c);
    }
    out
}

// ------------------------------------------------------------------ VIQR

/// VIQR marks: the shape after the vowel (^ ( +), then the tone (' ` ? ~ .).
const VIQR_TONES: [char; 5] = ['\'', '`', '?', '~', '.'];

fn viqr_shape(c: char) -> Option<Mark> {
    match c {
        '^' => Some(Mark::Hat),
        '(' => Some(Mark::Breve),
        '+' => Some(Mark::Horn),
        _ => None,
    }
}

/// Characters a backslash keeps as they are in VIQR text.
fn viqr_escapable(c: char) -> bool {
    viqr_shape(c).is_some() || VIQR_TONES.contains(&c) || matches!(c, 'd' | 'D' | '\\')
}

/// Can `v` (a plain vowel, lower case) take the shape `m`?
fn shape_fits(v: char, m: Mark) -> bool {
    matches!((v, m), ('a' | 'e' | 'o', Mark::Hat) | ('a', Mark::Breve) | ('o' | 'u', Mark::Horn))
}

/// A Vietnamese letter as (plain letter lower case, shape, tone 0–5); None for anything else.
fn split_letter(c: char) -> Option<(char, Mark, u8)> {
    // A letter whose small form is two characters (Turkish İ is i + a dot) is not one of ours:
    // taking its first part would drop the dot.
    let mut low = c.to_lowercase();
    let lc = low.next().unwrap_or(c);
    if low.next().is_some() {
        return None;
    }
    if lc == 'đ' {
        return Some(('d', Mark::Bar, 0));
    }
    for cand in ['a', 'ă', 'â', 'e', 'ê', 'i', 'o', 'ô', 'ơ', 'u', 'ư', 'y'] {
        for t in 0..=5u8 {
            if toned(cand, t) == lc {
                let (b, m) = match cand {
                    'â' => ('a', Mark::Hat),
                    'ê' => ('e', Mark::Hat),
                    'ô' => ('o', Mark::Hat),
                    'ă' => ('a', Mark::Breve),
                    'ơ' => ('o', Mark::Horn),
                    'ư' => ('u', Mark::Horn),
                    other => (other, Mark::None),
                };
                return Some((b, m, t));
            }
        }
    }
    None
}

/// Unicode Vietnamese → VIQR ("Việt" → "Vie^.t"). Marks that the reader would take for marks
/// are kept with a backslash ("ba." → "ba\."), so `from_viqr` gives the same text back.
pub fn to_viqr(s: &str) -> String {
    // Decomposed letters first become whole ones (their marks would be lost otherwise).
    let chars: Vec<char> = compose(s).chars().collect();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    // A tone was written in this word: the reader takes no second one.
    let mut toned_word = false;
    for (i, &c) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        let prev_letter = i > 0 && chars[i - 1].is_alphabetic();
        if c == '\\' {
            out.push('\\');
            // đ is written "dd": the reader would take "\d" as a plain d.
            if next.is_some_and(|n| viqr_escapable(n) || matches!(n, 'đ' | 'Đ')) {
                out.push('\\');
            }
            toned_word = false;
            continue;
        }
        let Some((b, m, t)) = split_letter(c) else {
            if c == 'd' || c == 'D' {
                out.push(c);
                // "dd" at the start of a word reads as đ.
                if !prev_letter && next.is_some_and(|n| n == 'd' || n == 'D') {
                    out.push('\\');
                }
                continue;
            }
            // Letters of other alphabets stay in the word, as the reader sees them.
            if !c.is_alphabetic() {
                toned_word = false;
            }
            out.push(c);
            continue;
        };
        let up = c.is_uppercase();
        if m == Mark::Bar {
            // The reader takes "dd" as đ only at the start of a word ("address" stays): one
            // inside a word stays đ, or it would come back as "dd".
            if prev_letter {
                out.push(c);
            } else {
                out.push_str(if up { "DD" } else { "dd" });
            }
            continue;
        }
        if t > 0 && toned_word {
            // A second tone in one word: the reader would take it as punctuation, so the letter
            // stays as it is.
            out.push(c);
            continue;
        }
        out.push(if up { b.to_ascii_uppercase() } else { b });
        let shape = match m {
            Mark::Hat => Some('^'),
            Mark::Breve => Some('('),
            Mark::Horn => Some('+'),
            _ => None,
        };
        out.extend(shape);
        if t > 0 {
            out.push(VIQR_TONES[t as usize - 1]);
            toned_word = true;
        }
        // The next character, if the reader would take it as a mark of this vowel.
        if let Some(n) = next {
            let as_shape = shape.is_none() && t == 0 && viqr_shape(n).is_some_and(|nm| shape_fits(b, nm));
            let as_tone = t == 0 && !toned_word && VIQR_TONES.contains(&n);
            if as_shape || as_tone {
                out.push('\\');
            }
        }
    }
    out
}

/// VIQR → Unicode Vietnamese ("Vie^.t Nam" → "Việt Nam"). After a vowel come its shape (^ ( +)
/// and its tone (' ` ? ~ .); a word takes one tone, so the full stop after "chào" stays a full
/// stop. "dd" at the start of a word is đ. A backslash keeps the next mark as it is.
pub fn from_viqr(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut toned_word = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev_letter = out.chars().last().is_some_and(char::is_alphabetic);
        if c == '\\' {
            match chars.get(i + 1) {
                Some(&n) if viqr_escapable(n) => {
                    out.push(n);
                    i += 2;
                }
                _ => {
                    out.push('\\');
                    i += 1;
                }
            }
            toned_word = false;
            continue;
        }
        let lc = c.to_ascii_lowercase();
        if lc == 'd' && !prev_letter && chars.get(i + 1).is_some_and(|n| n.eq_ignore_ascii_case(&'d')) {
            out.push(if c.is_ascii_uppercase() { 'Đ' } else { 'đ' });
            i += 2;
            continue;
        }
        if !c.is_ascii_alphabetic() {
            // A letter written whole (đ, ñ) is still part of the word.
            if !c.is_alphabetic() {
                toned_word = false;
            }
            out.push(c);
            i += 1;
            continue;
        }
        if !is_vowel(lc) {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let mut m = Mark::None;
        if let Some(nm) = chars.get(i).and_then(|&n| viqr_shape(n)) {
            if shape_fits(lc, nm) {
                m = nm;
                i += 1;
            }
        }
        let mut t = 0u8;
        if !toned_word {
            if let Some(p) = chars.get(i).and_then(|n| VIQR_TONES.iter().position(|x| x == n)) {
                t = p as u8 + 1;
                toned_word = true;
                i += 1;
            }
        }
        let v = toned(base(&L { c: lc, up: false, m, w: false }), t);
        if c.is_ascii_uppercase() {
            out.extend(v.to_uppercase());
        } else {
            out.push(v);
        }
    }
    out
}

/// Each word with a capital first letter. An apostrophe between letters stays inside its word
/// ("it's" → "It's", not "It'S").
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let inner = matches!(c, '\'' | '’') && i > 0 && chars[i - 1].is_alphabetic() && chars.get(i + 1).is_some_and(|n| n.is_alphabetic());
        if inner {
            out.push(c);
            continue;
        }
        if is_combining(c) {
            // The mark of the letter before it (decomposed text): still the same word.
            out.push(c);
            continue;
        }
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

/// Each Vietnamese word of `s` with its tone where the chosen style puts it: modern "hoà, thuý,
/// khoẻ", classic "hòa, thúy, khỏe". Only the place of the tone moves; a word that is not a
/// Vietnamese syllable (English, a typo, two tones) stays as it is.
pub fn retone(s: &str, modern: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    for c in s.chars() {
        if c.is_alphabetic() {
            word.push(c);
            continue;
        }
        out.push_str(&retone_word(&word, modern));
        word.clear();
        out.push(c);
    }
    out.push_str(&retone_word(&word, modern));
    out
}

fn retone_word(word: &str, modern: bool) -> String {
    let mut w = Word::default();
    // The word with its tone taken off, as written.
    let mut bare = String::with_capacity(word.len());
    for c in word.chars() {
        let up = c.is_uppercase();
        let (b, m, t) = match split_letter(c) {
            Some(x) => x,
            None if c.is_ascii_alphabetic() => (c.to_ascii_lowercase(), Mark::None, 0),
            None => return word.to_string(),
        };
        if t > 0 {
            if w.tone > 0 {
                return word.to_string();
            }
            w.tone = t;
        }
        let l = L { c: b, up, m, w: false };
        let plain = base(&l);
        if up {
            bare.extend(plain.to_uppercase());
        } else {
            bare.push(plain);
        }
        w.ls.push(l);
    }
    if w.tone == 0 || !check(&w.plain(), w.tone, true, true) {
        return word.to_string();
    }
    let tone = w.tone;
    w.tone = 0;
    // Only the tone may move: a word the engine would write with other letters stays.
    if w.text(modern) != bare {
        return word.to_string();
    }
    w.tone = tone;
    w.text(modern)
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
            ("aanh", "aanh"),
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
    fn run(keys: &str, o: &Opts) -> String {
        render(&keys.chars().collect::<Vec<_>>(), o)
    }

    /// The keys that type one syllable, in the orders people use:
    /// a) each mark right after its letter, the tone last ("dduwowcj");
    /// b) the same with the tone before the final consonant ("dduwowjc");
    /// c) the marks then the tone at the end of the word ("dduocwj");
    /// d) the tone then the marks at the end ("dduocjw").
    fn orders(syl: &str, m: Method) -> Vec<String> {
        let mut tone = 0u8;
        // (plain letter, mark key)
        let mut ps: Vec<(char, Option<char>)> = vec![];
        for c in syl.chars() {
            let mut v = c;
            'find: for cand in ['a', 'ă', 'â', 'e', 'ê', 'i', 'o', 'ô', 'ơ', 'u', 'ư', 'y'] {
                for t in 1..=5u8 {
                    if toned(cand, t) == c {
                        v = cand;
                        tone = t;
                        break 'find;
                    }
                }
            }
            let (b, k) = match (v, m) {
                ('â', Method::Telex) => ('a', Some('a')),
                ('ê', Method::Telex) => ('e', Some('e')),
                ('ô', Method::Telex) => ('o', Some('o')),
                ('ă', Method::Telex) => ('a', Some('w')),
                ('ơ', Method::Telex) => ('o', Some('w')),
                ('ư', Method::Telex) => ('u', Some('w')),
                ('đ', Method::Telex) => ('d', Some('d')),
                ('â', Method::Vni) => ('a', Some('6')),
                ('ê', Method::Vni) => ('e', Some('6')),
                ('ô', Method::Vni) => ('o', Some('6')),
                ('ă', Method::Vni) => ('a', Some('8')),
                ('ơ', Method::Vni) => ('o', Some('7')),
                ('ư', Method::Vni) => ('u', Some('7')),
                ('đ', Method::Vni) => ('d', Some('9')),
                (other, _) => (other, None),
            };
            ps.push((b, k));
        }
        let tk: Option<char> = (tone > 0).then(|| match m {
            Method::Telex => ['s', 'f', 'r', 'x', 'j'][tone as usize - 1],
            Method::Vni => (b'0' + tone) as char,
        });
        let last_vowel = ps.iter().rposition(|p| is_vowel(p.0)).unwrap_or(0);
        let (mut a, mut b, mut c, mut d) = (String::new(), String::new(), String::new(), String::new());
        let mut late: Vec<char> = vec![];
        for (i, (l, k)) in ps.iter().enumerate() {
            a.push(*l);
            b.push(*l);
            c.push(*l);
            if let Some(k) = k {
                a.push(*k);
                b.push(*k);
                if *l == 'd' {
                    c.push(*k);
                } else if !late.contains(k) {
                    late.push(*k);
                }
            }
            if i == last_vowel {
                b.extend(tk);
            }
        }
        a.extend(tk);
        d.push_str(&c);
        c.extend(late.iter());
        c.extend(tk);
        d.extend(tk);
        d.extend(late.iter());
        let stop = matches!(ps.last().map(|p| p.0), Some('c' | 'p' | 't' | 'h'));
        let hat = late.iter().any(|k| matches!(k, 'a' | 'e' | 'o'));
        let mut out = vec![a, b, d];
        // Telex: a hat typed after a stop ending needs the tone first ("vietje"); "viete" alone
        // is left as typed so that "data" stays English.
        if !(m == Method::Telex && stop && hat) {
            out.push(c);
        }
        out.dedup();
        out
    }

    /// Real syllables for every rhyme family, tones written the modern way.
    const SYLLABLES: &str = "
        a á à ả ã ạ ba cá gà mả ngã lạ ác bạc sách gạch hai mái lại tám làm bạn màn ngang sáng hàng anh nhanh mạnh bánh cao sáo bảo tháp đạp bát mạt sau màu máy ngày tay
        ắt bắc mặc năm nằm ăn bắn năng nặng bắp gặp mặt cắt tấc bậc tâm cấm sân gần lâng tầng cấp tập đất mật đâu cầu nấu cây mấy đầy
        e mẹ bé séc em kém đen xẻng kẹp đẹp béo mèo hét về lễ ếch lệch đêm mềm bên đến lên bệnh kênh bếp nếp hết tết mệt kêu nếu
        đi kí lì ỉ mĩ thị bia mía kịch thích tìm kim tin nhìn tinh mình kịp nhịp ít thịt dịu chịu việc tiệc kiếm tiêm tiền biển điện tiếng miệng tiếp hiệp viết biết việt nhiều chiều hiểu
        có nhỏ lọ học móc nói hỏi xóm con tròn trong sóng họp góp ngọt hoa hoà toả khoác hoạch ngoài loại xoài ngoạm toán hoàn hoàng loãng hoành doanh ngoáo thoát hoạt xoay ngoáy hoặc ngoắc xoăn hoẵng thoắt khoẻ hoè khoen ngoẹo khoét loẹt
        cô số độc tốc tôi mỗi hôm tôm bốn tôn không sông hộp tốt một mơ chờ sở mới lời cơm sớm lớn hơn lớp hợp ớt vợt
        cũ thu lụa của múa chúc lục núi vui chùm cụm bún chung cùng úp chụp út phút tuy thuý huỷ luỹ khuya huỵch tuyn huynh tuýp huýt suýt khuỷu chuyện tuyên thuyền nguyễn tuyết nguyệt
        tuần luân xuất luật khuâng khuấy thuế huệ khuếch huênh thuở huơ thuộc cuộc cuối tuổi buồm muốn buôn chuông uống chuột buốt
        tư thứ chữ mưa cửa đứa mực sức gửi ngửi hừm hưng đừng đứt mứt lưu hưu cứu được nước người mười gươm bướm vườn lượn trường thương hướng cướp mượt lướt rượu hươu bươu
        y ý kỹ mỹ yếm yên yến yểng yết yêu yếu
        quá quả quà quý quỳ quỹ quýt quỳnh quyển quyết quốc quên quét quen quê quơ quở quẹo quào quạu quay quân quầng quất quây quăn quắt quăng quang quanh quan quai quách que
        gì gỉ già giá giữ giếng giêng giết giờ giỏi giống giường giàu giấy giặt giáo giải giữa giúp giục giùm gìn giễu
        nghe nghĩ nghề nghiêng nghiệp nghỉ ghế ghi ghét ghềnh kẻ kiểu khó nhớ phở thở trả chả đỏ đã đường vẫn những đặc chẳng nhất rằng pin xanh rừng sẽ vậy
    ";

    #[test]
    fn round_trip_syllables() {
        let mut bad = vec![];
        let mut n = 0;
        for syl in SYLLABLES.split_whitespace() {
            n += 1;
            for m in [Method::Telex, Method::Vni] {
                let o = Opts { method: m, ..Default::default() };
                for keys in orders(syl, m) {
                    let got = run(&keys, &o);
                    if got != syl {
                        bad.push(format!("{m:?} {keys} -> {got} (want {syl})"));
                    }
                    // The Typer puts the same word on screen, key by key.
                    let mut s = Screen::new(o);
                    if s.keys(&keys) != syl {
                        bad.push(format!("{m:?} typer {keys} -> {} (want {syl})", s.text));
                    }
                }
            }
        }
        assert!(n >= 400, "only {n} syllables");
        assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn orders_helper() {
        assert_eq!(orders("được", Method::Telex), ["dduwowcj", "dduwowjc", "dduocjw", "dduocwj"]);
        assert_eq!(orders("việt", Method::Telex), ["vieetj", "vieejt", "vietje"]);
        assert_eq!(orders("người", Method::Telex), ["nguwowif", "nguoifw", "nguoiwf"]);
        assert_eq!(orders("trường", Method::Vni), ["tru7o7ng2", "tru7o72ng", "truong27", "truong72"]);
    }

    #[test]
    fn tone_place_modern_and_classic() {
        let modern = Opts::default();
        let classic = Opts { modern: false, ..Default::default() };
        for (k, m, c) in [
            ("hoaf", "hoà", "hòa"),
            ("thuys", "thuý", "thúy"),
            ("khoer", "khoẻ", "khỏe"),
            ("toar", "toả", "tỏa"),
            ("huyr", "huỷ", "hủy"),
            ("hoef", "hoè", "hòe"),
            // With a final consonant, or with ê/â/ơ, both styles agree.
            ("hoafn", "hoàn", "hoàn"),
            ("thuyeenf", "thuyền", "thuyền"),
            ("khoets", "khoét", "khoét"),
            ("thuees", "thuế", "thuế"),
            ("muaf", "mùa", "mùa"),
            ("miaf", "mìa", "mìa"),
            ("ngoaif", "ngoài", "ngoài"),
            // "gi" and "qu": the i and the u belong to the consonant.
            ("gif", "gì", "gì"),
            ("giaf", "già", "già"),
            ("giuwx", "giữ", "giữ"),
            ("gieengs", "giếng", "giếng"),
            ("quas", "quá", "quá"),
            ("quar", "quả", "quả"),
            ("quyeenr", "quyển", "quyển"),
            ("quoocs", "quốc", "quốc"),
            ("quys", "quý", "quý"),
            ("quyr", "quỷ", "quỷ"),
        ] {
            assert_eq!(run(k, &modern), m, "modern {k}");
            assert_eq!(run(k, &classic), c, "classic {k}");
        }
        let v = Opts { method: Method::Vni, ..classic };
        assert_eq!(run("hoa2", &v), "hòa");
        assert_eq!(run("thuy1", &v), "thúy");
        assert_eq!(run("qua1", &v), "quá");
    }

    #[test]
    fn upper_case() {
        for (k, want) in [
            ("Vieejt", "Việt"),
            ("VIEEJT", "VIỆT"),
            ("DDaay", "Đây"),
            ("DDAAY", "ĐÂY"),
            ("As", "Á"),
            ("AS", "Á"),
            ("aS", "á"),
            ("Uwowcs", "Ước"),
            ("OOng", "Ông"),
            ("Ys", "Ý"),
            ("W", "Ư"),
            ("Tw", "Tư"),
            ("NGUWOWIF", "NGƯỜI"),
            ("HOAF", "HOÀ"),
            ("Dduwowngf", "Đường"),
            ("dD", "đ"),
            ("Dd", "Đ"),
            ("THUOWR", "THUỞ"),
            ("Google", "Google"),
            ("ISSUE", "ISSUE"),
        ] {
            assert_eq!(t(k), want, "keys {k}");
        }
        assert_eq!(vni("Vie65t"), "Việt");
        assert_eq!(vni("D9A6Y"), "ĐÂY");
        assert_eq!(vni("A1"), "Á");
    }

    #[test]
    fn undo_by_typing_twice() {
        for (k, want) in [
            ("ass", "as"),
            ("aaa", "aa"),
            ("ddd", "dd"),
            ("aww", "aw"),
            ("eee", "ee"),
            ("uww", "uw"),
            ("oww", "ow"),
            ("ooo", "oo"),
            ("ww", "w"),
            ("aff", "af"),
            ("arr", "ar"),
            ("axx", "ax"),
            ("ajj", "aj"),
            ("uoww", "uow"),
            // The same key once more is a plain letter: this is how "pass" and "off" are typed.
            ("asss", "ass"),
            ("assss", "asss"),
            ("passs", "pass"),
            ("offf", "off"),
            ("aaaa", "aaa"),
            ("eeee", "eee"),
            ("dddd", "ddd"),
            ("awww", "aww"),
            // Other letters after an undo are plain too.
            ("ddda", "dda"),
            ("dddaa", "ddaa"),
            ("neeed", "need"),
            ("awwful", "awful"),
            ("xooong", "xoong"),
            ("seee", "see"),
            ("boook", "book"),
            // Not undos: the word goes on.
            ("ddaa", "đâ"),
            ("ddaay", "đây"),
            ("aas", "ấ"),
            // z takes the tone off.
            ("asz", "a"),
            ("hoafz", "hoa"),
            ("vieejtz", "viêt"),
            // A different tone replaces the old one.
            ("asf", "à"),
            ("vieetjs", "viết"),
        ] {
            assert_eq!(t(k), want, "keys {k}");
        }
        for (k, want) in [("a11", "a1"), ("a66", "a6"), ("d99", "d9"), ("a88", "a8"), ("u77", "u7"), ("a111", "a11"), ("d999", "d99"), ("d99a", "d9a"), ("a10", "a"), ("a12", "à"), ("o66", "o6"), ("e66", "e6"), ("o77", "o7")] {
            assert_eq!(vni(k), want, "vni keys {k}");
        }
    }

    #[test]
    fn english_stays_as_typed() {
        let words = "
            class windows issue user error express access offset process follow password terraform docker redis server select insert cluster release buffer
            the and for you with that have from they will would their what about which when make like time just know take people into year your good some could them other than then
            look only come over think also back after work first well way even new want because any give day are were not but all get got can may should where why who many much few each every both
            between through during before under again further once file name type value code map key set string int float bool null true false return function const let import export async await try catch throw
            result option config client request response header body query path route index table column field record admin login logout token session cache worker job task event message log debug info warn trace check build run start stop deploy
            kafka linux github commit push pull merge branch review fix bug feature version update install remove delete create read write open close save load print format parse json yaml html css python java script node react api http https url port
            database sql mysql postgres email phone address city street office meeting project report budget plan team member manager staff offer stuff app add zoo book food need feel week free three screen green cool tool pool school
            uses cases bases users errors issues classes passes address success session message offline suffix prefix syntax matrix array assert struct static public private proxy www wifi view review world word window while white write
            email image small still style title total track train under until using valid video visit voice watch water where width yield youth zero zone
        ";
        let mut bad = vec![];
        let mut n = 0;
        for w in words.split_whitespace() {
            n += 1;
            let mut s = Screen::new(Opts::default());
            if s.keys(w) != w {
                bad.push(format!("{w} -> {}", s.text));
            }
            // The same word with a capital, and in VNI (where letters are never marks).
            let cap = title_case(w);
            if t(&cap) != cap {
                bad.push(format!("{cap} -> {}", t(&cap)));
            }
            if vni(w) != w {
                bad.push(format!("vni {w} -> {}", vni(w)));
            }
        }
        assert!(n >= 250, "only {n} words");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// English words whose Telex keys spell a possible Vietnamese syllable do convert, as in
    /// every Telex keyboard; typing the tone key twice gives the English word ("iss" → "is").
    /// A doubled s/f/r/x/j that ends such a word is read as that undo: "pass" → "pas", and one
    /// more key gives "pass".
    #[test]
    fn english_that_is_vietnamese_in_telex() {
        for (k, want) in [
            ("how", "hơ"),
            ("as", "á"),
            ("is", "í"),
            ("us", "ú"),
            ("has", "há"),
            ("was", "ứa"),
            ("or", "ỏ"),
            ("if", "ì"),
            ("of", "ò"),
            ("this", "thí"),
            ("its", "ít"),
            ("test", "tét"),
            ("list", "lít"),
            ("most", "mót"),
            ("must", "mút"),
            ("host", "hót"),
            ("rust", "rút"),
            ("did", "đi"),
            ("var", "vả"),
            ("row", "rơ"),
            ("now", "nơ"),
            ("two", "tưo"),
            ("see", "sê"),
            ("too", "tô"),
            ("been", "bên"),
            ("soon", "sôn"),
            ("moon", "môn"),
            ("room", "rôm"),
            ("keep", "kêp"),
            ("tree", "trê"),
            ("door", "dổ"),
            ("here", "hể"),
            ("there", "thể"),
            ("these", "thế"),
            ("more", "moẻ"),
            ("does", "doé"),
            ("mongo", "mông"),
            ("queue", "quêu"),
            ("nginx", "ngĩn"),
            ("trust", "trút"),
            ("wrong", "ưởng"),
            ("pass", "pas"),
            ("less", "les"),
            ("miss", "mis"),
            ("boss", "bos"),
            ("loss", "los"),
            ("diff", "dif"),
            ("off", "of"),
        ] {
            assert_eq!(t(k), want, "keys {k}");
        }
        // The way out, for each kind.
        for (k, want) in [("iss", "is"), ("hass", "has"), ("orr", "or"), ("thiss", "this"), ("passs", "pass"), ("lesss", "less"), ("difff", "diff"), ("seee", "see"), ("tooo", "too"), ("howw", "how"), ("testt", "testt")] {
            assert_eq!(t(k), want, "keys {k}");
        }
    }

    #[test]
    fn uo_with_horn() {
        for (k, want) in [
            // "ươ" at the end of a word after a consonant is written "uơ".
            ("thuowr", "thuở"),
            ("thuwowr", "thuở"),
            ("huow", "huơ"),
            ("quow", "quơ"),
            ("uow", "ươ"),
            // One more letter brings the horn on the u back.
            ("dduwowcj", "được"),
            ("nguwowif", "người"),
            ("muwowjn", "mượn"),
            ("thuowng", "thương"),
            ("ruwowuj", "rượu"),
            ("huwowu", "hươu"),
            // "uwo" is enough when a letter follows.
            ("dduwocj", "được"),
            ("nuwocs", "nước"),
            ("nguwoif", "người"),
            ("truwongf", "trường"),
            ("ruwouj", "rượu"),
            // One w marks the right vowel.
            ("muaw", "mưa"),
            ("luuw", "lưu"),
            ("cuuws", "cứu"),
            ("guiwr", "gửi"),
            ("hoawcj", "hoặc"),
            ("quawn", "quăn"),
        ] {
            assert_eq!(t(k), want, "keys {k}");
        }
        assert_eq!(vni("thuo73"), "thuở");
        assert_eq!(vni("d9u7oc5"), "được");
        assert_eq!(vni("mua7"), "mưa");
        assert_eq!(vni("luu7"), "lưu");
        // Typed key by key the screen follows: "muợ" becomes "mượn".
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("muwowj"), "muợ");
        assert_eq!(s.keys("n"), "mượn");
        assert_eq!(s.keys("<"), "mượ");
        assert_eq!(s.keys("n"), "mượn");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("thuwowng<<"), "thươ");
        assert_eq!(s.keys("r"), "thuở");
    }

    #[test]
    fn spell_check() {
        // Rhymes that do not exist are not Vietnamese.
        for k in ["win", "wit", "yes", "ties", "qus", "data", "kem5"] {
            assert_eq!(t(k), k, "keys {k}");
        }
        // c, ch, p, t take sắc and nặng only.
        for (k, want) in [("cacs", "các"), ("cacj", "cạc"), ("cacf", "cacf"), ("sachr", "sachr"), ("hopx", "hopx"), ("matf", "matf"), ("mats", "mát")] {
            assert_eq!(t(k), want, "keys {k}");
        }
        // Without the check every key is applied.
        let o = Opts { spell: false, ..Default::default() };
        assert_eq!(run("cacf", &o), "càc");
        assert_eq!(run("class", &o), "clas");
        assert_eq!(run("yes", &o), "ýe");
    }

    /// A small generator (LCG): the same sequences on every run.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    #[test]
    fn random_keys_and_backspaces() {
        for (m, alphabet) in [(Method::Telex, "adeouwsfrxjzngtchiy<<<"), (Method::Vni, "adeoungtchiy0123456789<<<")] {
            let abc: Vec<char> = alphabet.chars().collect();
            let mut rng = Lcg(20240607);
            for round in 0..4000 {
                let o = Opts { method: m, modern: round % 2 == 0, spell: round % 5 != 0, auto_cap: false, restore: true };
                let mut ty = Typer::default();
                let mut screen = String::new();
                let mut typed = String::new();
                let mut plain = true;
                for _ in 0..1 + rng.next(14) {
                    let mut k = abc[rng.next(abc.len())];
                    if rng.next(7) == 0 {
                        k = k.to_ascii_uppercase();
                    }
                    typed.push(k);
                    if k == '<' {
                        plain = false;
                        screen.pop();
                        ty.backspace(&o);
                    } else {
                        match ty.key(k, &o) {
                            None => screen.push(k),
                            Some(e) => {
                                assert!(e.back <= screen.chars().count(), "{m:?} {typed}: deletes more than the word");
                                for _ in 0..e.back {
                                    screen.pop();
                                }
                                screen.push_str(&e.text);
                            }
                        }
                    }
                    assert_eq!(ty.shown(), screen, "{m:?} keys {typed}");
                    // Without a Backspace the screen is the word built from all the keys.
                    if plain {
                        assert_eq!(screen, run(&typed, &o), "{m:?} keys {typed}");
                    }
                }
            }
        }
    }

    #[test]
    fn random_words_survive_backspace() {
        // Delete the end of a real word and type it again: the same word comes back.
        let syls: Vec<&str> = SYLLABLES.split_whitespace().collect();
        let mut rng = Lcg(7);
        for m in [Method::Telex, Method::Vni] {
            let o = Opts { method: m, ..Default::default() };
            for syl in &syls {
                let keys = &orders(syl, m)[0];
                let n = syl.chars().count();
                let cut = 1 + rng.next(n);
                let mut s = Screen::new(o);
                s.keys(keys);
                s.keys(&"<".repeat(cut));
                let left: String = syl.chars().take(n - cut).collect();
                assert_eq!(s.text, left, "{syl} minus {cut}");
                // Plain letters and one tone finish it again.
                let rest: String = syl.chars().skip(n - cut).collect();
                let again = keys_for(&rest, m);
                let again: String = again.iter().collect();
                s.keys(&again);
                assert_eq!(s.ty.shown(), s.text, "{syl}");
            }
        }
    }

    #[test]
    fn long_words_freeze() {
        // Past 24 keys the letters go through as typed and the screen stays whole.
        let mut s = Screen::new(Opts::default());
        let long = "nghieengnghieengnghieengaasaas";
        s.keys(long);
        assert_eq!(s.text, long);
        assert_eq!(s.ty.shown(), s.text);
        s.keys("<<<as");
        assert_eq!(s.text, "nghieengnghieengnghieengaasas");
        assert_eq!(s.ty.shown(), s.text);
        // A new word works again.
        s.ty.reset();
        s.text.clear();
        assert_eq!(s.keys("vieejt"), "việt");
        // 40 keys of marks and undos.
        let mut s = Screen::new(Opts::default());
        s.keys(&"aw".repeat(20));
        assert_eq!(s.ty.shown(), s.text);
        let mut s = Screen::new(Opts { method: Method::Vni, ..Default::default() });
        s.keys(&"a1".repeat(20));
        assert_eq!(s.ty.shown(), s.text);
    }

    fn abbrevs() -> Vec<(String, String)> {
        vec![("vn".into(), "Việt Nam".into()), ("ko".into(), "không".into()), ("".into(), "trống".into()), ("HN".into(), "Hà Nội".into())]
    }

    #[test]
    fn abbreviations_follow_the_case_typed() {
        let l = abbrevs();
        assert_eq!(expand_abbrev("vn", &l, false).as_deref(), Some("Việt Nam"));
        assert_eq!(expand_abbrev("Vn", &l, false), None);
        assert_eq!(expand_abbrev("Vn", &l, true).as_deref(), Some("Việt Nam"));
        assert_eq!(expand_abbrev("VN", &l, true).as_deref(), Some("VIỆT NAM"));
        assert_eq!(expand_abbrev("Ko", &l, true).as_deref(), Some("Không"));
        assert_eq!(expand_abbrev("KO", &l, true).as_deref(), Some("KHÔNG"));
        // Mixed case, an unknown word, an empty word and an empty key are not abbreviations.
        assert_eq!(expand_abbrev("vN", &l, true), None);
        assert_eq!(expand_abbrev("xyz", &l, true), None);
        assert_eq!(expand_abbrev("", &l, true), None);
        // A key stored in capitals matches exactly only.
        assert_eq!(expand_abbrev("HN", &l, true).as_deref(), Some("Hà Nội"));
        assert_eq!(expand_abbrev("hn", &l, true), None);
    }

    #[test]
    fn simulation_types_like_the_hook() {
        let o = Opts::default();
        let l = abbrevs();
        let ex = |w: &str| expand_abbrev(w, &l, true);
        assert_eq!(simulate("Vieejt Nam ddepj quas!", &o, ex), "Việt Nam đẹp quá!");
        // Abbreviations expand when the word ends, not while it is typed, nor glued to a dot.
        assert_eq!(simulate("toi o vn ", &o, ex), "toi o Việt Nam ");
        assert_eq!(simulate("Vn, VN.", &o, ex), "Việt Nam, VIỆT NAM.");
        assert_eq!(simulate("vn", &o, ex), "vn");
        assert_eq!(simulate("hasaki.vn ", &o, ex), "hasaki.vn ");
        assert_eq!(simulate("a@vn ", &o, ex), "a@vn ");
        // English stays English, digits end a word in Telex.
        assert_eq!(simulate("class windows 2024", &o, |_| None), "class windows 2024");
        assert_eq!(simulate("as1", &o, |_| None), "á1");
        // VNI: the digits are marks.
        let v = Opts { method: Method::Vni, ..Default::default() };
        assert_eq!(simulate("Vie65t Nam d9e5p qua1!", &v, |_| None), "Việt Nam đẹp quá!");
        // Text that is not keys (already Vietnamese, other scripts) goes through.
        assert_eq!(simulate("đã có dấu", &o, |_| None), "đã có dấu");
        assert_eq!(simulate("", &o, |_| None), "");
    }

    #[test]
    fn viqr_both_ways() {
        for (u, q) in [
            ("Việt Nam", "Vie^.t Nam"),
            ("Đường", "DDu+o+`ng"),
            ("người ơi", "ngu+o+`i o+i"),
            ("Xin chào.", "Xin cha`o."),
            ("Ai đó?", "Ai ddo'?"),
            ("hoà bình", "hoa` bi`nh"),
            ("ăn", "a(n"),
            ("quả", "qua?"),
            ("mỹ", "my~"),
        ] {
            assert_eq!(to_viqr(u), q, "to {u}");
            assert_eq!(from_viqr(q), u, "from {q}");
        }
        // A mark that is only punctuation is kept with a backslash.
        assert_eq!(to_viqr("Ba."), "Ba\\.");
        assert_eq!(from_viqr("Ba\\."), "Ba.");
        assert_eq!(from_viqr("Ba."), "Bạ");
        assert_eq!(to_viqr("C++ u+1"), "C++ u\\+1");
        assert_eq!(to_viqr("dd"), "d\\d");
        assert_eq!(from_viqr("address"), "address");
        assert_eq!(from_viqr("C:\\path"), "C:\\path");
    }

    #[test]
    fn viqr_round_trip_of_every_syllable() {
        let mut bad = vec![];
        for syl in SYLLABLES.split_whitespace() {
            for w in [syl.to_string(), title_case(syl), syl.to_uppercase()] {
                for s in [w.clone(), format!("{w}."), format!("({w}?)"), format!("{w}\\'x")] {
                    let back = from_viqr(&to_viqr(&s));
                    if back != s {
                        bad.push(format!("{s} -> {} -> {back}", to_viqr(&s)));
                    }
                }
            }
        }
        for s in ["a^ b( c+ d' e` f? g~ h.", "100% ok? yes. no!", "dd dd. add", "\\\\ \\. \\x"] {
            assert_eq!(from_viqr(&to_viqr(s)), s, "{s}");
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn viqr_keeps_what_it_cannot_write() {
        // đ inside a word, a second tone in one word, letters of other alphabets and a backslash
        // before đ: the text comes back as it was.
        for s in ["ZOĐ", "ađb", "ạạ", "Hóá.", "İstanbul", "a\\đi", "\\Đà", "ñá.", "áñ."] {
            assert_eq!(from_viqr(&to_viqr(s)), s, "{s}");
        }
        assert_eq!(to_viqr("ađ"), "ađ");
        assert_eq!(to_viqr("đi ađ"), "ddi ađ");
        assert_eq!(to_viqr("a\\đ"), "a\\\\dd");
        assert_eq!(to_viqr("ạạ"), "a.ạ");
        // Turkish İ is not an I with a mark: it is kept, also before a combining mark.
        assert_eq!(to_viqr("İ"), "İ");
        assert_eq!(compose("İ\u{301}"), "İ\u{301}");
        assert_eq!(retone("İá", true), "İá");
    }

    #[test]
    fn backspace_more_cases() {
        // Backspace on an empty word, and more of them than letters.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("<<as<<<"), "");
        assert_eq!(s.keys("vieejt"), "việt");
        // After an undo.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("ass<"), "a");
        assert_eq!(s.keys("s"), "á");
        // An English word that was given back, edited, then finished.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("issue<<"), "iss");
        assert_eq!(s.keys("ue"), "issue");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("windows<<<"), "wind");
        assert_eq!(s.keys("ow"), "window");
        // Upper case survives.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("VIEEJT<"), "VIỆ");
        assert_eq!(s.keys("T"), "VIỆT");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("DDuwowngf<<<<"), "Đ");
        assert_eq!(s.keys("i"), "Đi");
    }

    /// Checks each (keys, want) pair with `o`, typed at once and key by key; lists every miss.
    fn all_typed(o: Opts, cases: &[(&str, &str)]) {
        let mut bad = vec![];
        for &(k, want) in cases {
            let got = run(k, &o);
            if got != want {
                bad.push(format!("{:?} {k} -> {got} (want {want})", o.method));
            }
            let mut s = Screen::new(o);
            if s.keys(k) != want {
                bad.push(format!("{:?} typer {k} -> {} (want {want})", o.method, s.text));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn gi_and_qu_clusters() {
        // The i of "gi" and the u of "qu" belong to the consonant: the tone goes on the vowel after.
        all_typed(
            Opts::default(),
            &[
                ("gias", "giá"),
                ("gir", "gỉ"),
                ("gieets", "giết"),
                ("giuwax", "giữa"),
                ("gioongs", "giống"),
                ("giuwowngf", "giường"),
                ("quaf", "quà"),
                ("quees", "quế"),
                ("quaanf", "quần"),
                ("quyts", "quýt"),
                ("quyeens", "quyến"),
                ("quoocs", "quốc"),
                ("Quys", "Quý"),
                ("QUYS", "QUÝ"),
            ],
        );
        let v = Opts { method: Method::Vni, ..Default::default() };
        all_typed(v, &[("gia1", "giá"), ("qua2", "quà"), ("quy1", "quý"), ("giu7o72ng", "giường")]);
        // Classic tone place does not move the tone onto the i or the u either.
        let classic = Opts { modern: false, ..Default::default() };
        all_typed(classic, &[("gias", "giá"), ("quas", "quá"), ("quys", "quý")]);
    }

    #[test]
    fn uo_with_and_without_the_second_horn() {
        all_typed(
            Opts::default(),
            &[
                // "ươ" on its own and inside a word.
                ("uow", "ươ"),
                ("uwow", "ươ"),
                ("ruwowuj", "rượu"),
                ("twowis", "tưới"),
                ("huwowngs", "hướng"),
                // "uơ" at the end of a word after a consonant.
                ("huow", "huơ"),
                ("quow", "quơ"),
                ("quowr", "quở"),
                ("khuowr", "khuở"),
                ("thuow", "thuơ"),
            ],
        );
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("u7o7", "ươ"), ("thuo73", "thuở"), ("d9u7o7c5", "được")]);
    }

    #[test]
    fn marks_typed_twice() {
        all_typed(
            Opts::default(),
            &[
                ("ass", "as"),
                ("aff", "af"),
                ("ddd", "dd"),
                ("ooo", "oo"),
                ("tooiss", "tôis"),
                // The tone key twice after a whole word: the tone comes off, one key stays.
                ("dduowcjj", "đươcj"),
            ],
        );
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("a11", "a1"), ("a66", "a6"), ("d99", "d9")]);
    }

    #[test]
    fn capitals_in_the_middle_of_a_word() {
        // Each letter keeps the case it was typed in; marks and tones follow their letter.
        all_typed(
            Opts::default(),
            &[("ViEEJT", "ViỆT"), ("vIEEJT", "vIỆT"), ("TieEngs", "Tiếng"), ("hOAF", "hOÀ"), ("nGUWOWIF", "nGƯỜI"), ("DDuWOwngf", "ĐưỜng")],
        );
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("vIE65T", "vIỆT")]);
    }

    #[test]
    fn w_at_the_start_of_a_word_is_u_with_horn() {
        all_typed(
            Opts::default(),
            &[
                ("w", "ư"),
                ("W", "Ư"),
                ("ws", "ứ"),
                ("wf", "ừ"),
                ("wj", "ự"),
                ("wa", "ưa"),
                ("wu", "ưu"),
                ("wng", "ưng"),
                ("wngs", "ứng"),
                ("wow", "ươ"),
                ("wowngf", "ường"),
                ("Wowcs", "Ước"),
                // Typed twice it is w; three times stays as typed.
                ("ww", "w"),
                ("www", "www"),
            ],
        );
    }

    #[test]
    fn sentences_start_with_a_capital_when_asked() {
        use Sentence::*;
        assert_eq!(next_sentence(Mid, '.'), Stop);
        assert_eq!(next_sentence(Stop, ' '), Start);
        assert_eq!(next_sentence(Stop, '"'), Stop);
        assert_eq!(next_sentence(Stop, 'v'), Mid);
        assert_eq!(next_sentence(Mid, ' '), Mid);
        assert_eq!(next_sentence(Start, ' '), Start);
        assert_eq!(next_sentence(Mid, '\n'), Start);
        assert_eq!(capitalize_first("việt nam"), "Việt nam");
        assert_eq!(capitalize_first(""), "");
        let on = Opts { auto_cap: true, ..Default::default() };
        let none = |_: &str| None;
        assert_eq!(simulate("xin chaof. ddaay laf vieejt nam! ok? vaang", &on, none), "Xin chào. Đây là việt nam! Ok? Vâng");
        // Not after a dot inside a word or a number, nor in the middle of a sentence.
        assert_eq!(simulate("web hasaki.vn la 3.5 diem", &on, none), "Web hasaki.vn la 3.5 diem");
        // A new line starts a sentence; a word typed in capitals stays so.
        assert_eq!(simulate("a\nb. VN", &on, none), "A\nB. VN");
        // VNI and a w that is ư.
        let vni = Opts { method: Method::Vni, ..on };
        assert_eq!(simulate("d9i. vie65t", &vni, none), "Đi. Việt");
        assert_eq!(simulate("wowcs", &on, none), "Ước");
        // Off by default.
        assert_eq!(simulate("xin. chao", &Opts::default(), none), "xin. chao");
        // An abbreviation at the start of a sentence expands with a capital.
        let l = abbrevs();
        assert_eq!(simulate("vn. ko ", &on, |w| expand_abbrev(w, &l, false)), "Việt Nam. Không ");
        assert_eq!(expand_word("Xyz", true, |w| expand_abbrev(w, &l, false)), None);
        assert_eq!(expand_word("Vn", false, |w| expand_abbrev(w, &l, false)), None);
    }

    #[test]
    fn w_typed_twice_keeps_the_capital() {
        assert_eq!(t("Ww"), "W");
        assert_eq!(t("WW"), "W");
        assert_eq!(t("ww"), "w");
        assert_eq!(t("Www"), "Www");
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("Wwindows"), "Windows");
    }

    #[test]
    fn a_digit_does_not_expand_an_abbreviation() {
        let l = abbrevs();
        let ex = |w: &str| expand_abbrev(w, &l, true);
        let o = Opts::default();
        assert_eq!(simulate("ko1 vn2024 ", &o, ex), "ko1 vn2024 ");
        assert_eq!(simulate("ko vn, ", &o, ex), "không Việt Nam, ");
    }

    #[test]
    fn decomposed_text_is_composed_and_back() {
        // NFD as macOS writes it: base letter, then marks by combining class.
        let nfd = "Vie\u{323}\u{302}t Nam đe\u{323}p qua\u{301}, ngu\u{31b}o\u{31b}\u{300}i ăn: a\u{306}\u{301}c";
        assert_eq!(compose(nfd), "Việt Nam đẹp quá, người ăn: ắc");
        assert_eq!(decompose("Việt Nam đẹp quá, người ăn: ắc"), nfd.replace("ăn", "a\u{306}n"));
        // Marks in the other order, on a half-built letter, and the old tone forms.
        assert_eq!(compose("e\u{302}\u{323}"), "ệ");
        assert_eq!(compose("ê\u{301}"), "ế");
        assert_eq!(compose("A\u{341}"), "Á");
        assert_eq!(compose("Ư\u{323}"), "Ự");
        // Marks that are not Vietnamese stay as they are.
        assert_eq!(compose("i\u{302}"), "i\u{302}");
        assert_eq!(compose("n\u{303}"), "n\u{303}");
        assert_eq!(compose("á\u{301}"), "á\u{301}");
        assert_eq!(compose("\u{301}x"), "\u{301}x");
        assert_eq!(decompose("abc đ"), "abc đ");
        // Every syllable goes there and back.
        for syl in SYLLABLES.split_whitespace() {
            assert_eq!(compose(&decompose(syl)), syl, "{syl}");
            let up = syl.to_uppercase();
            assert_eq!(compose(&decompose(&up)), up, "{up}");
        }
        assert_eq!(strip_marks(nfd), "Viet Nam dep qua, nguoi an: ac");
        assert_eq!(to_viqr("Vie\u{323}\u{302}t"), "Vie^.t");
    }

    fn restored(keys: &str, o: &Opts) -> Option<String> {
        restore_word(&keys.chars().collect::<Vec<_>>(), o)
    }

    #[test]
    fn real_words_are_never_restored() {
        // Every syllable, in every key order, capitalised and in capitals, both methods and both
        // tone styles: the word stays as Vietnamese when it ends.
        let mut bad = vec![];
        for syl in SYLLABLES.split_whitespace() {
            for m in [Method::Telex, Method::Vni] {
                for modern in [true, false] {
                    let o = Opts { method: m, modern, ..Default::default() };
                    for keys in orders(syl, m) {
                        for k in [keys.clone(), title_case(&keys), keys.to_uppercase()] {
                            if let Some(r) = restored(&k, &o) {
                                bad.push(format!("{m:?} {k} ({syl}) -> {r}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} restored:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn words_that_are_not_vietnamese_go_back_to_their_keys() {
        let o = Opts::default();
        for (k, shown) in [("keep", "kêp"), ("two", "tưo"), ("aw", "ă"), ("Keep", "Kêp"), ("TWO", "TƯO"), ("deep", "dêp"), ("vieet", "viêt"), ("tooc", "tôc")] {
            assert_eq!(t(k), shown, "shown for {k}");
            assert_eq!(restored(k, &o).as_deref(), Some(k), "restored {k}");
        }
        // Not restored: Vietnamese words, words shown as typed, undos made on purpose, and
        // consonants only ("100đ").
        for k in ["vieetj", "tooi", "class", "aaa", "ass", "pass", "iss", "dd", "DD", "ww", "w", "ow", "tw", "ddi", "nguwowif", "gi", "xin", "a"] {
            assert_eq!(restored(k, &o), None, "keys {k}");
        }
        // VNI too.
        let v = Opts { method: Method::Vni, ..Default::default() };
        assert_eq!(restored("a8", &v).as_deref(), Some("a8"));
        assert_eq!(restored("vie6t", &v).as_deref(), Some("vie6t"));
        assert_eq!(restored("vie6t5", &v), None);
        assert_eq!(restored("d9", &v), None);
        assert_eq!(restored("a11", &v), None);
        // Only with the spelling check and the option on.
        for o in [Opts { restore: false, ..Default::default() }, Opts { spell: false, ..Default::default() }] {
            assert_eq!(restored("keep", &o), None);
        }
    }

    #[test]
    fn the_typer_restores_when_the_word_ends() {
        let o = Opts::default();
        let mut s = Screen::new(o);
        assert_eq!(s.keys("keep"), "kêp");
        assert_eq!(s.ty.finish(&o), Some(Edit { back: 2, text: "eep".into() }));
        // A Vietnamese word, or nothing typed: nothing to do.
        let mut s = Screen::new(o);
        s.keys("vieejt");
        assert_eq!(s.ty.finish(&o), None);
        assert_eq!(Typer::default().finish(&o), None);
        // After a Backspace the keys are not the ones typed: left alone.
        let mut s = Screen::new(o);
        assert_eq!(s.keys("keep<p"), "kêp");
        assert_eq!(s.ty.finish(&o), None);
        // A word too long to be one goes through as typed already.
        let mut s = Screen::new(o);
        s.keys(&"keep".repeat(7));
        assert_eq!(s.ty.finish(&o), None);
        // A new word after reset is judged again.
        s.ty.reset();
        s.text.clear();
        s.keys("two");
        assert_eq!(s.ty.finish(&o), Some(Edit { back: 2, text: "wo".into() }));
    }

    #[test]
    fn the_simulation_restores_at_the_end_of_a_word() {
        let o = Opts::default();
        let none = |_: &str| None;
        assert_eq!(simulate("keep two vieejt, deep.", &o, none), "keep two việt, deep.");
        // The word still being typed is not restored yet, and a digit does not end it.
        assert_eq!(simulate("keep", &o, none), "kêp");
        assert_eq!(simulate("aw1 ", &o, none), "ă1 ");
        // "100dd" keeps its đ.
        assert_eq!(simulate("100dd ", &o, none), "100đ ");
        // An abbreviation wins over the restore.
        let l = vec![("kêp".to_string(), "kê phiếu".to_string())];
        assert_eq!(simulate("keep ", &o, |w| expand_abbrev(w, &l, false)), "kê phiếu ");
        // Off: the word stays as typed by the engine.
        assert_eq!(simulate("keep ", &Opts { restore: false, ..o }, none), "kêp ");
    }

    #[test]
    fn w_after_gi_is_u_with_horn() {
        all_typed(Opts::default(), &[("giw", "giư"), ("giwx", "giữ"), ("giwax", "giữa"), ("Giwx", "Giữ"), ("GIWX", "GIỮ"), ("giwowngf", "giường"), ("giwr", "giử"), ("giwf", "giừ")]);
        // Not after other vowels, and not after a gi that is already more than gi.
        all_typed(Opts::default(), &[("iw", "iw"), ("giaw", "giă"), ("gin", "gin")]);
    }

    #[test]
    fn title_case_keeps_apostrophes_inside_words() {
        assert_eq!(title_case("it's rock'n'roll"), "It's Rock'n'roll");
        assert_eq!(title_case("don’t stop"), "Don’t Stop");
        assert_eq!(title_case("'quoted' words"), "'Quoted' Words");
        assert_eq!(title_case("a ' b"), "A ' B");
        assert_eq!(title_case(""), "");
    }

    #[test]
    fn tone_moves_as_the_word_grows() {
        // The tone is typed early and moves to its place as letters come.
        all_typed(
            Opts::default(),
            &[
                ("hoaf", "hoà"),
                ("hoafn", "hoàn"),
                ("hoafng", "hoàng"),
                ("thuyf", "thuỳ"),
                ("tuas", "túa"),
                ("tuaasn", "tuấn"),
                ("thuyfnh", "thuỳnh"),
                ("mias", "mía"),
                ("ngoais", "ngoái"),
                ("khuyur", "khuỷu"),
                ("ngoeoj", "ngoẹo"),
            ],
        );
        let classic = Opts { modern: false, ..Default::default() };
        all_typed(classic, &[("hoaf", "hòa"), ("hoafn", "hoàn"), ("oaf", "òa"), ("uyr", "ủy"), ("Huyfnh", "Huỳnh"), ("Thuyr", "Thủy"), ("KHOER", "KHỎE")]);
        all_typed(Opts::default(), &[("oaf", "oà"), ("uyr", "uỷ"), ("OAF", "OÀ")]);
    }

    #[test]
    fn odd_keys_do_not_break_the_word() {
        let o = Opts::default();
        // Tone and mark keys with no vowel yet are letters.
        for (k, want) in [("s", "s"), ("f", "f"), ("j", "j"), ("z", "z"), ("dz", "dz"), ("ddz", "ddz"), ("x", "x"), ("tr", "tr")] {
            assert_eq!(t(k), want, "keys {k}");
        }
        // z with no tone does nothing but type itself.
        assert_eq!(t("az"), "az");
        // A tone, z, then the tone again: one tone.
        assert_eq!(t("aszs"), "á");
        // VNI: digits with no vowel, and 0 with no tone, are digits.
        for (k, want) in [("1", "1"), ("0", "0"), ("a0", "a0"), ("x1", "x1"), ("9", "9"), ("d9d9", "d9d9")] {
            assert_eq!(vni(k), want, "vni keys {k}");
        }
        // Long runs of the same key never panic and stay as typed past the undo.
        for k in ["ssssssss", "aaaaaaaa", "wwwwwwww", "dddddddd", "jjjjjjjj"] {
            let got = run(k, &o);
            assert!(got.chars().count() >= k.len() - 1, "{k} -> {got}");
        }
        // Non-ASCII keys (other layouts) are kept as letters.
        assert_eq!(t("ñas"), "ñas");
    }

    #[test]
    fn uppercase_follows_each_key() {
        all_typed(
            Opts::default(),
            &[("DDi", "Đi"), ("dDi", "đi"), ("ddI", "đI"), ("VIEETJ", "VIỆT"), ("VieeJt", "Việt"), ("UWOWNG", "ƯƠNG"), ("NGHIEENG", "NGHIÊNG"), ("QUAS", "QUÁ"), ("GIAF", "GIÀ"), ("Aw", "Ă"), ("aW", "ă")],
        );
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("VIE65T", "VIỆT"), ("D9I", "ĐI"), ("U7O7NG", "ƯƠNG"), ("A8", "Ă")]);
    }

    #[test]
    fn abbreviations_with_mark_keys_expand_from_the_keys_typed() {
        let l: Vec<(String, String)> = [("pwd", "password"), ("as", "anh sẽ"), ("sw", "software"), ("dc", "được"), ("đt", "điện thoại"), ("đc", "địa chỉ")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let o = Opts::default();
        let ex = |w: &str| expand_abbrev(w, &l, true);
        // "pwd" shows "pưd", "as" shows "á", "sw" shows "sư": the keys typed still find them.
        assert_eq!(simulate("pwd sw as, dc ", &o, ex), "password software anh sẽ, được ");
        // Written with marks: "ddt" and "ddc" are shown as typed (no syllable), "đt" and "đc" found.
        assert_eq!(simulate("ddt ddc ", &o, ex), "điện thoại địa chỉ ");
        // The word as shown is looked up first: "dc" finds "dc", not "đc".
        assert_eq!(simulate("dc ", &o, ex), "được ");
        // Capitals follow, and at the start of a sentence too.
        assert_eq!(simulate("Pwd SW ", &o, ex), "Password SOFTWARE ");
        let cap = Opts { auto_cap: true, ..o };
        assert_eq!(simulate("ok. pwd ", &cap, |w: &str| expand_abbrev(w, &l, false)), "Ok. Password ");
        // Not a key of the list: the word stays (and goes back to its keys if it is no word).
        assert_eq!(simulate("pwds tw ", &o, ex), "pwds tư ");
        // VNI: digits are keys of the word.
        let v = Opts { method: Method::Vni, ..o };
        let lv = vec![("a1".to_string(), "anh một".to_string())];
        assert_eq!(simulate("a1 ", &v, |w: &str| expand_abbrev(w, &lv, false)), "anh một ");
    }

    #[test]
    fn the_keys_typed_are_known_until_a_backspace_makes_them_up() {
        let o = Opts::default();
        let mut s = Screen::new(o);
        s.keys("sw");
        assert_eq!(s.ty.shown(), "sư");
        assert_eq!(s.ty.typed().as_deref(), Some("sw"));
        // A Backspace that leaves keys typed: still known.
        let mut s = Screen::new(o);
        s.keys("ass<");
        assert_eq!(s.text, "a");
        assert_eq!(s.ty.typed().as_deref(), Some("a"));
        // Keys made up from the text ("được" minus its c): not known.
        let mut s = Screen::new(o);
        s.keys("dduowcj<");
        assert_eq!(s.text, "đượ");
        assert_eq!(s.ty.typed(), None);
        // Too long to be a word, nothing typed, or a reset.
        let mut s = Screen::new(o);
        s.keys(&"ab".repeat(13));
        assert_eq!(s.ty.typed(), None);
        assert_eq!(Typer::default().typed(), None);
        let mut ty = Typer::default();
        ty.key('a', &o);
        ty.reset();
        assert_eq!(ty.typed(), None);
    }

    #[test]
    fn tone_place_is_changed_in_text() {
        let classic = "Hòa bình, thúy, KHỎE, hoàn toàn; Thủy quý giữa, gì? hòa-hợp hoè";
        assert_eq!(retone(classic, true), "Hoà bình, thuý, KHOẺ, hoàn toàn; Thuỷ quý giữa, gì? hoà-hợp hoè");
        assert_eq!(retone(&retone(classic, true), false), "Hòa bình, thúy, KHỎE, hoàn toàn; Thủy quý giữa, gì? hòa-hợp hòe");
        // Not Vietnamese, two tones, other letters, empty: as they are.
        for s in ["café", "hóà", "ñoá", "", "hello world", "x1 a.b", "100%"] {
            assert_eq!(retone(s, true), s, "{s}");
            assert_eq!(retone(s, false), s, "{s}");
        }
        // Every syllable goes to the classic place and back; capitals stay.
        for syl in SYLLABLES.split_whitespace() {
            assert_eq!(retone(&retone(syl, false), true), syl, "{syl}");
            let up = syl.to_uppercase();
            assert_eq!(retone(&retone(&up, false), true), up, "{up}");
            // Classic is what the engine types with the classic setting.
            let keys: Vec<char> = keys_for(syl, Method::Telex);
            assert_eq!(retone(syl, false), render(&keys, &Opts { modern: false, ..Default::default() }), "{syl}");
        }
    }

    #[test]
    fn place_names_with_a_final_k() {
        all_typed(
            Opts::default(),
            &[("DDawsk", "Đắk"), ("DDawks", "Đắk"), ("DDakws", "Đắk"), ("DDawk", "Đăk"), ("DDak", "Đak"), ("Lawsk", "Lắk"), ("Lawks", "Lắk"), ("Kroong", "Krông"), ("DDAWSK", "ĐẮK")],
        );
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("D9a81k", "Đắk"), ("La8k1", "Lắk"), ("Kro6ng", "Krông")]);
        // Kept when the word ends; no other word gets a final k.
        assert_eq!(simulate("DDawsk Lawsk, DDawk Noong. Kroong Pawsc ", &Opts::default(), |_| None), "Đắk Lắk, Đăk Nông. Krông Pắc ");
        for k in ["hawk", "lake", "lakes", "dark", "dawk", "look", "Krakow", "task"] {
            assert_eq!(t(k), k, "keys {k}");
        }
        assert_eq!(retone("Đắk Lắk", false), "Đắk Lắk");
    }

    #[test]
    fn abbreviations_with_a_barred_d_are_shown() {
        all_typed(Opts::default(), &[("ddc", "đc"), ("DDC", "ĐC"), ("ddt", "đt"), ("ddk", "đk"), ("ddv", "đv"), ("DDHQG", "ĐHQG"), ("DDTD", "ĐTD"), ("dddc", "ddc")]);
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("d9c", "đc"), ("d9t", "đt"), ("D9H", "ĐH"), ("d9t9", "d9t9")]);
        assert_eq!(simulate("sao ddc, ok ", &Opts::default(), |_| None), "sao đc, ok ");
        for k in ["ddr", "DDR", "DDL", "ddns", "DDP", "ddca"] {
            assert_eq!(t(k), k, "keys {k}");
        }
        // A Backspace gives the đ back, and the word goes on.
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("ddt<"), "đ");
        assert_eq!(s.keys("i"), "đi");
    }

    #[test]
    fn title_case_of_decomposed_text() {
        assert_eq!(title_case("vie\u{323}\u{302}t nam"), "Vie\u{323}\u{302}t Nam");
    }

    /// Random text for the fuzz tests: Vietnamese letters (whole), VIQR marks, a backslash, d and
    /// đ, digits, other alphabets, an emoji and loose combining marks.
    const FUZZ_TEXT: &str = "aăâeêioôơuưydđAĂÂEÊIOÔƠUƯYDĐáàảãạấầẩẫậắằẳẵặéèẻẽẹếềểễệíìỉĩịóòỏõọốồổỗộớờởỡợúùủũụứừửữựýỳỷỹỵÁÀẢÃẠẤẦẨẪẬẮẰẲẴẶÉÈẺẼẸẾỀỂỄỆÍÌỈĨỊÓÒỎÕỌỐỒỔỖỘỚỜỞỠỢÚÙỦŨỤỨỪỬỮỰÝỲỶỸỴbcghklmnpqrstvxwzBCGHKLMNPQRSTVXWZ^(+'`?~.\\\\  0123456789,!-İßñÑ😀\u{300}\u{301}\u{302}\u{303}\u{306}\u{309}\u{31b}\u{323}\u{340}\u{341}\n";

    fn rand_text(r: &mut Lcg, abc: &[char], max: usize) -> String {
        (0..r.next(max + 1)).map(|_| abc[r.next(abc.len())]).collect()
    }

    #[test]
    fn fuzz_text_conversions_round_trip() {
        // VIQR gives back the composed text; compose and retone are stable; nothing panics.
        let abc: Vec<char> = FUZZ_TEXT.chars().collect();
        let mut r = Lcg(99);
        let mut bad = vec![];
        for _ in 0..20000 {
            let s = rand_text(&mut r, &abc, 30);
            let c = compose(&s);
            if compose(&c) != c {
                bad.push(format!("compose twice {s:?} -> {c:?}"));
            }
            if compose(&decompose(&s)) != c {
                bad.push(format!("compose(decompose) {s:?}"));
            }
            let q = to_viqr(&s);
            if from_viqr(&q) != c {
                bad.push(format!("viqr {s:?} -> {q:?} -> {:?} (want {c:?})", from_viqr(&q)));
            }
            // What the reader made is written and read back the same (composed: to_viqr composes).
            let u = compose(&from_viqr(&s));
            if from_viqr(&to_viqr(&u)) != u {
                bad.push(format!("viqr read {s:?} -> {u:?}"));
            }
            for m in [true, false] {
                let a = retone(&s, m);
                if retone(&a, m) != a || strip_marks(&a) != strip_marks(&s) {
                    bad.push(format!("retone {m} {s:?} -> {a:?}"));
                }
            }
            let _ = title_case(&s);
            if bad.len() > 20 {
                break;
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn fuzz_viqr_text_that_looks_like_marks() {
        // ASCII text full of ^ ( + ' ` ? ~ . \ and dd: written and read back unchanged.
        let abc: Vec<char> = "aeiouydDAEIOUYbcnt^(+'`?~.\\\\ :/,-\n\"".chars().collect();
        let mut r = Lcg(4242);
        for _ in 0..30000 {
            let s = rand_text(&mut r, &abc, 40);
            let q = to_viqr(&s);
            assert_eq!(from_viqr(&q), s, "{s:?} -> {q:?}");
        }
    }

    #[test]
    fn fuzz_simulate_and_the_typer() {
        // Any text through the simulation, and any keys (Backspace, digits, capitals, letters of
        // other layouts) through the typer: no panic, no edit past the word, screen and typer agree.
        let abc: Vec<char> = FUZZ_TEXT.chars().chain("adeowsfrxjzAWDSF".chars()).collect();
        let mut r = Lcg(5);
        for i in 0..6000 {
            let s = rand_text(&mut r, &abc, 16);
            let o = Opts { method: if i % 2 == 0 { Method::Telex } else { Method::Vni }, modern: i % 3 == 0, spell: i % 5 != 0, auto_cap: i % 7 == 0, restore: i % 4 != 0 };
            let _ = simulate(&s, &o, |w| (w == "vn").then(|| "Việt Nam".to_string()));
        }
        let keys: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789<<<<<ñé".chars().collect();
        let mut r = Lcg(31337);
        for round in 0..8000 {
            let o = Opts { method: if round % 2 == 0 { Method::Telex } else { Method::Vni }, modern: round % 3 == 0, spell: round % 5 != 0, auto_cap: false, restore: round % 4 != 0 };
            let mut ty = Typer::default();
            let mut screen = String::new();
            let mut typed = String::new();
            let mut plain = true;
            for _ in 0..1 + r.next(30) {
                let k = keys[r.next(keys.len())];
                typed.push(k);
                if k == '<' {
                    plain = false;
                    screen.pop();
                    ty.backspace(&o);
                } else if let Some(e) = ty.key(k, &o) {
                    assert!(e.back <= screen.chars().count(), "{:?} {typed}: deletes more than the word", o.method);
                    for _ in 0..e.back {
                        screen.pop();
                    }
                    screen.push_str(&e.text);
                } else {
                    screen.push(k);
                }
                assert_eq!(ty.shown(), screen, "{:?} {typed}", o.method);
                if plain && typed.chars().count() < 24 {
                    assert_eq!(screen, run(&typed, &o), "{:?} {typed}", o.method);
                }
            }
            if let Some(e) = ty.finish(&o) {
                assert!(e.back <= screen.chars().count(), "{:?} {typed}: restore deletes more than the word", o.method);
            }
        }
    }

    /// The text without its tone, and the tone.
    fn tone_of(s: &str) -> (String, u8) {
        let mut t = 0;
        let mut out = String::new();
        for c in s.chars() {
            match split_letter(c) {
                Some((b, m, tt)) if m != Mark::Bar => {
                    t = t.max(tt);
                    let v = base(&L { c: b, up: false, m, w: false });
                    if c.is_uppercase() {
                        out.extend(v.to_uppercase());
                    } else {
                        out.push(v);
                    }
                }
                _ => out.push(c),
            }
        }
        (out, t)
    }

    #[test]
    fn every_initial_with_every_rhyme_and_tone() {
        // Each initial, rhyme and tone the spelling check allows, in both methods and tone
        // styles: the keys give that syllable (also in capitals), it is not restored, and it goes
        // through VIQR and the tone-place converter unchanged.
        let mut bad = vec![];
        let mut n = 0;
        for ini in INITIALS.iter().chain(&[""]) {
            for rh in RHYMES {
                // q alone, "gi" + i…, "qu" + u… are no syllables; "uơ" needs a consonant before it.
                if *ini == "q" || (*ini == "gi" && (rh.starts_with('i') || *rh == "uơ")) || (*ini == "qu" && rh.starts_with('u')) || (ini.is_empty() && *rh == "uơ") {
                    continue;
                }
                let plain = format!("{ini}{rh}");
                let stop = ["c", "ch", "p", "t"].iter().any(|e| plain.ends_with(e));
                for t in 0..=5u8 {
                    if stop && t != 1 && t != 5 {
                        continue;
                    }
                    for m in [Method::Telex, Method::Vni] {
                        // Telex "oo" is ô: "oong" takes the o three times (see undo_by_typing_twice).
                        if m == Method::Telex && rh.starts_with("oo") {
                            continue;
                        }
                        for modern in [true, false] {
                            let o = Opts { method: m, modern, ..Default::default() };
                            let mut keys = keys_for(&plain, m);
                            if t > 0 {
                                keys.push(match m {
                                    Method::Telex => ['s', 'f', 'r', 'x', 'j'][t as usize - 1],
                                    Method::Vni => (b'0' + t) as char,
                                });
                            }
                            n += 1;
                            let ks: String = keys.iter().collect();
                            let got = render(&keys, &o);
                            if tone_of(&got) != (plain.clone(), t) {
                                bad.push(format!("{m:?} {ks} -> {got} (want {plain}, tone {t})"));
                                continue;
                            }
                            if restore_word(&keys, &o).is_some() {
                                bad.push(format!("{m:?} {ks} -> {got} is restored"));
                            }
                            let up: Vec<char> = keys.iter().map(|k| k.to_ascii_uppercase()).collect();
                            if render(&up, &o) != got.to_uppercase() {
                                bad.push(format!("{m:?} {ks} in capitals -> {}", render(&up, &o)));
                            }
                            if from_viqr(&to_viqr(&got)) != got {
                                bad.push(format!("viqr {got} -> {}", to_viqr(&got)));
                            }
                            if retone(&retone(&got, !modern), modern) != got {
                                bad.push(format!("retone {got}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 80000, "only {n}");
        bad.truncate(40);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn backspace_then_the_rest_of_the_word_again() {
        // Any end of a real word deleted and typed again gives the word back: in capitals too
        // ("ƯƠ" was frozen), and with the classic tone place ("hoàn" minus "n" was frozen).
        let mut bad = vec![];
        for syl in SYLLABLES.split_whitespace() {
            for w in [syl.to_string(), title_case(syl), syl.to_uppercase()] {
                for m in [Method::Telex, Method::Vni] {
                    for modern in [true, false] {
                        let o = Opts { method: m, modern, ..Default::default() };
                        let w = retone(&w, modern);
                        let keys: String = keys_for(&w, m).iter().collect();
                        let n = w.chars().count();
                        for cut in 1..n {
                            let mut s = Screen::new(o);
                            s.keys(&keys);
                            s.keys(&"<".repeat(cut));
                            let rest: String = w.chars().skip(n - cut).collect();
                            let again: String = keys_for(&rest, m).iter().collect();
                            if s.keys(&again) != w {
                                bad.push(format!("{m:?} modern {modern}: {keys} minus {cut} + {again} -> {}", s.text));
                            }
                        }
                    }
                }
            }
        }
        bad.truncate(40);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
        let mut s = Screen::new(Opts::default());
        assert_eq!(s.keys("THUWOWNG<<"), "THƯƠ");
        assert_eq!(s.keys("R"), "THUỞ");
        let mut s = Screen::new(Opts { modern: false, ..Default::default() });
        assert_eq!(s.keys("hoafn<"), "hoà");
        assert_eq!(s.keys("n"), "hoàn");
        assert_eq!(s.keys("<<<"), "h");
        assert_eq!(s.keys("oaf"), "hòa");
    }

    #[test]
    fn sentences_typed_come_out_as_written() {
        // Real words with capitals and punctuation, typed as keys through the simulation (with
        // the restore on): the text comes out exactly.
        let syls: Vec<&str> = SYLLABLES.split_whitespace().collect();
        let mut r = Lcg(77);
        let mut bad = vec![];
        for m in [Method::Telex, Method::Vni] {
            for modern in [true, false] {
                let o = Opts { method: m, modern, ..Default::default() };
                for _ in 0..500 {
                    let (mut text, mut keys) = (String::new(), String::new());
                    for j in 0..1 + r.next(6) {
                        let w = retone(syls[r.next(syls.len())], modern);
                        let w = match r.next(4) {
                            0 => title_case(&w),
                            1 => w.to_uppercase(),
                            _ => w,
                        };
                        if j > 0 {
                            let sep = [" ", ", ", ". ", "; ", "\n", " (", ") "][r.next(7)];
                            text.push_str(sep);
                            keys.push_str(sep);
                        }
                        text.push_str(&w);
                        keys.extend(keys_for(&w, m));
                    }
                    text.push(' ');
                    keys.push(' ');
                    let got = simulate(&keys, &o, |_| None);
                    if got != text {
                        bad.push(format!("{m:?} {keys:?} -> {got:?} (want {text:?})"));
                    }
                }
            }
        }
        bad.truncate(40);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn a_key_that_comes_again_later_in_an_english_word_is_a_letter() {
        // The second s, e, o… is no undo when it is not right after the first one: the word goes
        // back whole when it ends ("lists" was "lits", "refuses" "rêus").
        let o = Opts::default();
        let words = "lists tests hosts costs exists rests refuses loses resets reference references referer deeper deepest tomorrow";
        assert_eq!(simulate(&format!("{words} "), &o, |_| None), format!("{words} "));
        // Right after it, it is still the undo.
        assert_eq!(simulate("tesst thiss iss ass keeep ", &o, |_| None), "test this is as keep ");
        for (k, want) in [("hosst", "host"), ("darrk", "dark"), ("worrd", "word"), ("sofft", "soft"), ("TESST", "TEST"), ("misstep", "misstep"), ("errno", "errno"), ("asset", "asset"), ("offs", "offs"), ("errs", "errs")] {
            assert_eq!(t(k), want, "keys {k}");
        }
        // A word shown as typed gets no tone from its last letter.
        assert_eq!(t("texts"), "texts");
    }

    #[test]
    fn the_second_horn_typed_late_is_no_undo() {
        // The o of "ưo" got its horn with the next letter; the w typed for it changes nothing.
        all_typed(Opts::default(), &[("dduwocwj", "được"), ("nguwoiwf", "người"), ("truwongwf", "trường"), ("dduwocwwj", "dduwocwj")]);
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("d9u7oc75", "được"), ("ngu7oi72", "người")]);
    }

    #[test]
    fn a_hat_and_the_tone_after_a_stop_ending() {
        all_typed(Opts::default(), &[("vietej", "việt"), ("motoj", "một"), ("nhapaj", "nhập"), ("vietes", "viết"), ("xuatas", "xuất"), ("VIETEJ", "VIỆT"), ("tiepes", "tiếp")]);
        // These could be English: as typed.
        for k in ["data", "datas", "photo", "photos", "papa", "viete", "pieces", "nieces"] {
            assert_eq!(t(k), k, "keys {k}");
        }
    }

    #[test]
    fn abbreviations_with_a_barred_d_inside() {
        all_typed(Opts::default(), &[("sddt", "sđt"), ("SDDT", "SĐT"), ("QDD", "QĐ"), ("NDD", "NĐ"), ("HDDND", "HĐND"), ("HDDLDD", "HĐLĐ"), ("HDDQT", "HĐQT"), ("sddd", "sdd")]);
        all_typed(Opts { method: Method::Vni, ..Default::default() }, &[("sd9t", "sđt"), ("HD9", "HĐ"), ("dc9", "đc")]);
        for k in ["HDD", "hdd", "TDD", "bdd", "cddr", "add", "addr", "odd", "ssd", "sdk", "middle"] {
            assert_eq!(t(k), k, "keys {k}");
        }
        assert_eq!(simulate("sddt HDD ", &Opts::default(), |_| None), "sđt HDD ");
    }

    #[test]
    fn a_backspace_after_the_space_goes_on_with_the_word() {
        let o = Opts::default();
        let mut s = Screen::new(o);
        s.keys("viet");
        s.ty.space();
        assert_eq!(s.ty.shown(), "");
        assert!(s.ty.backspace(&o));
        assert_eq!(s.keys("ej"), "việt");
        // The next Backspace takes a letter, as ever.
        assert!(!s.ty.backspace(&o));
        assert_eq!(s.ty.shown(), "việ");
        // Two Spaces, a letter typed since, or a reset: the old word is not known any more.
        for step in 0..3 {
            let mut ty = Typer::default();
            ty.key('a', &o);
            ty.space();
            match step {
                0 => ty.space(),
                1 => {
                    ty.key('b', &o);
                    ty.backspace(&o);
                }
                _ => ty.reset(),
            }
            assert!(!ty.backspace(&o), "step {step}");
            assert_eq!(ty.shown(), "");
        }
    }

    #[test]
    fn words_kept_as_typed() {
        let keep = ["test".to_string(), "err".into(), "nginx".into()];
        let o = Opts::default();
        assert_eq!(simulate_kept("test Test err, nginx tets vieetj test", &o, &keep, |_| None), "test Test err, nginx tét việt tét");
        // An abbreviation of the same keys wins; without the list they are typed as ever.
        assert_eq!(simulate_kept("test ", &o, &keep, |w| (w == "test").then(|| "x".to_string())), "x ");
        assert_eq!(simulate_kept("test ", &o, &[], |_| None), "tét ");
        assert_eq!(Typer::default().finish_kept(&keep), None);
    }

    #[test]
    fn words_kept_as_typed_with_a_digit() {
        let o = Opts::default();
        let sim = |s: &str, keep: &[&str], o: &Opts| simulate_kept(s, o, &keep.iter().map(|w| w.to_string()).collect::<Vec<_>>(), |_| None);
        assert_eq!(sim("test1 Test12 ", &["test1"], &o), "test1 Test12 ");
        // The letters alone in the list keep it with any digit; another digit or word does not.
        assert_eq!(sim("test1 test2 ", &["test"], &o), "test1 test2 ");
        assert_eq!(sim("test2 test tets1 as1 ", &["test1"], &o), "tét2 tét tét1 á1 ");
        assert_eq!(sim("as1 ", &["asus", "không"], &o), "á1 ");
        // In VNI a digit is a key of the word, which is compared whole.
        let vni = Opts { method: Method::Vni, ..o };
        assert_eq!(sim("test1 ", &["test1"], &vni), "test1 ");
        assert_eq!(Typer::default().finish_kept_at_digit(&["1".to_string()], '1'), None);
    }

    #[test]
    fn letters_never_written_together_are_an_english_word() {
        let o = Opts::default();
        let words = "more core does goes those pose nose boxes gets gee ghost nginx scores";
        assert_eq!(simulate(&format!("{words} "), &o, |_| None), format!("{words} "));
        // Real words with the same letters stay, foreign place names too.
        for (k, want) in [("loes", "loé"), ("khoer", "khoẻ"), ("nhoef", "nhoè"), ("ngoeoj", "ngoẹo"), ("gif", "gì"), ("gieengs", "giếng"), ("ghees", "ghế"), ("nghix", "nghĩ"), ("Kaj", "Kạ"), ("Koong", "Kông"), ("cuar", "của"), ("DDoes", "Đoé")] {
            assert_eq!(simulate(&format!("{k} "), &o, |_| None), format!("{want} "), "keys {k}");
        }
        // Off, or the mark taken off on purpose: as shown.
        assert_eq!(simulate("more ", &Opts { restore: false, ..o }, |_| None), "moẻ ");
        assert_eq!(simulate("getss ", &o, |_| None), "gets ");
    }

    #[test]
    fn the_tone_key_and_late_marks_anywhere_after_the_vowel() {
        // Every real syllable, the tone after any letter from its last marked vowel on, the marks
        // where they belong or at the end of the word.
        let mut bad = vec![];
        for syl in SYLLABLES.split_whitespace() {
            let (plain, t) = tone_of(syl);
            if t == 0 {
                continue;
            }
            for m in [Method::Telex, Method::Vni] {
                let tk = keys_for(&toned('a', t).to_string(), m)[1];
                let ls: Vec<char> = plain.chars().collect();
                let from = ls.iter().rposition(|&c| "ăâêôơư".contains(c)).or(ls.iter().rposition(|&c| is_vowel(c))).unwrap_or(0);
                for at in from..ls.len() {
                    let mut keys = vec![];
                    for (i, c) in ls.iter().enumerate() {
                        keys.extend(keys_for(&c.to_string(), m));
                        if i == at {
                            keys.push(tk);
                        }
                    }
                    let ks: String = keys.iter().collect();
                    let got = simulate(&format!("{ks} "), &Opts { method: m, ..Default::default() }, |_| None);
                    if got.trim_end() != syl {
                        bad.push(format!("{m:?} {ks} -> {got}(want {syl})"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
        all_typed(Opts::default(), &[("chieces", "chiếc"), ("tieces", "tiếc")]);
    }
}
