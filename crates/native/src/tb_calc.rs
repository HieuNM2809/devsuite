//! Toolbox page: a programmer calculator. A hand-written expression parser (integers in i128 with
//! overflow reported, floats in f64), the result live in DEC / HEX / BIN / OCT for a chosen word
//! size, a clickable 64-bit grid, a history, and converters for data sizes, durations and bases.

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
            }
        }
    }

    fn err<T>(pos: usize, kind: ErrKind) -> Result<T, CalcError> {
        Err(CalcError { pos, kind })
    }

    pub const FUNCS: &[&str] = &["sqrt", "abs", "min", "max", "round", "floor", "ceil", "log", "ln", "sin", "cos", "tan"];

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
    }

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
                return self.unary();
            }
            let mut lhs = self.binary(level + 1)?;
            while let Some(op) = self.peek_op(LEVELS[level]) {
                let pos = self.bump().pos;
                let rhs = self.binary(level + 1)?;
                lhs = apply(op, lhs, rhs, pos)?;
            }
            Ok(lhs)
        }

        fn unary(&mut self) -> Result<Val, CalcError> {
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
            let base = self.atom()?;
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
                        _ => err(t.pos, ErrKind::UnknownName(name)),
                    }
                }
                Tok::End => err(t.pos, ErrKind::UnexpectedEnd),
                _ => err(t.pos, ErrKind::Unexpected(t.text)),
            }
        }
    }

    /// Evaluates an expression; `ans` is the value of the name `ans` (the last result).
    pub fn eval(src: &str, ans: Option<Val>) -> Result<Val, CalcError> {
        if src.trim().is_empty() {
            return err(0, ErrKind::Empty);
        }
        let toks = lex(src)?;
        let mut p = Parser { toks: &toks, i: 0, ans };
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

    /// A float this close to the i128 limits is not converted (the cast would saturate).
    const I128_SAFE: f64 = 1.7e38;

    fn to_int(v: Val, op: &'static str, pos: usize) -> Result<i128, CalcError> {
        match v {
            Val::Int(x) => Ok(x),
            Val::Float(f) if f.is_finite() && f.fract() == 0.0 && f.abs() < I128_SAFE => Ok(f as i128),
            Val::Float(_) => err(pos, ErrKind::NeedInteger(op)),
        }
    }

    fn apply(op: &'static str, a: Val, b: Val, pos: usize) -> Result<Val, CalcError> {
        use Val::*;
        let overflow = CalcError { pos, kind: ErrKind::Overflow };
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
        let r = (x as f64).sqrt().round() as i128;
        (r.saturating_sub(1)..=r + 1).find(|&k| k >= 0 && k.checked_mul(k) == Some(x))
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
            "round" | "floor" | "ceil" => {
                want(1, 1)?;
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
                    return fin(x().ln() / b.ln(), pos);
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
            "sin" | "cos" | "tan" => {
                want(1, 1)?;
                fin(
                    match name {
                        "sin" => x().sin(),
                        "cos" => x().cos(),
                        _ => x().tan(),
                    },
                    pos,
                )
            }
            _ => err(pos, ErrKind::UnknownName(name.to_string())),
        }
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

    /// A float to 15 significant digits (so 0.1 + 0.2 shows 0.3), exponent form when very large
    /// or very small.
    pub fn fmt_float(f: f64) -> String {
        if f == 0.0 {
            return "0".into();
        }
        if !f.is_finite() {
            return f.to_string();
        }
        let r: f64 = format!("{f:.14e}").parse().unwrap_or(f);
        let a = r.abs();
        if !(1e-7..1e16).contains(&a) { format!("{r:e}") } else { format!("{r}") }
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
                'x' => Some(16),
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
        v * from / to
    }

    /// Up to `dp` decimals, trailing zeros dropped.
    pub fn short(x: f64, dp: usize) -> String {
        let s = format!("{x:.dp$}");
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    }

    /// A byte count in the largest unit that keeps it ≥ 1: KiB… (IEC) or KB… (SI).
    pub fn human_bytes(b: f64, iec: bool) -> String {
        let (base, units): (f64, [&str; 7]) = if iec { (1024.0, ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]) } else { (1000.0, ["B", "KB", "MB", "GB", "TB", "PB", "EB"]) };
        let mut x = b.abs();
        let mut i = 0;
        while x >= base && i < units.len() - 1 {
            x /= base;
            i += 1;
        }
        format!("{}{} {}", if b < 0.0 { "-" } else { "" }, short(x, 2), units[i])
    }

    /// (negative, days, hours, minutes, seconds, nanoseconds) of a duration, or None when it is
    /// too long to split exactly.
    fn split_secs(secs: f64) -> Option<(bool, u128, u128, u128, u128, u128)> {
        if !secs.is_finite() || secs.abs() > 1e20 {
            return None;
        }
        let ns = (secs.abs() * 1e9).round() as u128;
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

    #[cfg(test)]
    mod tests {
        use super::*;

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
}

impl Default for Saved {
    fn default() -> Self {
        Saved { tab: Tab::Calc, word: 64, signed: true, primary: Radix::Dec, history: Vec::new(), data_unit: 9, time_unit: 3, base_from: 10, base_to: 36 }
    }
}

const HISTORY_MAX: usize = 200;
const CONTROL_H: f32 = 30.0;

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-calc.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Saved>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

pub struct State {
    loaded: bool,
    s: Saved,
    input: String,
    /// The input `result` was computed from, and the `ans` it used.
    evaluated: Option<(String, Option<Val>)>,
    result: Option<Result<Val, CalcError>>,
    ans: Option<Val>,
    /// Position in the history while browsing it with ↑ / ↓ (None: editing the live input).
    hist_cursor: Option<usize>,
    /// Focus the input (and put the cursor at its end) next frame.
    focus_input: bool,
    dirty: bool,
    data_in: String,
    time_in: String,
    base_in: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            s: Saved::default(),
            input: String::new(),
            evaluated: None,
            result: None,
            ans: None,
            hist_cursor: None,
            focus_input: true,
            dirty: false,
            data_in: "1".into(),
            time_in: "90".into(),
            base_in: "255".into(),
        }
    }
}

fn card(p: &Palette) -> egui::Frame {
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12)
}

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

impl State {
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.loaded = true;
            if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none() {
                self.s = load_saved();
            }
            if !matches!(self.s.word, 8 | 16 | 32 | 64) {
                self.s.word = 64;
            }
            self.s.data_unit = self.s.data_unit.min(engine::DATA.len() - 1);
            self.s.time_unit = self.s.time_unit.min(engine::TIME.len() - 1);
            self.s.base_from = self.s.base_from.clamp(2, 36);
            self.s.base_to = self.s.base_to.clamp(2, 36);
        }
        let before_tab = self.s.tab;

        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = CONTROL_H;
                kit::tabs(
                    ui,
                    p,
                    &mut self.s.tab,
                    &[(Tab::Calc, t("Máy tính")), (Tab::Data, t("Dung lượng")), (Tab::Time, t("Thời gian")), (Tab::Base, t("Hệ cơ số"))],
                );
            });
        });
        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom(), Stroke::new(1.0, p.border));
        if self.s.tab != before_tab {
            self.dirty = true;
            self.focus_input = self.s.tab == Tab::Calc;
        }

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().interact_size.y = CONTROL_H;
                match self.s.tab {
                    Tab::Calc => self.calc_ui(ui, p),
                    Tab::Data => self.data_ui(ui, p),
                    Tab::Time => self.time_ui(ui, p),
                    Tab::Base => self.base_ui(ui, p),
                }
            });
        });

        if self.dirty {
            self.dirty = false;
            self.save();
        }
    }

    fn save(&self) {
        // A screenshot run never writes the user's settings.
        if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
            return;
        }
        if let Ok(text) = serde_json::to_string(&self.s) {
            std::thread::spawn(move || {
                let _ = std::fs::write(saved_path(), text);
            });
        }
    }

    fn evaluate(&mut self) {
        let key = (self.input.clone(), self.ans);
        if self.evaluated.as_ref() == Some(&key) {
            return;
        }
        self.result = if self.input.trim().is_empty() { None } else { Some(engine::eval(&self.input, self.ans)) };
        self.evaluated = Some(key);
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
        let item = HistItem { expr: expr.clone(), result: engine::fmt_val(v) };
        self.s.history.retain(|h| *h != item);
        self.s.history.insert(0, item);
        self.s.history.truncate(HISTORY_MAX);
        self.ans = Some(v);
        self.input = match v {
            Val::Int(i) => engine::literal(i, self.s.primary.n()),
            Val::Float(f) => engine::fmt_float(f),
        };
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
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(Vec2::new(main_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(main_w);
                    self.main_column(ui, p);
                });
                ui.allocate_ui_with_layout(Vec2::new(hist_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(hist_w);
                    self.history_ui(ui, p);
                });
            });
        } else {
            self.main_column(ui, p);
            ui.add_space(12.0);
            self.history_ui(ui, p);
        }
    }

    fn main_column(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.input_ui(ui, p);
        self.evaluate();
        ui.add_space(10.0);
        self.result_ui(ui, p);
        ui.add_space(10.0);
        self.bits_ui(ui, p);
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
                if ui.add_sized([60.0, CONTROL_H], kit::primary("=", p)).on_hover_text(t("Tính và lưu vào lịch sử (Enter)")).clicked() {
                    commit = true;
                }
                if kit::btn(ui, p, "copy", "").on_hover_text(t("Sao chép kết quả")).clicked() {
                    if let Some(Ok(v)) = &self.result {
                        copy(ui, &engine::fmt_val(*v));
                    }
                }
                if kit::btn(ui, p, "close", "").on_hover_text(t("Xoá (Esc)")).clicked() {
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
        if self.s.history.is_empty() {
            return;
        }
        let next = match (self.hist_cursor, older) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(i), true) => Some((i + 1).min(self.s.history.len() - 1)),
            (Some(0), false) => None,
            (Some(i), false) => Some(i - 1),
        };
        self.hist_cursor = next;
        self.input = next.map(|i| self.s.history[i].expr.clone()).unwrap_or_default();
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
                        for ex in ["0xFF & 0b1010", "1 << 20", "(0xDEAD_BEEF >> 16) ^ 0xFF", "sqrt(2) * pi", "max(3, 7, 5) ** 2", "~0", "-1 // 3"] {
                            if kit::btn(ui, p, "", ex).clicked() {
                                self.input = ex.to_string();
                                self.focus_input = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    caption(ui, p, t("Phép toán: + − × ÷ // % ** & | ^ ~ << >>  ·  Hàm: sqrt abs min max round floor ceil log ln sin cos tan  ·  Hằng: pi e ans"));
                }
                Some(Err(e)) => {
                    ui.horizontal(|ui| {
                        let ir = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover()).0;
                        crate::icons::paint(ui, ir, "alert", 16.0, kit::RED);
                        ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::RED));
                    });
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(error_job(&self.input, e.pos, p)).wrap());
                }
                Some(Ok(v)) => self.values_ui(ui, p, v),
            }
        });
    }

    fn values_ui(&mut self, ui: &mut egui::Ui, p: &Palette, v: Val) {
        let main = engine::fmt_val(v);
        ui.horizontal(|ui| {
            ui.label(RichText::new("=").font(mono(22.0)).color(p.fg3));
            ui.add(egui::Label::new(RichText::new(&main).font(mono(22.0)).color(p.fg)).wrap());
            if matches!(v, Val::Float(_)) {
                kit::badge(ui, p, "f64");
            } else {
                kit::badge(ui, p, "i128");
            }
        });
        let iv = engine::int_view(v);
        let (bits, signed) = (self.s.word, self.s.signed);
        if let Some((i, exact)) = iv {
            if !exact {
                caption(ui, p, t("Số thực: các hệ bên dưới dùng phần nguyên"));
            }
            if !engine::fits(i, bits, signed) {
                ui.label(RichText::new(tf(format!("Không vừa {bits} bit {}: các hệ bên dưới đã cắt theo word", if signed { t("có dấu") } else { t("không dấu") }))).size(12.0).color(Color32::from_rgb(0xd0, 0x8a, 0x1c)));
            }
        } else {
            caption(ui, p, t("Quá lớn để hiển thị theo bit"));
        }
        ui.add_space(6.0);
        let mut pick = None;
        for r in [Radix::Dec, Radix::Hex, Radix::Bin, Radix::Oct] {
            let text = iv.map(|(i, _)| engine::format_base(i, r.n(), bits, signed)).unwrap_or_else(|| "—".into());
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
                ui.allocate_ui_with_layout(Vec2::new((ui.available_width() - copy_w).max(60.0), 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&text).font(mono(14.0)).color(if on { p.fg } else { p.fg2 })).wrap());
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
        if let Some(r) = pick {
            self.s.primary = r;
            self.dirty = true;
        }
    }

    fn bits_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let cur = self.current_int().map(|x| x.0);
        let (bits, signed) = (self.s.word, self.s.signed);
        let word = engine::word_value(cur.unwrap_or(0), bits, signed);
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
            if let Some(i) = self.bit_grid(ui, p, word, bits, signed) {
                let u = ((word as u128) & engine::mask(bits)) ^ (1u128 << i);
                new_value = Some(engine::word_value(u as i128, bits, signed));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let m = engine::mask(bits);
                let u = (word as u128) & m;
                let mut op = |ui: &mut egui::Ui, label: &str, tip: &str, f: &dyn Fn(u128) -> u128| {
                    if kit::btn(ui, p, "", label).on_hover_text(tip).clicked() {
                        new_value = Some(engine::word_value((f(u) & m) as i128, bits, signed));
                    }
                };
                op(ui, "NOT", t("Đảo mọi bit trong word"), &|u| !u);
                op(ui, "<< 1", t("Dịch trái 1 bit"), &|u| u << 1);
                op(ui, ">> 1", t("Dịch phải 1 bit (logic)"), &|u| u >> 1);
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
    /// word size are greyed out. Returns the bit clicked.
    fn bit_grid(&self, ui: &mut egui::Ui, p: &Palette, word: i128, bits: u32, signed: bool) -> Option<u32> {
        let u = (word as u128) & engine::mask(bits);
        let w = ui.available_width();
        let per_row: u32 = if w >= 32.0 * 20.0 + 7.0 * 8.0 { 32 } else { 16 };
        let nib_gap = 8.0;
        let gap = 2.0;
        let groups = (per_row / 4) as f32;
        let cell = ((w - (groups - 1.0) * nib_gap - (per_row as f32 - groups) * gap) / per_row as f32).clamp(12.0, 26.0);
        let row_h = cell + 16.0;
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
                let active = bit < bits;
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

    fn history_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut load: Option<String> = None;
        let mut clear = false;
        let mut remove = None;
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Lịch sử")).family(crate::theme::semibold()));
                kit::badge(ui, p, &self.s.history.len().to_string());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.s.history.is_empty() && kit::icon_btn(ui, p, "trash", t("Xoá lịch sử")).clicked() {
                        clear = true;
                    }
                });
            });
            ui.add_space(6.0);
            if self.s.history.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(16.0);
                    let ir = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover()).0;
                        crate::icons::paint(ui, ir, "history", 24.0, p.fg3);
                    ui.add_space(6.0);
                    ui.label(RichText::new(t("Chưa có phép tính nào")).color(p.fg2));
                    caption(ui, p, t("Nhấn Enter để lưu kết quả vào đây; ↑ / ↓ trong ô nhập để gọi lại."));
                    ui.add_space(16.0);
                });
                return;
            }
            egui::ScrollArea::vertical().id_salt("tb-calc-hist").max_height(520.0).auto_shrink([false, true]).show(ui, |ui| {
                for (i, h) in self.s.history.iter().enumerate() {
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::click());
                    let (hv, _) = kit::anim(ui, &resp);
                    let sel = self.hist_cursor == Some(i);
                    if sel {
                        ui.painter().rect_filled(rect, 6.0, p.sel);
                    } else if hv > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, p.bg2.gamma_multiply(hv.max(0.6)));
                    }
                    let tw = w - 40.0;
                    let expr = kit::elide_with(&h.expr, tw, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), mono(12.0), p.fg).size().x));
                    let res = kit::elide_with(&format!("= {}", h.result), tw, |t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), mono(13.5), p.fg).size().x));
                    ui.painter().text(rect.left_top() + egui::vec2(8.0, 5.0), egui::Align2::LEFT_TOP, expr, mono(12.0), p.fg2);
                    ui.painter().text(rect.left_top() + egui::vec2(8.0, 22.0), egui::Align2::LEFT_TOP, res, mono(13.5), p.fg);
                    if resp.hovered() {
                        let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(24.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr));
                        if kit::icon_btn(&mut child, p, "close", t("Xoá dòng này")).clicked() {
                            remove = Some(i);
                        }
                    }
                    let resp = resp.on_hover_text(t("Nhấn để dùng lại biểu thức; chuột phải để chèn kết quả"));
                    if remove.is_none() && resp.clicked() {
                        load = Some(h.expr.clone());
                    } else if remove.is_none() && resp.secondary_clicked() {
                        load = Some(format!("{}{}", self.input, h.result));
                    }
                }
            });
        });
        if clear {
            self.s.history.clear();
            self.hist_cursor = None;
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

    // ---------- converters ----------

    /// The value row of a converter: an expression field and its error, if any. Returns the value.
    fn value_input(ui: &mut egui::Ui, p: &Palette, text: &mut String, id: &str, after: impl FnOnce(&mut egui::Ui)) -> Option<f64> {
        let mut out = None;
        ui.horizontal_wrapped(|ui| {
            caption(ui, p, t("Giá trị"));
            ui.add(egui::TextEdit::singleline(text).id(egui::Id::NULL.with(id)).font(mono(14.0)).desired_width(220.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER).hint_text(t("số hoặc biểu thức")));
            after(ui);
        });
        match engine::eval(text, None) {
            Ok(v) => out = Some(v.as_f64()),
            Err(e) if e.kind == engine::ErrKind::Empty => {}
            Err(e) => {
                ui.add_space(4.0);
                ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::RED).size(12.5));
                ui.add(egui::Label::new(error_job(text, e.pos, p)).wrap());
            }
        }
        out
    }

    /// A table of label / value rows with a copy button each.
    fn rows_ui(ui: &mut egui::Ui, p: &Palette, id: &str, rows: &[(String, String, bool)]) {
        egui::Grid::new(id).num_columns(3).spacing([12.0, 4.0]).min_row_height(28.0).show(ui, |ui| {
            for (label, value, strong) in rows {
                ui.label(RichText::new(label).color(if *strong { p.accent } else { p.fg2 }).family(if *strong { crate::theme::semibold() } else { egui::FontFamily::Proportional }));
                ui.add(egui::Label::new(RichText::new(value).font(mono(13.5)).color(p.fg)).wrap());
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    copy(ui, value);
                }
                ui.end_row();
            }
        });
    }

    fn unit_combo(ui: &mut egui::Ui, id: &str, sel: &mut usize, units: &[(&str, f64)], label: fn(&str) -> String) -> bool {
        let mut changed = false;
        egui::ComboBox::from_id_salt(id).selected_text(label(units[*sel].0)).width(150.0).show_ui(ui, |ui| {
            for (i, u) in units.iter().enumerate() {
                if ui.selectable_label(*sel == i, label(u.0)).clicked() {
                    *sel = i;
                    changed = true;
                }
            }
        });
        changed
    }

    fn data_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let label = |k: &str| k.to_string();
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Đổi dung lượng dữ liệu")).family(crate::theme::semibold()));
            caption(ui, p, t("KB, MB… theo hệ 10 (1000); KiB, MiB… theo hệ 2 (1024); 1 byte = 8 bit."));
            ui.add_space(8.0);
            let mut unit = self.s.data_unit;
            let v = Self::value_input(ui, p, &mut self.data_in, "tb-calc-data", |ui| {
                Self::unit_combo(ui, "tb-calc-data-unit", &mut unit, engine::DATA, label);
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
            for (i, (k, f)) in engine::DATA.iter().enumerate() {
                rows.push((k.to_string(), engine::fmt_float(engine::convert(v, engine::DATA[unit].1, *f)), i == unit));
            }
            Self::rows_ui(ui, p, "tb-calc-data-rows", &rows);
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
            caption(ui, p, t("Một năm tính là 365 ngày. Có thể nhập biểu thức, vd. 3 * 24 + 5."));
            ui.add_space(8.0);
            let mut unit = self.s.time_unit;
            let v = Self::value_input(ui, p, &mut self.time_in, "tb-calc-time", |ui| {
                Self::unit_combo(ui, "tb-calc-time-unit", &mut unit, engine::TIME, Self::time_label);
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
            Self::rows_ui(ui, p, "tb-calc-time-rows", &rows);
        });
    }

    fn base_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Đổi hệ cơ số")).family(crate::theme::semibold()));
            caption(ui, p, t("Số nguyên có dấu bất kỳ trong i128, hệ 2 đến 36. Tiền tố 0x / 0b / 0o được nhận ra tự động."));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                caption(ui, p, t("Số"));
                ui.add(egui::TextEdit::singleline(&mut self.base_in).id(egui::Id::NULL.with("tb-calc-base")).font(mono(14.0)).desired_width(260.0).min_size(egui::vec2(0.0, CONTROL_H)).align(egui::Align2::LEFT_CENTER));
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
            match engine::parse_in_base(&self.base_in, self.s.base_from) {
                Err(e) if e.kind == engine::ErrKind::Empty => {
                    caption(ui, p, t("Nhập một số để đổi."));
                }
                Err(e) => {
                    ui.label(RichText::new(tf(format!("Lỗi ở vị trí {}: {}", e.pos + 1, e.message()))).color(kit::RED).size(12.5));
                    ui.add(egui::Label::new(error_job(&self.base_in, e.pos, p)).wrap());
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
                    Self::rows_ui(ui, p, "tb-calc-base-rows", &rows);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        caption(ui, p, t("Sang hệ khác"));
                        if ui.add(egui::DragValue::new(&mut self.s.base_to).range(2..=36).prefix(t("hệ "))).changed() {
                            self.dirty = true;
                        }
                        let s = engine::signed_radix(v, self.s.base_to);
                        ui.add(egui::Label::new(RichText::new(&s).font(mono(13.5)).color(p.fg)).wrap());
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
