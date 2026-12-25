//! Toolbox page: a programmer calculator. A hand-written expression parser (integers in i128 with
//! overflow reported, floats in f64), the result live in DEC / HEX / BIN / OCT for a chosen word
//! size, a clickable 64-bit grid, a history, and converters for data sizes, durations and bases.
//! A line may carry data-size or time units ("5 MB + 300 KB", "2h + 45min in min", "1h 30m"); results can be
//! shown with a thousands separator and a fixed precision; a percentage tab does the usual
//! "x % of y", change and ratio sums.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, text::CCursor, text::CCursorRange, Color32, RichText, Sense, Stroke, Vec2};
use engine::{CalcError, Val};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// The engine: lexer, parser / evaluator, number formatting and unit tables. No egui in here.
// ---------------------------------------------------------------------------------------------

pub mod engine {
    use crate::i18n::{t, tf};

    /// A value: an exact integer, or a float once any operand or operation needs one.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Val {
        Int(i128),
        Float(f64),
    }

    impl Val {
        pub fn as_f64(self) -> f64 {
            match self {
                Val::Int(i) => i as f64,
                Val::Float(f) => f,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum ErrKind {
        Empty,
        UnexpectedChar(char),
        UnexpectedEnd,
        Unexpected(String),
        BadNumber,
        BadDigit(char, u32),
        NumberTooBig,
        UnknownName(String),
        NeedParen(String),
        NoAns,
        UnclosedParen,
        UnmatchedParen,
        ArgCount { name: String, min: usize, max: usize },
        NeedInteger(&'static str),
        DivZero,
        Overflow,
        FloatOverflow,
        ShiftRange,
        Domain(&'static str),
        BadAssign,
        Reserved(String),
        /// Data sizes and durations in one expression.
        UnitMix,
        /// A unit raised to a power (MB × MB): neither a size nor a duration.
        UnitPower,
        /// "1,5": a comma where the decimal dot belongs.
        DecimalComma,
        /// "1.250.000": dots between the thousands.
        DotGroups,
        /// Brackets or prefix operators nested deeper than `MAX_DEPTH`.
        TooDeep,
    }

    /// An error at a character position (0-based, in chars) of the input.
    #[derive(Clone, Debug, PartialEq)]
    pub struct CalcError {
        pub pos: usize,
        pub kind: ErrKind,
    }

    impl CalcError {
        pub fn message(&self) -> String {
            use ErrKind::*;
            match &self.kind {
                Empty => t("Biểu thức trống").into(),
                UnexpectedChar(c) => tf(format!("Ký tự không hợp lệ '{c}'")),
                UnexpectedEnd => t("Biểu thức chưa kết thúc").into(),
                Unexpected(s) => tf(format!("Không mong đợi '{s}'")),
                BadNumber => t("Số không hợp lệ").into(),
                BadDigit(c, r) => tf(format!("Chữ số '{c}' không hợp lệ trong hệ {r}")),
                NumberTooBig => t("Số quá lớn (vượt i128)").into(),
                UnknownName(n) => tf(format!("Không biết tên '{n}'")),
                NeedParen(n) => tf(format!("Hàm '{n}' cần dấu ngoặc: {n}(…)")),
                NoAns => t("Chưa có kết quả trước để dùng 'ans'").into(),
                UnclosedParen => t("Thiếu dấu ')' cho ngoặc này").into(),
                UnmatchedParen => t("Dấu ')' không có ngoặc mở").into(),
                ArgCount { name, min, max } => {
                    if min == max {
                        tf(format!("Hàm '{name}' cần {min} tham số"))
                    } else if *max == usize::MAX {
                        tf(format!("Hàm '{name}' cần ít nhất {min} tham số"))
                    } else {
                        tf(format!("Hàm '{name}' cần {min} đến {max} tham số"))
                    }
                }
                NeedInteger(op) => tf(format!("Phép '{op}' chỉ dùng cho số nguyên")),
                DivZero => t("Chia cho 0").into(),
                Overflow => t("Tràn số: kết quả vượt phạm vi i128").into(),
                FloatOverflow => t("Tràn số thực: kết quả là vô cực").into(),
                ShiftRange => t("Số bit dịch phải từ 0 đến 127").into(),
                Domain(f) => tf(format!("Giá trị nằm ngoài miền xác định của {f}")),
                BadAssign => t("Vế trái của '=' phải là một tên biến, vd. x = 5").into(),
                Reserved(n) => tf(format!("'{n}' là tên dành sẵn, không gán được")),
                UnitMix => t("Không trộn được dung lượng với thời gian trong một biểu thức").into(),
                UnitPower => t("Kết quả không còn là dung lượng hay thời gian (vd. MB × MB)").into(),
                DecimalComma => t("Dùng dấu chấm cho số lẻ, vd. 1.5").into(),
                DotGroups => t("Dấu chấm không dùng để nhóm hàng nghìn, viết 1,250,000 hoặc 1250000").into(),
                TooDeep => tf(format!("Lồng nhau quá sâu: tối đa {MAX_DEPTH} tầng ngoặc")),
            }
        }
    }

    fn err<T>(pos: usize, kind: ErrKind) -> Result<T, CalcError> {
        Err(CalcError { pos, kind })
    }

    pub const FUNCS: &[&str] = &[
        "sqrt", "cbrt", "abs", "sign", "min", "max", "round", "floor", "ceil", "trunc", "log", "log2", "ln", "exp", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "deg", "rad",
        "hypot", "gcd", "lcm", "fact", "ncr", "npr", "popcnt", "rol", "ror", "pct", "pctof", "pctchg",
    ];

    /// The functions with their call form and a short description (Vietnamese, shown via `t`).
    pub const FUNC_INFO: &[(&str, &str, &str)] = &[
        ("sqrt", "sqrt(x)", "Căn bậc hai (số chính phương cho kết quả nguyên)"),
        ("cbrt", "cbrt(x)", "Căn bậc ba"),
        ("abs", "abs(x)", "Giá trị tuyệt đối"),
        ("sign", "sign(x)", "Dấu của x: -1, 0 hoặc 1"),
        ("min", "min(a, b, …)", "Số nhỏ nhất"),
        ("max", "max(a, b, …)", "Số lớn nhất"),
        ("round", "round(x) · round(x, n)", "Làm tròn tới số nguyên, hoặc tới n chữ số lẻ"),
        ("floor", "floor(x)", "Làm tròn xuống"),
        ("ceil", "ceil(x)", "Làm tròn lên"),
        ("trunc", "trunc(x)", "Bỏ phần thập phân (làm tròn về 0)"),
        ("log", "log(x) · log(x, b)", "Logarit cơ số 10, hoặc cơ số b"),
        ("log2", "log2(x)", "Logarit cơ số 2"),
        ("ln", "ln(x)", "Logarit tự nhiên"),
        ("exp", "exp(x)", "e mũ x"),
        ("sin", "sin(x)", "Sin (radian)"),
        ("cos", "cos(x)", "Cos (radian)"),
        ("tan", "tan(x)", "Tan (radian)"),
        ("asin", "asin(x)", "Arcsin, kết quả bằng radian"),
        ("acos", "acos(x)", "Arccos, kết quả bằng radian"),
        ("atan", "atan(x)", "Arctan, kết quả bằng radian"),
        ("atan2", "atan2(y, x)", "Góc của điểm (x, y) so với trục x, radian"),
        ("deg", "deg(x)", "Đổi radian sang độ"),
        ("rad", "rad(x)", "Đổi độ sang radian, vd. sin(rad(30))"),
        ("hypot", "hypot(a, b)", "Cạnh huyền: căn của a² + b²"),
        ("gcd", "gcd(a, b, …)", "Ước chung lớn nhất (số nguyên)"),
        ("lcm", "lcm(a, b, …)", "Bội chung nhỏ nhất (số nguyên)"),
        ("fact", "fact(n) · n!", "Giai thừa (số thực khi vượt i128)"),
        ("ncr", "ncr(n, k)", "Tổ hợp: số cách chọn k trong n"),
        ("npr", "npr(n, k)", "Chỉnh hợp: số cách xếp k trong n"),
        ("popcnt", "popcnt(x)", "Số bit 1 của số nguyên không âm"),
        ("rol", "rol(x, n, bits)", "Xoay trái n bit trong word bits (mặc định 64)"),
        ("ror", "ror(x, n, bits)", "Xoay phải n bit trong word bits (mặc định 64)"),
        ("pct", "pct(a, b)", "a là bao nhiêu phần trăm của b"),
        ("pctof", "pctof(p, x)", "p phần trăm của x"),
        ("pctchg", "pctchg(a, b)", "Thay đổi bao nhiêu phần trăm từ a đến b"),
    ];

    /// Names that are not variables: the constants and `ans`.
    pub const CONSTS: &[&str] = &["pi", "π", "e", "tau", "ans"];

    /// User variables (`x = 5`), by exact name.
    pub type Vars = std::collections::BTreeMap<String, Val>;

    /// Whether `name` is a function or a constant (case-insensitive), so not assignable.
    pub fn is_reserved(name: &str) -> bool {
        let l = name.to_lowercase();
        FUNCS.contains(&l.as_str()) || CONSTS.contains(&l.as_str())
    }

    /// A letter or `_`, then letters, digits or `_`.
    pub fn valid_name(s: &str) -> bool {
        let mut c = s.chars();
        c.next().is_some_and(|f| f.is_alphabetic() || f == '_') && c.all(|x| x.is_alphanumeric() || x == '_')
    }

    /// Splits `name = expr`: the name and the char offset where `expr` starts; None when the
    /// input has no `=`.
    pub fn split_assign(src: &str) -> Result<Option<(String, usize)>, CalcError> {
        let Some(at) = src.find('=') else { return Ok(None) };
        let lhs = &src[..at];
        let name = lhs.trim();
        // "5 + 3 =", as on a pocket calculator: the last "=" asks for the result.
        if !name.is_empty() && !valid_name(name) && src[at + 1..].trim().is_empty() {
            return Ok(None);
        }
        let start = lhs.chars().take_while(|c| c.is_whitespace()).count();
        if !valid_name(name) {
            return err(start, ErrKind::BadAssign);
        }
        if is_reserved(name) {
            return err(start, ErrKind::Reserved(name.to_string()));
        }
        Ok(Some((name.to_string(), src[..at + 1].chars().count())))
    }

    /// Runs one line: an expression, or `name = expr`. Returns the name assigned (if any) and the
    /// value; error positions count from the start of the whole line.
    pub fn run(src: &str, ans: Option<Val>, vars: &Vars) -> Result<(Option<String>, Val), CalcError> {
        match split_assign(src)? {
            None => eval_vars(src, ans, vars).map(|v| (None, v)),
            Some((name, off)) => {
                let rhs: String = src.chars().skip(off).collect();
                eval_vars(&rhs, ans, vars).map(|v| (Some(name), v)).map_err(|mut e| {
                    e.pos += off;
                    e
                })
            }
        }
    }

    /// A value as saved text: integers in decimal, floats in Rust's shortest round-trip form.
    pub fn val_store(v: Val) -> String {
        match v {
            Val::Int(i) => i.to_string(),
            Val::Float(f) => format!("{f:?}"),
        }
    }

    pub fn val_load(s: &str) -> Option<Val> {
        if let Ok(i) = s.parse::<i128>() {
            return Some(Val::Int(i));
        }
        s.parse::<f64>().ok().filter(|f| f.is_finite()).map(Val::Float)
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Tok {
        Num(Val),
        Ident(String),
        Op(&'static str),
        LParen,
        RParen,
        Comma,
        End,
    }

    #[derive(Clone, Debug)]
    struct Token {
        tok: Tok,
        pos: usize,
        text: String,
    }

    /// Digits and `_` separators of a decimal run, appended to `s`. A `_` must follow a digit
    /// (or another `_`) and may not end the run. Returns whether any digit was read.
    fn take_digits(c: &[char], i: &mut usize, s: &mut String) -> Result<bool, CalcError> {
        let mut any = false;
        while *i < c.len() && (c[*i].is_ascii_digit() || c[*i] == '_') {
            if c[*i] == '_' {
                if !any {
                    return err(*i, ErrKind::BadNumber);
                }
            } else {
                s.push(c[*i]);
                any = true;
            }
            *i += 1;
        }
        if *i > 0 && c[*i - 1] == '_' && any {
            return err(*i - 1, ErrKind::BadNumber);
        }
        Ok(any)
    }

    fn lex_number(c: &[char], start: usize) -> Result<(Val, usize), CalcError> {
        let mut i = start;
        let radix = if c[i] == '0' {
            match c.get(i + 1) {
                Some('x' | 'X') => Some(16),
                Some('b' | 'B') => Some(2),
                Some('o' | 'O') => Some(8),
                _ => None,
            }
        } else {
            None
        };
        if let Some(r) = radix {
            i += 2;
            let ds = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let mut acc: u128 = 0;
            let mut any = false;
            for (k, &d) in c[ds..i].iter().enumerate() {
                if d == '_' {
                    continue;
                }
                let Some(dv) = d.to_digit(r) else { return err(ds + k, ErrKind::BadDigit(d, r)) };
                acc = acc.checked_mul(r as u128).and_then(|a| a.checked_add(dv as u128)).ok_or(CalcError { pos: start, kind: ErrKind::NumberTooBig })?;
                any = true;
            }
            if !any {
                return err(start, ErrKind::BadNumber);
            }
            if c[i - 1] == '_' {
                return err(i - 1, ErrKind::BadNumber);
            }
            let v = i128::try_from(acc).map_err(|_| CalcError { pos: start, kind: ErrKind::NumberTooBig })?;
            return Ok((Val::Int(v), i));
        }
        let mut s = String::new();
        let mut float = false;
        take_digits(c, &mut i, &mut s)?;
        if i < c.len() && c[i] == '.' {
            float = true;
            s.push('.');
            i += 1;
            take_digits(c, &mut i, &mut s)?;
        }
        if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
            let mut j = i + 1;
            if j < c.len() && (c[j] == '+' || c[j] == '-') {
                j += 1;
            }
            if j < c.len() && c[j].is_ascii_digit() {
                float = true;
                s.push('e');
                if j == i + 2 {
                    s.push(c[i + 1]);
                }
                i = j;
                take_digits(c, &mut i, &mut s)?;
            }
        }
        if i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
            return err(i, ErrKind::BadNumber);
        }
        if float {
            match s.parse::<f64>() {
                Ok(f) if f.is_finite() => Ok((Val::Float(f), i)),
                Ok(_) => err(start, ErrKind::NumberTooBig),
                Err(_) => err(start, ErrKind::BadNumber),
            }
        } else {
            match s.parse::<i128>() {
                Ok(v) => Ok((Val::Int(v), i)),
                Err(_) => err(start, ErrKind::NumberTooBig),
            }
        }
    }

    fn lex(src: &str) -> Result<Vec<Token>, CalcError> {
        let c: Vec<char> = src.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            if ch.is_whitespace() {
                i += 1;
                continue;
            }
            let start = i;
            // A "=" that ends the line (see `split_assign`).
            if ch == '=' && !out.is_empty() && c[i + 1..].iter().all(|x| x.is_whitespace()) {
                break;
            }
            if ch.is_ascii_digit() || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
                let (v, n) = lex_number(&c, i)?;
                out.push(Token { tok: Tok::Num(v), pos: start, text: c[start..n].iter().collect() });
                i = n;
                continue;
            }
            if ch.is_alphabetic() || ch == '_' {
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let name: String = c[start..i].iter().collect();
                out.push(Token { tok: Tok::Ident(name.clone()), pos: start, text: name });
                continue;
            }
            let (tok, len) = match (ch, c.get(i + 1).copied()) {
                ('*', Some('*')) => (Tok::Op("**"), 2),
                ('/', Some('/')) => (Tok::Op("//"), 2),
                ('<', Some('<')) => (Tok::Op("<<"), 2),
                ('>', Some('>')) => (Tok::Op(">>"), 2),
                ('+', _) => (Tok::Op("+"), 1),
                ('-' | '−', _) => (Tok::Op("-"), 1),
                ('*' | '×', _) => (Tok::Op("*"), 1),
                ('/' | '÷', _) => (Tok::Op("/"), 1),
                ('%', _) => (Tok::Op("%"), 1),
                ('&', _) => (Tok::Op("&"), 1),
                ('|', _) => (Tok::Op("|"), 1),
                ('^', _) => (Tok::Op("^"), 1),
                ('~', _) => (Tok::Op("~"), 1),
                ('!', _) => (Tok::Op("!"), 1),
                ('(', _) => (Tok::LParen, 1),
                (')', _) => (Tok::RParen, 1),
                (',', _) => (Tok::Comma, 1),
                _ => return err(i, ErrKind::UnexpectedChar(ch)),
            };
            out.push(Token { tok, pos: start, text: c[start..start + len].iter().collect() });
            i += len;
        }
        out.push(Token { tok: Tok::End, pos: c.len(), text: String::new() });
        Ok(out)
    }

    /// Binary operators from the loosest to the tightest; all left-associative. `**` (right-
    /// associative) and the unary `- + ~` bind tighter than all of these.
    const LEVELS: &[&[&str]] = &[&["|"], &["^"], &["&"], &["<<", ">>"], &["+", "-"], &["*", "/", "//", "%"]];

    struct Parser<'a> {
        toks: &'a [Token],
        i: usize,
        ans: Option<Val>,
        vars: &'a Vars,
        /// How deep the recursive descent is (every nesting goes through `unary`).
        depth: usize,
        /// The number before the sign when the operand just read is a bare percentage (`10%`):
        /// added to or taken from a value it is a share of that value.
        pct: Option<Val>,
    }

    /// The most nested brackets / prefix operators a line may have: a pasted "((((…" or
    /// "-----…" thousands deep would otherwise overflow the stack and abort the app.
    pub const MAX_DEPTH: usize = 64;

    impl Parser<'_> {
        fn peek(&self) -> &Token {
            &self.toks[self.i]
        }

        fn bump(&mut self) -> Token {
            let t = self.toks[self.i].clone();
            if self.i + 1 < self.toks.len() {
                self.i += 1;
            }
            t
        }

        fn peek_op(&self, ops: &[&str]) -> Option<&'static str> {
            match self.peek().tok {
                Tok::Op(o) if ops.contains(&o) => Some(o),
                _ => None,
            }
        }

        fn expr(&mut self) -> Result<Val, CalcError> {
            self.binary(0)
        }

        fn binary(&mut self, level: usize) -> Result<Val, CalcError> {
            if level == LEVELS.len() {
                return self.operand();
            }
            let mut lhs = self.binary(level + 1)?;
            // So far only percentages added up: "5% + 3%" is one itself for the next "+ 10%".
            let mut pct_sum = false;
            while let Some(op) = self.peek_op(LEVELS[level]) {
                let lhs_pct = self.pct.take().is_some() || pct_sum;
                let pos = self.bump().pos;
                let rhs = self.binary(level + 1)?;
                let rhs_pct = self.pct.take();
                pct_sum = lhs_pct && rhs_pct.is_some() && matches!(op, "+" | "-");
                lhs = match (op, rhs_pct) {
                    // 200 + 10% is 220; 5% + 3% is still 8%.
                    ("+" | "-", Some(p)) if !lhs_pct => {
                        let part = percent_of(p, lhs, pos)?;
                        apply(op, lhs, part, pos)?
                    }
                    _ => apply(op, lhs, rhs, pos)?,
                };
            }
            Ok(lhs)
        }

        /// A unary expression, with `%` after it when that means "per cent" and not a remainder:
        /// `10%`, `10% of 200`.
        fn operand(&mut self) -> Result<Val, CalcError> {
            let mut v = self.unary()?;
            self.pct = None;
            while self.at_percent() {
                let pos = self.bump().pos;
                if self.at_of() {
                    self.bump();
                    let whole = self.unary()?;
                    v = percent_of(v, whole, pos)?;
                    self.pct = None;
                } else {
                    self.pct = Some(v);
                    v = apply("/", v, Val::Int(100), pos)?;
                }
            }
            Ok(v)
        }

        fn at_of(&self) -> bool {
            matches!(&self.peek().tok, Tok::Ident(n) if n.eq_ignore_ascii_case("of"))
        }

        /// Whether the next token is a `%` with no right operand. Before `+` / `-`, which may also
        /// be a sign, the spacing decides: `10% + 5` is a percentage, `10 % -3` a remainder.
        fn at_percent(&self) -> bool {
            let (Tok::Op("%"), Some(next)) = (&self.peek().tok, self.toks.get(self.i + 1)) else { return false };
            match &next.tok {
                Tok::End | Tok::RParen | Tok::Comma => true,
                Tok::Ident(n) => n.eq_ignore_ascii_case("of"),
                Tok::Op("+" | "-") => {
                    let touches = self.i > 0 && self.toks[self.i - 1].pos + self.toks[self.i - 1].text.chars().count() == self.peek().pos;
                    touches && self.toks.get(self.i + 2).is_some_and(|t| t.pos > next.pos + 1)
                }
                Tok::Op(o) => matches!(*o, "*" | "/" | "//" | "%" | "&" | "|" | "^" | "<<" | ">>"),
                _ => false,
            }
        }

        fn unary(&mut self) -> Result<Val, CalcError> {
            if self.depth >= MAX_DEPTH {
                return err(self.peek().pos, ErrKind::TooDeep);
            }
            self.depth += 1;
            let r = self.unary_inner();
            self.depth -= 1;
            r
        }

        fn unary_inner(&mut self) -> Result<Val, CalcError> {
            if let Some(op) = self.peek_op(&["-", "+", "~"]) {
                let pos = self.bump().pos;
                let v = self.unary()?;
                return match op {
                    "-" => match v {
                        Val::Int(x) => x.checked_neg().map(Val::Int).ok_or(CalcError { pos, kind: ErrKind::Overflow }),
                        Val::Float(f) => Ok(Val::Float(-f)),
                    },
                    "~" => Ok(Val::Int(!to_int(v, "~", pos)?)),
                    _ => Ok(v),
                };
            }
            self.power()
        }

        fn power(&mut self) -> Result<Val, CalcError> {
            let mut base = self.atom()?;
            // Postfix factorial binds tighter than `**`: 3!**2 is 36.
            while self.peek_op(&["!"]).is_some() {
                let pos = self.bump().pos;
                base = factorial(base, pos)?;
            }
            if self.peek_op(&["**"]).is_some() {
                let pos = self.bump().pos;
                let exp = self.unary()?;
                return pow(base, exp, pos);
            }
            Ok(base)
        }

        fn close(&mut self, open: usize) -> Result<(), CalcError> {
            let t = self.bump();
            match t.tok {
                Tok::RParen => Ok(()),
                Tok::End => err(open, ErrKind::UnclosedParen),
                _ => err(t.pos, ErrKind::Unexpected(t.text)),
            }
        }

        fn atom(&mut self) -> Result<Val, CalcError> {
            let t = self.bump();
            match t.tok {
                Tok::Num(v) => Ok(v),
                Tok::LParen => {
                    let v = self.expr()?;
                    self.close(t.pos)?;
                    Ok(v)
                }
                Tok::Ident(name) => {
                    let lower = name.to_lowercase();
                    if self.peek().tok == Tok::LParen {
                        let open = self.bump().pos;
                        let mut args = Vec::new();
                        if self.peek().tok != Tok::RParen {
                            loop {
                                args.push(self.expr()?);
                                if self.peek().tok == Tok::Comma {
                                    self.bump();
                                } else {
                                    break;
                                }
                            }
                        }
                        self.close(open)?;
                        if !FUNCS.contains(&lower.as_str()) {
                            return err(t.pos, ErrKind::UnknownName(name));
                        }
                        return call(&lower, &args, t.pos);
                    }
                    match lower.as_str() {
                        "pi" | "π" => Ok(Val::Float(std::f64::consts::PI)),
                        "e" => Ok(Val::Float(std::f64::consts::E)),
                        "tau" => Ok(Val::Float(std::f64::consts::TAU)),
                        "ans" => self.ans.ok_or(CalcError { pos: t.pos, kind: ErrKind::NoAns }),
                        l if FUNCS.contains(&l) => err(t.pos, ErrKind::NeedParen(lower)),
                        _ => match self.vars.get(&name) {
                            Some(v) => Ok(*v),
                            None => err(t.pos, ErrKind::UnknownName(name)),
                        },
                    }
                }
                Tok::End => err(t.pos, ErrKind::UnexpectedEnd),
                _ => err(t.pos, ErrKind::Unexpected(t.text)),
            }
        }
    }

    /// The words and numbers of `c` outside function calls, each with the commas right inside it.
    /// Inside a call a comma separates.
    fn loose_words(c: &[char]) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        // The open brackets: true for those of a call.
        let mut open: Vec<bool> = Vec::new();
        let mut i = 0;
        while i < c.len() {
            if c[i] == '(' {
                let before = c[..i].iter().rev().find(|x| !x.is_whitespace());
                open.push(before.is_some_and(|x| x.is_alphanumeric() || *x == '_'));
            } else if c[i] == ')' {
                open.pop();
            }
            if !c[i].is_alphanumeric() && !matches!(c[i], '_' | '.') {
                i += 1;
                continue;
            }
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || matches!(c[i], '_' | '.') || (c[i] == ',' && c.get(i + 1).is_some_and(char::is_ascii_digit))) {
                i += 1;
            }
            if !open.contains(&true) {
                out.push(start..i);
            }
        }
        out
    }

    /// "1,234,567": digits in thousands with `sep` between them.
    fn grouped(num: &str, sep: char) -> bool {
        let mut groups = num.split(sep);
        let head = groups.next().unwrap_or("");
        num.contains(sep) && (1..=3).contains(&head.len()) && !head.starts_with('0') && groups.all(|g| g.len() == 3) && num.chars().all(|x| x == sep || x.is_ascii_digit())
    }

    /// The first number written the Vietnamese way ("1,5", "1.234,5", "1.250.000"), which no line
    /// can hold here, and the line with all of them written with a dot. No such line when another
    /// number in it can be read two ways ("1,234", "1.234"): that would be a guess.
    fn comma_style(src: &str) -> Option<(CalcError, Option<String>)> {
        if !src.contains([',', '.']) {
            return None;
        }
        let c: Vec<char> = src.chars().collect();
        let (mut first, mut unsure) = (None, false);
        let (mut out, mut at) = (String::new(), 0);
        for r in loose_words(&c) {
            let word: String = c[r.clone()].iter().collect();
            let (num, rest) = word.split_at(word.find(|x: char| !x.is_ascii_digit() && x != ',' && x != '.').unwrap_or(word.len()));
            let (int, frac) = num.split_once(',').map_or((num, None), |(i, f)| (i, Some(f)));
            let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
            let dots = grouped(int, '.');
            let (kind, mark, fixed) = match frac {
                Some(f) if !grouped(num, ',') && digits(f) && (dots || digits(int)) && !rest.contains(',') => (ErrKind::DecimalComma, int.len(), format!("{}.{f}", int.replace('.', ""))),
                None if dots && int.matches('.').count() > 1 && !rest.contains(',') => (ErrKind::DotGroups, int.find('.').unwrap_or(0), int.replace('.', "")),
                _ => {
                    unsure |= frac.is_some() || dots || rest.contains(',');
                    continue;
                }
            };
            first.get_or_insert(CalcError { pos: r.start + mark, kind });
            out.extend(&c[at..r.start]);
            out.push_str(&fixed);
            out.push_str(rest);
            at = r.end;
        }
        out.extend(&c[at..]);
        first.map(|e| (e, (!unsure).then_some(out)))
    }

    /// The line `src` with its decimal commas turned into dots, when that is what is wrong with it.
    pub fn comma_fix(src: &str) -> Option<String> {
        comma_style(src)?.1
    }

    /// "1,250,000 * 2": the commas that group thousands turned into `_`, which the lexer skips (one
    /// character for one, so error positions stay). Inside a function call a comma separates.
    fn ungroup(src: &str) -> String {
        if !src.contains(',') {
            return src.to_string();
        }
        let mut c: Vec<char> = src.chars().collect();
        for r in loose_words(&c) {
            let int = c[r.clone()].iter().take_while(|x| x.is_ascii_digit() || **x == ',').count();
            let word: String = c[r.start..r.start + int].iter().collect();
            if grouped(&word, ',') && !c[r.start + int..r.end].contains(&',') {
                for x in &mut c[r.start..r.start + int] {
                    if *x == ',' {
                        *x = '_';
                    }
                }
            }
        }
        c.into_iter().collect()
    }

    /// Evaluates an expression; `ans` is the value of the name `ans` (the last result).
    pub fn eval(src: &str, ans: Option<Val>) -> Result<Val, CalcError> {
        eval_vars(src, ans, &Vars::new())
    }

    /// Like `eval`, with user variables.
    pub fn eval_vars(src: &str, ans: Option<Val>, vars: &Vars) -> Result<Val, CalcError> {
        if src.trim().is_empty() {
            return err(0, ErrKind::Empty);
        }
        if let Some((e, _)) = comma_style(src) {
            return Err(e);
        }
        let toks = lex(&ungroup(src))?;
        let mut p = Parser { toks: &toks, i: 0, ans, vars, depth: 0, pct: None };
        let v = p.expr()?;
        let t = p.peek();
        match t.tok {
            Tok::End => Ok(v),
            Tok::RParen => err(t.pos, ErrKind::UnmatchedParen),
            _ => err(t.pos, ErrKind::Unexpected(t.text.clone())),
        }
    }

    fn fin(r: f64, pos: usize) -> Result<Val, CalcError> {
        if r.is_nan() {
            err(pos, ErrKind::Domain("NaN"))
        } else if r.is_infinite() {
            err(pos, ErrKind::FloatOverflow)
        } else {
            Ok(Val::Float(r))
        }
    }

    /// `p` per cent of `x`; exact for integers that divide evenly.
    fn percent_of(p: Val, x: Val, pos: usize) -> Result<Val, CalcError> {
        apply("/", apply("*", x, p, pos)?, Val::Int(100), pos)
    }

    /// A float this close to the i128 limits is not converted (the cast would saturate).
    const I128_SAFE: f64 = 1.7e38;

    fn to_int(v: Val, op: &'static str, pos: usize) -> Result<i128, CalcError> {
        match v {
            Val::Int(x) => Ok(x),
            Val::Float(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < I128_SAFE => Ok(f as i128),
            Val::Float(_) => err(pos, ErrKind::NeedInteger(op)),
        }
    }

    /// A number as people write it: `m` × 10^-`k`. None past 15 significant digits: a float with
    /// more is the rounded result of something (1 / 3), not a decimal somebody typed.
    fn decimal(v: Val) -> Option<(i128, u32)> {
        let f = match v {
            Val::Int(i) => return (i.unsigned_abs() < 10u128.pow(30)).then_some((i, 0)),
            Val::Float(f) if f.is_finite() => f,
            Val::Float(_) => return None,
        };
        let s = format!("{f:e}");
        let (m, e) = s.split_once('e')?;
        let e: i32 = e.parse().ok()?;
        let frac = m.split_once('.').map_or(0, |x| x.1.len()) as i32;
        let digits = m.replace('.', "");
        if digits.trim_start_matches('-').len() > 15 {
            return None;
        }
        let m: i128 = digits.parse().ok()?;
        match e - frac {
            up @ 0..=30 => m.checked_mul(10i128.pow(up as u32)).map(|m| (m, 0)),
            down @ -30..=-1 => Some((m, down.unsigned_abs())),
            _ => None,
        }
    }

    /// `a op b` worked out in decimal and rounded once, as on paper: 0.1 + 0.2 is 0.3, 0.3 - 0.1 * 3
    /// is 0 and 0.3 // 0.1 is 3 (in binary floats 5.6e-17 is left over and the last one is 2).
    /// None when a number is not a short decimal or the sum does not fit.
    fn decimal_op(op: &str, a: Val, b: Val) -> Option<f64> {
        let ((x, kx), (y, ky)) = (decimal(a)?, decimal(b)?);
        let value = |m: i128, k: u32| format!("{m}e-{k}").parse::<f64>().ok();
        if op == "*" {
            return value(x.checked_mul(y)?, kx + ky);
        }
        let k = kx.max(ky);
        let x = x.checked_mul(10i128.checked_pow(k - kx)?)?;
        let y = y.checked_mul(10i128.checked_pow(k - ky)?)?;
        match op {
            "+" => value(x.checked_add(y)?, k),
            "-" => value(x.checked_sub(y)?, k),
            "%" => value(x.checked_rem(y)?, k),
            "//" => {
                let (q, r) = (x.checked_div(y)?, x.checked_rem(y)?);
                Some(if r != 0 && ((r < 0) != (y < 0)) { q - 1 } else { q } as f64)
            }
            "/" => {
                if y == 0 {
                    return None;
                }
                let g = i128::try_from(gcd(x.unsigned_abs(), y.unsigned_abs())).ok()?;
                let (n, d) = (x / g, y / g);
                // Both exact as floats: the quotient is rounded once.
                (d.abs() == 1 || (n.abs() < 1 << 53 && d.abs() < 1 << 53)).then(|| n as f64 / d as f64)
            }
            _ => None,
        }
    }

    /// `a op b` (+ - * /) on plain numbers: in decimal when both are short, else in floats.
    pub fn arith(op: &str, a: f64, b: f64) -> f64 {
        decimal_op(op, Val::Float(a), Val::Float(b)).unwrap_or_else(|| match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            _ => a / b,
        })
    }

    fn apply(op: &'static str, a: Val, b: Val, pos: usize) -> Result<Val, CalcError> {
        use Val::*;
        let overflow = CalcError { pos, kind: ErrKind::Overflow };
        if matches!((a, b), (Float(_), _) | (_, Float(_))) {
            if let Some(r) = decimal_op(op, a, b).filter(|r| r.is_finite()) {
                return Ok(Float(r));
            }
        }
        match op {
            "+" | "-" | "*" => match (a, b) {
                (Int(x), Int(y)) => match op {
                    "+" => x.checked_add(y),
                    "-" => x.checked_sub(y),
                    _ => x.checked_mul(y),
                }
                .map(Int)
                .ok_or(overflow),
                _ => {
                    let (x, y) = (a.as_f64(), b.as_f64());
                    fin(
                        match op {
                            "+" => x + y,
                            "-" => x - y,
                            _ => x * y,
                        },
                        pos,
                    )
                }
            },
            "/" | "//" | "%" => {
                if b.as_f64() == 0.0 {
                    return err(pos, ErrKind::DivZero);
                }
                match (a, b) {
                    (Int(x), Int(y)) => match op {
                        "/" => match x.checked_rem(y) {
                            Some(r) if r != 0 => Ok(Float(x as f64 / y as f64)),
                            _ => x.checked_div(y).map(Int).ok_or(overflow),
                        },
                        "//" => {
                            let q = x.checked_div(y).ok_or(overflow)?;
                            let r = x - q * y;
                            Ok(Int(if r != 0 && ((r < 0) != (y < 0)) { q - 1 } else { q }))
                        }
                        _ => x.checked_rem(y).map(Int).ok_or(overflow),
                    },
                    _ => {
                        let (x, y) = (a.as_f64(), b.as_f64());
                        fin(
                            match op {
                                "/" => x / y,
                                "//" => (x / y).floor(),
                                _ => x % y,
                            },
                            pos,
                        )
                    }
                }
            }
            "&" | "|" | "^" => {
                let (x, y) = (to_int(a, op, pos)?, to_int(b, op, pos)?);
                Ok(Int(match op {
                    "&" => x & y,
                    "|" => x | y,
                    _ => x ^ y,
                }))
            }
            "<<" | ">>" => {
                let (x, n) = (to_int(a, op, pos)?, to_int(b, op, pos)?);
                if !(0..128).contains(&n) {
                    return err(pos, ErrKind::ShiftRange);
                }
                let n = n as u32;
                if op == ">>" {
                    return Ok(Int(x >> n));
                }
                let r = x << n;
                if (r >> n) != x {
                    return Err(overflow);
                }
                Ok(Int(r))
            }
            _ => err(pos, ErrKind::Unexpected(op.to_string())),
        }
    }

    fn pow(a: Val, b: Val, pos: usize) -> Result<Val, CalcError> {
        let overflow = CalcError { pos, kind: ErrKind::Overflow };
        match (a, b) {
            // 0 to a negative power is 1 / 0.
            _ if a.as_f64() == 0.0 && b.as_f64() < 0.0 => err(pos, ErrKind::DivZero),
            (Val::Int(x), Val::Int(y)) if y >= 0 => match x {
                0 => Ok(Val::Int(if y == 0 { 1 } else { 0 })),
                1 => Ok(Val::Int(1)),
                -1 => Ok(Val::Int(if y % 2 == 0 { 1 } else { -1 })),
                _ => {
                    let e = u32::try_from(y).map_err(|_| overflow.clone())?;
                    x.checked_pow(e).map(Val::Int).ok_or(overflow)
                }
            },
            _ => {
                let r = a.as_f64().powf(b.as_f64());
                if r.is_nan() {
                    return err(pos, ErrKind::Domain("**"));
                }
                fin(r, pos)
            }
        }
    }

    /// The integer square root of `x` when `x` is a perfect square.
    fn exact_sqrt(x: i128) -> Option<i128> {
        if x < 0 {
            return None;
        }
        // In integers: past 2^106 the root of the f64 is off by more than one.
        let r = x.isqrt();
        (r * r == x).then_some(r)
    }

    fn call(name: &str, args: &[Val], pos: usize) -> Result<Val, CalcError> {
        let n = args.len();
        let want = |min: usize, max: usize| -> Result<(), CalcError> {
            if n < min || n > max {
                err(pos, ErrKind::ArgCount { name: name.to_string(), min, max })
            } else {
                Ok(())
            }
        };
        let x = || args[0].as_f64();
        match name {
            "sqrt" => {
                want(1, 1)?;
                if x() < 0.0 {
                    return err(pos, ErrKind::Domain("sqrt"));
                }
                if let Val::Int(i) = args[0] {
                    if let Some(r) = exact_sqrt(i) {
                        return Ok(Val::Int(r));
                    }
                }
                fin(x().sqrt(), pos)
            }
            "cbrt" => {
                want(1, 1)?;
                if let Val::Int(i) = args[0] {
                    let r = (i as f64).cbrt().round() as i128;
                    if let Some(k) = (r - 1..=r + 1).find(|k| k.checked_mul(*k).and_then(|k2| k2.checked_mul(*k)) == Some(i)) {
                        return Ok(Val::Int(k));
                    }
                }
                fin(x().cbrt(), pos)
            }
            "sign" => {
                want(1, 1)?;
                Ok(match args[0] {
                    Val::Int(i) => Val::Int(i.signum()),
                    Val::Float(f) => Val::Int(if f > 0.0 { 1 } else if f < 0.0 { -1 } else { 0 }),
                })
            }
            "trunc" => {
                want(1, 1)?;
                match args[0] {
                    Val::Int(i) => Ok(Val::Int(i)),
                    Val::Float(f) => Ok(if f.abs() < I128_SAFE { Val::Int(f.trunc() as i128) } else { Val::Float(f.trunc()) }),
                }
            }
            "log2" => {
                want(1, 1)?;
                if x() <= 0.0 {
                    return err(pos, ErrKind::Domain("log2"));
                }
                if let Val::Int(i) = args[0] {
                    if i.count_ones() == 1 {
                        return Ok(Val::Int(i.trailing_zeros() as i128));
                    }
                }
                fin(x().log2(), pos)
            }
            "asin" | "acos" => {
                want(1, 1)?;
                if !(-1.0..=1.0).contains(&x()) {
                    return err(pos, ErrKind::Domain(if name == "asin" { "asin" } else { "acos" }));
                }
                fin(if name == "asin" { x().asin() } else { x().acos() }, pos)
            }
            "atan" => {
                want(1, 1)?;
                fin(x().atan(), pos)
            }
            "atan2" => {
                want(2, 2)?;
                fin(args[0].as_f64().atan2(args[1].as_f64()), pos)
            }
            "deg" | "rad" => {
                want(1, 1)?;
                fin(if name == "deg" { x().to_degrees() } else { x().to_radians() }, pos)
            }
            "fact" => {
                want(1, 1)?;
                factorial(args[0], pos)
            }
            "ncr" | "npr" => {
                want(2, 2)?;
                let op: &'static str = if name == "ncr" { "ncr" } else { "npr" };
                let (n, k) = (to_int(args[0], op, pos)?, to_int(args[1], op, pos)?);
                if n < 0 || k < 0 {
                    return err(pos, ErrKind::Domain(op));
                }
                if k > n {
                    return Ok(Val::Int(0));
                }
                // Past i128 the rest goes on as a float, like a factorial: ncr(200, 100) is 9.05e58.
                // It stops at the f64 limit, about 1000 steps at most.
                let float = |r: i128, from: i128, to: i128, ncr: bool| {
                    let mut f = r as f64;
                    for j in from..to {
                        f *= (n - j) as f64;
                        if ncr {
                            f /= (j + 1) as f64;
                        }
                        if f.is_infinite() {
                            break;
                        }
                    }
                    fin(f, pos)
                };
                let mut r: i128 = 1;
                if name == "ncr" {
                    // C(n, k) = C(n, n − k). Each step r · (n − i) / (i + 1) is a whole number; the
                    // gcd split keeps the product small enough not to overflow early.
                    let k = k.min(n - k);
                    for i in 0..k {
                        let g = gcd(r as u128, (i + 1) as u128) as i128;
                        let (r1, d) = (r / g, (i + 1) / g);
                        match r1.checked_mul((n - i) / d) {
                            Some(x) => r = x,
                            None => return float(r, i, k, true),
                        }
                    }
                } else {
                    for i in 0..k {
                        match r.checked_mul(n - i) {
                            Some(x) => r = x,
                            None => return float(r, i, k, false),
                        }
                    }
                }
                Ok(Val::Int(r))
            }
            "popcnt" => {
                want(1, 1)?;
                let v = to_int(args[0], "popcnt", pos)?;
                if v < 0 {
                    return err(pos, ErrKind::Domain("popcnt"));
                }
                Ok(Val::Int(v.count_ones() as i128))
            }
            "rol" | "ror" => {
                want(2, 3)?;
                let op: &'static str = if name == "rol" { "rol" } else { "ror" };
                let v = to_int(args[0], op, pos)?;
                let n = to_int(args[1], op, pos)?;
                let bits = if args.len() == 3 { to_int(args[2], op, pos)? } else { 64 };
                if !(1..=64).contains(&bits) {
                    return err(pos, ErrKind::Domain(op));
                }
                Ok(Val::Int(rotate(v, n, bits as u32, name == "rol") as i128))
            }
            "abs" => {
                want(1, 1)?;
                match args[0] {
                    Val::Int(i) => i.checked_abs().map(Val::Int).ok_or(CalcError { pos, kind: ErrKind::Overflow }),
                    Val::Float(f) => Ok(Val::Float(f.abs())),
                }
            }
            "min" | "max" => {
                want(1, usize::MAX)?;
                let ints: Option<Vec<i128>> = args.iter().map(|a| if let Val::Int(i) = a { Some(*i) } else { None }).collect();
                if let Some(v) = ints {
                    let r = if name == "min" { v.into_iter().min() } else { v.into_iter().max() };
                    return Ok(Val::Int(r.unwrap_or(0)));
                }
                let it = args.iter().map(|a| a.as_f64());
                Ok(Val::Float(if name == "min" { it.fold(f64::INFINITY, f64::min) } else { it.fold(f64::NEG_INFINITY, f64::max) }))
            }
            "round" if n == 2 => {
                let dp = to_int(args[1], "round", pos)?;
                if !(0..=15).contains(&dp) {
                    return err(pos, ErrKind::Domain("round"));
                }
                Ok(match args[0] {
                    Val::Float(f) if f.abs() < 1e15 => Val::Float(fixed_dp(f, dp as usize).parse().unwrap_or(f)),
                    v => v,
                })
            }
            "round" | "floor" | "ceil" => {
                want(1, if name == "round" { 2 } else { 1 })?;
                match args[0] {
                    Val::Int(i) => Ok(Val::Int(i)),
                    Val::Float(f) => {
                        let r = match name {
                            "round" => f.round(),
                            "floor" => f.floor(),
                            _ => f.ceil(),
                        };
                        Ok(if r.abs() < I128_SAFE { Val::Int(r as i128) } else { Val::Float(r) })
                    }
                }
            }
            "log" => {
                want(1, 2)?;
                if x() <= 0.0 {
                    return err(pos, ErrKind::Domain("log"));
                }
                if n == 2 {
                    let b = args[1].as_f64();
                    if b <= 0.0 || b == 1.0 {
                        return err(pos, ErrKind::Domain("log"));
                    }
                    let r = x().ln() / b.ln();
                    // log(1000, 10) came out as 2.9999999999999996, so its floor was 2.
                    let whole = r.round();
                    let exact = (r - whole).abs() < 1e-9 && whole.abs() < 2000.0 && b.powi(whole as i32) == x();
                    return fin(if exact { whole } else { r }, pos);
                }
                fin(x().log10(), pos)
            }
            "ln" => {
                want(1, 1)?;
                if x() <= 0.0 {
                    return err(pos, ErrKind::Domain("ln"));
                }
                fin(x().ln(), pos)
            }
            "exp" => {
                want(1, 1)?;
                fin(x().exp(), pos)
            }
            "hypot" => {
                want(2, 2)?;
                fin(args[0].as_f64().hypot(args[1].as_f64()), pos)
            }
            "gcd" | "lcm" => {
                want(2, usize::MAX)?;
                let op: &'static str = if name == "gcd" { "gcd" } else { "lcm" };
                let mut acc: u128 = if name == "gcd" { 0 } else { 1 };
                for a in args {
                    let v = to_int(*a, op, pos)?.unsigned_abs();
                    acc = if name == "gcd" {
                        gcd(acc, v)
                    } else if acc == 0 || v == 0 {
                        0
                    } else {
                        (acc / gcd(acc, v)).checked_mul(v).ok_or(CalcError { pos, kind: ErrKind::Overflow })?
                    };
                }
                i128::try_from(acc).map(Val::Int).map_err(|_| CalcError { pos, kind: ErrKind::Overflow })
            }
            "sin" | "cos" | "tan" => {
                want(1, 1)?;
                let r = match name {
                    "sin" => x().sin(),
                    "cos" => x().cos(),
                    _ => x().tan(),
                };
                // sin(pi) is 1.2e-16 only because pi is rounded: smaller than the rounding error of
                // the angle itself, the result is 0. Not for big angles, where that error covers
                // every result (sin(1e16) came out as 0).
                let near_zero = |r: f64| matches!(args[0], Val::Float(_)) && (1.0..1e6).contains(&x().abs()) && r.abs() <= x().abs() * f64::EPSILON;
                // tan(pi / 2) has no value: it was shown as 1.6e16.
                if name == "tan" && near_zero(x().cos()) {
                    return err(pos, ErrKind::Domain("tan"));
                }
                fin(if near_zero(r) { 0.0 } else { r }, pos)
            }
            "pct" | "pctof" | "pctchg" => {
                want(2, 2)?;
                let (a, b) = (args[0].as_f64(), args[1].as_f64());
                match name {
                    "pct" if b == 0.0 => err(pos, ErrKind::DivZero),
                    "pct" => fin(arith("/", arith("*", a, 100.0), b), pos),
                    "pctof" => fin(arith("/", arith("*", a, b), 100.0), pos),
                    _ if a == 0.0 => err(pos, ErrKind::DivZero),
                    _ => fin(arith("/", arith("*", arith("-", b, a), 100.0), a.abs()), pos),
                }
            }
            _ => err(pos, ErrKind::UnknownName(name.to_string())),
        }
    }

    /// `n!` for an integer n ≥ 0: exact while it fits i128 (n ≤ 33), a float up to 170!.
    fn factorial(v: Val, pos: usize) -> Result<Val, CalcError> {
        let n = to_int(v, "!", pos)?;
        if n < 0 {
            return err(pos, ErrKind::Domain("!"));
        }
        if n > 170 {
            return err(pos, ErrKind::FloatOverflow);
        }
        let mut acc: i128 = 1;
        for k in 2..=n {
            match acc.checked_mul(k) {
                Some(a) => acc = a,
                None => {
                    let f = (k..=n).fold(acc as f64, |a, j| a * j as f64);
                    return fin(f, pos);
                }
            }
        }
        Ok(Val::Int(acc))
    }

    /// The low `bits` bits (1..=64) of `v` rotated by `n` (left when `left`; a negative n turns
    /// the other way), read back unsigned.
    pub fn rotate(v: i128, n: i128, bits: u32, left: bool) -> u128 {
        let m = mask(bits);
        let u = (v as u128) & m;
        let b = bits as i128;
        let r = n.rem_euclid(b);
        let n = (if left { r } else { (b - r) % b }) as u32;
        if n == 0 {
            return u;
        }
        ((u << n) | (u >> (bits - n))) & m
    }

    fn gcd(mut a: u128, mut b: u128) -> u128 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }

    // ---------- formatting ----------

    /// The low `bits` bits set (bits ≤ 64 in practice).
    pub fn mask(bits: u32) -> u128 {
        if bits >= 128 { u128::MAX } else { (1u128 << bits) - 1 }
    }

    /// `v` as a `bits`-bit word read back as signed (two's complement) or unsigned.
    pub fn word_value(v: i128, bits: u32, signed: bool) -> i128 {
        let u = (v as u128) & mask(bits);
        if signed && bits > 0 && bits < 128 && (u >> (bits - 1)) & 1 == 1 {
            (u as i128) - (1i128 << bits)
        } else {
            u as i128
        }
    }

    /// Whether `v` fits a `bits`-bit word without being cut.
    pub fn fits(v: i128, bits: u32, signed: bool) -> bool {
        if signed {
            let half = 1i128 << (bits - 1);
            (-half..half).contains(&v)
        } else {
            v >= 0 && (v as u128) <= mask(bits)
        }
    }

    /// `u` in `radix` (2..=36), upper-case letters.
    pub fn radix_digits(mut u: u128, radix: u32) -> String {
        if u == 0 {
            return "0".into();
        }
        let mut out = Vec::new();
        while u > 0 {
            let d = (u % radix as u128) as u32;
            out.push(std::char::from_digit(d, radix).unwrap_or('?').to_ascii_uppercase());
            u /= radix as u128;
        }
        out.iter().rev().collect()
    }

    /// Groups `s` in runs of `n` from the right, separated by spaces.
    pub fn group(s: &str, n: usize) -> String {
        let c: Vec<char> = s.chars().collect();
        let mut out = String::new();
        for (i, ch) in c.iter().enumerate() {
            if i > 0 && (c.len() - i) % n == 0 {
                out.push(' ');
            }
            out.push(*ch);
        }
        out
    }

    /// `v` as a `bits`-bit word in `radix` (2, 8, 10 or 16): decimal is signed or unsigned, the
    /// others show the raw bits (two's complement for negatives); hex and binary are grouped by 4.
    pub fn format_base(v: i128, radix: u32, bits: u32, signed: bool) -> String {
        let u = (v as u128) & mask(bits);
        match radix {
            10 => word_value(v, bits, signed).to_string(),
            2 => {
                let mut s = radix_digits(u, 2);
                while s.len() % 4 != 0 {
                    s.insert(0, '0');
                }
                group(&s, 4)
            }
            16 => group(&radix_digits(u, 16), 4),
            r => radix_digits(u, r),
        }
    }

    /// `v` as a literal the parser reads back: 0x / 0b / 0o for non-negative values in those
    /// bases, plain decimal otherwise.
    pub fn literal(v: i128, radix: u32) -> String {
        let prefix = match radix {
            16 => "0x",
            2 => "0b",
            8 => "0o",
            _ => return v.to_string(),
        };
        if v < 0 { v.to_string() } else { format!("{prefix}{}", radix_digits(v as u128, radix)) }
    }

    /// 2^53: up to here a float holds every whole number.
    pub const WHOLE_EXACT: f64 = 9_007_199_254_740_992.0;

    /// A float to 15 significant digits (so 0.1 + 0.2 shows 0.3), exponent form when very large
    /// or very small.
    pub fn fmt_float(f: f64) -> String {
        if f == 0.0 {
            return "0".into();
        }
        if !f.is_finite() {
            return f.to_string();
        }
        // Whole numbers a float holds exactly keep every digit: 2 ** 53 as a float ended in …990.
        if f.fract() == 0.0 && f.abs() <= WHOLE_EXACT {
            return (f as i128).to_string();
        }
        if (1e15..WHOLE_EXACT).contains(&f.abs()) {
            return format!("{f}");
        }
        let r: f64 = format!("{f:.14e}").parse().unwrap_or(f);
        let a = r.abs();
        if !(1e-7..1e16).contains(&a) { format!("{r:e}") } else { format!("{r}") }
    }

    /// `fmt_float` when that loses nothing but binary noise (0.3 for 0.1 + 0.2), else every digit:
    /// 1 / 3 put back in the input as 0.333333333333333 gave 0.999999999999999 when tripled.
    pub fn fmt_full(f: f64) -> String {
        let s = fmt_float(f);
        let digits = s.split('e').next().unwrap_or("").bytes().filter(u8::is_ascii_digit).skip_while(|b| *b == b'0').count();
        if digits < 14 || s.parse::<f64>() == Ok(f) { s } else { format!("{f:?}") }
    }

    /// `x` with exactly `dp` decimals, rounded half away from zero on its 15-significant-digit
    /// decimal form, the way people round: 2.5 → "3", 1.005 → "1.01", 0.125 → "0.13" (Rust's
    /// own `{:.2}` rounds the binary value half to even and gives "2", "1.00" and "0.12"). No
    /// "-0.00": a value that rounds to zero has no sign.
    pub fn fixed_dp(x: f64, dp: usize) -> String {
        if !x.is_finite() {
            return x.to_string();
        }
        let a = x.abs();
        // More than 15 digits asked for: take the float's own digits when it holds them, else the
        // cents of 123456789012345.67 and the last digit of 1234567890123456 became zeros.
        let step = 10f64.powi(-(dp.min(300) as i32));
        let ulp = f64::from_bits(a.to_bits() + 1) - a;
        let long = a >= 1.0 && a.log10().floor() + 1.0 + dp as f64 > 15.0;
        let own = long && ((a.fract() == 0.0 && a <= WHOLE_EXACT) || ulp * 4.0 <= step || (dp <= 2 && ulp <= step * 2.0));
        let sci = if own { format!("{a:e}") } else { format!("{a:.14e}") };
        let (m, e) = sci.split_once('e').unwrap_or((&sci, "0"));
        let exp: i64 = e.parse().unwrap_or(0);
        let digits: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
        // How many of the significant digits stay: the value is (kept digits) × 10^-dp.
        let k = exp + 1 + dp as i64;
        let mut kept: Vec<u8> = if k <= 0 { Vec::new() } else { digits.iter().take(k as usize).copied().collect() };
        while (kept.len() as i64) < k {
            kept.push(0);
        }
        let next = if k < 0 { 0 } else { digits.get(k as usize).copied().unwrap_or(0) };
        if next >= 5 {
            let mut i = kept.len();
            loop {
                if i == 0 {
                    kept.insert(0, 1);
                    break;
                }
                i -= 1;
                if kept[i] == 9 {
                    kept[i] = 0;
                } else {
                    kept[i] += 1;
                    break;
                }
            }
        }
        let mut s: String = kept.iter().map(|d| (b'0' + d) as char).collect();
        if s.len() < dp + 1 {
            s = format!("{}{s}", "0".repeat(dp + 1 - s.len()));
        }
        let sign = if x < 0.0 && s.bytes().any(|b| b != b'0') { "-" } else { "" };
        let (int, frac) = s.split_at(s.len() - dp);
        if dp == 0 { format!("{sign}{int}") } else { format!("{sign}{int}.{frac}") }
    }

    pub fn fmt_val(v: Val) -> String {
        match v {
            Val::Int(i) => i.to_string(),
            Val::Float(f) => fmt_float(f),
        }
    }

    /// The integer the bit views show for a value, and whether it is exact (false: a float cut
    /// to its integer part). None for floats too big for i128.
    pub fn int_view(v: Val) -> Option<(i128, bool)> {
        match v {
            Val::Int(i) => Some((i, true)),
            Val::Float(f) if f.is_finite() && f.abs() < I128_SAFE => Some((f.trunc() as i128, f.fract() == 0.0)),
            Val::Float(_) => None,
        }
    }

    /// Reads an integer written in `radix` (2..=36): optional sign, spaces and `_` ignored, and a
    /// 0x / 0b / 0o prefix switches the base when its letter is not a digit of `radix`.
    /// Returns the value and the base used.
    pub fn parse_in_base(s: &str, radix: u32) -> Result<(i128, u32), CalcError> {
        let c: Vec<(usize, char)> = s.chars().enumerate().filter(|(_, ch)| !ch.is_whitespace() && *ch != '_').collect();
        if c.is_empty() {
            return err(0, ErrKind::Empty);
        }
        let mut i = 0;
        let neg = matches!(c[0].1, '-' | '−');
        if neg || c[0].1 == '+' {
            i = 1;
        }
        let mut radix = radix;
        if i + 1 < c.len() && c[i].1 == '0' {
            let r = match c[i + 1].1.to_ascii_lowercase() {
                // In bases above 33 'x' is a digit, as 'b' is above 11 and 'o' above 24.
                'x' if radix <= 33 => Some(16),
                'b' if radix <= 11 => Some(2),
                'o' if radix <= 24 => Some(8),
                _ => None,
            };
            if let Some(r) = r {
                radix = r;
                i += 2;
            }
        }
        if i >= c.len() {
            return err(c.last().map_or(0, |x| x.0), ErrKind::BadNumber);
        }
        let mut acc: u128 = 0;
        for &(pos, ch) in &c[i..] {
            let Some(d) = ch.to_digit(radix) else { return err(pos, ErrKind::BadDigit(ch, radix)) };
            acc = acc.checked_mul(radix as u128).and_then(|a| a.checked_add(d as u128)).ok_or(CalcError { pos: 0, kind: ErrKind::NumberTooBig })?;
        }
        let v = if neg {
            if acc == 1u128 << 127 { i128::MIN } else { -(i128::try_from(acc).map_err(|_| CalcError { pos: 0, kind: ErrKind::NumberTooBig })?) }
        } else {
            i128::try_from(acc).map_err(|_| CalcError { pos: 0, kind: ErrKind::NumberTooBig })?
        };
        Ok((v, radix))
    }

    /// `v` in `radix` with a leading minus for negatives.
    pub fn signed_radix(v: i128, radix: u32) -> String {
        let s = radix_digits(v.unsigned_abs(), radix);
        if v < 0 { format!("-{s}") } else { s }
    }

    // ---------- units ----------

    /// Data sizes: key and bytes per unit.
    pub const DATA: &[(&str, f64)] = &[
        ("bit", 0.125),
        ("B", 1.0),
        ("KB", 1e3),
        ("MB", 1e6),
        ("GB", 1e9),
        ("TB", 1e12),
        ("PB", 1e15),
        ("KiB", 1024.0),
        ("MiB", 1_048_576.0),
        ("GiB", 1_073_741_824.0),
        ("TiB", 1_099_511_627_776.0),
        ("PiB", 1_125_899_906_842_624.0),
        ("Kbit", 125.0),
        ("Mbit", 125e3),
        ("Gbit", 125e6),
        // Added later, so at the end: the saved converter unit is an index into this table.
        ("EB", 1e18),
        ("EiB", 1_152_921_504_606_846_976.0),
        ("Tbit", 125e9),
    ];

    /// Durations: key and seconds per unit (a year is 365 days).
    pub const TIME: &[(&str, f64)] = &[
        ("ns", 1e-9),
        ("µs", 1e-6),
        ("ms", 1e-3),
        ("s", 1.0),
        ("min", 60.0),
        ("h", 3600.0),
        ("d", 86400.0),
        ("wk", 604_800.0),
        ("y", 31_536_000.0),
    ];

    pub fn convert(v: f64, from: f64, to: f64) -> f64 {
        arith("/", arith("*", v, from), to)
    }

    /// Up to `dp` decimals, trailing zeros dropped.
    pub fn short(x: f64, dp: usize) -> String {
        let s = fixed_dp(x, dp);
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    }

    /// A byte count in the largest unit that keeps it ≥ 1: KiB… (IEC) or KB… (SI).
    pub fn human_bytes(b: f64, iec: bool) -> String {
        let (x, unit) = bytes_scaled(b, iec);
        // Rounding may reach the next unit: 999,999 B is "1 MB", not "1000 KB".
        let up = if iec { 1024.0 } else { 1000.0 };
        let (x, unit) = if !unit.starts_with('E') && short(x, 2).parse::<f64>().is_ok_and(|r| r >= up) { (1.0, bytes_scaled(b * 1.01, iec).1) } else { (x, unit) };
        format!("{}{} {unit}", if b < 0.0 { "-" } else { "" }, short(x, 2))
    }

    /// |b| in the unit `human_bytes` picks, and that unit.
    fn bytes_scaled(b: f64, iec: bool) -> (f64, &'static str) {
        let (base, units): (f64, [&str; 7]) = if iec { (1024.0, ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]) } else { (1000.0, ["B", "KB", "MB", "GB", "TB", "PB", "EB"]) };
        let mut x = b.abs();
        let mut i = 0;
        while x >= base && i < units.len() - 1 {
            x /= base;
            i += 1;
        }
        (x, units[i])
    }

    /// (negative, days, hours, minutes, seconds, nanoseconds) of a duration, or None when it is
    /// too long to split exactly.
    fn split_secs(secs: f64) -> Option<(bool, u128, u128, u128, u128, u128)> {
        if !secs.is_finite() || secs.abs() > 1e20 {
            return None;
        }
        // From the decimal form: times 1e9 a whole 1e15 s became …59.999999983 s.
        let a = secs.abs();
        let (whole, frac) = if a.fract() == 0.0 { (a as u128, 0) } else { fixed_dp(a, 9).split_once('.').and_then(|(w, f)| Some((w.parse().ok()?, f.parse().ok()?))).unwrap_or((a as u128, 0)) };
        let ns: u128 = whole * 1_000_000_000 + frac;
        let s_all = ns / 1_000_000_000;
        Some((secs < 0.0 && ns > 0, s_all / 86400, s_all % 86400 / 3600, s_all % 3600 / 60, s_all % 60, ns % 1_000_000_000))
    }

    fn secs_text(s: u128, ns: u128) -> String {
        if ns == 0 { s.to_string() } else { format!("{s}.{}", format!("{ns:09}").trim_end_matches('0')) }
    }

    /// "1d 2h 3m 4.5s".
    pub fn humanize(secs: f64) -> String {
        let Some((neg, d, h, m, s, ns)) = split_secs(secs) else { return format!("{} s", fmt_float(secs)) };
        let mut parts = Vec::new();
        if d > 0 {
            parts.push(format!("{d}d"));
        }
        if h > 0 {
            parts.push(format!("{h}h"));
        }
        if m > 0 {
            parts.push(format!("{m}m"));
        }
        if s > 0 || ns > 0 || parts.is_empty() {
            parts.push(format!("{}s", secs_text(s, ns)));
        }
        format!("{}{}", if neg { "-" } else { "" }, parts.join(" "))
    }

    /// ISO 8601 duration in days and time: "P1DT2H3M4.5S", "PT0S".
    pub fn iso8601(secs: f64) -> String {
        let Some((neg, d, h, m, s, ns)) = split_secs(secs) else { return "—".into() };
        let mut out = String::from(if neg { "-P" } else { "P" });
        if d > 0 {
            out.push_str(&format!("{d}D"));
        }
        if h > 0 || m > 0 || s > 0 || ns > 0 || d == 0 {
            out.push('T');
            if h > 0 {
                out.push_str(&format!("{h}H"));
            }
            if m > 0 {
                out.push_str(&format!("{m}M"));
            }
            if s > 0 || ns > 0 || (h == 0 && m == 0) {
                out.push_str(&format!("{}S", secs_text(s, ns)));
            }
        }
        out
    }

    // ---------- units in an expression ----------

    /// What a unit measures.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Dim {
        Data,
        Time,
    }

    /// The units of a calculator line: what they measure, whether IEC sizes (KiB…) were used, and
    /// the unit asked for with `to` / `in` (an index into DATA or TIME).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct UnitInfo {
        pub dim: Dim,
        pub iec: bool,
        pub target: Option<usize>,
    }

    impl UnitInfo {
        pub fn table(&self) -> &'static [(&'static str, f64)] {
            match self.dim {
                Dim::Data => DATA,
                Dim::Time => TIME,
            }
        }
    }

    /// DATA indexes in the order a list shows them: bit and B, then KB…EB, KiB…EiB and Kbit…Tbit,
    /// each group from small to large (the table itself keeps its saved order).
    pub fn data_order() -> Vec<usize> {
        let group = |k: &str| match k {
            "bit" | "B" => 0,
            _ if k.ends_with("iB") => 2,
            _ if k.ends_with("bit") => 3,
            _ => 1,
        };
        let mut idx: Vec<usize> = (0..DATA.len()).collect();
        idx.sort_by(|&a, &b| (group(DATA[a].0), DATA[a].1).partial_cmp(&(group(DATA[b].0), DATA[b].1)).unwrap_or(std::cmp::Ordering::Equal));
        idx
    }

    /// Whether DATA[i] is a power-of-1024 size (KiB…); "Kbit" has an 'i' too but is not one.
    fn is_iec(i: usize) -> bool {
        DATA[i].0.ends_with("iB")
    }

    /// A unit name: an exact DATA / TIME key, or a lower-case alias ("mb", "gib", "hours"…).
    pub fn unit_of(name: &str) -> Option<(Dim, usize)> {
        if let Some(i) = DATA.iter().position(|u| u.0 == name) {
            return Some((Dim::Data, i));
        }
        if let Some(i) = TIME.iter().position(|u| u.0 == name) {
            return Some((Dim::Time, i));
        }
        if name != name.to_lowercase() {
            return None;
        }
        let data = match name {
            "byte" | "bytes" => Some("B"),
            "bits" => Some("bit"),
            "kb" => Some("KB"),
            "mb" => Some("MB"),
            "gb" => Some("GB"),
            "tb" => Some("TB"),
            "pb" => Some("PB"),
            "kib" => Some("KiB"),
            "mib" => Some("MiB"),
            "gib" => Some("GiB"),
            "tib" => Some("TiB"),
            "pib" => Some("PiB"),
            "kbit" => Some("Kbit"),
            "mbit" => Some("Mbit"),
            "gbit" => Some("Gbit"),
            "tbit" => Some("Tbit"),
            "eb" => Some("EB"),
            "eib" => Some("EiB"),
            _ => None,
        };
        if let Some(k) = data {
            return DATA.iter().position(|u| u.0 == k).map(|i| (Dim::Data, i));
        }
        let time = match name {
            "us" => Some("µs"),
            "sec" | "secs" | "second" | "seconds" => Some("s"),
            // "m" as `humanize` writes it ("2h 45m"), so a shown duration reads back.
            "m" | "mins" | "minute" | "minutes" => Some("min"),
            "hr" | "hrs" | "hour" | "hours" => Some("h"),
            "day" | "days" => Some("d"),
            "w" | "week" | "weeks" => Some("wk"),
            "yr" | "yrs" | "year" | "years" => Some("y"),
            _ => None,
        };
        time.and_then(|k| TIME.iter().position(|u| u.0 == k)).map(|i| (Dim::Time, i))
    }

    /// A line with its units turned into plain arithmetic in base units (bytes, seconds):
    /// `5 MB` becomes `(5 * 1000000.0)`. `map` gives, for each character of `expr`, its position
    /// in the source, so errors still point at what the user typed.
    #[derive(Clone, Debug, PartialEq)]
    pub struct UnitExpr {
        pub expr: String,
        pub map: Vec<usize>,
        pub end: usize,
        pub info: UnitInfo,
    }

    fn ident_end(c: &[char], mut i: usize) -> usize {
        while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
            i += 1;
        }
        i
    }

    /// Rewrites the units of `src`; None when it has none (and no `to` / `in` unit at the end).
    pub fn unit_rewrite(src: &str) -> Result<Option<UnitExpr>, CalcError> {
        unit_rewrite_scaled(src, 1.0)
    }

    /// `unit_rewrite` with every unit factor multiplied by `scale`: evaluating the line again
    /// with scale 2 tells how the result depends on the units (see `run_units`).
    fn unit_rewrite_scaled(src: &str, scale: f64) -> Result<Option<UnitExpr>, CalcError> {
        let c: Vec<char> = src.chars().collect();
        // "… to MB" / "… in min": the last two words, the second a unit.
        let mut body_end = c.len();
        let mut target: Option<(Dim, usize)> = None;
        let words: Vec<(usize, usize)> = {
            let mut w = Vec::new();
            let mut i = 0;
            while i < c.len() {
                if c[i].is_alphabetic() || c[i] == '_' || c[i] == 'µ' {
                    let e = ident_end(&c, i + 1);
                    w.push((i, e));
                    i = e;
                } else {
                    i += 1;
                }
            }
            w
        };
        if let [.., (ks, ke), (us, ue)] = words[..] {
            let kw: String = c[ks..ke].iter().collect::<String>().to_lowercase();
            let between_ws = c[ke..us].iter().all(|x| x.is_whitespace()) && us > ke;
            let tail_ws = c[ue..].iter().all(|x| x.is_whitespace() || *x == '=');
            let before_ok = ks > 0 && c[ks - 1].is_whitespace();
            if (kw == "to" || kw == "in") && between_ws && tail_ws && before_ok {
                let name: String = c[us..ue].iter().collect();
                match unit_of(&name) {
                    Some(u) => {
                        target = Some(u);
                        body_end = ks;
                    }
                    None => return err(us, ErrKind::UnknownName(name)),
                }
            }
        }
        let mut out: Vec<(char, usize)> = Vec::with_capacity(c.len() + 16);
        let mut dim: Option<Dim> = target.map(|t| t.0);
        let mut iec = target.is_some_and(|(d, i)| d == Dim::Data && is_iec(i));
        let mut found = false;
        let push_str = |out: &mut Vec<(char, usize)>, s: &str, pos: usize| out.extend(s.chars().map(|ch| (ch, pos)));
        // The unit right after position `j` (spaces allowed): its (start, end, dim, index).
        let unit_after = |j: usize| -> Option<(usize, usize, Dim, usize)> {
            let mut k = j;
            while k < body_end && c[k].is_whitespace() {
                k += 1;
            }
            if k >= body_end || !(c[k].is_alphabetic() || c[k] == 'µ') {
                return None;
            }
            let m = ident_end(&c, k + 1).min(body_end);
            let name: String = c[k..m].iter().collect();
            unit_of(&name).map(|(d, i)| (k, m, d, i))
        };
        let mut note = |d: Dim, i: usize, pos: usize| -> Result<(), CalcError> {
            if dim.is_some_and(|x| x != d) {
                return err(pos, ErrKind::UnitMix);
            }
            dim = Some(d);
            if d == Dim::Data && is_iec(i) {
                iec = true;
            }
            found = true;
            Ok(())
        };
        let factor = |d: Dim, i: usize| format!("{:?}", scale * if d == Dim::Data { DATA[i].1 } else { TIME[i].1 });
        let is_num_start = |i: usize| i < body_end && (c[i].is_ascii_digit() || (c[i] == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit())));
        // Where the number starting at `i` ends.
        let num_end = |i: usize| -> usize {
            let mut j = i;
            if c[i] == '0' && matches!(c.get(i + 1), Some('x' | 'X' | 'b' | 'B' | 'o' | 'O')) && c.get(i + 2).is_some_and(|d| d.is_ascii_alphanumeric() || *d == '_') {
                j = ident_end(&c, i + 2);
            } else {
                while j < body_end && (c[j].is_ascii_digit() || c[j] == '_' || c[j] == '.') {
                    j += 1;
                }
                if j < body_end && (c[j] == 'e' || c[j] == 'E') {
                    let mut k = j + 1;
                    if k < body_end && (c[k] == '+' || c[k] == '-') {
                        k += 1;
                    }
                    if k < body_end && c[k].is_ascii_digit() {
                        j = k;
                        while j < body_end && (c[j].is_ascii_digit() || c[j] == '_') {
                            j += 1;
                        }
                    }
                }
            }
            j.min(body_end)
        };
        // Where each open bracket starts in `out` (at the function's name for a call), and the
        // last word written there: a unit after `)` belongs to the whole bracket.
        let mut open: Vec<usize> = Vec::new();
        let mut word = 0..0;
        let mut i = 0;
        while i < body_end {
            let ch = c[i];
            if is_num_start(i) {
                let start = i;
                let j = num_end(i);
                match unit_after(j) {
                    Some((us, ue, d, ui)) => {
                        // "1h 30min", "1d 2h 3m 4.5s", "5 MB 300 KB": quantities of one kind
                        // written side by side add up, bracketed so "2 * 1h 30min" is 3 h.
                        let mut parts = vec![(start, j, us, ue, d, ui)];
                        loop {
                            let mut s = parts[parts.len() - 1].3;
                            while s < body_end && c[s].is_whitespace() {
                                s += 1;
                            }
                            if !is_num_start(s) {
                                break;
                            }
                            let e = num_end(s);
                            match unit_after(e) {
                                Some((us2, ue2, d2, ui2)) if d2 == d => parts.push((s, e, us2, ue2, d2, ui2)),
                                _ => break,
                            }
                        }
                        let many = parts.len() > 1;
                        if many {
                            out.push(('(', start));
                        }
                        for (n, &(ps, pe, us, _, d, ui)) in parts.iter().enumerate() {
                            note(d, ui, us)?;
                            if n > 0 {
                                push_str(&mut out, " + ", ps);
                            }
                            out.push(('(', ps));
                            out.extend((ps..pe).map(|p| (c[p], p)));
                            push_str(&mut out, &format!(" * {})", factor(d, ui)), us);
                        }
                        let last_end = parts[parts.len() - 1].3;
                        if many {
                            out.push((')', last_end - 1));
                        }
                        i = last_end;
                    }
                    None => {
                        out.extend((start..j).map(|p| (c[p], p)));
                        i = j;
                    }
                }
                continue;
            }
            if ch.is_alphabetic() || ch == '_' {
                let e = ident_end(&c, i + 1).min(body_end);
                word = out.len()..out.len() + (e - i);
                out.extend((i..e).map(|p| (c[p], p)));
                i = e;
                continue;
            }
            if ch == '(' {
                let name: String = out[word.clone()].iter().map(|x| x.0).collect::<String>().to_lowercase();
                let call = FUNCS.contains(&name.as_str()) && out[word.end..].iter().all(|x| x.0.is_whitespace());
                open.push(if call { word.start } else { out.len() });
            }
            out.push((ch, i));
            i += 1;
            if ch == ')' {
                let start = open.pop();
                if let Some((us, ue, d, ui)) = unit_after(i) {
                    note(d, ui, us)?;
                    // Bracketed like "2 MB", so "x / (1 + 1) MB" divides by the whole size. A `)`
                    // with no `(` is an error either way.
                    if let Some(s) = start {
                        out.insert(s, ('(', out[s].1));
                    }
                    push_str(&mut out, &format!(" * {}{}", factor(d, ui), if start.is_some() { ")" } else { "" }), us);
                    i = ue;
                }
            }
        }
        if !found && target.is_none() {
            return Ok(None);
        }
        let dim = dim.unwrap_or(Dim::Data);
        Ok(Some(UnitExpr {
            expr: out.iter().map(|x| x.0).collect(),
            map: out.iter().map(|x| x.1).collect(),
            end: body_end,
            info: UnitInfo { dim, iec, target: target.map(|t| t.1) },
        }))
    }

    /// Like `run`, with units: also returns what the units measure. The value is in base units
    /// (bytes, seconds).
    pub fn run_units(src: &str, ans: Option<Val>, vars: &Vars) -> Result<(Option<String>, Val, Option<UnitInfo>), CalcError> {
        let (name, off) = match split_assign(src)? {
            Some((n, o)) => (Some(n), o),
            None => (None, 0),
        };
        let rhs = ungroup(&src.chars().skip(off).collect::<String>());
        let shift = |mut e: CalcError| {
            e.pos += off;
            e
        };
        // Before the units are rewritten: "1,5 MB" would come out as "1,(5 * …)".
        if let Some((e, _)) = comma_style(&rhs) {
            return Err(shift(e));
        }
        match unit_rewrite(&rhs).map_err(shift)? {
            None => eval_vars(&rhs, ans, vars).map(|v| (name, v, None)).map_err(shift),
            Some(u) => {
                if u.expr.trim().is_empty() {
                    return Err(shift(CalcError { pos: 0, kind: ErrKind::Empty }));
                }
                let v = eval_vars(&u.expr, ans, vars).map_err(|mut e| {
                    e.pos = u.map.get(e.pos).copied().unwrap_or(u.end);
                    shift(e)
                })?;
                // With every unit worth twice as much, a size or a duration doubles; a ratio of
                // two (5 GB / 1 MB) stays the same and is a plain number, not "5 KB".
                let at = |scale: f64| match unit_rewrite_scaled(&rhs, scale) {
                    // The same text: the units are only in the `to` / `in` target.
                    Ok(Some(u2)) if u2.expr != u.expr => eval_vars(&u2.expr, ans, vars).ok().map(|v2| v2.as_f64()),
                    _ => None,
                };
                match at(2.0).map_or(UnitPow::One, |v2| unit_power(v.as_f64(), v2, curved(v.as_f64(), at))) {
                    UnitPow::One => Ok((name, v, Some(u.info))),
                    UnitPow::Zero => Ok((name, v, None)),
                    UnitPow::Other => Err(shift(CalcError { pos: 0, kind: ErrKind::UnitPower })),
                }
            }
        }
    }

    /// The value of a converter field, in units of `factor` base units: a plain expression, or one
    /// with its own units ("1h 30m", "1.5 GB + 300 MB") of the same kind.
    pub fn field_value(src: &str, dim: Dim, factor: f64) -> Result<f64, CalcError> {
        match run_units(src, None, &Vars::new())? {
            (Some(_), ..) => err(0, ErrKind::UnexpectedChar('=')),
            (None, v, Some(u)) if u.dim == dim => Ok(arith("/", v.as_f64(), factor)),
            (None, _, Some(_)) => err(0, ErrKind::UnitMix),
            (None, v, None) => Ok(v.as_f64()),
        }
    }

    /// How a unit line's result depends on its units.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum UnitPow {
        /// A size or a duration (or a sum that also has plain numbers in it: kept as one).
        One,
        /// A plain number: a ratio of two sizes, or a stored value divided by a unit.
        Zero,
        /// Squared, cubed…: MB × MB.
        Other,
    }

    /// Whether a unit line's value bends as its units grow (`at`: its value with every unit factor
    /// multiplied by that much; `v1` is `at(1)`). A size is a straight line, also with plain
    /// numbers in the sum; a logarithm, a root or a square is not. The bend over a step twice as
    /// long is four times as large; that of a rounding, a remainder, a `max` that changes sides
    /// or float noise is not, so those stay sizes.
    fn curved(v1: f64, at: impl Fn(f64) -> Option<f64>) -> bool {
        const H: f64 = 1.0 / 8192.0;
        let (Some(a), Some(b), Some(c), Some(d)) = (at(1.0 + H), at(1.0 + 2.0 * H), at(1.0 + 4.0 * H), at(1.0 + 8.0 * H)) else { return false };
        let bend = |mid: f64, far: f64| (far - mid) - (mid - v1);
        let (d1, d2, d4) = (bend(a, b), bend(b, c), bend(c, d));
        let four = |x: f64, y: f64| (y / x - 4.0).abs() < 0.1;
        // Not finite: every comparison is false.
        d1.abs() > 1e-12 * v1.abs().max(d.abs()) && four(d1, d2) && four(d2, d4)
    }

    /// Compares the result `v1` with `v2`, the same line with every unit factor doubled; `curved`
    /// as the function of that name tells.
    fn unit_power(v1: f64, v2: f64, curved: bool) -> UnitPow {
        if !v1.is_finite() || !v2.is_finite() || (v1 == 0.0 && !curved) {
            return UnitPow::One;
        }
        let r = v2 / v1;
        let near = |x: f64| (r - x).abs() <= 1e-9 * x;
        if near(2.0) && !curved {
            UnitPow::One
        } else if near(1.0) || near(0.5) {
            // 0.5: `x / 1 MB` with `x = 5 MB` stored as plain bytes reads as the ratio it is.
            UnitPow::Zero
        } else if [4.0, 8.0, 16.0, 0.25, 0.125].into_iter().any(near) {
            UnitPow::Other
        } else if curved {
            // The root of a size is no size, as its square is none; a logarithm is a number.
            if near(2f64.sqrt()) || near(2f64.cbrt()) { UnitPow::Other } else { UnitPow::Zero }
        } else {
            UnitPow::One
        }
    }

    /// A value in base units shown in the asked unit, or the best one: "5.3 MB", "2h 45m".
    pub fn unit_text(base: f64, u: &UnitInfo) -> String {
        match (u.target, u.dim) {
            (Some(i), _) => format!("{} {}", fmt_float(arith("/", base, u.table()[i].1)), u.table()[i].0),
            (None, Dim::Data) => human_bytes(base, u.iec),
            (None, Dim::Time) => humanize(base),
        }
    }

    /// `unit_text` in the chosen number display: the separator, and `dp` decimals when set.
    pub fn unit_text_as(base: f64, u: &UnitInfo, sep: Sep, dp: Option<usize>) -> String {
        if (sep == Sep::None && dp.is_none()) || (u.target, u.dim) == (None, Dim::Time) {
            return unit_text(base, u);
        }
        let text = if dp.is_some() { unit_text_full(base, u) } else { unit_text(base, u) };
        match text.split_once(' ').and_then(|(n, unit)| Some((n.parse::<f64>().ok()?, unit))) {
            Some((n, unit)) => format!("{} {unit}", format_num(Val::Float(n), sep, dp)),
            None => text,
        }
    }

    /// `unit_text` without its 2-decimal rounding of sizes ("1.536 KB", not "1.54 KB"): what
    /// copying and re-inserting a result use, so they do not lose precision.
    pub fn unit_text_full(base: f64, u: &UnitInfo) -> String {
        match (u.target, u.dim) {
            (None, Dim::Data) => {
                let (x, unit) = bytes_scaled(base, u.iec);
                format!("{} {unit}", fmt_full(if base < 0.0 { -x } else { x }))
            }
            (Some(_), _) => unit_input(base, u),
            (None, Dim::Time) => unit_text(base, u),
        }
    }

    /// The bytes of a `bits`-bit word as ASCII, most significant first, leading zero bytes
    /// dropped (0x4142 → "AB"); bytes outside printable ASCII show as '·'.
    pub fn ascii_view(u: u128, bits: u32) -> String {
        let n = (bits / 8).clamp(1, 16) as usize;
        let bytes = &u.to_be_bytes()[16 - n..];
        let first = bytes.iter().position(|b| *b != 0).unwrap_or(n - 1);
        bytes[first..].iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '·' }).collect()
    }

    /// `v` as a Unicode code point, "U+00E9 é", when it is one; control characters, surrogates
    /// and values past U+10FFFF give None.
    pub fn char_view(v: i128) -> Option<String> {
        let c = u32::try_from(v).ok().and_then(char::from_u32).filter(|c| !c.is_control())?;
        Some(format!("U+{:04X} {c}", c as u32))
    }

    /// The same value as an input line the calculator reads back exactly.
    pub fn unit_input(base: f64, u: &UnitInfo) -> String {
        match u.target {
            Some(i) => format!("{} {}", fmt_full(arith("/", base, u.table()[i].1)), u.table()[i].0),
            None => format!("{} {}", fmt_full(base), if u.dim == Dim::Data { "B" } else { "s" }),
        }
    }

    // ---------- number display ----------

    /// The thousands separator (and with it the decimal mark) of a shown result.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
    pub enum Sep {
        #[default]
        None,
        /// 1,234.5
        Comma,
        /// 1.234,5
        Dot,
        /// 1 234.5
        Space,
    }

    /// A value for reading: grouped by thousands and, for floats, with `dp` decimals (None:
    /// the shortest form). Exponent forms are left alone.
    pub fn format_num(v: Val, sep: Sep, dp: Option<usize>) -> String {
        let s = match (v, dp) {
            (Val::Int(i), _) => i.to_string(),
            (Val::Float(f), Some(d)) if f.abs() < 1e16 => fixed_dp(f, d),
            (Val::Float(f), _) => fmt_float(f),
        };
        if sep == Sep::None || s.contains(['e', 'E', 'i', 'N']) {
            return s;
        }
        let (neg, rest) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s.as_str()),
        };
        let (int, frac) = rest.split_once('.').unwrap_or((rest, ""));
        let (g, mark) = match sep {
            Sep::Comma => (',', '.'),
            Sep::Dot => ('.', ','),
            _ => (' ', '.'),
        };
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        if neg {
            out.push('-');
        }
        for (k, ch) in int.chars().enumerate() {
            if k > 0 && (int.len() - k) % 3 == 0 {
                out.push(g);
            }
            out.push(ch);
        }
        if !frac.is_empty() {
            out.push(mark);
            out.push_str(frac);
        }
        out
    }

    // ---------- percentages and ratios ----------

    /// `a : b` in lowest terms, worked out in decimal. None for 0 : 0, non-finite numbers and those
    /// with no short decimal form (1 / 3).
    pub fn simplify_ratio(a: f64, b: f64) -> Option<(i128, i128)> {
        if a == 0.0 && b == 0.0 {
            return None;
        }
        let ((x, kx), (y, ky)) = (decimal(Val::Float(a))?, decimal(Val::Float(b))?);
        let k = kx.max(ky);
        let x = x.checked_mul(10i128.checked_pow(k - kx)?)?;
        let y = y.checked_mul(10i128.checked_pow(k - ky)?)?;
        let g = i128::try_from(gcd(x.unsigned_abs(), y.unsigned_abs())).ok()?;
        // -1 : -2 is 1 : 2.
        let g = if x < 0 && y < 0 { -g } else { g };
        Some((x / g, y / g))
    }

    /// The usual percentage questions about two numbers: (label, answer); "—" when it divides by 0.
    pub fn pct_rows(a: f64, b: f64) -> Vec<(&'static str, String)> {
        let num = |x: f64| if x.is_finite() { fmt_float(x) } else { "—".to_string() };
        let pc = |x: f64| if x.is_finite() { format!("{} %", fmt_float(x)) } else { "—".to_string() };
        let change = if a == 0.0 { f64::NAN } else { arith("/", arith("*", arith("-", b, a), 100.0), a.abs()) };
        // A per cent of B; added and taken off as it is, 1 - 0.9999 left digits of its own.
        let part = arith("/", arith("*", a, b), 100.0);
        let change = if change.is_finite() && change > 0.0 { format!("+{}", pc(change)) } else { pc(change) };
        let ratio = match simplify_ratio(a, b) {
            Some((x, y)) => format!("{x} : {y}"),
            None => "—".to_string(),
        };
        vec![
            ("A là bao nhiêu % của B", pc(if b == 0.0 { f64::NAN } else { arith("/", arith("*", a, 100.0), b) })),
            ("Thay đổi từ A đến B", change),
            ("A % của B", num(part)),
            ("B tăng thêm A %", num(arith("+", b, part))),
            ("B giảm đi A %", num(arith("-", b, part))),
            ("Tỉ lệ A : B", ratio),
            ("A ÷ B", num(if b == 0.0 { f64::NAN } else { arith("/", a, b) })),
        ]
    }

    // ---------- IEEE-754 ----------

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum FloatClass {
        Zero,
        Subnormal,
        Normal,
        Inf,
        NaN,
    }

    /// The three fields of a binary32 / binary64 bit pattern.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct FloatFields {
        pub sign: u64,
        pub exp: u64,
        pub frac: u64,
        pub exp_bits: u32,
        pub frac_bits: u32,
    }

    impl FloatFields {
        pub fn bias(&self) -> i64 {
            (1i64 << (self.exp_bits - 1)) - 1
        }
        pub fn class(&self) -> FloatClass {
            let max = (1u64 << self.exp_bits) - 1;
            match (self.exp, self.frac) {
                (0, 0) => FloatClass::Zero,
                (0, _) => FloatClass::Subnormal,
                (e, 0) if e == max => FloatClass::Inf,
                (e, _) if e == max => FloatClass::NaN,
                _ => FloatClass::Normal,
            }
        }
        /// The power of two the significand is scaled by: exp − bias, or 1 − bias for subnormals.
        pub fn unbiased(&self) -> i64 {
            if self.exp == 0 { 1 - self.bias() } else { self.exp as i64 - self.bias() }
        }
    }

    pub fn float_width(single: bool) -> u32 {
        if single { 32 } else { 64 }
    }

    pub fn float_fields(bits: u64, single: bool) -> FloatFields {
        let (eb, fb) = if single { (8u32, 23u32) } else { (11, 52) };
        FloatFields { sign: (bits >> (eb + fb)) & 1, exp: (bits >> fb) & ((1 << eb) - 1), frac: bits & ((1 << fb) - 1), exp_bits: eb, frac_bits: fb }
    }

    pub fn float_to_bits(f: f64, single: bool) -> u64 {
        if single { (f as f32).to_bits() as u64 } else { f.to_bits() }
    }

    pub fn float_from_bits(bits: u64, single: bool) -> f64 {
        if single { f32::from_bits(bits as u32) as f64 } else { f64::from_bits(bits) }
    }

    /// The shortest text that reads back to the same bits ("inf", "-inf", "nan" for specials).
    pub fn float_text(bits: u64, single: bool) -> String {
        let f = float_from_bits(bits, single);
        if f.is_nan() {
            return "nan".into();
        }
        if f.is_infinite() {
            return if f < 0.0 { "-inf".into() } else { "inf".into() };
        }
        if single { format!("{:?}", f32::from_bits(bits as u32)) } else { format!("{f:?}") }
    }

    /// The bit pattern of a value typed as an expression (or inf / -inf / nan).
    pub fn parse_float_input(s: &str, single: bool) -> Result<u64, String> {
        let l = s.trim().to_lowercase();
        let special = match l.as_str() {
            "inf" | "+inf" | "infinity" | "+infinity" | "∞" => Some(f64::INFINITY),
            "-inf" | "-infinity" | "-∞" => Some(f64::NEG_INFINITY),
            "nan" | "+nan" | "-nan" => Some(f64::NAN),
            _ => None,
        };
        if let Some(f) = special {
            return Ok(float_to_bits(f, single));
        }
        // "-0" is the integer 0 to the calculator; here it means the float −0.
        if let Some(rest) = s.trim().strip_prefix(['-', '−']).map(str::trim) {
            if rest.starts_with(['0', '.']) && rest.chars().all(|c| matches!(c, '0' | '.' | '_')) && eval(rest, None).is_ok_and(|v| v.as_f64() == 0.0) {
                return Ok(float_to_bits(-0.0, single));
            }
        }
        // A plain f32 literal is rounded once, from its text: through f64 it could end up one bit off.
        if single && eval(s, None).is_ok() {
            if let Ok(f) = s.trim().replace('_', "").replace('−', "-").parse::<f32>() {
                return Ok(f.to_bits() as u64);
            }
        }
        eval(s, None).map(|v| float_to_bits(v.as_f64(), single)).map_err(|e| tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message())))
    }

    /// A raw bit pattern written in hex (0x, spaces and `_` allowed).
    pub fn parse_bits_hex(s: &str, single: bool) -> Result<u64, String> {
        let clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != '_').collect();
        let clean = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")).unwrap_or(&clean);
        let max = (float_width(single) / 4) as usize;
        if clean.is_empty() {
            return Err(t("Nhập các bit dạng hex").into());
        }
        if let Some(c) = clean.chars().find(|c| !c.is_ascii_hexdigit()) {
            return Err(tf(format!("Ký tự không phải hex '{c}'")));
        }
        if clean.len() > max {
            return Err(tf(format!("Quá nhiều chữ số hex: tối đa {max}")));
        }
        u64::from_str_radix(clean, 16).map_err(|e| e.to_string())
    }

    /// The neighbouring representable value toward +∞ (`up`) or −∞; infinities and NaN stay.
    pub fn float_step(bits: u64, single: bool, up: bool) -> u64 {
        let f = float_from_bits(bits, single);
        let sign_mask = 1u64 << (float_width(single) - 1);
        if f.is_nan() || (f.is_infinite() && (f > 0.0) == up) {
            return bits;
        }
        if f == 0.0 {
            return if up { 1 } else { sign_mask | 1 };
        }
        if (bits & sign_mask == 0) == up { bits + 1 } else { bits - 1 }
    }

    /// The gap between |x| and the next value away from zero (the last finite value's gap for
    /// the largest one). None for infinities and NaN.
    pub fn float_ulp(bits: u64, single: bool) -> Option<f64> {
        let sign_mask = 1u64 << (float_width(single) - 1);
        let a = bits & !sign_mask;
        let x = float_from_bits(a, single);
        if !x.is_finite() {
            return None;
        }
        let next = float_from_bits(a + 1, single);
        Some(if next.is_finite() { next - x } else { x - float_from_bits(a - 1, single) })
    }

    /// Multiplies a base-1e9 little-endian big number by `f`.
    fn big_mul(limbs: &mut Vec<u32>, f: u32) {
        let mut carry = 0u64;
        for l in limbs.iter_mut() {
            let v = *l as u64 * f as u64 + carry;
            *l = (v % 1_000_000_000) as u32;
            carry = v / 1_000_000_000;
        }
        while carry > 0 {
            limbs.push((carry % 1_000_000_000) as u32);
            carry /= 1_000_000_000;
        }
    }

    fn big_text(limbs: &[u32]) -> String {
        let mut s = limbs.last().map_or("0".to_string(), |l| l.to_string());
        for l in limbs.iter().rev().skip(1) {
            s.push_str(&format!("{l:09}"));
        }
        s
    }

    /// The exact decimal value of a finite float (every binary float is a finite decimal), e.g.
    /// 0.1 → 0.1000000000000000055511151231257827021181583404541015625. None for inf / NaN.
    pub fn exact_decimal(bits: u64, single: bool) -> Option<String> {
        let ff = float_fields(bits, single);
        let sign = if ff.sign == 1 { "-" } else { "" };
        match ff.class() {
            FloatClass::Inf | FloatClass::NaN => return None,
            FloatClass::Zero => return Some(format!("{sign}0")),
            _ => {}
        }
        let (m, e) = if ff.exp == 0 { (ff.frac, ff.unbiased() - ff.frac_bits as i64) } else { (ff.frac | (1 << ff.frac_bits), ff.unbiased() - ff.frac_bits as i64) };
        let mut big = Vec::new();
        let mut mm = m;
        while mm > 0 {
            big.push((mm % 1_000_000_000) as u32);
            mm /= 1_000_000_000;
        }
        if e >= 0 {
            let mut k = e;
            while k > 0 {
                let s = k.min(29);
                big_mul(&mut big, 1 << s);
                k -= s;
            }
            return Some(format!("{sign}{}", big_text(&big)));
        }
        // m · 2^−k = m · 5^k / 10^k.
        let k = (-e) as usize;
        let mut left = k;
        while left > 0 {
            let s = left.min(13);
            big_mul(&mut big, 5u32.pow(s as u32));
            left -= s;
        }
        let mut digits = big_text(&big);
        if digits.len() <= k {
            digits = format!("{}{digits}", "0".repeat(k + 1 - digits.len()));
        }
        let (int, frac) = digits.split_at(digits.len() - k);
        let frac = frac.trim_end_matches('0');
        Some(if frac.is_empty() { format!("{sign}{int}") } else { format!("{sign}{int}.{frac}") })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn percent_operands() {
            assert_eq!(int("200 + 10%"), 220);
            assert_eq!(int("200 - 10%"), 180);
            assert_eq!(ev("10%"), Val::Float(0.1));
            assert!(close(flt("200 * 10%"), 20.0));
            assert!(close(flt("50 / 10%"), 500.0));
            assert_eq!(int("10% of 200"), 20);
            assert_eq!(int("100 + 10% of 200"), 120);
            assert_eq!(int("10% of 10% of 200"), 2);
            assert_eq!(int("max(200 + 10%, 5)"), 220);
            assert_eq!(int("(100 + 20%) * 2"), 240);
            assert!(close(flt("5% + 3%"), 0.08));
            assert!(close(flt("5% + 3% + 10%"), 0.18));
            assert!(close(flt("50% - 10% - 5% + 1%"), 0.36));
            // Once a plain number is in the sum, a percentage is a share of it again.
            assert!(close(flt("5% + 3% + 100 + 10%"), 110.088));
            assert_eq!(int("200 + 10% + 10%"), 242);
            assert!(close(flt("50% * 50% + 100%"), 0.5));
            assert!(close(flt("10% + 5"), 5.1));
            assert!(close(flt("200 + (10%)"), 200.1));
            // Still a remainder with a right operand.
            assert_eq!(int("10 % 3"), 1);
            assert_eq!(int("10%3"), 1);
            assert_eq!(int("10 % -3"), 1);
            assert_eq!(int("10%-3"), 1);
            assert_eq!(int("10 % (3)"), 1);
            let (_, v, u) = run_units("5 GB + 10%", None, &Vars::new()).unwrap();
            assert_eq!(unit_text(v.as_f64(), &u.unwrap()), "5.5 GB");
        }

        #[test]
        fn decimal_arithmetic() {
            assert_eq!(ev("0.1 + 0.2"), Val::Float(0.3));
            assert_eq!(ev("0.1 + 0.2 - 0.3"), Val::Float(0.0));
            assert_eq!(ev("0.1 * 3"), Val::Float(0.3));
            assert_eq!(int("floor(0.29 * 100)"), 29);
            assert_eq!(flt("0.3 // 0.1"), 3.0);
            assert_eq!(flt("-0.3 // 0.2"), -2.0);
            assert_eq!(flt("1 % 0.1"), 0.0);
            assert_eq!(flt("5.5 % 2"), 1.5);
            assert_eq!(int("floor(0.3 / 0.1)"), 3);
            assert_eq!(ev("1.1 * 1.1"), Val::Float(1.21));
            // Not short decimals: the float result stays.
            assert_eq!(flt("1 / 3 * 3"), 1.0);
            assert_eq!(flt("1e300 * 1e-300"), 1e300 * 1e-300);
            // Snapped to 0 only for |x| < 1e6: beyond, the tolerance grew past 1 and hid every result.
            assert!((flt("sin(1e16)") - 0.7796880066069787).abs() < 1e-12);
            assert!((flt("cos(2 ** 53)") + 0.5285117844130).abs() < 1e-9);
            assert!((flt("cos(2.0 ** 53)") + 0.5285117844130).abs() < 1e-9);
            assert_eq!(flt("sin(1000 * pi)"), 0.0);
            assert!(flt("sin(1000000 * pi)") != 0.0);
            assert_eq!(e("tan(pi / 2)").1, ErrKind::Domain("tan"));
            assert!(close(flt("ncr(200, 100)") / 9.054851465610328e58, 1.0));
            assert!(close(flt("npr(40, 38)") / flt("40! / 2"), 1.0));
            assert_eq!(e("ncr(1e30, 5e29)").1, ErrKind::FloatOverflow);
            assert_eq!(arith("-", 273.16, 273.15), 0.01);
        }

        #[test]
        fn grouped_thousands() {
            assert_eq!(int("1,250,000 * 2"), 2_500_000);
            assert_eq!(flt("(1,234.5 + 1)"), 1235.5);
            assert_eq!(int("max(1,250,3)"), 250);
            assert!(eval("0,125", None).is_err() && eval("1,5", None).is_err() && eval("1,234,5", None).is_err() && eval("1234,567", None).is_err());
            assert_eq!(e("1,234 +").0, 7);
            assert_eq!(run_units("1,500 MB", None, &Vars::new()).unwrap().1.as_f64(), 1.5e9);
            assert_eq!(ungroup("x1,234 + é,1"), "x1,234 + é,1");
        }

        #[test]
        fn a_decimal_comma_is_explained_and_can_be_fixed() {
            let fix = |s: &str| comma_fix(s).unwrap_or_default();
            let at = |s: &str| run_units(s, None, &Vars::new()).map(|_| ()).unwrap_err();
            assert_eq!(at("1,5 + 2"), CalcError { pos: 1, kind: ErrKind::DecimalComma });
            assert_eq!(at("x = 2 * 0,125"), CalcError { pos: 9, kind: ErrKind::DecimalComma });
            assert_eq!(at("1,5 MB"), CalcError { pos: 1, kind: ErrKind::DecimalComma });
            assert_eq!(at("1.250.000 * 2"), CalcError { pos: 1, kind: ErrKind::DotGroups });
            assert_eq!(eval("(1,5 + 2)", None), Err(CalcError { pos: 2, kind: ErrKind::DecimalComma }));
            for (s, want) in [("1,5 + 2", "1.5 + 2"), ("x = 0,125MB", "x = 0.125MB"), ("1.234,5 - 1.250.000", "1234.5 - 1250000"), ("1234,567e3 + max(1,2)", "1234.567e3 + max(1,2)"), ("é + 1,5", "é + 1.5")] {
                assert_eq!(fix(s), want, "{s}");
            }
            // Another number that can be read two ways: explained, not guessed.
            for s in ["1,234 + 2,5", "1.234 + 2,5", "1,234.5 + 2,5"] {
                assert_eq!((fix(s).as_str(), at(s).kind), ("", ErrKind::DecimalComma), "{s}");
            }
            // Fine as they are, or wrong for another reason.
            for s in ["1,234 * 2", "1.234 * 2", "max(1,5)", "1.5 + 2", "1,2,3", "0x1,5", ""] {
                assert_eq!(comma_style(s), None, "{s}");
            }
        }

        #[test]
        fn long_numbers_keep_their_digits() {
            assert_eq!(fmt_float(9_007_199_254_740_991.0), "9007199254740991");
            assert_eq!(fmt_float(-1e15), "-1000000000000000");
            assert_eq!(fixed_dp(123_456_789_012_345.67, 2), "123456789012345.67");
            assert_eq!(fixed_dp(1_234_567_890_123_456.0, 2), "1234567890123456.00");
            assert_eq!(fixed_dp(123_456_789_012.3456, 4), "123456789012.3456");
            assert_eq!(fixed_dp(5.300000000000001, 12), "5.300000000000");
            assert_eq!(human_bytes(999_999.0, false), "1 MB");
            assert_eq!(human_bytes(-1_048_575.0, true), "-1 MiB");
            assert_eq!(human_bytes(999_990.0, false), "999.99 KB");
            assert_eq!(humanize(1e15), "11574074074d 1h 46m 40s");
            assert_eq!(humanize(59.9999999999), "1m");
            assert_eq!(simplify_ratio(1e-7, 1.0), Some((1, 10_000_000)));
            assert_eq!(simplify_ratio(-1.0, -2.0), Some((1, 2)));
            assert_eq!(pct_rows(99.99, 1.0)[4].1, "0.0001");
            // Halfway between two f32 values but for its last digit: through f64 it rounded up.
            assert_eq!(parse_float_input("1.00000017881393432617187499", true), Ok(0x3F80_0001));
            let si = UnitInfo { dim: Dim::Data, iec: false, target: None };
            assert_eq!(unit_text_as(1_536_000.0, &si, Sep::None, Some(4)), "1.5360 MB");
            assert_eq!(unit_text_as(5.0e9, &UnitInfo { target: Some(2), ..si }, Sep::Comma, None), "5,000,000 KB");
            assert_eq!(unit_text_as(5400.0, &UnitInfo { dim: Dim::Time, iec: false, target: None }, Sep::Comma, Some(2)), "1h 30m");
        }

        #[test]
        fn trailing_equals_and_field_units() {
            let vars = Vars::new();
            assert_eq!(run("5 + 3 =", None, &vars), Ok((None, Val::Int(8))));
            assert_eq!(run_units("2h + 45min in min = ", None, &vars).unwrap().1.as_f64(), 9900.0);
            assert_eq!(run("x =", None, &vars).unwrap_err().kind, ErrKind::Empty);
            assert_eq!(run("=", None, &vars).unwrap_err().kind, ErrKind::BadAssign);
            assert_eq!(field_value("1h 30m", Dim::Time, 60.0), Ok(90.0));
            assert_eq!(field_value("3 * 24 + 5", Dim::Time, 60.0), Ok(77.0));
            assert_eq!(field_value("1.5 GB + 500 MB", Dim::Data, 1e6), Ok(2000.0));
            assert_eq!(field_value("5 MB", Dim::Time, 1.0).unwrap_err().kind, ErrKind::UnitMix);
            assert_eq!(field_value("", Dim::Time, 1.0).unwrap_err().kind, ErrKind::Empty);
            assert!(field_value("x = 5", Dim::Time, 1.0).is_err());
        }

        #[test]
        fn exact_where_people_expect_it() {
            assert_eq!(int("floor(log(1000, 10))"), 3);
            assert_eq!(int("floor(log(243, 3))"), 5);
            assert!(close(flt("log(10, 2)"), std::f64::consts::LOG2_10));
            assert_eq!(flt("sin(pi)"), 0.0);
            assert_eq!(flt("cos(pi / 2)"), 0.0);
            assert_eq!(flt("tan(pi)"), 0.0);
            assert!(flt("sin(1e-20)") > 0.0);
            assert_eq!(int("sqrt((2 ** 62 + 1) ** 2)"), (1i128 << 62) + 1);
            assert_eq!(flt("round(3.14159, 2)"), 3.14);
            assert_eq!(flt("round(1.005, 2)"), 1.01);
            assert_eq!(int("round(5, 2)"), 5);
            assert_eq!(e("round(1.5, 16)").1, ErrKind::Domain("round"));
            assert_eq!(e("round(1, 2, 3)").1, ErrKind::ArgCount { name: "round".into(), min: 1, max: 2 });
            // A result put back in the input keeps its value, without binary noise.
            assert_eq!(fmt_full(0.1 + 0.2), "0.3");
            assert_eq!(fmt_full(2.5), "2.5");
            assert_eq!(fmt_full(1.0 / 3.0), "0.3333333333333333");
            assert_eq!(flt(&format!("{} * 3", fmt_full(1.0 / 3.0))), 1.0);
        }

        #[test]
        fn variables_and_assignment() {
            let mut vars = Vars::new();
            assert_eq!(run("x = 5", None, &vars), Ok((Some("x".into()), Val::Int(5))));
            vars.insert("x".into(), Val::Int(5));
            vars.insert("rate_2".into(), Val::Float(0.5));
            assert_eq!(run("x * 2 + 1", None, &vars), Ok((None, Val::Int(11))));
            assert_eq!(run("y = x * rate_2", None, &vars), Ok((Some("y".into()), Val::Float(2.5))));
            assert_eq!(eval_vars("X", None, &vars).unwrap_err().kind, ErrKind::UnknownName("X".into()));
            // Errors in the right side point into the whole line.
            assert_eq!(run("y = 1 +", None, &vars).unwrap_err().pos, 7);
            assert_eq!(run("y = $", None, &vars).unwrap_err(), CalcError { pos: 4, kind: ErrKind::UnexpectedChar('$') });
            assert_eq!(run("  2x = 1", None, &vars).unwrap_err(), CalcError { pos: 2, kind: ErrKind::BadAssign });
            assert_eq!(run("= 1", None, &vars).unwrap_err().kind, ErrKind::BadAssign);
            assert_eq!(run("PI = 3", None, &vars).unwrap_err().kind, ErrKind::Reserved("PI".into()));
            assert_eq!(run("sqrt = 3", None, &vars).unwrap_err().kind, ErrKind::Reserved("sqrt".into()));
            assert_eq!(run("x == 3", None, &vars).unwrap_err().kind, ErrKind::UnexpectedChar('='));
            assert!(valid_name("_a1") && valid_name("tốc_độ") && !valid_name("1a") && !valid_name("a b") && !valid_name(""));
            for v in [Val::Int(-42), Val::Int(i128::MAX), Val::Float(0.1), Val::Float(3.0), Val::Float(1e300), Val::Float(-2.5e-10)] {
                assert_eq!(val_load(&val_store(v)), Some(v));
            }
            assert_eq!(val_load("abc"), None);
        }

        #[test]
        fn units_in_expressions() {
            let vars = Vars::new();
            let run = |s: &str| run_units(s, None, &vars);
            let (_, v, u) = run("5 MB + 300 KB").unwrap();
            assert_eq!(v.as_f64(), 5_300_000.0);
            let u = u.unwrap();
            assert_eq!((u.dim, u.iec, u.target), (Dim::Data, false, None));
            assert_eq!(unit_text(v.as_f64(), &u), "5.3 MB");
            let (_, v, u) = run("1GiB - 512MiB").unwrap();
            assert_eq!(unit_text(v.as_f64(), &u.unwrap()), "512 MiB");
            let (_, v, u) = run("2h + 45min in min").unwrap();
            let u = u.unwrap();
            assert_eq!(v.as_f64(), 9900.0);
            assert_eq!(unit_text(v.as_f64(), &u), "165 min");
            assert_eq!(unit_input(v.as_f64(), &u), "165 min");
            assert_eq!(run_units(&unit_input(v.as_f64(), &u), None, &vars).unwrap().1.as_f64(), 9900.0);
            let (_, v, u) = run("(1 + 2) GB / 4 to MB").unwrap();
            assert_eq!(unit_text(v.as_f64(), &u.unwrap()), "750 MB");
            assert_eq!(run("3 * 2 hours").unwrap().1.as_f64(), 21600.0);
            assert_eq!(run("1.5e3 s").unwrap().1.as_f64(), 1500.0);
            assert_eq!(run("0B + 1 KB").unwrap().1.as_f64(), 1000.0);
            assert_eq!(run("3600 in h").unwrap().2.map(|u| u.target), Some(Some(TIME.iter().position(|t| t.0 == "h").unwrap())));
            // Assignment keeps the bytes.
            assert_eq!(run("size = 2 KiB"), Ok((Some("size".into()), Val::Float(2048.0), Some(UnitInfo { dim: Dim::Data, iec: true, target: None }))));
            // No units: the plain calculator.
            assert_eq!(run("0b101 + 1"), Ok((None, Val::Int(6), None)));
            assert_eq!(run("1 << 4"), Ok((None, Val::Int(16), None)));
            // Errors.
            assert_eq!(run("5 MB + 2 s").unwrap_err(), CalcError { pos: 9, kind: ErrKind::UnitMix });
            assert_eq!(run("5 MB to h").unwrap_err().kind, ErrKind::UnitMix);
            assert_eq!(run("5 MB to parsecs").unwrap_err(), CalcError { pos: 8, kind: ErrKind::UnknownName("parsecs".into()) });
            assert_eq!(run("5 MB + * 2").unwrap_err().pos, 7);
            assert_eq!(run("x = 5 MB +").unwrap_err().pos, 10);
            assert_eq!(unit_of("Mb"), None);
            assert_eq!(unit_of("mb"), Some((Dim::Data, 3)));
        }

        #[test]
        fn compound_quantities() {
            let vars = Vars::new();
            let secs = |s: &str| run_units(s, None, &vars).unwrap_or_else(|e| panic!("{s}: {e:?}")).1.as_f64();
            assert_eq!(secs("1h 30min"), 5400.0);
            assert_eq!(secs("1h 30min in min"), 5400.0);
            assert_eq!(secs("2 * 1h 30m"), 10800.0);
            assert_eq!(secs("-1m 30s"), -90.0);
            assert_eq!(secs("1h 30min + 15 min"), 6300.0);
            assert_eq!(secs("5 MB 300 KB"), 5_300_000.0);
            // What the calculator shows reads back.
            for v in [93784.5, 90.0, -90.0, 3600.0, 0.25] {
                let u = UnitInfo { dim: Dim::Time, iec: false, target: None };
                assert_eq!(secs(&unit_text(v, &u)), v, "{}", unit_text(v, &u));
            }
            assert_eq!(unit_of("m"), Some((Dim::Time, TIME.iter().position(|t| t.0 == "min").unwrap())));
            // Kinds do not mix, and a bare number after a unit is still an error.
            assert_eq!(run_units("1h 5 MB", None, &vars).unwrap_err().kind, ErrKind::UnitMix);
            assert!(run_units("1h 30", None, &vars).is_err());
            // Errors still point into the typed text.
            assert_eq!(run_units("1h 30min +", None, &vars).unwrap_err().pos, 10);
        }

        #[test]
        fn deep_nesting_is_an_error_not_a_crash() {
            let deep = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
            assert_eq!(e(&deep).1, ErrKind::TooDeep);
            assert_eq!(e(&"-".repeat(100_000)).1, ErrKind::TooDeep);
            assert_eq!(e(&format!("{}1", "~".repeat(5000))).1, ErrKind::TooDeep);
            let ok = format!("{}1{}", "(".repeat(MAX_DEPTH - 1), ")".repeat(MAX_DEPTH - 1));
            assert_eq!(int(&ok), 1);
            assert!(!CalcError { pos: 0, kind: ErrKind::TooDeep }.message().is_empty());
        }

        #[test]
        fn data_list_order() {
            let names: Vec<&str> = data_order().into_iter().map(|i| DATA[i].0).collect();
            assert_eq!(names, ["bit", "B", "KB", "MB", "GB", "TB", "PB", "EB", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB", "Kbit", "Mbit", "Gbit", "Tbit"]);
        }

        #[test]
        fn unit_dimensions() {
            let vars = Vars::new();
            let run = |s: &str| run_units(s, None, &vars);
            // A ratio of two sizes or two durations is a plain number, not "5 KB".
            assert_eq!(run("5 GB / 1 MB"), Ok((None, Val::Float(5000.0), None)));
            assert_eq!(run("2h / 30min").unwrap().2, None);
            assert_eq!(run("1 GB / 1 MB in MB").unwrap().2, None);
            assert_eq!(run("floor(1 GB / 300 MB)").unwrap().1.as_f64(), 3.0);
            // Still a size: scaled, a remainder, a plain number added.
            assert!(run("1 GiB / 4").unwrap().2.is_some());
            assert!(run("1 GB % 300 MB").unwrap().2.is_some());
            assert!(run("5 MB + 3").unwrap().2.is_some());
            assert!(run("5 MB - 5 MB").unwrap().2.is_some());
            // A bare number with a target is in base units, as before.
            assert!(run("3600 in h").unwrap().2.is_some());
            // Squared units are not a size.
            assert_eq!(run("2 MB * 3 MB").unwrap_err().kind, ErrKind::UnitPower);
            assert_eq!(run("x = 2 MB * 3 MB").unwrap_err(), CalcError { pos: 3, kind: ErrKind::UnitPower });
            // Bits are SI: "Mbit" has an 'i' but does not switch the result to KiB.
            assert!(!run("5 Mbit + 1 KB").unwrap().2.unwrap().iec);
            assert!(run("1 KiB + 1 Kbit").unwrap().2.unwrap().iec);
            let text = |s: &str| run(s).map(|r| unit_text(r.1.as_f64(), &r.2.unwrap()));
            assert_eq!(text("1 EiB to PiB"), Ok("1024 PiB".into()));
            assert_eq!(text("2 tbit to GB"), Ok("250 GB".into()));
            assert_eq!(text("1 EB"), Ok("1 EB".into()));
        }

        #[test]
        fn a_unit_after_a_bracket_is_bound_to_it() {
            let vars = Vars::from([("x".to_string(), Val::Float(1e10))]);
            let run = |s: &str| run_units(s, None, &vars).unwrap_or_else(|e| panic!("{s}: {e:?}"));
            let (_, v, u) = run("7 min % (1 + 1) min");
            assert_eq!(unit_text(v.as_f64(), &u.unwrap()), "1m");
            for s in ["x / (1 + 1) MB", "10 GB / (1 + 1) MB", "10 GB / ((1 + 1)) MB", "10 GB / sqrt(4) MB", "10 GB / SQRT (4) MB", "10 GB / max(1, (1 + 1)) MB"] {
                let (_, v, u) = run(s);
                assert_eq!((v.as_f64(), u), (5000.0, None), "{s}");
            }
            // Nested units, and `of`, which is no function.
            assert_eq!(run("10 GB - (1 + 2 * (3 - 1)) GB").1.as_f64(), 5e9);
            assert_eq!(run("10% of (1 + 1) GB").1.as_f64(), 2e8);
            assert_eq!(run("2 * (1 + 1) h").1.as_f64(), 14400.0);
            // Errors still point into the typed text.
            assert_eq!(run_units("5 + (1 / 0) MB", None, &vars).unwrap_err(), CalcError { pos: 7, kind: ErrKind::DivZero });
            assert!(run_units("1 + 1) MB", None, &vars).is_err());
        }

        #[test]
        fn a_unit_result_put_back_keeps_every_digit() {
            let vars = Vars::new();
            let run = |s: &str| run_units(s, None, &vars).unwrap();
            for s in ["1 GB / 3", "1 GiB / 3", "1 h / 7", "1 GB / 3 to MB", "1 h / 7 in min"] {
                let (_, v, u) = run(s);
                let (v, u) = (v.as_f64(), u.unwrap());
                let back = run(&unit_input(v, &u)).1.as_f64();
                assert!((back - v).abs() <= v * 4e-16, "{s}: {back} is not {v}");
                if u.dim == Dim::Data || u.target.is_some() {
                    let back = run(&unit_text_full(v, &u)).1.as_f64();
                    assert!((back - v).abs() <= v * 1e-15, "{s}: {back} is not {v}");
                }
            }
            let (_, v, u) = run("1 GB / 3");
            let next = format!("{} * 3", unit_input(v.as_f64(), &u.unwrap()));
            assert_eq!(run(&next).1.as_f64(), 1e9);
            // No binary noise in short numbers.
            let (_, v, u) = run("5 MB + 300 KB");
            assert_eq!((unit_input(v.as_f64(), &u.unwrap()), unit_text_full(v.as_f64(), &u.unwrap())), ("5300000 B".into(), "5.3 MB".into()));
        }

        #[test]
        fn logs_and_roots_of_a_size_are_not_sizes() {
            let vars = Vars::from([("x".to_string(), Val::Float(8e6))]);
            let run = |s: &str| run_units(s, None, &vars);
            for (s, want) in [("log2(1 GiB)", 30.0), ("log2(1 GiB) + 3", 33.0), ("log2(2 B)", 1.0), ("log2(1 B)", 0.0), ("x / 1 MB + 5", 13.0)] {
                let (_, v, u) = run(s).unwrap_or_else(|e| panic!("{s}: {e:?}"));
                assert!((v.as_f64() - want).abs() < 1e-9 && u.is_none(), "{s}: {v:?} {u:?}");
            }
            for s in ["sqrt(4 MB)", "cbrt(8 MB)"] {
                assert_eq!(run(s).unwrap_err().kind, ErrKind::UnitPower, "{s}");
            }
            // Still sizes: roundings, remainders, the larger of two, sums with plain numbers.
            for s in ["round(10 MB / 3)", "floor(1 GB / 7)", "ceil(1 GiB / 3)", "10 MB // 3", "5 MB % 7", "max(5 MB, x)", "max(8 MB, x)", "min(5 MB, x)", "abs(5 MB - x)", "1 GB / 3 - 333333333", "1 GB / 3 - 333333333 B", "sqrt(16 MB * 1 MB)"] {
                assert!(run(s).unwrap_or_else(|e| panic!("{s}: {e:?}")).2.is_some(), "{s}");
            }
        }

        #[test]
        fn rounding_and_edge_numbers() {
            // Half away from zero, on the decimal form people see.
            assert_eq!(fixed_dp(2.5, 0), "3");
            assert_eq!(fixed_dp(-2.5, 0), "-3");
            assert_eq!(fixed_dp(0.5, 0), "1");
            assert_eq!(fixed_dp(0.4, 0), "0");
            assert_eq!(fixed_dp(1.005, 2), "1.01");
            assert_eq!(fixed_dp(0.125, 2), "0.13");
            assert_eq!(fixed_dp(9.995, 2), "10.00");
            assert_eq!(fixed_dp(0.006, 2), "0.01");
            assert_eq!(fixed_dp(0.0004, 2), "0.00");
            assert_eq!(fixed_dp(-0.0004, 2), "0.00");
            assert_eq!(fixed_dp(0.0, 3), "0.000");
            assert_eq!(fixed_dp(123_456.0, 0), "123456");
            assert_eq!(fixed_dp(0.1 + 0.2, 4), "0.3000");
            assert_eq!(format_num(Val::Float(2.675), Sep::Comma, Some(2)), "2.68");
            assert_eq!(format_num(Val::Float(-1234.5), Sep::Comma, Some(0)), "-1,235");
            assert_eq!(human_bytes(1152.0, true), "1.13 KiB");
            // 0 to a negative power divides by zero (it was reported as an overflow).
            assert_eq!(e("0 ** -1"), (2, ErrKind::DivZero));
            assert_eq!(e("0.0 ** -0.5").1, ErrKind::DivZero);
            assert_eq!(int("0 ** 0"), 1);
            // In base 34 and up, 'x' is a digit, not a hex prefix.
            assert_eq!(parse_in_base("x", 36), Ok((33, 36)));
            assert_eq!(parse_in_base("0x10", 36), Ok((42_804, 36)));
            assert_eq!(parse_in_base("0x10", 33).map(|r| r.1), Ok(16));
        }

        #[test]
        fn display_formats() {
            assert_eq!(format_num(Val::Int(1234567), Sep::Comma, None), "1,234,567");
            assert_eq!(format_num(Val::Int(-1234567), Sep::Dot, Some(2)), "-1.234.567");
            assert_eq!(format_num(Val::Float(1234.5), Sep::Dot, Some(2)), "1.234,50");
            assert_eq!(format_num(Val::Float(1234.5), Sep::Space, None), "1 234.5");
            assert_eq!(format_num(Val::Float(0.1 + 0.2), Sep::None, None), "0.3");
            assert_eq!(format_num(Val::Float(2.0 / 3.0), Sep::None, Some(4)), "0.6667");
            assert_eq!(format_num(Val::Float(-0.001), Sep::Comma, Some(2)), "0.00");
            assert_eq!(format_num(Val::Float(1e20), Sep::Comma, Some(2)), "1e20");
            assert_eq!(format_num(Val::Int(999), Sep::Comma, None), "999");
        }

        #[test]
        fn percentages_and_ratios() {
            assert!(close(flt("pct(45, 60)"), 75.0));
            assert!(close(flt("pctof(15, 200)"), 30.0));
            assert!(close(flt("pctchg(80, 100)"), 25.0));
            assert!(close(flt("pctchg(-50, -25)"), 50.0));
            assert_eq!(e("pct(1, 0)").1, ErrKind::DivZero);
            assert_eq!(e("pctchg(0, 5)").1, ErrKind::DivZero);
            assert_eq!(simplify_ratio(45.0, 60.0), Some((3, 4)));
            assert_eq!(simplify_ratio(1.5, 0.25), Some((6, 1)));
            assert_eq!(simplify_ratio(-2.0, 4.0), Some((-1, 2)));
            assert_eq!(simplify_ratio(0.0, 0.0), None);
            assert_eq!(simplify_ratio(1.0 / 3.0, 1.0), None);
            let rows = pct_rows(45.0, 60.0);
            let get = |k: &str| rows.iter().find(|r| r.0 == k).unwrap().1.clone();
            assert_eq!(get("A là bao nhiêu % của B"), "75 %");
            assert_eq!(get("Thay đổi từ A đến B"), "+33.3333333333333 %");
            assert_eq!(get("A % của B"), "27");
            assert_eq!(get("B tăng thêm A %"), "87");
            assert_eq!(get("B giảm đi A %"), "33");
            assert_eq!(get("Tỉ lệ A : B"), "3 : 4");
            assert_eq!(pct_rows(0.0, 0.0)[0].1, "—");
        }

        #[test]
        fn more_functions() {
            assert_eq!(int("gcd(12, 18)"), 6);
            assert_eq!(int("gcd(-12, 18, 4)"), 2);
            assert_eq!(int("lcm(4, 6)"), 12);
            assert_eq!(int("lcm(4, 6, 10)"), 60);
            assert_eq!(int("lcm(0, 5)"), 0);
            assert_eq!(e("gcd(1.5, 3)"), (0, ErrKind::NeedInteger("gcd")));
            assert_eq!(e("gcd(3)").1, ErrKind::ArgCount { name: "gcd".into(), min: 2, max: usize::MAX });
            assert!(close(flt("exp(1)"), std::f64::consts::E));
            assert!(close(flt("hypot(3, 4)"), 5.0));
            assert!(FUNC_INFO.iter().all(|f| FUNCS.contains(&f.0)) && FUNC_INFO.len() == FUNCS.len());
        }

        #[test]
        fn scientific_and_combinatorics() {
            assert_eq!(int("5!"), 120);
            assert_eq!(int("0!"), 1);
            assert_eq!(int("3!**2"), 36);
            assert_eq!(int("-3!"), -6);
            assert_eq!(int("fact(20)"), 2_432_902_008_176_640_000);
            assert!(matches!(ev("40!"), Val::Float(f) if (f / 8.159152832478977e47 - 1.0).abs() < 1e-12));
            assert_eq!(e("171!").1, ErrKind::FloatOverflow);
            assert_eq!(e("(-1)!").1, ErrKind::Domain("!"));
            assert_eq!(e("2.5!").1, ErrKind::NeedInteger("!"));
            assert_eq!(int("ncr(5, 2)"), 10);
            assert_eq!(int("ncr(52, 5)"), 2_598_960);
            assert_eq!(int("ncr(100, 50)"), 100_891_344_545_564_193_334_812_497_256);
            assert_eq!(int("ncr(3, 5)"), 0);
            assert_eq!(int("npr(5, 2)"), 20);
            assert_eq!(e("ncr(-1, 2)").1, ErrKind::Domain("ncr"));
            assert_eq!(int("cbrt(27)"), 3);
            assert_eq!(int("cbrt(-8)"), -2);
            assert!(close(flt("cbrt(2)"), 2f64.cbrt()));
            assert_eq!(int("log2(1024)"), 10);
            assert!(close(flt("log2(10)"), 10f64.log2()));
            assert_eq!(int("sign(-4.5)"), -1);
            assert_eq!(int("sign(0)"), 0);
            assert_eq!(int("trunc(-2.7)"), -2);
            assert!(close(flt("deg(pi)"), 180.0));
            assert!(close(flt("sin(rad(30))"), 0.5));
            assert!(close(flt("asin(1)"), std::f64::consts::FRAC_PI_2));
            assert_eq!(e("acos(2)").1, ErrKind::Domain("acos"));
            assert!(close(flt("atan2(1, 1)"), std::f64::consts::FRAC_PI_4));
            assert_eq!(int("popcnt(0xFF)"), 8);
            assert_eq!(e("popcnt(-1)").1, ErrKind::Domain("popcnt"));
            assert_eq!(int("rol(0x81, 1, 8)"), 0x03);
            assert_eq!(int("ror(0x81, 1, 8)"), 0xC0);
            assert_eq!(int("rol(1, 63)"), 1i128 << 63);
            assert_eq!(int("rol(1, -1, 8)"), 0x80);
            assert_eq!(int("ror(0x1234, 16, 16)"), 0x1234);
            assert_eq!(e("rol(1, 1, 65)").1, ErrKind::Domain("rol"));
            assert_eq!(rotate(-1, 3, 8, true), 0xFF);
            assert_eq!(rotate(0x81, i128::MIN, 8, false), 0x81);
            assert_eq!(rotate(0x81, i128::MAX, 8, true), rotate(0x81, 7, 8, true));
            // "!" is not a prefix operator.
            assert!(eval("!3", None).is_err());
        }

        #[test]
        fn negative_zero_in_ieee_input() {
            assert_eq!(parse_float_input("-0", false).unwrap(), 0x8000_0000_0000_0000);
            assert_eq!(parse_float_input(" -0.0 ", true).unwrap(), 0x8000_0000);
            assert_eq!(parse_float_input("0", false).unwrap(), 0);
            assert_eq!(parse_float_input("-0 + 1", false).unwrap(), 1f64.to_bits());
            assert_eq!(parse_float_input("-1", false).unwrap(), (-1f64).to_bits());
        }

        #[test]
        fn ieee754() {
            let one = float_to_bits(1.0, false);
            assert_eq!(one, 0x3FF0_0000_0000_0000);
            assert_eq!(float_to_bits(1.0, true), 0x3F80_0000);
            let f = float_fields(one, false);
            assert_eq!((f.sign, f.exp, f.frac, f.bias(), f.unbiased(), f.class()), (0, 1023, 0, 1023, 0, FloatClass::Normal));
            let f = float_fields(0xC000_0000, true);
            assert_eq!((f.sign, f.exp, f.frac, f.unbiased()), (1, 128, 0, 1));
            assert_eq!(float_fields(1, false).class(), FloatClass::Subnormal);
            assert_eq!(float_fields(1, false).unbiased(), -1022);
            assert_eq!(float_fields(0x8000_0000, true).class(), FloatClass::Zero);
            assert_eq!(float_fields(0x7F80_0000, true).class(), FloatClass::Inf);
            assert_eq!(float_fields(0x7FC0_0000, true).class(), FloatClass::NaN);
            assert_eq!(float_text(float_to_bits(0.1, true), true), "0.1");
            assert_eq!(float_text(float_to_bits(-0.0, false), false), "-0.0");
            assert_eq!(float_text(0x7FF0_0000_0000_0000, false), "inf");
            assert_eq!(float_text(0xFFF8_0000_0000_0000, false), "nan");
            assert_eq!(parse_float_input("1/4", false), Ok(0x3FD0_0000_0000_0000));
            assert_eq!(parse_float_input(" -INF ", true), Ok(0xFF80_0000));
            assert!(float_from_bits(parse_float_input("nan", false).unwrap(), false).is_nan());
            assert!(parse_float_input("1 +", false).is_err());
            assert_eq!(parse_bits_hex("0x3ff0_0000 0000 0000", false), Ok(one));
            assert!(parse_bits_hex("123456789", true).is_err());
            assert!(parse_bits_hex("zz", true).is_err());
            assert!(parse_bits_hex("", true).is_err());
            // Text round trip for every class.
            for b in [one, 1, 0x7FEF_FFFF_FFFF_FFFF, 0x8000_0000_0000_0000, float_to_bits(0.1, false)] {
                assert_eq!(parse_float_input(&float_text(b, false), false), Ok(b));
            }
        }

        #[test]
        fn ieee754_neighbours_and_exact() {
            let one = float_to_bits(1.0, false);
            assert_eq!(float_from_bits(float_step(one, false, true), false), 1.0 + f64::EPSILON);
            assert_eq!(float_step(0, false, true), 1);
            assert_eq!(float_step(0, true, false), 0x8000_0001);
            assert_eq!(float_from_bits(float_step(float_to_bits(-1.0, false), false, true), false), -1.0 + f64::EPSILON / 2.0);
            assert_eq!(float_step(0x7FF0_0000_0000_0000, false, true), 0x7FF0_0000_0000_0000);
            assert_eq!(float_step(0x7FEF_FFFF_FFFF_FFFF, false, true), 0x7FF0_0000_0000_0000);
            assert_eq!(float_ulp(one, false), Some(f64::EPSILON));
            assert_eq!(float_ulp(float_to_bits(1.0, true), true), Some(f32::EPSILON as f64));
            assert_eq!(float_ulp(0x7FF0_0000_0000_0000, false), None);
            assert!(float_ulp(0x7FEF_FFFF_FFFF_FFFF, false).is_some_and(|u| u.is_finite() && u > 0.0));
            assert_eq!(exact_decimal(float_to_bits(0.1, false), false).unwrap(), "0.1000000000000000055511151231257827021181583404541015625");
            assert_eq!(exact_decimal(float_to_bits(0.1, true), true).unwrap(), "0.100000001490116119384765625");
            assert_eq!(exact_decimal(float_to_bits(3.0, false), false).unwrap(), "3");
            assert_eq!(exact_decimal(float_to_bits(-2.5, false), false).unwrap(), "-2.5");
            assert_eq!(exact_decimal(float_to_bits(2f64.powi(70), false), false).unwrap(), "1180591620717411303424");
            assert_eq!(exact_decimal(0x8000_0000, true).unwrap(), "-0");
            assert_eq!(exact_decimal(0x7F80_0000, true), None);
            let tiny = exact_decimal(1, false).unwrap();
            assert!(tiny.starts_with(&format!("0.{}49406564584124654", "0".repeat(323))), "{tiny}");
            assert_eq!(exact_decimal(float_to_bits(f64::MAX, false), false).unwrap().len(), 309);
        }

        fn ev(s: &str) -> Val {
            eval(s, None).unwrap_or_else(|e| panic!("{s}: {e:?}"))
        }
        fn int(s: &str) -> i128 {
            match ev(s) {
                Val::Int(i) => i,
                v => panic!("{s}: not an int: {v:?}"),
            }
        }
        fn flt(s: &str) -> f64 {
            ev(s).as_f64()
        }
        fn close(a: f64, b: f64) -> bool {
            (a - b).abs() <= 1e-9 * b.abs().max(1.0)
        }
        fn e(s: &str) -> (usize, ErrKind) {
            let er = eval(s, None).expect_err(s);
            (er.pos, er.kind)
        }

        #[test]
        fn precedence_and_associativity() {
            assert_eq!(int("1 + 2 * 3"), 7);
            assert_eq!(int("(1 + 2) * 3"), 9);
            assert_eq!(int("10 - 4 - 3"), 3);
            assert_eq!(int("100 / 10 / 5"), 2);
            assert_eq!(int("2 ** 3 ** 2"), 512);
            assert_eq!(int("-2 ** 2"), -4);
            assert_eq!(int("(-2) ** 2"), 4);
            assert!(close(flt("2 ** -1"), 0.5));
            assert_eq!(int("1 << 2 + 1"), 8);
            assert_eq!(int("1 | 2 ^ 3 & 4"), 3);
            assert_eq!(int("6 & 3 | 8"), 10);
            assert_eq!(int("7 % 3 * 2"), 2);
            assert_eq!(int("2 * 3 % 4"), 2);
            assert_eq!(int("-7 // 2"), -4);
            assert_eq!(int("7 // 2"), 3);
            assert_eq!(int("-7 % 3"), -1);
            assert_eq!(ev("7 / 2"), Val::Float(3.5));
            assert_eq!(ev("6 / 3"), Val::Int(2));
            assert_eq!(int("--3"), 3);
            assert_eq!(int("2 × 3 − 1"), 5);
            assert_eq!(ev("9 ÷ 2"), Val::Float(4.5));
            assert_eq!(int("((((1))))"), 1);
        }

        #[test]
        fn bitwise() {
            assert_eq!(int("0xF0 | 0x0F"), 255);
            assert_eq!(int("0b1100 ^ 0b1010"), 6);
            assert_eq!(int("0b1100 & 0b1010"), 8);
            assert_eq!(int("~5"), -6);
            assert_eq!(int("~0 & 0xFF"), 255);
            assert_eq!(int("1 << 63"), 1i128 << 63);
            assert_eq!(int("-16 >> 2"), -4);
            assert_eq!(int("0xFF >> 4"), 15);
            assert_eq!(int("4.0 | 1"), 5);
            assert_eq!(e("1.5 & 1"), (4, ErrKind::NeedInteger("&")));
            assert_eq!(e("1 << 128"), (2, ErrKind::ShiftRange));
            assert_eq!(e("1 << -1"), (2, ErrKind::ShiftRange));
            assert_eq!(e("1 << 127"), (2, ErrKind::Overflow));
            assert_eq!(e("~1.5"), (0, ErrKind::NeedInteger("~")));
        }

        #[test]
        fn literals() {
            assert_eq!(int("1_000_000"), 1_000_000);
            assert_eq!(int("0xFF_FF"), 65535);
            assert_eq!(int("0xff"), 255);
            assert_eq!(int("0o17"), 15);
            assert_eq!(int("0b_1010"), 10);
            assert_eq!(ev("1e3"), Val::Float(1000.0));
            assert_eq!(ev("2.5e-1"), Val::Float(0.25));
            assert_eq!(ev(".5"), Val::Float(0.5));
            assert_eq!(int("0xFFFFFFFFFFFFFFFF"), u64::MAX as i128);
            assert_eq!(e("1_"), (1, ErrKind::BadNumber));
            assert_eq!(e("0x"), (0, ErrKind::BadNumber));
            assert_eq!(e("0b102"), (4, ErrKind::BadDigit('2', 2)));
            assert_eq!(e("0o8"), (2, ErrKind::BadDigit('8', 8)));
            assert_eq!(e("2pi"), (1, ErrKind::BadNumber));
            assert_eq!(e("1 + 99999999999999999999999999999999999999999"), (4, ErrKind::NumberTooBig));
        }

        #[test]
        fn functions_and_constants() {
            assert_eq!(ev("sqrt(16)"), Val::Int(4));
            assert!(close(flt("sqrt(2)"), std::f64::consts::SQRT_2));
            assert_eq!(int("max(1, 5, 3)"), 5);
            assert_eq!(int("min(4, -2)"), -2);
            assert_eq!(ev("min(2, 1.5)"), Val::Float(1.5));
            assert_eq!(int("round(2.5)"), 3);
            assert_eq!(int("floor(-1.5)"), -2);
            assert_eq!(int("ceil(1.2)"), 2);
            assert_eq!(int("abs(-5)"), 5);
            assert!(close(flt("log(1000)"), 3.0));
            assert!(close(flt("log(8, 2)"), 3.0));
            assert!(close(flt("ln(e)"), 1.0));
            assert!(close(flt("sin(0)"), 0.0));
            assert!(close(flt("cos(pi)"), -1.0));
            assert!(close(flt("tan(0)"), 0.0));
            assert!(close(flt("2 * PI"), std::f64::consts::TAU));
            assert_eq!(eval("ans + 1", Some(Val::Int(41))), Ok(Val::Int(42)));
            assert_eq!(e("ans"), (0, ErrKind::NoAns));
            assert_eq!(e("sqrt(-1)"), (0, ErrKind::Domain("sqrt")));
            assert_eq!(e("1 + ln(0)"), (4, ErrKind::Domain("ln")));
            assert_eq!(e("max()"), (0, ErrKind::ArgCount { name: "max".into(), min: 1, max: usize::MAX }));
            assert_eq!(e("sqrt(1, 2)"), (0, ErrKind::ArgCount { name: "sqrt".into(), min: 1, max: 1 }));
            assert_eq!(e("2 + sqrt"), (4, ErrKind::NeedParen("sqrt".into())));
            assert_eq!(e("foo + 1"), (0, ErrKind::UnknownName("foo".into())));
            assert_eq!(e("bar(1)"), (0, ErrKind::UnknownName("bar".into())));
        }

        #[test]
        fn errors_with_positions() {
            assert_eq!(e(""), (0, ErrKind::Empty));
            assert_eq!(e("   "), (0, ErrKind::Empty));
            assert_eq!(e("1 +"), (3, ErrKind::UnexpectedEnd));
            assert_eq!(e("(1 + 2"), (0, ErrKind::UnclosedParen));
            assert_eq!(e("2 * (1 + max(1, 2)"), (4, ErrKind::UnclosedParen));
            assert_eq!(e("1 + 2)"), (5, ErrKind::UnmatchedParen));
            assert_eq!(e("1 $ 2"), (2, ErrKind::UnexpectedChar('$')));
            assert_eq!(e("1 2"), (2, ErrKind::Unexpected("2".into())));
            assert_eq!(e("1 + * 2"), (4, ErrKind::Unexpected("*".into())));
            assert_eq!(e("()"), (1, ErrKind::Unexpected(")".into())));
            assert_eq!(e("1 / 0"), (2, ErrKind::DivZero));
            assert_eq!(e("1 % 0"), (2, ErrKind::DivZero));
            assert_eq!(e("1.5 / 0"), (4, ErrKind::DivZero));
            assert_eq!(e("170141183460469231731687303715884105727 + 1"), (40, ErrKind::Overflow));
            assert_eq!(e("2 ** 200"), (2, ErrKind::Overflow));
            assert_eq!(e("-(-170141183460469231731687303715884105727 - 1)"), (0, ErrKind::Overflow));
            assert_eq!(e("1e308 * 10"), (6, ErrKind::FloatOverflow));
            assert_eq!(e("(-8) ** 0.5"), (5, ErrKind::Domain("**")));
            // Positions count characters, not bytes.
            assert_eq!(e("2 × $"), (4, ErrKind::UnexpectedChar('$')));
            assert!(!e("1 +").1.eq(&ErrKind::Empty));
            assert!(!CalcError { pos: 0, kind: ErrKind::DivZero }.message().is_empty());
        }

        #[test]
        fn base_formatting() {
            assert_eq!(format_base(255, 16, 64, false), "FF");
            assert_eq!(format_base(0x12345, 16, 64, false), "1 2345");
            assert_eq!(format_base(5, 2, 8, false), "0101");
            assert_eq!(format_base(0xA5, 2, 8, false), "1010 0101");
            assert_eq!(format_base(8, 8, 32, false), "10");
            assert_eq!(format_base(0x1FF, 16, 8, false), "FF");
            assert_eq!(group("1234567", 3), "1 234 567");
            assert_eq!(radix_digits(35, 36), "Z");
            assert_eq!(literal(255, 16), "0xFF");
            assert_eq!(literal(5, 2), "0b101");
            assert_eq!(literal(-3, 16), "-3");
            assert_eq!(literal(42, 10), "42");
            assert_eq!(eval(&literal(0xBEEF, 16), None), Ok(Val::Int(0xBEEF)));
            assert_eq!(fmt_float(0.1 + 0.2), "0.3");
            assert_eq!(fmt_float(1e20), "1e20");
            assert_eq!(fmt_float(2.5), "2.5");
            assert_eq!(fmt_float(-0.0), "0");
            assert_eq!(int_view(Val::Float(3.7)), Some((3, false)));
            assert_eq!(int_view(Val::Float(4.0)), Some((4, true)));
            assert_eq!(int_view(Val::Float(1e300)), None);
        }

        #[test]
        fn twos_complement() {
            assert_eq!(format_base(-1, 16, 8, true), "FF");
            assert_eq!(format_base(-1, 16, 64, true), "FFFF FFFF FFFF FFFF");
            assert_eq!(format_base(-1, 2, 8, true), "1111 1111");
            assert_eq!(format_base(-1, 10, 8, true), "-1");
            assert_eq!(format_base(-1, 10, 8, false), "255");
            assert_eq!(format_base(-128, 16, 8, true), "80");
            assert_eq!(format_base(128, 10, 8, true), "-128");
            assert_eq!(format_base(-2, 8, 16, true), "177776");
            assert_eq!(word_value(0x7F, 8, true), 127);
            assert_eq!(word_value(0x80, 8, true), -128);
            assert_eq!(word_value(0xFFFF_FFFF, 32, true), -1);
            assert_eq!(word_value(-1, 64, false), u64::MAX as i128);
            assert_eq!(word_value(-1, 64, true), -1);
            assert!(fits(127, 8, true));
            assert!(!fits(128, 8, true));
            assert!(fits(-128, 8, true));
            assert!(fits(255, 8, false));
            assert!(!fits(-1, 8, false));
            assert!(!fits(256, 8, false));
            assert!(fits(i64::MIN as i128, 64, true));
        }

        #[test]
        fn base_parsing() {
            assert_eq!(parse_in_base("ff", 16), Ok((255, 16)));
            assert_eq!(parse_in_base("-101", 2), Ok((-5, 2)));
            assert_eq!(parse_in_base("0x1F", 10), Ok((31, 16)));
            assert_eq!(parse_in_base("0b11", 10), Ok((3, 2)));
            assert_eq!(parse_in_base("0b1", 16), Ok((0xB1, 16)));
            assert_eq!(parse_in_base("1 000_000", 10), Ok((1_000_000, 10)));
            assert_eq!(parse_in_base("z", 36), Ok((35, 36)));
            assert_eq!(parse_in_base("12", 2).unwrap_err().kind, ErrKind::BadDigit('2', 2));
            assert_eq!(parse_in_base("12", 2).unwrap_err().pos, 1);
            assert_eq!(parse_in_base("", 10).unwrap_err().kind, ErrKind::Empty);
            assert_eq!(signed_radix(-255, 16), "-FF");
            assert_eq!(signed_radix(35, 36), "Z");
        }

        #[test]
        fn units() {
            let f = |k: &str| DATA.iter().find(|u| u.0 == k).unwrap().1;
            assert_eq!(convert(1.0, f("GiB"), f("B")), 1_073_741_824.0);
            assert!(close(convert(1.0, f("GB"), f("GiB")), 0.931_322_574_615_478_5));
            assert_eq!(convert(8.0, f("bit"), f("B")), 1.0);
            assert_eq!(convert(1.0, f("Gbit"), f("MB")), 125.0);
            assert_eq!(human_bytes(1536.0, true), "1.5 KiB");
            assert_eq!(human_bytes(1536.0, false), "1.54 KB");
            assert_eq!(human_bytes(10.0, true), "10 B");
            let ts = |k: &str| TIME.iter().find(|u| u.0 == k).unwrap().1;
            assert_eq!(convert(2.0, ts("h"), ts("min")), 120.0);
            assert_eq!(humanize(93784.5), "1d 2h 3m 4.5s");
            assert_eq!(humanize(0.0), "0s");
            assert_eq!(humanize(-90.0), "-1m 30s");
            assert_eq!(humanize(0.25), "0.25s");
            assert_eq!(iso8601(93784.5), "P1DT2H3M4.5S");
            assert_eq!(iso8601(0.0), "PT0S");
            assert_eq!(iso8601(86400.0), "P1D");
            assert_eq!(iso8601(3600.0), "PT1H");
            assert_eq!(short(2.500, 3), "2.5");
        }

        #[test]
        fn full_unit_text_and_char_views() {
            let si = UnitInfo { dim: Dim::Data, iec: false, target: None };
            assert_eq!(unit_text(1536.0, &si), "1.54 KB");
            assert_eq!(unit_text_full(1536.0, &si), "1.536 KB");
            assert_eq!(unit_text_full(-1536.0, &si), "-1.536 KB");
            assert_eq!(unit_text_full(1152.0, &UnitInfo { dim: Dim::Data, iec: true, target: None }), "1.125 KiB");
            assert_eq!(unit_text_full(5400.0, &UnitInfo { dim: Dim::Time, iec: false, target: None }), "1h 30m");
            // The full text reads back to the same bytes.
            let vars = Vars::new();
            assert_eq!(run_units(&unit_text_full(1536.0, &si), None, &vars).unwrap().1.as_f64(), 1536.0);
            assert_eq!(ascii_view(0x4142, 64), "AB");
            assert_eq!(ascii_view(0x8950_4E47, 32), "·PNG");
            assert_eq!(ascii_view(0x0041_0042, 32), "A·B");
            assert_eq!(ascii_view(0x41, 8), "A");
            assert_eq!(ascii_view(0, 16), "·");
            assert_eq!(char_view(0x41), Some("U+0041 A".into()));
            assert_eq!(char_view(0xE9), Some("U+00E9 é".into()));
            assert_eq!(char_view(0x1F600), Some("U+1F600 😀".into()));
            assert_eq!(char_view(10), None);
            assert_eq!(char_view(0xD800), None);
            assert_eq!(char_view(-1), None);
            assert_eq!(char_view(0x11_0000), None);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The page.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
enum Tab {
    #[default]
    Calc,
    Data,
    Time,
    Base,
    Float,
    Pct,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
enum Radix {
    #[default]
    Dec,
    Hex,
    Bin,
    Oct,
}

impl Radix {
    fn n(self) -> u32 {
        match self {
            Radix::Dec => 10,
            Radix::Hex => 16,
            Radix::Bin => 2,
            Radix::Oct => 8,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Radix::Dec => "DEC",
            Radix::Hex => "HEX",
            Radix::Bin => "BIN",
            Radix::Oct => "OCT",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct HistItem {
    expr: String,
    result: String,
    /// The result at full precision when `result` is rounded for display ("1.536 KB" for
    /// "1.54 KB"); empty when they are the same, and in files from before.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    exact: String,
}

impl HistItem {
    /// What copying or re-inserting the result uses.
    fn full(&self) -> &str {
        if self.exact.is_empty() { &self.result } else { &self.exact }
    }
}

/// History as plain text, oldest first, one "expr = result" per line.
fn history_text(h: &[HistItem]) -> String {
    h.iter().rev().map(|x| format!("{} = {}", x.expr, x.full())).collect::<Vec<_>>().join("\n")
}

/// What the page keeps between runs (native-tb-calc.json).
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    tab: Tab,
    word: u32,
    signed: bool,
    primary: Radix,
    history: Vec<HistItem>,
    data_unit: usize,
    time_unit: usize,
    base_from: u32,
    base_to: u32,
    /// User variables as (name, value saved with `engine::val_store`).
    vars: Vec<(String, String)>,
    /// The function list opened or closed by hand; None: open when the pane is tall enough.
    funcs_show: Option<bool>,
    fl_single: bool,
    /// How the result is shown: thousands separator, and decimals (-1: shortest form).
    sep: engine::Sep,
    dp: i8,
    /// The converter and percentage fields, so they survive a restart.
    data_in: String,
    time_in: String,
    base_in: String,
    pct_a: String,
    pct_b: String,
    /// The calculator line and `ans` (saved with `engine::val_store`, empty: none), so a restart
    /// does not lose the expression being worked on.
    input: String,
    ans: String,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            tab: Tab::Calc,
            word: 64,
            signed: true,
            primary: Radix::Dec,
            history: Vec::new(),
            data_unit: 9,
            time_unit: 3,
            base_from: 10,
            base_to: 36,
            vars: Vec::new(),
            funcs_show: None,
            fl_single: false,
            sep: engine::Sep::None,
            dp: -1,
            data_in: "1".into(),
            time_in: "90".into(),
            base_in: "255".into(),
            pct_a: "45".into(),
            pct_b: "60".into(),
            input: String::new(),
            ans: String::new(),
        }
    }
}

/// Whether a history entry matches the filter: every word of `q` is in its expression or its
/// result, ignoring case.
fn hist_matches(h: &HistItem, q: &str) -> bool {
    let hay = format!("{}\n{}", h.expr, h.result).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

/// Above this many entries the history shows a filter field.
const HIST_FILTER_MIN: usize = 6;

/// What an armed "clear all" button would clear.
#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    History,
    Vars,
}

/// The input after picking a function in the reference: a valid expression is wrapped
/// (`sqrt(2+2)`), anything else gets `name(` appended.
fn insert_func(input: &str, name: &str, valid: bool) -> String {
    let tr = input.trim();
    if valid && !tr.is_empty() && !tr.contains('=') {
        format!("{name}({tr})")
    } else {
        format!("{}{}{name}(", input, if input.ends_with(|c: char| c.is_alphanumeric() || c == ')' || c == '_') { " * " } else { "" })
    }
}

/// The input after picking a constant, a variable or a history result: appended, with ` * `
/// after a value.
fn insert_name(input: &str, name: &str) -> String {
    format!("{}{}{name}", input, if input.ends_with(|c: char| c.is_alphanumeric() || c == ')' || c == '_' || c == '.') { " * " } else { "" })
}

/// A result as copied or put back in the input: without the display rounding of floats.
fn full_text(v: Val) -> String {
    match v {
        Val::Int(i) => i.to_string(),
        Val::Float(f) => engine::fmt_full(f),
    }
}

/// Where ↑ (`older`) or ↓ goes from `cur` in a history of `len` entries; None is the typed line.
fn browse_step(cur: Option<usize>, older: bool, len: usize) -> Option<usize> {
    match (cur, older) {
        (_, _) if len == 0 => None,
        (None, true) => Some(0),
        (Some(i), true) => Some((i + 1).min(len - 1)),
        (None, false) | (Some(0), false) => None,
        (Some(i), false) => Some(i - 1),
    }
}

const HISTORY_MAX: usize = 200;
const CONTROL_H: f32 = 30.0;
/// From this pane height the function list starts open: closed, the page ended half way down.
const FUNCS_OPEN_H: f32 = 640.0;

/// A screenshot run shows the defaults, unless it was given a data folder of its own.
pub fn shot_defaults() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    set("DEVSUITE_NATIVE_SHOT") && !set("DEVSUITE_NATIVE_DATA_DIR")
}

/// The width of one line of `text`.
pub fn text_w(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, Color32::WHITE).size().x)
}

/// The width `kit::seg` takes for these labels (12.5 px semibold, 22 px padding each, 3 px inset).
pub fn seg_w(ui: &egui::Ui, labels: &[&str]) -> f32 {
    labels.iter().map(|l| text_w(ui, l, egui::FontId::new(12.5, crate::theme::semibold())) + 22.0).sum::<f32>() + 6.0
}

/// In a wrapping row: starts a new line when the next `need` px do not fit on this one, so a
/// label is never left at the end of a line with its control on the next. True when it did.
pub fn keep_together(ui: &mut egui::Ui, need: f32) -> bool {
    if ui.cursor().left() <= ui.max_rect().left() + 1.0 || ui.available_size_before_wrap().x >= need {
        return false;
    }
    ui.end_row();
    // end_row starts a line 0 px high: its first label would sit above the taller control after it.
    ui.set_row_height(CONTROL_H);
    true
}

/// A small pill (a count, a type). `kit::badge` takes the height of its row, a tall pill in the
/// 30 px rows here.
fn pill(ui: &mut egui::Ui, p: &Palette, text: &str) {
    let font = egui::FontId::proportional(11.0);
    let w = (text_w(ui, text, font.clone()) + 12.0).max(18.0);
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 18.0), Sense::hover());
    ui.painter().rect_filled(r, 9.0, p.bg3);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, font, p.fg2);
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-calc.json")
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

/// Set while native-tb-calc.json could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn load_saved() -> Saved {
    load_kept(&saved_path(), &KEEP_SAVED)
}

pub struct State {
    loaded: bool,
    s: Saved,
    input: String,
    /// The input `result` was computed from, the `ans` it used and the variables' revision.
    evaluated: Option<(String, Option<Val>, u64)>,
    result: Option<Result<Val, CalcError>>,
    /// The variable the input assigns (`x = …`), when it does.
    assign: Option<String>,
    /// The units of the input (`5 MB + 300 KB`), when it has some.
    unit: Option<engine::UnitInfo>,
    /// The history filter (not saved).
    hist_filter: String,
    vars: engine::Vars,
    vars_rev: u64,
    confirm: Option<Confirm>,
    /// IEEE-754 tab: the bit pattern, and the value / hex fields being edited.
    fl_bits: u64,
    fl_in: String,
    fl_hex: String,
    fl_err: Option<String>,
    ans: Option<Val>,
    /// Position in the history while browsing it with ↑ / ↓ (None: editing the live input).
    hist_cursor: Option<usize>,
    /// The line being typed when browsing the history began: ↓ past the newest entry brings it back.
    draft: String,
    /// Scroll the history to the entry just reached with ↑ / ↓.
    hist_scroll: bool,
    /// Focus the input (and put the cursor at its end) next frame.
    focus_input: bool,
    dirty: bool,
    /// The height of the pane under the tabs, and of the variables card in the last frame: the
    /// history beside the calculator fills what is left of it.
    view_h: f32,
    vars_h: f32,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            s: Saved::default(),
            input: String::new(),
            evaluated: None,
            result: None,
            assign: None,
            unit: None,
            hist_filter: String::new(),
            vars: engine::Vars::new(),
            vars_rev: 0,
            confirm: None,
            fl_bits: engine::float_to_bits(0.1, false),
            fl_in: "0.1".into(),
            fl_hex: "3FB9 9999 9999 999A".into(),
            fl_err: None,
            ans: None,
            hist_cursor: None,
            draft: String::new(),
            hist_scroll: false,
            focus_input: true,
            dirty: false,
            view_h: 0.0,
            vars_h: 96.0,
        }
    }
}

fn card(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12)
}

/// Beside a label use 13.0: at 12.5, 13.5 and 14 the font lands 1 to 2 px above the label's line.
fn mono(size: f32) -> egui::FontId {
    egui::FontId::monospace(size)
}

fn copy(ui: &egui::Ui, text: &str) {
    ui.ctx().copy_text(text.to_string());
    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {}", kit::elide_with(text, 40.0 * 8.0, |t| t.chars().count() as f32 * 8.0))));
}

/// A small caption label.
fn caption(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(11.5).color(p.fg3));
}

/// A caption in a column `w` wide, so the fields after several of them line up.
fn caption_col(ui: &mut egui::Ui, p: &Palette, text: &str, w: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, CONTROL_H), Sense::hover());
    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(11.5), p.fg3);
}

/// The input with the error position marked: the character at `pos` on a red background (a
/// marked space when the error is at the end).
fn error_job(src: &str, pos: usize, p: &Palette) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = mono(13.0);
    let normal = egui::TextFormat { font_id: font.clone(), color: p.fg2, ..Default::default() };
    let mark = egui::TextFormat { font_id: font, color: Color32::WHITE, background: kit::RED, ..Default::default() };
    let chars: Vec<char> = src.chars().collect();
    let before: String = chars.iter().take(pos).collect();
    job.append(&before, 0.0, normal.clone());
    if pos < chars.len() {
        job.append(&chars[pos].to_string(), 0.0, mark);
        let after: String = chars.iter().skip(pos + 1).collect();
        job.append(&after, 0.0, normal);
    } else {
        job.append(" ", 0.0, mark);
    }
    job
}

/// `lead` then `text` in one font, so both sit on one line whatever wraps. A value without spaces
/// is cut where the line ends: egui prefers to break after a "-", which left the minus of a long
/// number alone on the first line.
fn value_job(lead: &str, lead_color: Color32, text: &str, color: Color32, font: egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = |color| egui::TextFormat { font_id: font.clone(), color, ..Default::default() };
    if !lead.is_empty() {
        job.append(lead, 0.0, format(lead_color));
    }
    job.append(text, 0.0, format(color));
    job.wrap.break_anywhere = !text.contains(' ');
    job
}

const AMBER: Color32 = Color32::from_rgb(0xd0, 0x8a, 0x1c);

/// "Clear all" and "Cancel" for a right-to-left header row: Some(true) clears, Some(false) cancels.
fn confirm_clear(ui: &mut egui::Ui, p: &Palette) -> Option<bool> {
    let mut out = None;
    if kit::danger_btn(ui, p, "trash", t("Xoá hết")).clicked() {
        out = Some(true);
    }
    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
        out = Some(false);
    }
    out
}

fn shortcuts_card(ui: &mut egui::Ui, p: &Palette) {
    ui.label(RichText::new(t("Phím tắt")).family(crate::theme::semibold()));
    ui.add_space(4.0);
    egui::Grid::new("tb-calc-keys").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
        for (k, d) in [
            ("Enter", t("Tính và lưu vào lịch sử")),
            ("↑ / ↓", t("Gọi lại lịch sử trong ô nhập")),
            ("Esc", t("Xoá ô nhập")),
            ("Alt+1 … 6", t("Chuyển thẻ")),
            ("x = 5", t("Gán biến, dùng lại bằng tên")),
            ("5 MB to KiB", t("Tính với đơn vị dung lượng / thời gian; to / in để đổi đơn vị")),
        ] {
            ui.label(RichText::new(k).font(mono(12.0)).color(p.accent));
            ui.label(RichText::new(d).color(p.fg2));
            ui.end_row();
        }
    });
}

/// The raw bits of a float in grouped upper-case hex, all digits shown.
fn hex_bits(bits: u64, single: bool) -> String {
    engine::group(&format!("{:0w$X}", bits, w = (engine::float_width(single) / 4) as usize), 4)
}

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.loaded = true;
            if !shot_defaults() {
                self.s = load_saved();
            }
            show_load_problems(ui.ctx());
            if !matches!(self.s.word, 8 | 16 | 32 | 64) {
                self.s.word = 64;
            }
            self.s.data_unit = self.s.data_unit.min(engine::DATA.len() - 1);
            self.s.time_unit = self.s.time_unit.min(engine::TIME.len() - 1);
            self.s.base_from = self.s.base_from.clamp(2, 36);
            self.s.base_to = self.s.base_to.clamp(2, 36);
            self.s.dp = self.s.dp.clamp(-1, 12);
            self.vars = self.s.vars.iter().filter(|(n, _)| engine::valid_name(n) && !engine::is_reserved(n)).filter_map(|(n, v)| Some((n.clone(), engine::val_load(v)?))).collect();
            if self.s.fl_single {
                self.set_float_bits(engine::float_to_bits(0.1, true));
            }
            self.input = self.s.input.clone();
            self.ans = engine::val_load(&self.s.ans);
        }
        // Alt+1…6 switch the tabs (Ctrl+digits belong to the app's tool switcher).
        let alt_tab = ui.input_mut(|i| {
            [(egui::Key::Num1, Tab::Calc), (egui::Key::Num2, Tab::Float), (egui::Key::Num3, Tab::Data), (egui::Key::Num4, Tab::Time), (egui::Key::Num5, Tab::Base), (egui::Key::Num6, Tab::Pct)]
                .into_iter()
                .find(|(k, _)| i.consume_key(egui::Modifiers::ALT, *k))
                .map(|(_, t)| t)
        });
        if let Some(tab) = alt_tab {
            self.s.tab = tab;
        }
        let before_tab = self.s.tab;
        let line_before = (self.input.clone(), self.ans);

        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The keyboard button first, from the right; the six tabs get the rest and scroll
            // sideways when the pane is narrower than them (they ran past the edge, hiding it).
            // 32 px: the tab bar's height, so the 24 px button centres on it.
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 32.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                kit::icon_btn(ui, p, "keyboard", "").on_hover_ui(|ui| shortcuts_card(ui, p));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let tabs = [(Tab::Calc, t("Máy tính")), (Tab::Float, "IEEE-754"), (Tab::Data, t("Dung lượng")), (Tab::Time, t("Thời gian")), (Tab::Base, t("Hệ cơ số")), (Tab::Pct, t("Phần trăm"))];
                    // In a narrow split the six names were cut to "Máy …", "Dun…": a list instead.
                    if ui.available_width() < seg_w(ui, &tabs.map(|x| x.1)) {
                        ui.spacing_mut().interact_size.y = CONTROL_H;
                        let name = tabs.iter().find(|x| x.0 == self.s.tab).map_or("", |x| x.1);
                        egui::ComboBox::from_id_salt("tb-calc-tab-list").selected_text(name).width((ui.available_width() - 8.0).clamp(120.0, 260.0)).show_ui(ui, |ui| {
                            for (tab, name) in tabs {
                                ui.selectable_value(&mut self.s.tab, tab, name);
                            }
                        });
                        return;
                    }
                    egui::ScrollArea::horizontal().id_salt("tb-calc-tabs").auto_shrink([false, true]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                        kit::tabs(ui, p, &mut self.s.tab, &tabs);
                    });
                });
            });
        });
        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, p.border));
        if self.s.tab != before_tab {
            self.dirty = true;
            self.focus_input = self.s.tab == Tab::Calc;
            // An armed "clear all" does not wait on a page left behind.
            self.confirm = None;
        }

        // The converter fields are saved too: a change to any of them marks the settings dirty.
        let fields = |s: &Saved| [s.data_in.clone(), s.time_in.clone(), s.base_in.clone(), s.pct_a.clone(), s.pct_b.clone()];
        let fields_before = fields(&self.s);
        self.view_h = ui.available_height();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().interact_size.y = CONTROL_H;
                match self.s.tab {
                    Tab::Calc => self.calc_ui(ui, p),
                    Tab::Data => self.data_ui(ui, p),
                    Tab::Time => self.time_ui(ui, p),
                    Tab::Base => self.base_ui(ui, p),
                    Tab::Float => self.float_ui(ui, p),
                    Tab::Pct => self.pct_ui(ui, p),
                }
            });
        });
        if fields(&self.s) != fields_before || (self.input.as_str(), self.ans) != (line_before.0.as_str(), line_before.1) {
            self.dirty = true;
        }

        if self.dirty {
            self.dirty = false;
            self.s.input = self.input.clone();
            self.s.ans = self.ans.map(engine::val_store).unwrap_or_default();
            self.save();
        }
    }

    fn save(&self) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        // Saves run off the UI thread; a numbered ticket and one lock make sure an older save that
        // finishes late never overwrites a newer one.
        static TICKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        if let Ok(text) = serde_json::to_string(&self.s) {
            let mine = TICKET.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            std::thread::spawn(move || {
                let _g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
                if TICKET.load(std::sync::atomic::Ordering::SeqCst) == mine {
                    let _ = crate::theme::write_atomic(&saved_path(), &text);
                }
            });
        }
    }

    fn evaluate(&mut self) {
        let key = (self.input.clone(), self.ans, self.vars_rev);
        if self.evaluated.as_ref() == Some(&key) {
            return;
        }
        self.assign = None;
        self.unit = None;
        self.result = if self.input.trim().is_empty() {
            None
        } else {
            Some(engine::run_units(&self.input, self.ans, &self.vars).map(|(name, v, unit)| {
                self.assign = name;
                self.unit = unit;
                v
            }))
        };
        self.evaluated = Some(key);
    }

    /// Copies the variables into the saved settings and marks them changed.
    fn vars_changed(&mut self) {
        self.s.vars = self.vars.iter().map(|(n, v)| (n.clone(), engine::val_store(*v))).collect();
        self.vars_rev += 1;
        self.dirty = true;
    }

    /// The integer the bit views show, and whether it is exact.
    fn current_int(&self) -> Option<(i128, bool)> {
        match &self.result {
            Some(Ok(v)) => engine::int_view(*v),
            _ => None,
        }
    }

    /// Puts `v` (a word value) in the input as a literal in the primary base.
    fn set_input_int(&mut self, v: i128) {
        self.input = engine::literal(v, self.s.primary.n());
        self.hist_cursor = None;
        self.focus_input = true;
    }

    /// Enter: the result goes to the history and becomes the input, ready for the next step.
    fn commit(&mut self) {
        self.evaluate();
        let Some(Ok(v)) = self.result.clone() else { return };
        let expr = self.input.trim().to_string();
        let unit = self.unit;
        let (shown, full) = match &unit {
            Some(u) => (engine::unit_text(v.as_f64(), u), engine::unit_text_full(v.as_f64(), u)),
            None => (engine::fmt_val(v), full_text(v)),
        };
        // The unit is kept so the next step goes on in it.
        let next = match (&unit, v) {
            (Some(u), _) => engine::unit_input(v.as_f64(), u),
            (None, Val::Int(i)) => engine::literal(i, self.s.primary.n()),
            (None, Val::Float(_)) => full.clone(),
        };
        // Enter again on a result just put in the input is not another calculation ("42 = 42").
        if self.assign.is_some() || (expr != next && expr != full) {
            let exact = if full == shown { String::new() } else { full };
            let item = HistItem { expr, result: shown, exact };
            self.s.history.retain(|h| *h != item);
            self.s.history.insert(0, item);
            self.s.history.truncate(HISTORY_MAX);
        }
        self.ans = Some(v);
        if let Some(name) = self.assign.take() {
            // `x = …`: keep the variable and start a fresh line.
            self.vars.insert(name, v);
            self.vars_changed();
            self.input.clear();
        } else {
            self.input = next;
        }
        self.hist_cursor = None;
        self.focus_input = true;
        self.dirty = true;
    }

    // ---------- calculator tab ----------

    fn calc_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let wide = ui.available_width() >= 780.0;
        if wide {
            let hist_w = 280.0;
            let gap = 12.0;
            let main_w = ui.available_width() - hist_w - gap;
            // The gap is for the two columns only: inside them controls keep the usual spacing.
            let sx = ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(Vec2::new(main_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = sx;
                    ui.set_width(main_w);
                    self.main_column(ui, p);
                });
                ui.allocate_ui_with_layout(Vec2::new(hist_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = sx;
                    ui.set_width(hist_w);
                    // 24: the page's margins; 22: the gap between the cards, and a little spare
                    // so this column alone never makes the page scroll.
                    self.history_ui(ui, p, (self.view_h - 24.0 - self.vars_h - 22.0).max(200.0));
                    ui.add_space(12.0);
                    let top = ui.cursor().top();
                    self.vars_ui(ui, p);
                    let h = ui.min_rect().bottom() - top;
                    if (h - self.vars_h).abs() > 0.5 {
                        self.vars_h = h;
                        ui.ctx().request_repaint();
                    }
                });
            });
        } else {
            self.main_column(ui, p);
            ui.add_space(12.0);
            self.history_ui(ui, p, 0.0);
            ui.add_space(12.0);
            self.vars_ui(ui, p);
        }
    }

    fn main_column(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.input_ui(ui, p);
        self.evaluate();
        ui.add_space(10.0);
        self.result_ui(ui, p);
        ui.add_space(10.0);
        self.bits_ui(ui, p);
        ui.add_space(10.0);
        self.funcs_ui(ui, p);
    }

    fn input_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut commit = false;
        let mut clear = false;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let side = 30.0 * 2.0 + 60.0 + ui.spacing().item_spacing.x * 3.0;
                let te = egui::TextEdit::singleline(&mut self.input)
                    .id(egui::Id::NULL.with("tb-calc-input"))
                    .font(mono(16.0))
                    .hint_text(t("Nhập biểu thức, vd. (0xFF << 4) | 0b1010"))
                    .desired_width((ui.available_width() - side).max(120.0))
                    .min_size(egui::vec2(0.0, 34.0))
                    .align(egui::Align2::LEFT_CENTER);
                let r = ui.add(te);
                if r.changed() {
                    self.hist_cursor = None;
                }
                if std::mem::take(&mut self.focus_input) {
                    r.request_focus();
                    if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                        let n = self.input.chars().count();
                        st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
                        st.store(ui.ctx(), r.id);
                    }
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    commit = true;
                    // Enter drops the focus; a line with an error is not committed, so take it
                    // back here or the user has to click the field to fix it.
                    self.focus_input = true;
                }
                if r.has_focus() || r.lost_focus() {
                    let (up, down, esc) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Escape)));
                    if (up || down) && r.has_focus() {
                        self.browse_history(up);
                    }
                    if esc {
                        clear = true;
                    }
                }
                let ok = matches!(self.result, Some(Ok(_)));
                let why = if self.input.trim().is_empty() { t("Nhập một biểu thức trước") } else { t("Sửa lỗi trong biểu thức trước") };
                if ui.add_enabled_ui(ok, |ui| ui.add_sized([60.0, CONTROL_H], kit::primary("=", p))).inner.on_hover_text(t("Tính và lưu vào lịch sử (Enter)")).on_disabled_hover_text(why).clicked() {
                    commit = true;
                }
                let cr = ui.add_enabled(ok, |ui: &mut egui::Ui| kit::btn(ui, p, "copy", "")).on_hover_text(t("Sao chép kết quả")).on_disabled_hover_text(t("Chưa có kết quả để sao chép"));
                if cr.clicked() {
                    if let Some(Ok(v)) = &self.result {
                        // Full precision: "1.536 KB", not the "1.54 KB" shown.
                        match &self.unit {
                            Some(u) => copy(ui, &engine::unit_text_full(v.as_f64(), u)),
                            None => copy(ui, &full_text(*v)),
                        }
                    }
                }
                if ui.add_enabled(!self.input.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "close", "")).on_hover_text(t("Xoá (Esc)")).on_disabled_hover_text(t("Ô nhập đang trống")).clicked() {
                    clear = true;
                }
            });
        });
        if clear {
            self.input.clear();
            self.hist_cursor = None;
            self.focus_input = true;
        }
        if commit {
            self.commit();
        }
    }

    fn browse_history(&mut self, older: bool) {
        let next = browse_step(self.hist_cursor, older, self.s.history.len());
        if next == self.hist_cursor {
            // Nowhere to go: ↓ on a line being typed must not wipe it.
            return;
        }
        if self.hist_cursor.is_none() {
            self.draft = self.input.clone();
        }
        self.hist_cursor = next;
        self.hist_scroll = true;
        self.input = match next {
            Some(i) => self.s.history[i].expr.clone(),
            None => std::mem::take(&mut self.draft),
        };
        self.focus_input = true;
    }

    fn result_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match self.result.clone() {
                None => {
                    caption(ui, p, t("Thử một ví dụ:"));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for ex in ["0xFF & 0b1010", "1 << 20", "(0xDEAD_BEEF >> 16) ^ 0xFF", "sqrt(2) * pi", "200 + 10%", "max(3, 7, 5) ** 2", "~0", "-1 // 3", "5 MB + 300 KB", "2h + 45min in min", "1d 2h 30m in h", "pct(45, 60)", "ncr(52, 5)", "rol(0x81, 1, 8)"] {
                            if kit::btn(ui, p, "", ex).clicked() {
                                self.input = ex.to_string();
                                self.focus_input = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    caption(ui, p, t("Gán biến bằng x = 5 rồi dùng x trong biểu thức · Danh sách hàm ở bên dưới"));
                }
                Some(Err(e)) => {
                    // Wrapped: a long message in the narrow layout goes on below, not past the edge.
                    ui.horizontal_wrapped(|ui| {
                        let ir = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover()).0;
                        crate::icons::paint(ui, ir, "alert", 16.0, kit::RED);
                        ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::bad_text(p)));
                    });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(error_job(&self.input, e.pos, p)).wrap());
                    if let Some(fixed) = engine::comma_fix(&self.input) {
                        ui.add_space(4.0);
                        let text = tf(format!("Sửa thành {fixed}"));
                        let shown = kit::elide(ui, &text, ui.available_width() - 60.0, 13.0);
                        let r = kit::btn(ui, p, "check", &shown);
                        let r = if shown == text { r } else { r.on_hover_text(&fixed) };
                        if r.clicked() {
                            self.input = fixed;
                            self.focus_input = true;
                        }
                    }
                }
                Some(Ok(v)) => self.values_ui(ui, p, v),
            }
        });
    }

    fn values_ui(&mut self, ui: &mut egui::Ui, p: &Palette, v: Val) {
        let dp = usize::try_from(self.s.dp).ok();
        let main = match &self.unit {
            Some(u) => engine::unit_text_as(v.as_f64(), u, self.s.sep, dp),
            None => engine::format_num(v, self.s.sep, dp),
        };
        let mut inspect = false;
        ui.horizontal(|ui| {
            let lead = match &self.assign {
                Some(n) => format!("{n} = "),
                None => "= ".into(),
            };
            // A long result wraps in the room left of the badge and the IEEE-754 button, which a
            // full-width wrap would push past the right edge.
            let reserve = 150.0;
            let w = (ui.available_width() - reserve).max(80.0);
            // As tall as the row: from a height of 0 the text hung 6 px below the row's centre.
            ui.allocate_ui_with_layout(Vec2::new(w, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(value_job(&lead, p.fg3, &main, p.fg, mono(22.0))).wrap());
            });
            if matches!(v, Val::Float(_)) {
                pill(ui, p, "f64");
            } else {
                pill(ui, p, "i128");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "", "IEEE-754").on_hover_text(t("Xem số này được lưu thế nào dưới dạng số thực IEEE-754")).clicked() {
                    inspect = true;
                }
            });
        });
        if inspect {
            self.open_float(v.as_f64());
        }
        if let Some(u) = self.unit {
            let b = v.as_f64();
            let num = engine::format_num(Val::Float(b), self.s.sep, None);
            let mut forms = match u.dim {
                engine::Dim::Data => vec![format!("{num} B"), engine::human_bytes(b, true), engine::human_bytes(b, false)],
                engine::Dim::Time => vec![format!("{num} s"), engine::humanize(b), engine::iso8601(b)],
            };
            // Not the one already shown above in large type, nor one twice ("500 B").
            forms.dedup();
            forms.retain(|f| *f != main);
            if !forms.is_empty() {
                ui.label(RichText::new(forms.join("  ·  ")).font(mono(13.0)).color(p.fg2));
            }
        }
        ui.horizontal_wrapped(|ui| {
            // Too narrow for both: the choices alone, not the word on a line of its own.
            let need = text_w(ui, t("Hiển thị"), egui::FontId::proportional(11.5)) + ui.spacing().item_spacing.x + seg_w(ui, &[t("Không nhóm"), "1,234.5", "1.234,5", "1 234.5"]);
            if ui.available_width() >= need {
                caption(ui, p, t("Hiển thị"));
            }
            let mut sep = self.s.sep;
            if kit::seg(ui, p, &mut sep, &[(engine::Sep::None, t("Không nhóm")), (engine::Sep::Comma, "1,234.5"), (engine::Sep::Dot, "1.234,5"), (engine::Sep::Space, "1 234.5")]) {
                self.s.sep = sep;
                self.dirty = true;
            }
            let need = text_w(ui, t("Số lẻ"), egui::FontId::proportional(11.5)) + ui.spacing().item_spacing.x + seg_w(ui, &[t("Tự động"), "0", "2", "4", "8"]);
            keep_together(ui, need);
            caption(ui, p, t("Số lẻ"));
            let mut d = self.s.dp;
            if kit::seg(ui, p, &mut d, &[(-1, t("Tự động")), (0, "0"), (2, "2"), (4, "4"), (8, "8")]) {
                self.s.dp = d;
                self.dirty = true;
            }
        })
        .response
        .on_hover_text(t("Chỉ đổi cách hiển thị kết quả; nút sao chép và lịch sử vẫn lấy giá trị đầy đủ"));
        if let Some(n) = &self.assign {
            let n = n.clone();
            caption(ui, p, &tf(format!("Nhấn Enter để lưu biến {n}")));
        }
        if let Some(u) = self.unit {
            caption(ui, p, if u.dim == engine::Dim::Data { t("Các hệ bên dưới tính theo byte") } else { t("Các hệ bên dưới tính theo giây") });
        }
        let iv = engine::int_view(v);
        let (bits, signed) = (self.s.word, self.s.signed);
        if let Some((i, exact)) = iv {
            if !exact {
                caption(ui, p, t("Số thực: các hệ bên dưới dùng phần nguyên"));
            }
            if !engine::fits(i, bits, signed) {
                ui.label(RichText::new(tf(format!("Không vừa {bits} bit {}: các hệ bên dưới đã cắt theo word", if signed { t("có dấu") } else { t("không dấu") }))).size(12.0).color(kit::warn_text(p)));
            }
        } else {
            caption(ui, p, t("Quá lớn để hiển thị theo bit"));
        }
        ui.add_space(6.0);
        let mut pick = None;
        let texts = [Radix::Dec, Radix::Hex, Radix::Bin, Radix::Oct].map(|r| (r, iv.map(|(i, _)| engine::format_base(i, r.n(), bits, signed)).unwrap_or_else(|| "—".into())));
        // The copy buttons line up after the widest value.
        let widest = texts.iter().map(|(_, s)| text_w(ui, s, mono(13.0))).fold(0.0, f32::max).ceil() + 2.0;
        for (r, text) in texts {
            let on = self.s.primary == r;
            ui.horizontal(|ui| {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, 26.0), Sense::click());
                let (h, _) = kit::anim(ui, &resp);
                if on {
                    ui.painter().rect_filled(rect, 6.0, kit::accent_bg(p));
                } else if h > 0.0 {
                    ui.painter().rect_filled(rect, 6.0, p.bg2);
                }
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, r.name(), egui::FontId::new(11.5, crate::theme::semibold()), if on { p.accent } else { p.fg2 });
                if resp.on_hover_text(t("Dùng làm hệ chính khi nhập từ lưới bit và khi nhấn Enter")).clicked() {
                    pick = Some(r);
                }
                let copy_w = 30.0 + ui.spacing().item_spacing.x;
                let vw = widest.min(ui.available_width() - copy_w).max(60.0);
                ui.allocate_ui_with_layout(Vec2::new(vw, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(vw);
                    ui.add(egui::Label::new(RichText::new(&text).font(mono(13.0)).color(if on { p.fg } else { p.fg2 })).wrap());
                });
                if iv.is_some() && kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    let raw: String = text.chars().filter(|c| *c != ' ').collect();
                    let lit = match r {
                        Radix::Dec => raw,
                        Radix::Hex => format!("0x{raw}"),
                        Radix::Bin => format!("0b{raw}"),
                        Radix::Oct => format!("0o{raw}"),
                    };
                    copy(ui, &lit);
                }
            });
        }
        // Magic numbers read as text: 0x89504E47 is "·PNG", 0xE9 is "é".
        if let Some((i, _)) = iv {
            let u = (i as u128) & engine::mask(bits);
            let mut text = format!("ASCII \"{}\"", engine::ascii_view(u, bits));
            if let Some(c) = engine::char_view(engine::word_value(i, bits, signed)) {
                // A character the fonts lack would show as an empty box: its code alone then.
                let known = c.chars().last().is_some_and(|ch| ui.fonts_mut(|f| f.has_glyph(&mono(13.0), ch)));
                text.push_str(&format!("  ·  {}", if known { c.as_str() } else { c.split(' ').next().unwrap_or("") }));
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, t("Dạng ký tự"));
                ui.label(RichText::new(text).font(mono(13.0)).color(p.fg2)).on_hover_text(t("Các byte của word theo ASCII, byte cao trước (· là byte không in được), và ký tự Unicode có mã bằng giá trị này"));
            });
        }
        if let Some(r) = pick {
            self.s.primary = r;
            self.dirty = true;
        }
    }

    fn bits_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let cur = self.current_int().map(|x| x.0);
        let (bits, signed) = (self.s.word, self.s.signed);
        let word = engine::word_value(cur.unwrap_or(0), bits, signed);
        // With an error (or a value too big for the bits) a click here would replace the line being
        // written with a number made from 0.
        let usable = self.result.is_none() || cur.is_some();
        let why = if matches!(self.result, Some(Err(_))) { t("Sửa lỗi trong biểu thức trước") } else { t("Quá lớn để hiển thị theo bit") };
        let mut new_value: Option<i128> = None;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t("Bit")).family(crate::theme::semibold()));
                ui.add_space(6.0);
                let mut w = self.s.word;
                if kit::seg(ui, p, &mut w, &[(8, "8"), (16, "16"), (32, "32"), (64, "64")]) {
                    self.s.word = w;
                    self.dirty = true;
                }
                let mut sg = self.s.signed;
                if kit::seg(ui, p, &mut sg, &[(true, t("Có dấu")), (false, t("Không dấu"))]) {
                    self.s.signed = sg;
                    self.dirty = true;
                }
                let ones = ((word as u128) & engine::mask(bits)).count_ones();
                caption(ui, p, &tf(format!("{ones} bit 1")));
            });
            ui.add_space(8.0);
            if let Some(i) = self.bit_grid(ui, p, word, bits, signed, usable) {
                let u = ((word as u128) & engine::mask(bits)) ^ (1u128 << i);
                new_value = Some(engine::word_value(u as i128, bits, signed));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let m = engine::mask(bits);
                let u = (word as u128) & m;
                let mut op = |ui: &mut egui::Ui, label: &str, tip: &str, f: &dyn Fn(u128) -> u128| {
                    if ui.add_enabled(usable, |ui: &mut egui::Ui| kit::btn(ui, p, "", label)).on_hover_text(tip).on_disabled_hover_text(why).clicked() {
                        new_value = Some(engine::word_value((f(u) & m) as i128, bits, signed));
                    }
                };
                op(ui, "NOT", t("Đảo mọi bit trong word"), &|u| !u);
                op(ui, "<< 1", t("Dịch trái 1 bit"), &|u| u << 1);
                op(ui, ">> 1", t("Dịch phải 1 bit (logic)"), &|u| u >> 1);
                op(ui, "RoL", t("Xoay trái 1 bit: bit cao nhất quay về bit 0"), &|u| engine::rotate(u as i128, 1, bits, true));
                op(ui, "RoR", t("Xoay phải 1 bit: bit 0 quay lên bit cao nhất"), &|u| engine::rotate(u as i128, 1, bits, false));
                op(ui, t("Đảo byte"), t("Đảo thứ tự byte (endian)"), &|u| {
                    let n = (bits / 8) as usize;
                    let b = u.to_le_bytes();
                    let mut out = 0u128;
                    for k in 0..n {
                        out |= (b[k] as u128) << (8 * (n - 1 - k));
                    }
                    out
                });
                op(ui, "0", t("Đặt về 0"), &|_| 0);
            });
        });
        if let Some(v) = new_value {
            self.set_input_int(v);
            self.evaluate();
        }
    }

    /// The 64 bits, most significant first, in rows of 32 (or 16 when narrow); bits above the
    /// word size (all of them when not `usable`) are greyed out. Returns the bit clicked.
    #[allow(clippy::too_many_arguments)]
    fn bit_grid(&self, ui: &mut egui::Ui, p: &Palette, word: i128, bits: u32, signed: bool, usable: bool) -> Option<u32> {
        let u = (word as u128) & engine::mask(bits);
        let w = ui.available_width();
        let per_row: u32 = if w >= 32.0 * 20.0 + 7.0 * 8.0 { 32 } else { 16 };
        let nib_gap = 8.0;
        let gap = 2.0;
        let groups = (per_row / 4) as f32;
        let cell = ((w - (groups - 1.0) * nib_gap - (per_row as f32 - groups) * gap) / per_row as f32).clamp(12.0, if per_row == 32 { 34.0 } else { 26.0 });
        // Room for the bit number under the cell: at 16 it touched the row below.
        let row_h = cell + 21.0;
        let rows = 64 / per_row;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, row_h * rows as f32), Sense::hover());
        let mut clicked = None;
        for row in 0..rows {
            let mut x = rect.left();
            let y = rect.top() + row as f32 * row_h;
            for col in 0..per_row {
                let bit = 63 - (row * per_row + col);
                if col > 0 {
                    x += if col % 4 == 0 { nib_gap } else { gap };
                }
                let r = egui::Rect::from_min_size(egui::pos2(x, y), Vec2::splat(cell));
                x += cell;
                let active = usable && bit < bits;
                let on = active && (u >> bit) & 1 == 1;
                let resp = ui.interact(r, ui.scope_id().with(("tb-calc-bit", bit)), if active { Sense::click() } else { Sense::hover() });
                let (h, _) = if active { kit::anim(ui, &resp) } else { (0.0, 0.0) };
                let fill = if on { p.accent } else if active { kit::mix(p.bg2, p.bg3, h) } else { p.bg2.gamma_multiply(0.5) };
                let sign_bit = signed && active && bit == bits - 1;
                let stroke = if sign_bit { Stroke::new(1.0, kit::mix(p.accent, p.fg3, 0.3)) } else if h > 0.0 { Stroke::new(1.0, kit::mix(p.border, p.accent, h)) } else { Stroke::new(1.0, if active { p.border } else { Color32::TRANSPARENT }) };
                ui.painter().rect(r, 4.0, fill, stroke, egui::StrokeKind::Inside);
                let fg = if on { Color32::WHITE } else if active { p.fg2 } else { kit::mix(p.fg3, p.bg, 0.5) };
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if on { "1" } else { "0" }, mono((cell * 0.55).clamp(9.0, 13.0)), fg);
                if bit % 4 == 0 {
                    ui.painter().text(egui::pos2(r.right(), r.bottom() + 2.0), egui::Align2::RIGHT_TOP, bit.to_string(), egui::FontId::proportional(10.0), if active { p.fg3 } else { kit::mix(p.fg3, p.bg, 0.5) });
                }
                if active {
                    let tip = if sign_bit { tf(format!("Bit {bit} (bit dấu) — nhấn để đảo")) } else { tf(format!("Bit {bit} — nhấn để đảo")) };
                    if resp.on_hover_text(tip).clicked() {
                        clicked = Some(bit);
                    }
                }
            }
        }
        clicked
    }

    /// `min_h`: the height the card fills beside the calculator (0: as tall as its content).
    fn history_ui(&mut self, ui: &mut egui::Ui, p: &Palette, min_h: f32) {
        let mut load: Option<String> = None;
        let mut clear = false;
        let mut remove = None;
        // Less the card's padding and border.
        let inner_h = (min_h - 26.0).max(0.0);
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(inner_h);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Lịch sử")).family(crate::theme::semibold()));
                pill(ui, p, &self.s.history.len().to_string());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.confirm == Some(Confirm::History) && !self.s.history.is_empty() {
                        match confirm_clear(ui, p) {
                            Some(true) => clear = true,
                            Some(false) => self.confirm = None,
                            None => {}
                        }
                    } else if !self.s.history.is_empty() {
                        if kit::icon_btn(ui, p, "trash", t("Xoá lịch sử")).clicked() {
                            self.confirm = Some(Confirm::History);
                        }
                        if kit::icon_btn(ui, p, "copy", t("Sao chép cả lịch sử (mỗi dòng: biểu thức = kết quả)")).clicked() {
                            ui.ctx().copy_text(history_text(&self.s.history));
                            kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng lịch sử", self.s.history.len())));
                        }
                    }
                });
            });
            ui.add_space(6.0);
            if self.s.history.is_empty() {
                ui.vertical_centered(|ui| {
                    // Centred in the card: the header takes 41 px, the icon and text about 100.
                    ui.add_space(((inner_h - 41.0 - 100.0) / 2.0).max(16.0));
                    let ir = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover()).0;
                    crate::icons::paint(ui, ir, "history", 24.0, p.fg3);
                    ui.add_space(6.0);
                    ui.label(RichText::new(t("Chưa có phép tính nào")).color(p.fg2));
                    caption(ui, p, t("Nhấn Enter để lưu kết quả vào đây; ↑ / ↓ trong ô nhập để gọi lại."));
                    ui.add_space(16.0);
                });
                return;
            }
            let filtering = self.s.history.len() > HIST_FILTER_MIN;
            if filtering {
                ui.horizontal(|ui| {
                    // Room for the clear button only while it is there.
                    let clear_w = if self.hist_filter.is_empty() { 0.0 } else { 24.0 + ui.spacing().item_spacing.x };
                    let te = egui::TextEdit::singleline(&mut self.hist_filter)
                        .id(egui::Id::NULL.with("tb-calc-hist-filter"))
                        .hint_text(t("Lọc lịch sử…"))
                        .desired_width((ui.available_width() - clear_w).max(60.0))
                        .min_size(egui::vec2(0.0, 26.0))
                        .align(egui::Align2::LEFT_CENTER);
                    let r = ui.add(te).on_hover_text(t("Mỗi từ phải có trong biểu thức hoặc kết quả"));
                    // egui drops the focus on Escape before the field runs: check lost_focus too.
                    if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.hist_filter.clear();
                    }
                    if !self.hist_filter.is_empty() && kit::icon_btn(ui, p, "close", t("Bỏ lọc")).clicked() {
                        self.hist_filter.clear();
                    }
                });
                ui.add_space(4.0);
            }
            let q = if filtering { self.hist_filter.trim().to_string() } else { String::new() };
            if !q.is_empty() && !self.s.history.iter().any(|h| hist_matches(h, &q)) {
                caption(ui, p, t("Không có phép tính nào khớp bộ lọc."));
                return;
            }
            let list_h = if min_h > 0.0 { (inner_h - 41.0 - if filtering { 40.0 } else { 0.0 }).max(88.0) } else { 520.0 };
            egui::ScrollArea::vertical().id_salt("tb-calc-hist").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                for (i, h) in self.s.history.iter().enumerate() {
                    if !q.is_empty() && !hist_matches(h, &q) {
                        continue;
                    }
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::click());
                    let sel = self.hist_cursor == Some(i);
                    if sel && std::mem::take(&mut self.hist_scroll) {
                        ui.scroll_to_rect(rect, None);
                    }
                    // Up to 200 entries: the ones scrolled out are not measured or painted.
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let (hv, _) = kit::anim(ui, &resp);
                    if sel {
                        ui.painter().rect_filled(rect, 6.0, p.sel);
                    } else if hv > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, p.bg2.gamma_multiply(hv.max(0.6)));
                    }
                    // Room on the right for the copy and remove buttons shown on hover.
                    let tw = w - 66.0;
                    let expr = kit::elide_with(&h.expr, tw, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), mono(12.0), p.fg).size().x));
                    let res = kit::elide_with(&format!("= {}", h.result), tw, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), mono(13.0), p.fg).size().x));
                    ui.painter().text(rect.left_top() + egui::vec2(8.0, 5.0), egui::Align2::LEFT_TOP, expr, mono(12.0), p.fg2);
                    ui.painter().text(rect.left_top() + egui::vec2(8.0, 22.0), egui::Align2::LEFT_TOP, res, mono(13.0), p.fg);
                    let mut copied = false;
                    // contains_pointer, not hovered: over its own buttons the row is not the
                    // hovered widget, so they vanished under the pointer and flickered.
                    if resp.contains_pointer() {
                        let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(24.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
                        if kit::icon_btn(&mut child, p, "close", t("Xoá dòng này")).clicked() {
                            remove = Some(i);
                        }
                        let cr = cr.translate(egui::vec2(-26.0, 0.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
                        if kit::icon_btn(&mut child, p, "copy", t("Sao chép kết quả")).clicked() {
                            copy(&child, h.full());
                            copied = true;
                        }
                    }
                    let resp = resp.on_hover_text(t("Nhấn để dùng lại biểu thức; chuột phải để chèn kết quả"));
                    if remove.is_none() && !copied && resp.clicked() {
                        load = Some(h.expr.clone());
                    } else if remove.is_none() && !copied && resp.secondary_clicked() {
                        // After a number, "* result" rather than gluing digits together; the full
                        // value, not the 2-decimal one shown.
                        load = Some(insert_name(&self.input, h.full()));
                    }
                }
            });
        });
        if clear {
            self.s.history.clear();
            self.hist_cursor = None;
            self.confirm = None;
            // Else the old filter hides entries again once the list is long enough to show it.
            self.hist_filter.clear();
            self.dirty = true;
        }
        if let Some(i) = remove {
            self.s.history.remove(i);
            self.hist_cursor = None;
            self.dirty = true;
        } else if let Some(e) = load {
            self.input = e;
            self.hist_cursor = None;
            self.focus_input = true;
            self.s.tab = Tab::Calc;
        }
    }

    // ---------- variables and the function reference ----------

    fn vars_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut insert: Option<String> = None;
        let mut remove: Option<String> = None;
        let mut clear = false;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(CONTROL_H);
                ui.label(RichText::new(t("Biến")).family(crate::theme::semibold()));
                pill(ui, p, &self.vars.len().to_string());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.confirm == Some(Confirm::Vars) && !self.vars.is_empty() {
                        match confirm_clear(ui, p) {
                            Some(true) => clear = true,
                            Some(false) => self.confirm = None,
                            None => {}
                        }
                    } else if !self.vars.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá mọi biến")).clicked() {
                        self.confirm = Some(Confirm::Vars);
                    }
                });
            });
            ui.add_space(4.0);
            if self.vars.is_empty() {
                caption(ui, p, t("Chưa có biến. Gõ x = 5 rồi Enter, sau đó dùng x trong biểu thức."));
                return;
            }
            // The minimum too: beside the calculator the column has no height of its own, and the
            // list was cut to egui's 64 px (two variables).
            let list_h = (self.view_h * 0.3).clamp(100.0, 260.0);
            egui::ScrollArea::vertical().id_salt("tb-calc-vars").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                for (name, v) in &self.vars {
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
                    let (hv, _) = kit::anim(ui, &resp);
                    if hv > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, p.bg2.gamma_multiply(hv.max(0.6)));
                    }
                    let text = format!("{name} = {}", engine::fmt_val(*v));
                    let shown = kit::elide_with(&text, w - 44.0, |s| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), mono(13.0), p.fg).size().x));
                    ui.painter().text(egui::pos2(rect.left() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, shown, mono(13.0), p.fg);
                    if resp.contains_pointer() {
                        let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(24.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
                        if kit::icon_btn(&mut child, p, "close", t("Xoá biến này")).clicked() {
                            remove = Some(name.clone());
                        }
                    }
                    if remove.is_none() && resp.on_hover_text(t("Nhấn để chèn tên biến vào ô nhập")).clicked() {
                        insert = Some(name.clone());
                    }
                }
            });
        });
        if clear {
            self.vars.clear();
            self.confirm = None;
            self.vars_changed();
        } else if let Some(n) = remove {
            self.vars.remove(&n);
            self.vars_changed();
        } else if let Some(n) = insert {
            self.input = insert_name(&self.input, &n);
            self.hist_cursor = None;
            self.focus_input = true;
        }
    }

    fn funcs_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let valid = matches!(self.result, Some(Ok(_)));
        let open = self.s.funcs_show.unwrap_or(self.view_h >= FUNCS_OPEN_H);
        let mut pick: Option<String> = None;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
            let (h, _) = kit::anim(ui, &resp);
            let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0, rect.center().y), Vec2::splat(16.0));
            crate::icons::paint(ui, ir, if open { "chevron-down" } else { "chevron-right" }, 14.0, kit::mix(p.fg3, p.fg, h));
            ui.painter().text(egui::pos2(rect.left() + 22.0, rect.center().y), egui::Align2::LEFT_CENTER, t("Hàm, hằng và phép toán"), egui::FontId::new(13.0, crate::theme::semibold()), kit::mix(p.fg2, p.fg, h));
            if resp.on_hover_text(t("Mở / thu gọn danh sách")).clicked() {
                self.s.funcs_show = Some(!open);
                self.dirty = true;
            }
            if !open {
                return;
            }
            ui.add_space(6.0);
            caption(ui, p, t("Nhấn một hàm để bọc biểu thức đang đúng, hoặc chèn vào cuối ô nhập."));
            ui.add_space(6.0);
            // Equal columns with the descriptions lined up and cut with "…" (full text on hover):
            // a Grid took their full width and ran past the card's edge.
            let w = ui.available_width();
            let cols = if w >= 1080.0 { 3 } else if w >= 640.0 { 2 } else { 1 };
            let gap = 16.0;
            let col_w = ((w - gap * (cols - 1) as f32) / cols as f32).floor();
            let sig_w = engine::FUNC_INFO.iter().map(|f| text_w(ui, f.1, egui::FontId::proportional(13.0))).fold(0.0, f32::max) + 24.0;
            for row in engine::FUNC_INFO.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (name, sig, desc) in row {
                        let (cell, _) = ui.allocate_exact_size(Vec2::new(col_w, CONTROL_H), Sense::hover());
                        let mut cu = ui.new_child(egui::UiBuilder::new().id_salt(("tb-calc-func", *name)).max_rect(cell).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        cu.spacing_mut().item_spacing.x = 0.0;
                        let b = kit::btn(&mut cu, p, "", sig).on_hover_text(t(desc));
                        if b.clicked() {
                            pick = Some(insert_func(&self.input, name, valid));
                        }
                        cu.add_space((sig_w - b.rect.width()).max(0.0) + 10.0);
                        cu.add(egui::Label::new(RichText::new(t(desc)).size(12.5).color(p.fg2)).truncate());
                    }
                });
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, t("Hằng"));
                for (name, tip) in [("pi", "π ≈ 3.14159265"), ("e", "e ≈ 2.71828183"), ("tau", "τ = 2π ≈ 6.28318531"), ("ans", t("Kết quả lần trước"))] {
                    if kit::btn(ui, p, "", name).on_hover_text(tip).clicked() {
                        pick = Some(insert_name(&self.input, name));
                    }
                }
            });
            ui.add_space(6.0);
            caption(ui, p, t("Phép toán: + − × ÷ · // chia lấy phần nguyên · % dư · ** luỹ thừa · & | ^ ~ << >> theo bit · số 0x / 0b / 0o, dấu _ để nhóm"));
            caption(ui, p, t("Phần trăm: 200 + 10% = 220 · 200 * 10% = 20 · 10% of 200 = 20"));
            caption(ui, p, t("Hậu tố ! là giai thừa: 5! = 120. Hàm lượng giác dùng radian; đổi bằng rad(độ) và deg(radian)."));
        });
        if let Some(s) = pick {
            self.input = s;
            self.hist_cursor = None;
            self.focus_input = true;
        }
    }

    // ---------- IEEE-754 tab ----------

    fn set_float_bits(&mut self, bits: u64) {
        let single = self.s.fl_single;
        self.fl_bits = bits;
        self.fl_in = engine::float_text(bits, single);
        self.fl_hex = hex_bits(bits, single);
        self.fl_err = None;
    }

    /// Opens the IEEE-754 tab on `f`.
    fn open_float(&mut self, f: f64) {
        self.set_float_bits(engine::float_to_bits(f, self.s.fl_single));
        self.s.tab = Tab::Float;
        self.dirty = true;
    }

    fn float_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let single = self.s.fl_single;
        let mut set: Option<u64> = None;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Số thực dấu phẩy động IEEE-754")).family(crate::theme::semibold()));
            caption(ui, p, t("Xem một số được lưu thế nào: bit dấu, số mũ và phần định trị. Nhấn vào một bit để đảo nó."));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let mut sg = single;
                if kit::seg(ui, p, &mut sg, &[(false, "f64 · double"), (true, "f32 · float")]) && sg != single {
                    let f = engine::float_from_bits(self.fl_bits, single);
                    self.s.fl_single = sg;
                    self.dirty = true;
                    self.set_float_bits(engine::float_to_bits(f, sg));
                }
            });
            let single = self.s.fl_single;
            ui.add_space(6.0);
            // The fields line up under each other when the two do not fit on one line.
            let lw = |ui: &egui::Ui, s: &str| text_w(ui, s, egui::FontId::proportional(11.5)).ceil();
            let (value_l, bits_l, preset_l) = (t("Giá trị"), t("Bit (hex)"), t("Chọn nhanh"));
            let two = lw(ui, value_l).max(lw(ui, preset_l));
            let sp = ui.spacing().item_spacing.x;
            let stacked = ui.available_width() < two + 260.0 + 6.0 + lw(ui, bits_l) + 220.0 + sp * 4.0 + 24.0;
            let label_w = if stacked { two.max(lw(ui, bits_l)) } else { two };
            ui.horizontal_wrapped(|ui| {
                caption_col(ui, p, value_l, label_w);
                let r = ui.add(egui::TextEdit::singleline(&mut self.fl_in).id(egui::Id::NULL.with("tb-calc-fl-in")).font(mono(13.0)).desired_width(260.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER).hint_text(t("số hoặc biểu thức, inf, nan")));
                if r.changed() {
                    match engine::parse_float_input(&self.fl_in, single) {
                        Ok(b) => {
                            self.fl_bits = b;
                            self.fl_hex = hex_bits(b, single);
                            self.fl_err = None;
                        }
                        Err(e) => self.fl_err = Some(e),
                    }
                }
                if stacked {
                    ui.end_row();
                } else {
                    ui.add_space(6.0);
                }
                caption_col(ui, p, bits_l, if stacked { label_w } else { lw(ui, bits_l) });
                let r = ui.add(egui::TextEdit::singleline(&mut self.fl_hex).id(egui::Id::NULL.with("tb-calc-fl-hex")).font(mono(13.0)).desired_width(if stacked { 260.0 } else { 220.0 }).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER));
                if r.changed() {
                    match engine::parse_bits_hex(&self.fl_hex, single) {
                        Ok(b) => {
                            self.fl_bits = b;
                            self.fl_in = engine::float_text(b, single);
                            self.fl_err = None;
                        }
                        Err(e) => self.fl_err = Some(e),
                    }
                }
            });
            if let Some(e) = &self.fl_err {
                ui.label(RichText::new(e).color(kit::bad_text(p)).size(12.5));
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                caption_col(ui, p, preset_l, label_w);
                let (max, eps) = if single { ((f32::MAX).to_bits() as u64, engine::float_to_bits(f32::EPSILON as f64, true)) } else { (f64::MAX.to_bits(), f64::EPSILON.to_bits()) };
                let presets: [(&str, &str, u64); 8] = [
                    ("0.1", t("Không biểu diễn chính xác được trong hệ 2"), engine::float_to_bits(0.1, single)),
                    ("1", "1.0", engine::float_to_bits(1.0, single)),
                    ("-0", t("Số 0 âm"), engine::float_to_bits(-0.0, single)),
                    ("∞", t("Vô cực"), engine::float_to_bits(f64::INFINITY, single)),
                    ("NaN", t("NaN (không phải số)"), engine::float_to_bits(f64::NAN, single)),
                    ("max", t("Số hữu hạn lớn nhất"), max),
                    ("min", t("Số dương nhỏ nhất (dưới chuẩn)"), 1),
                    ("ε", t("Epsilon: khoảng cách từ 1 tới số kế tiếp"), eps),
                ];
                for (label, tip, bits) in presets {
                    if kit::btn(ui, p, "", label).on_hover_text(tip).clicked() {
                        set = Some(bits);
                    }
                }
            });
        });
        let single = self.s.fl_single;
        let bits = self.fl_bits;
        let ff = engine::float_fields(bits, single);
        ui.add_space(10.0);
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                for (color, label) in [(kit::RED, t("Dấu (1 bit)").to_string()), (AMBER, tf(format!("Số mũ ({} bit)", ff.exp_bits))), (p.accent, tf(format!("Phần định trị ({} bit)", ff.frac_bits)))] {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    ui.painter().rect_filled(r, 3.0, color);
                    ui.label(RichText::new(label).size(12.0).color(p.fg2));
                    ui.add_space(8.0);
                }
            });
            ui.add_space(8.0);
            if let Some(i) = Self::float_grid(ui, p, bits, ff) {
                set = Some(bits ^ (1u64 << i));
            }
        });
        ui.add_space(10.0);
        let mut to_calc = false;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let class = ff.class();
            let class_name = match class {
                engine::FloatClass::Zero => t("Số 0"),
                engine::FloatClass::Subnormal => t("Dưới chuẩn (subnormal)"),
                engine::FloatClass::Normal => t("Chuẩn (normal)"),
                engine::FloatClass::Inf => t("Vô cực"),
                engine::FloatClass::NaN => t("NaN (không phải số)"),
            };
            let eb = ff.exp_bits as usize;
            let fb = ff.frac_bits as usize;
            let exp = match class {
                engine::FloatClass::Inf | engine::FloatClass::NaN => {
                    let bin = format!("{:0eb$b}", ff.exp);
                    tf(format!("{} = 0b{bin} (toàn bit 1)", ff.exp))
                }
                _ => format!("{} = 0b{:0eb$b}  →  2^{}", ff.exp, ff.exp, ff.unbiased()),
            };
            let lead = if matches!(class, engine::FloatClass::Normal) { "1" } else { "0" };
            let frac_bin = format!("{:0fb$b}", ff.frac);
            let frac_bin = frac_bin.trim_end_matches('0');
            let frac = format!("0x{:0w$X}  ·  {lead}.{}", ff.frac, if frac_bin.is_empty() { "0" } else { frac_bin }, w = fb.div_ceil(4));
            let mut rows: Vec<(String, String, bool)> = vec![
                (t("Giá trị").to_string(), engine::float_text(bits, single), true),
                (t("Loại").to_string(), class_name.to_string(), false),
                (t("Dấu").to_string(), format!("{} ({})", ff.sign, if ff.sign == 1 { t("âm") } else { t("dương") }), false),
                (t("Số mũ").to_string(), exp, false),
                (t("Phần định trị").to_string(), frac, false),
                ("Hex".to_string(), format!("0x{}", hex_bits(bits, single).replace(' ', "")), false),
            ];
            if let Some(x) = engine::exact_decimal(bits, single) {
                rows.push((t("Giá trị chính xác").to_string(), x, false));
            }
            rows.push((t("Số liền dưới").to_string(), engine::float_text(engine::float_step(bits, single, false), single), false));
            rows.push((t("Số liền trên").to_string(), engine::float_text(engine::float_step(bits, single, true), single), false));
            if let Some(u) = engine::float_ulp(bits, single) {
                rows.push(("ULP".to_string(), format!("{u:e}"), false));
            }
            Self::rows_ui(ui, p, &rows);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if kit::btn(ui, p, "arrow-left", t("Số liền dưới")).on_hover_text(t("Giảm tới số biểu diễn được liền trước")).clicked() {
                    set = Some(engine::float_step(bits, single, false));
                }
                if kit::btn(ui, p, "arrow-right", t("Số liền trên")).on_hover_text(t("Tăng tới số biểu diễn được liền sau")).clicked() {
                    set = Some(engine::float_step(bits, single, true));
                }
                let finite = engine::float_from_bits(bits, single).is_finite();
                if finite && kit::btn(ui, p, "calculator", t("Dùng trong máy tính")).clicked() {
                    to_calc = true;
                }
            });
        });
        if let Some(b) = set {
            self.set_float_bits(b);
        }
        if to_calc {
            self.input = engine::float_text(self.fl_bits, single);
            self.s.tab = Tab::Calc;
            self.focus_input = true;
            self.dirty = true;
        }
    }

    /// The bits of a float, most significant first, coloured by field (sign, exponent,
    /// fraction). Returns the bit clicked.
    fn float_grid(ui: &mut egui::Ui, p: &Palette, bits: u64, ff: engine::FloatFields) -> Option<u32> {
        let n = 1 + ff.exp_bits + ff.frac_bits;
        let w = ui.available_width();
        // An f32 keeps one row while its 10 px minimum cells fit; narrower, it takes two rows
        // instead of running past the right edge.
        let per_row: u32 = if w >= 32.0 * 20.0 + 7.0 * 8.0 || (n == 32 && w >= 32.0 * 10.0 + 7.0 * 8.0 + 24.0 * 2.0) { 32 } else { 16 };
        let (nib_gap, gap) = (8.0, 2.0);
        let groups = (per_row / 4) as f32;
        let cell = ((w - (groups - 1.0) * nib_gap - (per_row as f32 - groups) * gap) / per_row as f32).clamp(10.0, if per_row == 32 { 34.0 } else { 26.0 });
        let row_h = cell + 21.0;
        let rows = n.div_ceil(per_row);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, row_h * rows as f32), Sense::hover());
        let mut clicked = None;
        for row in 0..rows {
            let mut x = rect.left();
            let y = rect.top() + row as f32 * row_h;
            for col in 0..per_row {
                let Some(bit) = (n - 1).checked_sub(row * per_row + col) else { break };
                if col > 0 {
                    x += if col % 4 == 0 { nib_gap } else { gap };
                }
                let r = egui::Rect::from_min_size(egui::pos2(x, y), Vec2::splat(cell));
                x += cell;
                let on = (bits >> bit) & 1 == 1;
                let (color, field) = if bit == n - 1 {
                    (kit::RED, t("dấu"))
                } else if bit >= ff.frac_bits {
                    (AMBER, t("số mũ"))
                } else {
                    (p.accent, t("phần định trị"))
                };
                let resp = ui.interact(r, ui.scope_id().with(("tb-calc-fbit", bit)), Sense::click());
                let (h, _) = kit::anim(ui, &resp);
                let fill = if on { color } else { kit::mix(color.gamma_multiply(if p.dark { 0.18 } else { 0.12 }), p.bg3, h * 0.5) };
                let stroke = Stroke::new(1.0, kit::mix(color.gamma_multiply(0.5), color, h));
                ui.painter().rect(r, 4.0, fill, stroke, egui::StrokeKind::Inside);
                let fg = if on { Color32::WHITE } else { p.fg2 };
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if on { "1" } else { "0" }, mono((cell * 0.55).clamp(9.0, 13.0)), fg);
                if bit % 4 == 0 {
                    ui.painter().text(egui::pos2(r.right(), r.bottom() + 2.0), egui::Align2::RIGHT_TOP, bit.to_string(), egui::FontId::proportional(10.0), p.fg3);
                }
                if resp.on_hover_text(tf(format!("Bit {bit} ({field}) — nhấn để đảo"))).clicked() {
                    clicked = Some(bit);
                }
            }
        }
        clicked
    }

    // ---------- converters ----------

    /// The value row of a converter: an expression field and its error, if any. Returns the value.
    /// (in units of `units[sel]`; `after` draws the unit picker, which changes `sel`).
    #[allow(clippy::too_many_arguments)]
    fn value_input(ui: &mut egui::Ui, p: &Palette, text: &mut String, id: &str, dim: engine::Dim, units: &[(&str, f64)], sel: &mut usize, after: impl FnOnce(&mut egui::Ui, &mut usize)) -> Option<f64> {
        let mut out = None;
        ui.horizontal_wrapped(|ui| {
            caption(ui, p, t("Giá trị"));
            ui.add(egui::TextEdit::singleline(text).id(egui::Id::NULL.with(id)).font(mono(13.0)).desired_width(220.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER).hint_text(t("số hoặc biểu thức")));
            after(ui, sel);
        });
        match engine::field_value(text, dim, units[*sel].1) {
            Ok(v) => out = Some(v),
            Err(e) if e.kind == engine::ErrKind::Empty => {}
            Err(e) => {
                ui.add_space(4.0);
                ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::bad_text(p)).size(12.5));
                ui.add(egui::Label::new(error_job(text, e.pos, p)).wrap());
            }
        }
        out
    }

    /// A table of label / value rows with a copy button each.
    ///
    /// Not a Grid: a wrapping label in a Grid's middle column only gets the column's width from
    /// the frame before (first time: 40 px), so the values were wrapped into a sliver.
    fn rows_ui(ui: &mut egui::Ui, p: &Palette, rows: &[(String, String, bool)]) {
        let size = egui::TextStyle::Body.resolve(ui.style()).size;
        let font = |strong: bool| egui::FontId::new(size, if strong { crate::theme::semibold() } else { egui::FontFamily::Proportional });
        let measure = |ui: &egui::Ui, s: &str, f: &egui::FontId| ui.fonts_mut(|fs| fs.layout_no_wrap(s.to_string(), f.clone(), p.fg).size().x);
        let gap = 12.0;
        let widest = rows.iter().map(|(l, _, s)| measure(ui, l, &font(*s))).fold(0.0, f32::max);
        let label_w = widest.min(ui.available_width() * 0.4).ceil().max(40.0);
        // The copy buttons line up just after the widest value, not at the far edge of a wide pane.
        let value_w = rows.iter().map(|r| measure(ui, &r.1, &mono(13.0))).fold(0.0, f32::max).ceil() + 2.0;
        for (label, value, strong) in rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.set_min_height(CONTROL_H);
                let f = font(*strong);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(label_w, 24.0), Sense::hover());
                let shown = kit::elide_with(label, label_w, |s| measure(ui, s, &f));
                ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, &shown, f, if *strong { p.accent } else { p.fg2 });
                if shown != *label {
                    resp.on_hover_text(label);
                }
                let vw = value_w.max(320.0).min(ui.available_width() - 24.0 - gap).max(60.0);
                // As tall as the row: from a height of 0 the values sat 6 px below their labels.
                ui.allocate_ui_with_layout(Vec2::new(vw, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // The same width in every row, so the copy buttons line up.
                    ui.set_min_width(vw);
                    ui.add(egui::Label::new(value_job("", p.fg, value, p.fg, mono(13.0))).wrap());
                });
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    copy(ui, value);
                }
            });
        }
    }

    /// A unit picker: `order` lists the indexes of `units` in the order shown.
    fn unit_combo(ui: &mut egui::Ui, id: &str, sel: &mut usize, units: &[(&str, f64)], order: &[usize], label: fn(&str) -> String) -> bool {
        let mut changed = false;
        egui::ComboBox::from_id_salt(id).selected_text(label(units[*sel].0)).width(150.0).show_ui(ui, |ui| {
            for &i in order {
                if ui.selectable_label(*sel == i, label(units[i].0)).clicked() {
                    *sel = i;
                    changed = true;
                }
            }
        });
        changed
    }

    fn data_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let label = |k: &str| k.to_string();
        let order = engine::data_order();
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Đổi dung lượng dữ liệu")).family(crate::theme::semibold()));
            caption(ui, p, t("KB, MB… theo hệ 10 (1000); KiB, MiB… theo hệ 2 (1024). Nhập số, biểu thức hoặc kèm đơn vị, vd. 1.5 GB + 300 MB."));
            ui.add_space(8.0);
            let mut unit = self.s.data_unit;
            let v = Self::value_input(ui, p, &mut self.s.data_in, "tb-calc-data", engine::Dim::Data, engine::DATA, &mut unit, |ui, unit| {
                Self::unit_combo(ui, "tb-calc-data-unit", unit, engine::DATA, &order, label);
            });
            if unit != self.s.data_unit {
                self.s.data_unit = unit;
                self.dirty = true;
            }
            let Some(v) = v else {
                return;
            };
            let bytes = v * engine::DATA[unit].1;
            ui.add_space(8.0);
            let mut rows = vec![(t("Tự động (IEC)").to_string(), engine::human_bytes(bytes, true), true), (t("Tự động (SI)").to_string(), engine::human_bytes(bytes, false), true)];
            for &i in &order {
                let (k, f) = engine::DATA[i];
                rows.push((k.to_string(), engine::fmt_float(engine::convert(v, engine::DATA[unit].1, f)), i == unit));
            }
            Self::rows_ui(ui, p, &rows);
        });
    }

    fn time_label(k: &str) -> String {
        match k {
            "ns" => t("nano giây (ns)").into(),
            "µs" => t("micro giây (µs)").into(),
            "ms" => t("mili giây (ms)").into(),
            "s" => t("giây (s)").into(),
            "min" => t("phút (min)").into(),
            "h" => t("giờ (h)").into(),
            "d" => t("ngày").into(),
            "wk" => t("tuần").into(),
            "y" => t("năm (365 ngày)").into(),
            other => other.into(),
        }
    }

    fn time_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Đổi khoảng thời gian")).family(crate::theme::semibold()));
            caption(ui, p, t("Một năm tính là 365 ngày. Nhập số, biểu thức hoặc kèm đơn vị, vd. 1h 30m."));
            ui.add_space(8.0);
            let mut unit = self.s.time_unit;
            let v = Self::value_input(ui, p, &mut self.s.time_in, "tb-calc-time", engine::Dim::Time, engine::TIME, &mut unit, |ui, unit| {
                Self::unit_combo(ui, "tb-calc-time-unit", unit, engine::TIME, &(0..engine::TIME.len()).collect::<Vec<_>>(), Self::time_label);
            });
            if unit != self.s.time_unit {
                self.s.time_unit = unit;
                self.dirty = true;
            }
            let Some(v) = v else {
                return;
            };
            let secs = v * engine::TIME[unit].1;
            ui.add_space(8.0);
            let mut rows = vec![(t("Dễ đọc").to_string(), engine::humanize(secs), true), ("ISO 8601".to_string(), engine::iso8601(secs), true)];
            for (i, (k, f)) in engine::TIME.iter().enumerate() {
                rows.push((Self::time_label(k), engine::fmt_float(engine::convert(v, engine::TIME[unit].1, *f)), i == unit));
            }
            Self::rows_ui(ui, p, &rows);
        });
    }

    fn base_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Đổi hệ cơ số")).family(crate::theme::semibold()));
            caption(ui, p, t("Số nguyên có dấu bất kỳ trong i128, hệ 2 đến 36. Tiền tố 0x / 0b / 0o được nhận ra tự động."));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, t("Số cần đổi"));
                // Wide enough for the 40 characters of the largest i128.
                ui.add(egui::TextEdit::singleline(&mut self.s.base_in).id(egui::Id::NULL.with("tb-calc-base")).font(mono(13.0)).desired_width(340.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER));
                let need = text_w(ui, t("Từ hệ"), egui::FontId::proportional(11.5)) + ui.spacing().item_spacing.x + seg_w(ui, &["2", "8", "10", "16", t("Khác")]);
                keep_together(ui, need);
                caption(ui, p, t("Từ hệ"));
                let mut from = self.s.base_from;
                let named = [(2u32, "2"), (8, "8"), (10, "10"), (16, "16")];
                let mut pick = if named.iter().any(|n| n.0 == from) { from } else { 0 };
                if kit::seg(ui, p, &mut pick, &[(2, "2"), (8, "8"), (10, "10"), (16, "16"), (0, t("Khác"))]) {
                    from = if pick == 0 { 36 } else { pick };
                }
                if pick == 0 {
                    ui.add(egui::DragValue::new(&mut from).range(2..=36).prefix(t("hệ ")));
                }
                if from != self.s.base_from {
                    self.s.base_from = from;
                    self.dirty = true;
                }
            });
            ui.add_space(8.0);
            match engine::parse_in_base(&self.s.base_in, self.s.base_from) {
                Err(e) if e.kind == engine::ErrKind::Empty => {
                    caption(ui, p, t("Nhập một số để đổi."));
                }
                Err(e) => {
                    ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::bad_text(p)).size(12.5));
                    ui.add(egui::Label::new(error_job(&self.s.base_in, e.pos, p)).wrap());
                }
                Ok((v, used)) => {
                    if used != self.s.base_from {
                        caption(ui, p, &tf(format!("Đọc theo tiền tố: hệ {used}")));
                    }
                    let mut rows: Vec<(String, String, bool)> = Vec::new();
                    for (r, name) in [(2u32, "BIN (2)"), (8, "OCT (8)"), (10, "DEC (10)"), (16, "HEX (16)"), (36, "BASE36")] {
                        let mut s = engine::signed_radix(v, r);
                        if r == 2 || r == 16 {
                            let neg = s.starts_with('-');
                            let g = engine::group(s.trim_start_matches('-'), 4);
                            s = if neg { format!("-{g}") } else { g };
                        }
                        rows.push((name.to_string(), s, r == used));
                    }
                    Self::rows_ui(ui, p, &rows);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        caption(ui, p, t("Sang hệ khác"));
                        if ui.add(egui::DragValue::new(&mut self.s.base_to).range(2..=36).prefix(t("hệ "))).changed() {
                            self.dirty = true;
                        }
                        let s = engine::signed_radix(v, self.s.base_to);
                        // Wrapped in the room left of the copy button (a 128-digit binary would
                        // push it past the edge).
                        let w = (text_w(ui, &s, mono(13.0)).ceil() + 2.0).min(ui.available_width() - 24.0 - ui.spacing().item_spacing.x).max(60.0);
                        ui.allocate_ui_with_layout(Vec2::new(w, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(value_job("", p.fg, &s, p.fg, mono(13.0))).wrap());
                        });
                        if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                            copy(ui, &s);
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if kit::btn(ui, p, "arrow-right", t("Mở trong máy tính")).clicked() {
                            self.input = engine::literal(v, 16);
                            self.s.tab = Tab::Calc;
                            self.focus_input = true;
                            self.dirty = true;
                        }
                    });
                }
            }
        });
    }
}

impl State {
    // ---------- percentage tab ----------

    fn pct_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Phần trăm và tỉ lệ")).family(crate::theme::semibold()));
            caption(ui, p, t("Nhập hai số A và B (có thể là biểu thức). Trong máy tính cũng có pct(a, b), pctof(p, x), pctchg(a, b)."));
            ui.add_space(8.0);
            let mut vals = [None, None];
            for (k, (label, text)) in [("A", &mut self.s.pct_a), ("B", &mut self.s.pct_b)].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).font(mono(13.0)).color(p.accent));
                    ui.add(egui::TextEdit::singleline(&mut *text).id(egui::Id::NULL.with(("tb-calc-pct", k))).font(mono(13.0)).desired_width(220.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER).hint_text(t("số hoặc biểu thức")));
                });
                // The error goes under the field: beside it, it ran past the edge when narrow.
                match engine::eval(text, None) {
                    Ok(v) => vals[k] = Some(v.as_f64()),
                    Err(e) if e.kind == engine::ErrKind::Empty => {}
                    Err(e) => {
                        ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::bad_text(p)).size(12.5));
                        ui.add_space(4.0);
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if kit::btn(ui, p, "swap", t("Đổi A ↔ B")).clicked() {
                    std::mem::swap(&mut self.s.pct_a, &mut self.s.pct_b);
                }
            });
            ui.add_space(8.0);
            let (Some(a), Some(b)) = (vals[0], vals[1]) else {
                caption(ui, p, t("Nhập cả A và B để xem kết quả."));
                return;
            };
            let rows: Vec<(String, String, bool)> = engine::pct_rows(a, b).into_iter().enumerate().map(|(i, (label, value))| (t(label).to_string(), value, i == 0)).collect();
            Self::rows_ui(ui, p, &rows);
        });
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn inserting_functions_and_names() {
        assert_eq!(insert_func("2 + 2", "sqrt", true), "sqrt(2 + 2)");
        assert_eq!(insert_func("", "sqrt", false), "sqrt(");
        assert_eq!(insert_func("1 +", "sqrt", false), "1 +sqrt(");
        assert_eq!(insert_func("x = 4", "sqrt", true), "x = 4 * sqrt(");
        assert_eq!(insert_func("2 * (", "max", false), "2 * (max(");
        assert_eq!(insert_name("", "pi"), "pi");
        assert_eq!(insert_name("2", "pi"), "2 * pi");
        assert_eq!(insert_name("2 + ", "x"), "2 + x");
        // A history result put after a number (right click) is multiplied, not glued on.
        assert_eq!(insert_name("12", "5.3 MB"), "12 * 5.3 MB");
        assert_eq!(insert_name("", "1h 30m"), "1h 30m");
        assert_eq!(hex_bits(0x3FF0_0000_0000_0000, false), "3FF0 0000 0000 0000");
        assert_eq!(hex_bits(0x3F80_0000, true), "3F80 0000");
    }

    #[test]
    fn enter_and_history_browsing() {
        let mut s = State { loaded: true, input: "1 / 3".into(), ..State::default() };
        s.commit();
        assert_eq!(s.input, "0.3333333333333333");
        assert_eq!(s.s.history.len(), 1);
        assert_eq!((s.s.history[0].result.as_str(), s.s.history[0].full()), ("0.333333333333333", "0.3333333333333333"));
        // Enter again on the result adds nothing.
        s.commit();
        assert_eq!(s.s.history.len(), 1);
        s.input = "x = 5".into();
        s.commit();
        assert_eq!((s.input.as_str(), s.s.history.len()), ("", 2));
        // The typed line survives a trip through the history, and ↓ does not wipe it.
        s.input = "7 *".into();
        s.browse_history(false);
        assert_eq!(s.input, "7 *");
        s.browse_history(true);
        assert_eq!(s.input, "x = 5");
        s.browse_history(true);
        s.browse_history(true);
        assert_eq!(s.input, "1 / 3");
        s.browse_history(false);
        s.browse_history(false);
        assert_eq!((s.input.as_str(), s.hist_cursor), ("7 *", None));
        assert_eq!(browse_step(None, true, 0), None);
    }

    #[test]
    fn broken_settings_are_kept_and_not_written() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = std::env::temp_dir().join(format!("devsuite-tb-calc-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("native-tb-calc.json");
        let keep = AtomicBool::new(false);
        // Missing: defaults, writable, nothing to say.
        let _ = std::fs::remove_file(&path);
        let s: Saved = load_kept(&path, &keep);
        assert_eq!(s.word, Saved::default().word);
        assert!(!keep.load(Ordering::Relaxed));
        // Broken: defaults, blocked, the problem queued once; no copy is made in tests.
        std::fs::write(&path, "{\"word\": 32,").unwrap();
        LOAD_PROBLEMS.lock().unwrap().clear();
        let _: Saved = load_kept(&path, &keep);
        assert!(keep.load(Ordering::Relaxed));
        assert_eq!(LOAD_PROBLEMS.lock().unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"word\": 32,");
        // Fixed: read again, writable again.
        std::fs::write(&path, "{\"word\": 32}").unwrap();
        let s: Saved = load_kept(&path, &keep);
        assert_eq!(s.word, 32);
        assert!(!keep.load(Ordering::Relaxed));
        LOAD_PROBLEMS.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_defaults_and_old_files() {
        let s: Saved = serde_json::from_str(r#"{"word":32,"history":[{"expr":"1+1","result":"2"}]}"#).unwrap();
        assert_eq!(s.word, 32);
        assert!(s.vars.is_empty() && !s.fl_single && s.tab == Tab::Calc);
        assert!(s.sep == engine::Sep::None && s.dp == -1);
        let s: Saved = serde_json::from_str(r#"{"tab":"Pct","sep":"Dot","dp":2}"#).unwrap();
        assert!(s.tab == Tab::Pct && s.sep == engine::Sep::Dot && s.dp == 2);
        let s: Saved = serde_json::from_str(r#"{"vars":[["x","5"],["y","0.5"]],"tab":"Float"}"#).unwrap();
        assert_eq!(s.vars.len(), 2);
        assert!(s.tab == Tab::Float);
        // The converter fields: defaults in an old file, kept when saved.
        assert_eq!((s.data_in.as_str(), s.time_in.as_str(), s.base_in.as_str(), s.pct_a.as_str(), s.pct_b.as_str()), ("1", "90", "255", "45", "60"));
        let s: Saved = serde_json::from_str(r#"{"base_in":"0xff","pct_b":"80"}"#).unwrap();
        assert_eq!((s.base_in.as_str(), s.pct_b.as_str(), s.pct_a.as_str()), ("0xff", "80", "45"));
        // The function list: an older file's "funcs_open" is ignored (automatic), a choice is kept.
        let s: Saved = serde_json::from_str(r#"{"funcs_open":false}"#).unwrap();
        assert_eq!(s.funcs_show, None);
        let s: Saved = serde_json::from_str(&serde_json::to_string(&Saved { funcs_show: Some(false), ..Saved::default() }).unwrap()).unwrap();
        assert_eq!(s.funcs_show, Some(false));
    }

    #[test]
    fn history_filter() {
        let h = HistItem { expr: "5 MB + 300 KB".into(), result: "5.3 MB".into(), exact: String::new() };
        assert!(hist_matches(&h, ""));
        assert!(hist_matches(&h, "   "));
        assert!(hist_matches(&h, "mb"));
        assert!(hist_matches(&h, "300 kb"));
        assert!(hist_matches(&h, "5.3"));
        assert!(!hist_matches(&h, "300 gb"));
        // Words are not matched across the expression and the result.
        assert!(!hist_matches(&h, "kb5.3"));
        let v = HistItem { expr: "Tốc_ĐỘ * 2".into(), result: "10".into(), exact: String::new() };
        assert!(hist_matches(&v, "tốc_độ"));
    }

    #[test]
    fn history_full_values_and_text() {
        let rounded = HistItem { expr: "1536 B".into(), result: "1.54 KB".into(), exact: "1.536 KB".into() };
        let plain = HistItem { expr: "1 + 1".into(), result: "2".into(), exact: String::new() };
        assert_eq!(rounded.full(), "1.536 KB");
        assert_eq!(plain.full(), "2");
        // Newest first in the list, oldest first in the text.
        assert_eq!(history_text(&[plain.clone(), rounded.clone()]), "1536 B = 1.536 KB\n1 + 1 = 2");
        assert_eq!(history_text(&[]), "");
        // `exact` is left out when empty and read back as empty from older files.
        assert_eq!(serde_json::to_string(&plain).unwrap(), r#"{"expr":"1 + 1","result":"2"}"#);
        let back: HistItem = serde_json::from_str(&serde_json::to_string(&rounded).unwrap()).unwrap();
        assert!(back == rounded);
    }

    #[test]
    fn saved_line_and_ans() {
        let s = Saved::default();
        assert!(s.input.is_empty() && s.ans.is_empty());
        let s: Saved = serde_json::from_str(r#"{"input":"ans * 2","ans":"21"}"#).unwrap();
        assert_eq!(s.input, "ans * 2");
        let ans = engine::val_load(&s.ans);
        assert_eq!(engine::eval(&s.input, ans), Ok(Val::Int(42)));
        assert_eq!(engine::val_load(&Saved::default().ans), None);
    }
}
