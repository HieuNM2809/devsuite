//! Tiện ích → Định dạng mã: a live code formatter. SQL (MySQL / PostgreSQL / SQL Server),
//! XML / HTML and CSS pretty-print or minify, YAML ↔ JSON with a small hand-written YAML subset
//! parser, and query string / form data ↔ JSON. Every formatter is a single pass over the text
//! with its own tokenizer, so strings, comments, CDATA and dollar quotes are never touched, and
//! every error carries a line and column.

use crate::i18n::{t, tf};
use crate::kit;
use crate::syntax;
use crate::theme::Palette;
use eframe::egui::{self, text::CCursor, text::CCursorRange, RichText, Stroke};
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{channel, Receiver, Sender};

// ---- logic ----

/// A formatter error: where (1-based line and column, and the char index for the cursor) and why.
#[derive(Clone, Debug, PartialEq)]
pub struct FmtError {
    pub line: usize,
    pub col: usize,
    pub index: usize,
    pub msg: String,
}

impl FmtError {
    /// An error at char index `i` of `src`.
    fn at(src: &[char], i: usize, msg: impl Into<String>) -> Self {
        let i = i.min(src.len());
        let (mut line, mut col) = (1, 1);
        for &c in &src[..i] {
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        FmtError { line, col, index: i, msg: msg.into() }
    }
}

fn s_of(src: &[char], a: usize, b: usize) -> String {
    src[a.min(src.len())..b.min(src.len())].iter().collect()
}

fn starts_at(src: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for c in pat.chars() {
        if src.get(k) != Some(&c) {
            return false;
        }
        k += 1;
    }
    true
}

fn find_from(src: &[char], from: usize, pat: &str) -> Option<usize> {
    (from..src.len()).find(|&i| starts_at(src, i, pat))
}

/// Runs of whitespace become one space. Only ASCII whitespace counts, as in XML / HTML / CSS: a
/// non-breaking or ideographic space is text and stays.
fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut ws = false;
    for c in s.chars() {
        if c.is_ascii_whitespace() {
            if !ws {
                out.push(' ');
            }
            ws = true;
        } else {
            out.push(c);
            ws = false;
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Indent {
    #[default]
    Two,
    Four,
    Tab,
}

impl Indent {
    pub fn unit(self) -> &'static str {
        match self {
            Indent::Two => "  ",
            Indent::Four => "    ",
            Indent::Tab => "\t",
        }
    }
}

fn push_indent(out: &mut String, unit: &str, n: usize) {
    for _ in 0..n {
        out.push_str(unit);
    }
}

// ==================== SQL ====================

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Dialect {
    #[default]
    MySql,
    Postgres,
    SqlServer,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum KwCase {
    #[default]
    Upper,
    Lower,
    Keep,
}

#[derive(Clone, Copy, Debug)]
pub struct SqlOpts {
    pub dialect: Dialect,
    pub case: KwCase,
    pub indent: Indent,
    /// SELECT lists, UPDATE … SET and VALUES rows: one item per line.
    pub one_col: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Tk {
    Word(String),
    /// Strings and quoted identifiers, verbatim.
    Lit(String),
    Num(String),
    /// $1, :name, @var, ?
    Param(String),
    Op(String),
    Open,
    Close,
    Comma,
    Semi,
    Dot,
    LineCom(String),
    BlockCom(String),
}

struct STok {
    k: Tk,
    pos: usize,
    /// The token is the first on its line.
    own_line: bool,
}

/// Keywords whose case follows the option. Common column names (name, type, value, status…)
/// are left out on purpose.
const SQL_KEYWORDS: &[&str] = &[
    "add", "all", "alter", "and", "any", "apply", "as", "asc", "begin", "between", "by", "cascade", "case", "check", "column", "commit", "conflict", "constraint", "create", "cross",
    "current_date", "current_time", "current_timestamp", "database", "declare", "default", "delete", "desc", "distinct", "do", "drop", "duplicate", "else", "end", "escape", "except", "exec",
    "exists", "false", "fetch", "first", "following", "for", "foreign", "from", "full", "function", "go", "grant", "group", "having", "if", "ignore", "ilike", "in", "index", "inner", "insert",
    "intersect", "interval", "into", "is", "join", "key", "last", "lateral", "left", "like", "limit", "minus", "natural", "next", "not", "nothing", "null", "nulls", "of", "offset", "on", "only",
    "or", "order", "outer", "over", "partition", "percent", "preceding", "primary", "procedure", "qualify", "range", "recursive", "references", "regexp", "rename", "replace", "returning",
    "revoke", "right", "rollback", "row", "rows", "select", "set", "similar", "table", "then", "ties", "to", "top", "transaction", "trigger", "true", "truncate", "unbounded", "union", "unique",
    "update", "use", "using", "values", "view", "when", "where", "window", "with", "within", "auto_increment", "identity", "serial", "bigserial", "unsigned", "nocount",
    // types
    "int", "integer", "bigint", "smallint", "tinyint", "decimal", "numeric", "float", "real", "double", "precision", "varchar", "nvarchar", "char", "nchar", "boolean", "bool", "datetime",
    "datetime2", "timestamp", "timestamptz", "jsonb", "uuid", "bytea", "varbinary",
    // functions
    "count", "sum", "avg", "min", "max", "coalesce", "cast", "convert", "nullif", "ifnull", "isnull", "now", "lower", "upper", "substring", "substr", "trim", "ltrim", "rtrim", "round",
    "concat", "extract", "length", "char_length", "row_number", "rank", "dense_rank", "lag", "lead", "first_value", "last_value", "string_agg", "group_concat", "array_agg", "json_agg", "abs",
    "ceil", "floor", "mod", "power", "date_trunc", "date_format", "datediff", "dateadd", "getdate", "iif", "to_char", "to_date",
];

/// Keywords written like a function: no space before their "(".
const SQL_FUNCS: &[&str] = &[
    "count", "sum", "avg", "min", "max", "coalesce", "cast", "convert", "nullif", "ifnull", "isnull", "now", "lower", "upper", "substring", "substr", "trim", "ltrim", "rtrim", "round", "concat",
    "extract", "length", "char_length", "row_number", "rank", "dense_rank", "lag", "lead", "first_value", "last_value", "string_agg", "group_concat", "array_agg", "json_agg", "abs", "ceil",
    "floor", "mod", "power", "date_trunc", "date_format", "datediff", "dateadd", "getdate", "iif", "to_char", "to_date", "left", "right", "replace", "any", "int", "integer", "bigint",
    "smallint", "tinyint", "decimal", "numeric", "float", "varchar", "nvarchar", "char", "nchar", "datetime2", "varbinary", "values", "top",
];

fn is_kw(l: &str) -> bool {
    SQL_KEYWORDS.contains(&l)
}

const SQL_OPS: &[&str] = &["->>", "#>>", "::", "<>", "<=", ">=", "!=", "||", "->", "#>", "@>", "<@", ":=", "=>", "**", "&&", "<<", ">>"];

/// Index after the closing `close` of a quoted run that starts at `i`; a doubled `close` is an
/// escaped one, and with `backslash` so is `\x`.
fn quoted_end(src: &[char], i: usize, close: char, backslash: bool) -> Option<usize> {
    let mut j = i + 1;
    while j < src.len() {
        let c = src[j];
        if backslash && c == '\\' {
            j += 2;
            continue;
        }
        if c == close {
            if src.get(j + 1) == Some(&close) {
                j += 2;
                continue;
            }
            return Some(j + 1);
        }
        j += 1;
    }
    None
}

fn sql_tokens(src: &[char], d: Dialect) -> Result<Vec<STok>, FmtError> {
    let n = src.len();
    let mut out = Vec::new();
    let mut i = 0;
    let mut nl = true;
    let word_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || (c == '#' && d == Dialect::SqlServer);
    while i < n {
        let c = src[i];
        if c.is_whitespace() {
            if c == '\n' {
                nl = true;
            }
            i += 1;
            continue;
        }
        let st = i;
        let next = src.get(i + 1).copied();
        // In MySQL "--" needs a space after it to be a comment, so 5--1 is 6. Most people leave the
        // space out of comments all the same: only "--" inside an expression reads as two signs.
        let signs = d == Dialect::MySql && i > 0 && (word_char(src[i - 1]) || src[i - 1] == ')') && src.get(i + 2).is_some_and(|x| x.is_ascii_digit() || matches!(x, '(' | '@'));
        let k = if (c == '-' && next == Some('-') && !signs) || (c == '#' && d == Dialect::MySql) {
            while i < n && src[i] != '\n' {
                i += 1;
            }
            Tk::LineCom(s_of(src, st, i).trim_end().to_string())
        } else if c == '/' && next == Some('*') {
            // PostgreSQL and SQL Server nest block comments; MySQL does not.
            let nested = d != Dialect::MySql;
            let mut depth = 0;
            loop {
                if i + 1 >= n {
                    return Err(FmtError::at(src, st, t("Chú thích /* chưa đóng")));
                }
                if src[i] == '/' && src[i + 1] == '*' {
                    depth = if nested { depth + 1 } else { 1 };
                    i += 2;
                } else if src[i] == '*' && src[i + 1] == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            Tk::BlockCom(s_of(src, st, i))
        } else if c == '\'' {
            i = quoted_end(src, i, '\'', d == Dialect::MySql).ok_or_else(|| FmtError::at(src, st, t("Chuỗi chưa đóng dấu '")))?;
            Tk::Lit(s_of(src, st, i))
        } else if c == '"' {
            i = quoted_end(src, i, '"', d == Dialect::MySql).ok_or_else(|| FmtError::at(src, st, t("Chuỗi chưa đóng dấu \"")))?;
            Tk::Lit(s_of(src, st, i))
        } else if c == '`' && d == Dialect::MySql {
            i = quoted_end(src, i, '`', false).ok_or_else(|| FmtError::at(src, st, t("Tên chưa đóng dấu `")))?;
            Tk::Lit(s_of(src, st, i))
        } else if c == '[' && d == Dialect::SqlServer {
            i = quoted_end(src, i, ']', false).ok_or_else(|| FmtError::at(src, st, t("Tên chưa đóng dấu ]")))?;
            Tk::Lit(s_of(src, st, i))
        } else if c == '$' && d == Dialect::Postgres && next.is_some_and(|x| x.is_ascii_digit()) {
            i += 1;
            while i < n && src[i].is_ascii_digit() {
                i += 1;
            }
            Tk::Param(s_of(src, st, i))
        } else if c == '$' && d == Dialect::Postgres && {
            let mut j = i + 1;
            while j < n && (src[j].is_alphanumeric() || src[j] == '_') {
                j += 1;
            }
            src.get(j) == Some(&'$')
        } {
            // Dollar quote: $$…$$ or $tag$…$tag$.
            let mut j = i + 1;
            while src[j] != '$' {
                j += 1;
            }
            let delim = s_of(src, i, j + 1);
            let close = find_from(src, j + 1, &delim).ok_or_else(|| FmtError::at(src, st, tf(format!("Chuỗi {delim} chưa đóng"))))?;
            i = close + delim.chars().count();
            Tk::Lit(s_of(src, st, i))
        } else if c.is_ascii_digit() || (c == '.' && next.is_some_and(|x| x.is_ascii_digit())) {
            if c == '0' && matches!(next, Some('x' | 'X')) {
                i += 2;
                while i < n && src[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < n && (src[i].is_ascii_digit() || src[i] == '.') {
                    i += 1;
                }
                if i < n && matches!(src[i], 'e' | 'E') && src.get(i + 1).is_some_and(|x| x.is_ascii_digit() || ((*x == '-' || *x == '+') && src.get(i + 2).is_some_and(|y| y.is_ascii_digit()))) {
                    i += 2;
                    while i < n && src[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            Tk::Num(s_of(src, st, i))
        } else if c == '@' && d != Dialect::Postgres && next.is_some_and(|x| x == '@' || x.is_alphanumeric() || x == '_') {
            i += 1;
            while i < n && (src[i] == '@' || word_char(src[i])) {
                i += 1;
            }
            Tk::Param(s_of(src, st, i))
        } else if c == ':' && next.is_some_and(|x| x.is_alphabetic() || x == '_') && !(i > 0 && src[i - 1] == ':') {
            i += 1;
            while i < n && word_char(src[i]) {
                i += 1;
            }
            Tk::Param(s_of(src, st, i))
        } else if c == '?' && d != Dialect::Postgres {
            i += 1;
            Tk::Param("?".into())
        } else if c.is_alphabetic() || c == '_' || (c == '#' && d == Dialect::SqlServer) {
            while i < n && word_char(src[i]) {
                i += 1;
            }
            let w = s_of(src, st, i);
            // N'…', E'…', X'…', B'…': a string with a prefix.
            if src.get(i) == Some(&'\'') && w.chars().count() == 1 && "nNeExXbB".contains(w.as_str()) {
                let bs = d == Dialect::MySql || w.eq_ignore_ascii_case("e");
                i = quoted_end(src, i, '\'', bs).ok_or_else(|| FmtError::at(src, st, t("Chuỗi chưa đóng dấu '")))?;
                Tk::Lit(s_of(src, st, i))
            } else {
                Tk::Word(w)
            }
        } else {
            i += 1;
            match c {
                '(' => Tk::Open,
                ')' => Tk::Close,
                ',' => Tk::Comma,
                ';' => Tk::Semi,
                '.' => Tk::Dot,
                _ => {
                    i -= 1;
                    let op = SQL_OPS.iter().find(|op| starts_at(src, i, op)).map(|s| s.to_string()).unwrap_or_else(|| c.to_string());
                    i += op.chars().count();
                    Tk::Op(op)
                }
            }
        };
        out.push(STok { k, pos: st, own_line: nl });
        nl = false;
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq)]
enum PKind {
    /// The whole statement, or a subquery: clauses start their own lines.
    Block,
    /// CREATE TABLE (…): one item per line.
    List,
    /// Anything else stays on its line.
    Inline,
}

struct Level {
    kind: PKind,
    base: usize,
    ret: usize,
    clause: String,
    pos: usize,
}

struct SqlOut<'a> {
    out: String,
    unit: &'a str,
    cur: usize,
    space: bool,
    force_nl: bool,
}

impl SqlOut<'_> {
    fn nl(&mut self, level: usize) {
        while self.out.ends_with(' ') || self.out.ends_with('\t') {
            self.out.pop();
        }
        if !self.out.is_empty() {
            if !self.out.ends_with('\n') {
                self.out.push('\n');
            }
            push_indent(&mut self.out, self.unit, level);
        }
        self.cur = level;
        self.space = false;
        self.force_nl = false;
    }

    fn put(&mut self, s: &str, space_before: bool) {
        if self.force_nl {
            let c = self.cur;
            self.nl(c);
        } else if (space_before && self.space) || (s.starts_with('-') && self.out.ends_with('-')) {
            // Two minus signs never touch: "- -1" written as "--1" starts a comment.
            self.out.push(' ');
        }
        self.out.push_str(s);
        self.space = true;
    }
}

/// The error for a bracket still open at a ";" or at the end.
fn sql_unclosed(src: &[char], lv: &Level) -> FmtError {
    FmtError::at(src, lv.pos, if lv.clause == "[" { t("Dấu [ chưa đóng") } else { t("Dấu ( chưa đóng") })
}

/// A `-- comment` that follows token `next - 1` on the same source line is written there, before
/// the formatter breaks the line (else "a, -- why" would put the comment above the next item).
fn sql_keep_trailing(toks: &[STok], next: usize, w: &mut SqlOut) -> bool {
    match toks.get(next) {
        Some(STok { k: Tk::LineCom(c), own_line: false, .. }) => {
            w.space = true;
            w.put(c, true);
            w.force_nl = true;
            true
        }
        _ => false,
    }
}

/// Formats SQL: clauses on their own lines, subqueries indented, keywords in the chosen case.
/// Strings, quoted names, dollar quotes and comments are copied as they are.
pub fn format_sql(src: &str, o: &SqlOpts) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let toks = sql_tokens(&chars, o.dialect)?;
    let case = |w: &str| match o.case {
        KwCase::Upper => w.to_uppercase(),
        KwCase::Lower => w.to_lowercase(),
        KwCase::Keep => w.to_string(),
    };
    let word = |i: usize| match toks.get(i).map(|t| &t.k) {
        Some(Tk::Word(w)) => w.to_lowercase(),
        _ => String::new(),
    };
    let mut w = SqlOut { out: String::new(), unit: o.indent.unit(), cur: 0, space: false, force_nl: false };
    let mut st = vec![Level { kind: PKind::Block, base: 0, ret: 0, clause: String::new(), pos: 0 }];
    let mut stmt = String::new();
    let mut between = false;
    let mut prev: Option<Tk> = None;
    // The output's last line ends in a -- comment: a ";" must not be written into it.
    let mut line_com = false;
    let mut i = 0;
    while i < toks.len() {
        let tk = &toks[i];
        let (kind, base) = {
            let l = st.last().unwrap();
            (l.kind, l.base)
        };
        let clause = st.last().unwrap().clause.clone();
        match &tk.k {
            Tk::LineCom(c) => {
                if tk.own_line && !w.out.is_empty() {
                    let c2 = w.cur;
                    w.nl(c2);
                }
                w.put(c, true);
                w.force_nl = true;
                line_com = true;
                i += 1;
                continue;
            }
            Tk::BlockCom(c) => {
                line_com = false;
                if tk.own_line && !w.out.is_empty() {
                    let c2 = w.cur;
                    w.nl(c2);
                    w.put(c, false);
                    // "/* x */ a" stays on one line: breaking it made a second run differ.
                    w.force_nl = toks.get(i + 1).is_none_or(|t| t.own_line);
                } else {
                    w.put(c, true);
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        let after_line_com = std::mem::take(&mut line_com);
        let this = tk.k.clone();
        match &tk.k {
            Tk::Word(text) => {
                let l = text.to_lowercase();
                let kw = !matches!(prev, Some(Tk::Dot)) && !matches!(toks.get(i + 1).map(|t| &t.k), Some(Tk::Dot)) && is_kw(&l);
                if stmt.is_empty() {
                    stmt = l.clone();
                }
                let shown = if kw { case(text) } else { text.clone() };
                let at_start = matches!(prev, None | Some(Tk::Semi));
                let mut handled = true;
                if kw && kind == PKind::Block {
                    match l.as_str() {
                        "select" => {
                            w.nl(base);
                            w.put(&shown, true);
                            i += 1;
                            if matches!(word(i).as_str(), "distinct" | "all") {
                                if let Some(Tk::Word(x)) = toks.get(i).map(|t| &t.k) {
                                    w.put(&case(x), true);
                                }
                                i += 1;
                            }
                            if o.dialect == Dialect::SqlServer && word(i) == "top" {
                                if let Some(Tk::Word(x)) = toks.get(i).map(|t| &t.k) {
                                    w.put(&case(x), true);
                                }
                                i += 1;
                                match (toks.get(i).map(|t| &t.k), toks.get(i + 1).map(|t| &t.k), toks.get(i + 2).map(|t| &t.k)) {
                                    (Some(Tk::Num(n)), _, _) | (Some(Tk::Param(n)), _, _) => {
                                        w.put(n, true);
                                        i += 1;
                                    }
                                    (Some(Tk::Open), Some(Tk::Num(n) | Tk::Param(n)), Some(Tk::Close)) => {
                                        w.put(&format!("({n})"), true);
                                        i += 3;
                                    }
                                    _ => {}
                                }
                                if word(i) == "percent" {
                                    w.put(&case("percent"), true);
                                    i += 1;
                                }
                            }
                            st.last_mut().unwrap().clause = "select".into();
                            if sql_keep_trailing(&toks, i, &mut w) {
                                i += 1;
                                line_com = true;
                            }
                            if o.one_col {
                                w.nl(base + 1);
                            }
                            prev = Some(this);
                            continue;
                        }
                        "from" if clause == "delete" => handled = false,
                        "into" if clause != "select" => handled = false,
                        "set" if stmt != "update" => handled = false,
                        "update" if matches!(prev, Some(Tk::Word(ref p)) if matches!(p.to_lowercase().as_str(), "do" | "key" | "for")) => handled = false,
                        "from" | "where" | "having" | "limit" | "offset" | "fetch" | "returning" | "window" | "qualify" | "into" | "set" | "values" | "update" | "using" => {
                            if l == "values" && !matches!(clause.as_str(), "insert" | "") && !at_start {
                                handled = false;
                            } else {
                                w.nl(base);
                                w.put(&shown, true);
                                st.last_mut().unwrap().clause = l.clone();
                                if sql_keep_trailing(&toks, i + 1, &mut w) {
                                    i += 1;
                                    line_com = true;
                                }
                                if o.one_col && matches!(l.as_str(), "set" | "values") {
                                    w.nl(base + 1);
                                }
                            }
                        }
                        "insert" | "delete" | "merge" => {
                            w.nl(base);
                            w.put(&shown, true);
                            let follow = if l == "insert" || l == "merge" { "into" } else { "from" };
                            if word(i + 1) == follow {
                                if let Some(Tk::Word(x)) = toks.get(i + 1).map(|t| &t.k) {
                                    w.put(&case(x), true);
                                }
                                i += 1;
                            }
                            st.last_mut().unwrap().clause = l.clone();
                        }
                        "with" if at_start || clause.is_empty() => {
                            w.nl(base);
                            w.put(&shown, true);
                            if word(i + 1) == "recursive" {
                                if let Some(Tk::Word(x)) = toks.get(i + 1).map(|t| &t.k) {
                                    w.put(&case(x), true);
                                }
                                i += 1;
                            }
                            st.last_mut().unwrap().clause = "with".into();
                        }
                        "union" | "intersect" | "except" | "minus" => {
                            w.nl(base);
                            w.put(&shown, true);
                            if matches!(word(i + 1).as_str(), "all" | "distinct") {
                                if let Some(Tk::Word(x)) = toks.get(i + 1).map(|t| &t.k) {
                                    w.put(&case(x), true);
                                }
                                i += 1;
                            }
                            w.force_nl = true;
                            st.last_mut().unwrap().clause = l.clone();
                        }
                        "group" | "order" | "partition" if word(i + 1) == "by" => {
                            w.nl(base);
                            w.put(&shown, true);
                            if let Some(Tk::Word(x)) = toks.get(i + 1).map(|t| &t.k) {
                                w.put(&case(x), true);
                            }
                            i += 1;
                            st.last_mut().unwrap().clause = format!("{l} by");
                        }
                        "natural" | "left" | "right" | "full" | "inner" | "outer" | "cross" | "join" => {
                            // A run of join words ending in JOIN (or APPLY on SQL Server).
                            let mut k = i;
                            while matches!(word(k).as_str(), "natural" | "left" | "right" | "full" | "inner" | "outer" | "cross") {
                                k += 1;
                            }
                            let end = word(k);
                            if end == "join" || (end == "apply" && k > i) {
                                w.nl(base);
                                for j in i..=k {
                                    if let Some(Tk::Word(x)) = toks.get(j).map(|t| &t.k) {
                                        w.put(&case(x), true);
                                    }
                                }
                                i = k;
                                st.last_mut().unwrap().clause = "join".into();
                            } else {
                                handled = false;
                            }
                        }
                        "on" if clause == "join" => {
                            w.nl(base + 1);
                            w.put(&shown, true);
                        }
                        "on" if matches!(clause.as_str(), "values" | "insert" | "select" | "from" | "where") && matches!(word(i + 1).as_str(), "conflict" | "duplicate") => {
                            w.nl(base);
                            w.put(&shown, true);
                            st.last_mut().unwrap().clause = "on".into();
                        }
                        "and" if between => {
                            between = false;
                            handled = false;
                        }
                        "and" | "or" if matches!(clause.as_str(), "where" | "having" | "join") => {
                            w.nl(base + 1);
                            w.put(&shown, true);
                        }
                        "go" if o.dialect == Dialect::SqlServer && tk.own_line => {
                            w.nl(0);
                            w.put(&shown, false);
                            w.out.push_str("\n\n");
                            w.cur = 0;
                            w.space = false;
                            stmt.clear();
                            st.truncate(1);
                            st[0].clause.clear();
                            prev = Some(Tk::Semi);
                            i += 1;
                            continue;
                        }
                        _ => handled = false,
                    }
                } else {
                    handled = false;
                }
                if !handled {
                    if l == "between" {
                        between = true;
                    }
                    w.put(&shown, true);
                }
                i += 1;
            }
            Tk::Lit(s) | Tk::Num(s) | Tk::Param(s) => {
                w.put(s, true);
                i += 1;
            }
            Tk::Op(op) => {
                if op == "[" {
                    // An array subscript or literal (a[1], ARRAY['x']): no spaces inside, and its
                    // commas never break the line.
                    let tight = matches!(prev, Some(Tk::Word(_) | Tk::Close | Tk::Lit(_) | Tk::Param(_))) || matches!(&prev, Some(Tk::Op(x)) if x == "]");
                    w.put("[", !tight);
                    w.space = false;
                    st.push(Level { kind: PKind::Inline, base, ret: w.cur, clause: "[".into(), pos: tk.pos });
                } else if op == "]" {
                    if st.len() > 1 && st.last().is_some_and(|l| l.clause == "[") {
                        st.pop();
                    }
                    w.put("]", false);
                } else if op == ":" && st.last().is_some_and(|l| l.clause == "[") {
                    // A slice: a[1:2].
                    w.put(":", false);
                    w.space = false;
                } else if op == "::" {
                    w.put("::", false);
                    w.space = false;
                } else if (op == "-" || op == "+") && match &prev {
                    None | Some(Tk::Open) | Some(Tk::Comma) | Some(Tk::Semi) => true,
                    Some(Tk::Op(x)) => x != "]",
                    Some(Tk::Word(x)) => is_kw(&x.to_lowercase()) && !SQL_FUNCS.contains(&x.to_lowercase().as_str()),
                    _ => false,
                } {
                    // A sign: -1, +x.
                    w.put(op, true);
                    w.space = false;
                } else {
                    w.put(op, true);
                }
                i += 1;
            }
            Tk::Dot => {
                w.put(".", false);
                w.space = false;
                i += 1;
            }
            Tk::Comma => {
                w.put(",", false);
                if sql_keep_trailing(&toks, i + 1, &mut w) {
                    i += 1;
                    line_com = true;
                }
                match kind {
                    PKind::Block if clause == "with" => w.nl(base),
                    PKind::Block if o.one_col && matches!(clause.as_str(), "select" | "set" | "values") => w.nl(base + 1),
                    PKind::List => w.nl(base),
                    _ => {}
                }
                i += 1;
            }
            Tk::Open => {
                // The next real token: a subquery starts with SELECT / WITH.
                let next = toks[i + 1..].iter().find(|t| !matches!(t.k, Tk::LineCom(_) | Tk::BlockCom(_)));
                let sub = matches!(next.map(|t| &t.k), Some(Tk::Word(x)) if matches!(x.to_lowercase().as_str(), "select" | "with"));
                let space = match &prev {
                    Some(Tk::Word(x)) => {
                        let lx = x.to_lowercase();
                        if is_kw(&lx) {
                            !SQL_FUNCS.contains(&lx.as_str()) || lx == "values" && sub
                        } else {
                            // A function call, or a table name before its column list.
                            i >= 2 && matches!(word(i - 2).as_str(), "into" | "table" | "exists" | "using")
                        }
                    }
                    Some(Tk::Lit(_)) => i >= 2 && matches!(word(i - 2).as_str(), "into" | "table"),
                    Some(Tk::Op(_)) | Some(Tk::Comma) | Some(Tk::Close) | Some(Tk::Num(_)) | Some(Tk::Param(_)) => true,
                    _ => false,
                };
                let ret = w.cur;
                w.put("(", space);
                w.space = false;
                if sub {
                    st.push(Level { kind: PKind::Block, base: ret + 1, ret, clause: String::new(), pos: tk.pos });
                } else if stmt == "create"
                    && st.len() == 1
                    && matches!(prev, Some(Tk::Word(_)) | Some(Tk::Lit(_)))
                    && !matches!(&prev, Some(Tk::Word(x)) if SQL_FUNCS.contains(&x.to_lowercase().as_str()))
                    // "CREATE FUNCTION f()": an empty list stays "()".
                    && !matches!(toks.get(i + 1).map(|t| &t.k), Some(Tk::Close))
                {
                    st.push(Level { kind: PKind::List, base: ret + 1, ret, clause: String::new(), pos: tk.pos });
                    if sql_keep_trailing(&toks, i + 1, &mut w) {
                        i += 1;
                        line_com = true;
                    }
                    w.nl(ret + 1);
                } else {
                    st.push(Level { kind: PKind::Inline, base, ret, clause: String::new(), pos: tk.pos });
                }
                i += 1;
            }
            Tk::Close => {
                if st.len() == 1 {
                    return Err(FmtError::at(&chars, tk.pos, t("Dấu ) thừa, không có ( tương ứng")));
                }
                if st.last().is_some_and(|l| l.clause == "[") {
                    return Err(sql_unclosed(&chars, st.last().unwrap()));
                }
                let lv = st.pop().unwrap();
                if lv.kind != PKind::Inline {
                    w.nl(lv.ret);
                }
                w.put(")", false);
                i += 1;
            }
            Tk::Semi => {
                if st.len() > 1 {
                    return Err(sql_unclosed(&chars, st.last().unwrap()));
                }
                w.force_nl = false;
                while w.out.ends_with(' ') || w.out.ends_with('\t') || w.out.ends_with('\n') {
                    w.out.pop();
                }
                if after_line_com {
                    w.out.push('\n');
                }
                w.out.push_str(";\n\n");
                w.cur = 0;
                w.space = false;
                stmt.clear();
                st[0].clause.clear();
                between = false;
                i += 1;
            }
            Tk::LineCom(_) | Tk::BlockCom(_) => unreachable!(),
        }
        prev = Some(this);
    }
    if st.len() > 1 {
        return Err(sql_unclosed(&chars, st.last().unwrap()));
    }
    let mut out = w.out.trim_end().to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

// ==================== XML / HTML ====================

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Markup {
    #[default]
    Xml,
    Html,
}

#[derive(Debug, Clone)]
enum XN {
    /// <?xml …?>, <!DOCTYPE …>.
    Decl(String),
    Comment(String),
    CData(String),
    Text(String),
    El(El),
}

#[derive(Debug, Clone)]
struct El {
    name: String,
    attrs: Vec<String>,
    kids: Vec<XN>,
    /// Written as <x/>.
    empty_tag: bool,
    /// An HTML void element (<br>).
    void: bool,
    /// The verbatim content of <script>, <style>, <pre>, <textarea>.
    raw: Option<String>,
}

const HTML_VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const HTML_RAW: &[&str] = &["script", "style", "pre", "textarea"];
const HTML_SELF_ENDING: &[&str] = &["li", "p", "option", "tr", "td", "th", "dt", "dd"];
const HTML_INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "br", "cite", "code", "data", "dfn", "em", "i", "img", "kbd", "label", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "u", "var",
];

/// How deep elements (XML/HTML), YAML blocks and query-string keys may nest. The printers and
/// the tree's drop recurse once per level, so a pasted wall of unclosed tags must stop here rather
/// than overflow the worker's stack (a stack overflow kills the process; catch_unwind cannot help).
const MAX_DEPTH: usize = 200;

fn parse_markup(src: &[char], html: bool) -> Result<Vec<XN>, FmtError> {
    let n = src.len();
    let mut i = 0;
    let mut stack: Vec<(El, usize)> = Vec::new();
    let mut root: Vec<XN> = Vec::new();
    fn add(stack: &mut [(El, usize)], root: &mut Vec<XN>, node: XN) {
        match stack.last_mut() {
            Some((e, _)) => e.kids.push(node),
            None => root.push(node),
        }
    }
    let same = |a: &str, b: &str| if html { a.eq_ignore_ascii_case(b) } else { a == b };
    while i < n {
        if src[i] == '<' {
            if starts_at(src, i, "<!--") {
                let e = find_from(src, i + 4, "-->").ok_or_else(|| FmtError::at(src, i, t("Chú thích <!-- chưa đóng")))?;
                add(&mut stack, &mut root, XN::Comment(s_of(src, i, e + 3)));
                i = e + 3;
                continue;
            }
            if starts_at(src, i, "<![CDATA[") {
                let e = find_from(src, i + 9, "]]>").ok_or_else(|| FmtError::at(src, i, t("Khối <![CDATA[ chưa đóng")))?;
                add(&mut stack, &mut root, XN::CData(s_of(src, i, e + 3)));
                i = e + 3;
                continue;
            }
            if starts_at(src, i, "<?") {
                let e = find_from(src, i + 2, "?>").ok_or_else(|| FmtError::at(src, i, t("Khai báo <? chưa đóng")))?;
                add(&mut stack, &mut root, XN::Decl(s_of(src, i, e + 2)));
                i = e + 2;
                continue;
            }
            if starts_at(src, i, "<!") {
                // <!DOCTYPE …>, with an optional [internal subset].
                let mut j = i + 2;
                let mut depth = 0;
                let mut q: Option<char> = None;
                while j < n {
                    let c = src[j];
                    match q {
                        Some(x) if c == x => q = None,
                        Some(_) => {}
                        None if c == '"' || c == '\'' => q = Some(c),
                        None if c == '[' => depth += 1,
                        None if c == ']' => depth -= 1,
                        None if c == '>' && depth <= 0 => break,
                        None => {}
                    }
                    j += 1;
                }
                if j >= n {
                    return Err(FmtError::at(src, i, t("Thẻ <! chưa đóng")));
                }
                add(&mut stack, &mut root, XN::Decl(collapse_ws(&s_of(src, i, j + 1))));
                i = j + 1;
                continue;
            }
            if starts_at(src, i, "</") {
                let e = find_from(src, i + 2, ">").ok_or_else(|| FmtError::at(src, i, t("Thẻ đóng thiếu >")))?;
                let name = s_of(src, i + 2, e).trim().to_string();
                match stack.iter().rposition(|(el, _)| same(&el.name, &name)) {
                    Some(k) if k + 1 == stack.len() || html => {
                        // HTML closes any element left open inside (<li> without </li>).
                        while stack.len() > k {
                            let (el, _) = stack.pop().unwrap();
                            add(&mut stack, &mut root, XN::El(el));
                        }
                    }
                    _ if html => {}
                    _ => {
                        return Err(FmtError::at(
                            src,
                            i,
                            match stack.last() {
                                Some((open, _)) => tf(format!("Thẻ đóng </{name}> không khớp với <{}>", open.name)),
                                None => tf(format!("Thẻ đóng </{name}> không có thẻ mở")),
                            },
                        ));
                    }
                }
                i = e + 1;
                continue;
            }
            if src.get(i + 1).is_some_and(|c| c.is_alphabetic() || *c == '_' || *c == ':') {
                let start = i;
                let mut j = i + 1;
                while j < n && !src[j].is_whitespace() && src[j] != '>' && !(src[j] == '/' && src.get(j + 1) == Some(&'>')) {
                    j += 1;
                }
                let name = s_of(src, i + 1, j);
                let mut attrs = Vec::new();
                let mut empty_tag = false;
                loop {
                    while j < n && src[j].is_whitespace() {
                        j += 1;
                    }
                    if j >= n {
                        return Err(FmtError::at(src, start, tf(format!("Thẻ <{name}> thiếu >"))));
                    }
                    if src[j] == '>' {
                        j += 1;
                        break;
                    }
                    if src[j] == '/' && src.get(j + 1) == Some(&'>') {
                        empty_tag = true;
                        j += 2;
                        break;
                    }
                    let a = j;
                    while j < n && !src[j].is_whitespace() && src[j] != '=' && src[j] != '>' && !(src[j] == '/' && src.get(j + 1) == Some(&'>')) {
                        j += 1;
                    }
                    if j == a {
                        // A stray character such as a lone "/".
                        j += 1;
                        continue;
                    }
                    let aname = s_of(src, a, j);
                    let mut k = j;
                    while k < n && src[k].is_whitespace() {
                        k += 1;
                    }
                    if k < n && src[k] == '=' {
                        k += 1;
                        while k < n && src[k].is_whitespace() {
                            k += 1;
                        }
                        if k < n && (src[k] == '"' || src[k] == '\'') {
                            let q = src[k];
                            let e = (k + 1..n).find(|&x| src[x] == q).ok_or_else(|| FmtError::at(src, k, t("Giá trị thuộc tính chưa đóng ngoặc")))?;
                            attrs.push(format!("{aname}={}", s_of(src, k, e + 1)));
                            j = e + 1;
                        } else {
                            if !html {
                                return Err(FmtError::at(src, k, tf(format!("Giá trị của thuộc tính {aname} phải nằm trong ngoặc kép"))));
                            }
                            let v0 = k;
                            while k < n && !src[k].is_whitespace() && src[k] != '>' {
                                k += 1;
                            }
                            let v = s_of(src, v0, k);
                            attrs.push(if v.contains('"') { format!("{aname}='{v}'") } else { format!("{aname}=\"{v}\"") });
                            j = k;
                        }
                    } else {
                        if !html {
                            return Err(FmtError::at(src, a, tf(format!("Thuộc tính {aname} thiếu giá trị"))));
                        }
                        attrs.push(aname);
                    }
                }
                let lname = name.to_lowercase();
                let void = html && HTML_VOID.contains(&lname.as_str());
                let mut el = El { name: name.clone(), attrs, kids: Vec::new(), empty_tag, void, raw: None };
                if empty_tag || void {
                    add(&mut stack, &mut root, XN::El(el));
                    i = j;
                } else if html && HTML_RAW.contains(&lname.as_str()) {
                    let mut k = j;
                    let close = loop {
                        let Some(x) = find_from(src, k, "</") else {
                            return Err(FmtError::at(src, start, tf(format!("Thẻ <{name}> chưa đóng"))));
                        };
                        let after = x + 2 + lname.chars().count();
                        let tail = s_of(src, x + 2, after.min(n));
                        // "</pre>" ends <pre>, "</prefix>" does not.
                        if tail.eq_ignore_ascii_case(&lname) && src.get(after).is_none_or(|c| *c == '>' || *c == '/' || c.is_whitespace()) {
                            break x;
                        }
                        k = x + 2;
                    };
                    let gt = find_from(src, close, ">").ok_or_else(|| FmtError::at(src, close, t("Thẻ đóng thiếu >")))?;
                    el.raw = Some(s_of(src, j, close));
                    add(&mut stack, &mut root, XN::El(el));
                    i = gt + 1;
                } else {
                    // <li>, <p>, <tr>, <td>… end at the next one of their kind.
                    if html && HTML_SELF_ENDING.contains(&lname.as_str()) && stack.last().is_some_and(|(e, _)| e.name.eq_ignore_ascii_case(&lname)) {
                        let (prev, _) = stack.pop().unwrap();
                        add(&mut stack, &mut root, XN::El(prev));
                    }
                    if stack.len() >= MAX_DEPTH {
                        return Err(FmtError::at(src, start, t("Lồng quá sâu")));
                    }
                    stack.push((el, start));
                    i = j;
                }
                continue;
            }
            if !html {
                return Err(FmtError::at(src, i, t("Ký tự < không hợp lệ (hãy viết &lt;)")));
            }
        }
        // Text up to the next tag (a stray "<" in HTML is text).
        let a = i;
        i += 1;
        while i < n && src[i] != '<' {
            i += 1;
        }
        add(&mut stack, &mut root, XN::Text(s_of(src, a, i)));
    }
    if let Some((el, pos)) = stack.last() {
        if !html {
            return Err(FmtError::at(src, *pos, tf(format!("Thẻ <{}> chưa đóng", el.name))));
        }
    }
    while let Some((el, _)) = stack.pop() {
        add(&mut stack, &mut root, XN::El(el));
    }
    Ok(root)
}

fn open_tag(e: &El) -> String {
    let mut s = format!("<{}", e.name);
    for a in &e.attrs {
        s.push(' ');
        s.push_str(a);
    }
    s
}

/// A leaf element written whole, or None when it has children.
fn leaf_str(e: &El) -> Option<String> {
    if e.empty_tag {
        return Some(format!("{}/>", open_tag(e)));
    }
    if e.void {
        return Some(format!("{}>", open_tag(e)));
    }
    if let Some(r) = &e.raw {
        return Some(format!("{}>{}</{}>", open_tag(e), r, e.name));
    }
    None
}

/// Marks a space of the text in `inline_run`: a place a long run may break, unlike a space inside
/// a tag or an attribute value.
const TEXT_SP: char = '\u{1}';

/// An element's children as one run, when they are only text (and, in HTML, inline elements);
/// the text's spaces are `TEXT_SP`.
fn inline_run(e: &El, html: bool) -> Option<String> {
    let mut s = String::new();
    for k in &e.kids {
        match k {
            XN::Text(x) => s.push_str(&collapse_ws(x).replace(' ', "\u{1}")),
            XN::CData(x) | XN::Comment(x) if !x.contains('\n') => s.push_str(x),
            XN::El(c) if html && HTML_INLINE.contains(&c.name.to_lowercase().as_str()) => {
                let one = match leaf_str(c) {
                    Some(l) => l,
                    None if c.kids.is_empty() => format!("{}></{}>", open_tag(c), c.name),
                    None => format!("{}>{}</{}>", open_tag(c), inline_run(c, html)?, c.name),
                };
                if one.contains('\n') {
                    return None;
                }
                s.push_str(&one);
            }
            _ => return None,
        }
    }
    Some(s.trim_matches(TEXT_SP).to_string())
}

/// An element's children on one line: text and inline elements up to 100 chars. In XML text
/// always stays on the tag's line, as space added around it would change the value.
fn compact_inner(e: &El, html: bool) -> Option<String> {
    let s = inline_run(e, html)?.replace(TEXT_SP, " ");
    let text_only = !html && e.kids.iter().all(|k| !matches!(k, XN::El(_)));
    (text_only || s.chars().count() <= 100).then_some(s)
}

/// A long run cut into lines of about `width` chars, only where the text had a space: there a
/// line break shows the same as the space did (breaking next to a tag could add a space).
fn wrap_run(run: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut len = 0;
    for word in run.split(TEXT_SP).filter(|w| !w.is_empty()) {
        let wl = word.chars().count();
        if len > 0 && len + 1 + wl > width {
            lines.push(std::mem::take(&mut cur));
            len = 0;
        }
        if len > 0 {
            cur.push(' ');
            len += 1;
        }
        cur.push_str(word);
        len += wl;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn markup_pp(nodes: &[XN], depth: usize, unit: &str, html: bool, out: &mut String) {
    let line = |out: &mut String| {
        if !out.is_empty() {
            out.push('\n');
        }
        push_indent(out, unit, depth);
    };
    for node in nodes {
        match node {
            XN::Text(x) => {
                let c = collapse_ws(x);
                let c = c.trim_matches(' ');
                if !c.is_empty() {
                    line(out);
                    out.push_str(c);
                }
            }
            XN::Comment(x) | XN::CData(x) | XN::Decl(x) => {
                line(out);
                out.push_str(x);
            }
            XN::El(e) => {
                line(out);
                if let Some(l) = leaf_str(e) {
                    out.push_str(&l);
                } else if e.kids.is_empty() {
                    out.push_str(&format!("{}></{}>", open_tag(e), e.name));
                } else if let Some(inner) = compact_inner(e, html) {
                    out.push_str(&format!("{}>{}</{}>", open_tag(e), inner, e.name));
                } else if let Some(run) = inline_run(e, html).filter(|_| html) {
                    // Long text with inline tags: wrapped at its spaces, never split at a tag.
                    out.push_str(&open_tag(e));
                    out.push('>');
                    for l in wrap_run(&run, 100) {
                        out.push('\n');
                        push_indent(out, unit, depth + 1);
                        out.push_str(&l);
                    }
                    out.push('\n');
                    push_indent(out, unit, depth);
                    out.push_str(&format!("</{}>", e.name));
                } else {
                    out.push_str(&open_tag(e));
                    out.push('>');
                    markup_pp(&e.kids, depth + 1, unit, html, out);
                    out.push('\n');
                    push_indent(out, unit, depth);
                    out.push_str(&format!("</{}>", e.name));
                }
            }
        }
    }
}

fn is_inline_node(n: Option<&XN>) -> bool {
    match n {
        Some(XN::Text(x)) => !x.trim_matches(|c: char| c.is_ascii_whitespace()).is_empty(),
        Some(XN::El(e)) => HTML_INLINE.contains(&e.name.to_lowercase().as_str()),
        _ => false,
    }
}

fn markup_min(nodes: &[XN], html: bool, out: &mut String) {
    for (k, node) in nodes.iter().enumerate() {
        match node {
            XN::Text(x) => {
                let mut c = collapse_ws(x);
                if c.trim_matches(' ').is_empty() {
                    // Whitespace between two inline HTML elements is a visible space.
                    if html && k > 0 && is_inline_node(nodes.get(k - 1)) && is_inline_node(nodes.get(k + 1)) {
                        out.push(' ');
                    }
                    continue;
                }
                if k == 0 {
                    c = c.trim_start_matches(' ').to_string();
                }
                if k + 1 == nodes.len() {
                    c = c.trim_end_matches(' ').to_string();
                }
                out.push_str(&c);
            }
            // Comments go, except IE conditional comments.
            XN::Comment(x) => {
                if html && x.starts_with("<!--[if") {
                    out.push_str(x);
                }
            }
            XN::CData(x) | XN::Decl(x) => out.push_str(x),
            XN::El(e) => {
                if let Some(l) = leaf_str(e) {
                    out.push_str(&l);
                } else {
                    out.push_str(&open_tag(e));
                    out.push('>');
                    markup_min(&e.kids, html, out);
                    out.push_str(&format!("</{}>", e.name));
                }
            }
        }
    }
}

pub fn markup_pretty(src: &str, html: bool, indent: Indent) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let nodes = parse_markup(&chars, html)?;
    let mut out = String::new();
    markup_pp(&nodes, 0, indent.unit(), html, &mut out);
    out.push('\n');
    Ok(out)
}

pub fn markup_minify(src: &str, html: bool) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let nodes = parse_markup(&chars, html)?;
    let mut out = String::new();
    markup_min(&nodes, html, &mut out);
    Ok(out)
}

// ==================== CSS ====================

#[derive(Debug, Clone, PartialEq)]
enum Ct {
    Str(String),
    Com(String),
    Ws,
    Ch(char),
}

fn css_tokens(src: &[char]) -> Result<Vec<(Ct, usize)>, FmtError> {
    let n = src.len();
    let mut out = Vec::new();
    let mut i = 0;
    let mut depth: Vec<usize> = Vec::new();
    while i < n {
        let c = src[i];
        let st = i;
        if c == '/' && src.get(i + 1) == Some(&'*') {
            let e = find_from(src, i + 2, "*/").ok_or_else(|| FmtError::at(src, st, t("Chú thích /* chưa đóng")))?;
            i = e + 2;
            out.push((Ct::Com(s_of(src, st, i)), st));
        } else if c == '"' || c == '\'' {
            i += 1;
            loop {
                match src.get(i) {
                    None | Some('\n') => return Err(FmtError::at(src, st, tf(format!("Chuỗi chưa đóng dấu {c}")))),
                    Some('\\') => i += 2,
                    Some(x) if *x == c => {
                        i += 1;
                        break;
                    }
                    _ => i += 1,
                }
            }
            out.push((Ct::Str(s_of(src, st, i)), st));
        } else if c.is_ascii_whitespace() {
            while i < n && src[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push((Ct::Ws, st));
        } else {
            if c == '{' {
                depth.push(i);
            } else if c == '}' && depth.pop().is_none() {
                return Err(FmtError::at(src, i, t("Dấu } thừa, không có { tương ứng")));
            }
            out.push((Ct::Ch(c), st));
            i += 1;
        }
    }
    if let Some(p) = depth.last() {
        return Err(FmtError::at(src, *p, t("Dấu { chưa đóng")));
    }
    Ok(out)
}

/// Splits at commas outside parentheses, brackets and quotes.
fn split_top(s: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut q: Option<char> = None;
    for c in s.chars() {
        match q {
            Some(x) => {
                if c == x {
                    q = None;
                }
            }
            None => match c {
                '"' | '\'' => q = Some(c),
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                _ if c == sep && depth == 0 => {
                    parts.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => {}
            },
        }
        cur.push(c);
    }
    parts.push(cur);
    parts
}

fn css_decl(d: &str) -> String {
    if d.starts_with('@') {
        return d.to_string();
    }
    let parts = split_top(d, ':');
    if parts.len() < 2 {
        return d.to_string();
    }
    let prop = parts[0].trim();
    let val = d[parts[0].len() + 1..].trim();
    format!("{prop}: {val}")
}

pub fn css_pretty(src: &str, indent: Indent) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let toks = css_tokens(&chars)?;
    let unit = indent.unit();
    let mut out = String::new();
    let mut depth = 0usize;
    let mut buf = String::new();
    let mut paren = 0usize;
    let line = |out: &mut String, depth: usize| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        push_indent(out, unit, depth);
    };
    for (tk, _) in toks {
        match tk {
            Ct::Com(c) => {
                if buf.trim().is_empty() {
                    buf.clear();
                    line(&mut out, depth);
                    out.push_str(&c);
                } else {
                    buf.push_str(&c);
                }
            }
            Ct::Str(s) => buf.push_str(&s),
            Ct::Ws => {
                if !buf.is_empty() && !buf.ends_with(' ') {
                    buf.push(' ');
                }
            }
            Ct::Ch('(') => {
                paren += 1;
                buf.push('(');
            }
            Ct::Ch(')') => {
                paren = paren.saturating_sub(1);
                buf.push(')');
            }
            Ct::Ch('{') if paren == 0 => {
                let pre = buf.trim().to_string();
                buf.clear();
                line(&mut out, depth);
                if pre.starts_with('@') {
                    out.push_str(&pre);
                } else {
                    let mut sep = String::from(",\n");
                    push_indent(&mut sep, unit, depth);
                    out.push_str(&split_top(&pre, ',').iter().map(|s| s.trim()).collect::<Vec<_>>().join(&sep));
                }
                out.push_str(if pre.is_empty() { "{" } else { " {" });
                depth += 1;
            }
            Ct::Ch(';') if paren == 0 => {
                let d = buf.trim().to_string();
                buf.clear();
                if !d.is_empty() {
                    line(&mut out, depth);
                    out.push_str(&css_decl(&d));
                    out.push(';');
                }
            }
            Ct::Ch('}') if paren == 0 => {
                let d = buf.trim().to_string();
                buf.clear();
                if !d.is_empty() {
                    line(&mut out, depth);
                    out.push_str(&css_decl(&d));
                    out.push(';');
                }
                depth = depth.saturating_sub(1);
                line(&mut out, depth);
                out.push('}');
                if depth == 0 {
                    out.push_str("\n\n");
                }
                paren = 0;
            }
            Ct::Ch(c) => buf.push(c),
        }
    }
    if !buf.trim().is_empty() {
        line(&mut out, depth);
        out.push_str(buf.trim());
    }
    let mut out = out.trim_end().to_string();
    out.push('\n');
    Ok(out)
}

pub fn css_minify(src: &str) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let toks = css_tokens(&chars)?;
    let mut out = String::new();
    let mut pending = false;
    // No space is needed after these, nor before the first set (":" only after: "a :hover" is
    // not "a:hover").
    let tight_after = |c: Option<char>| c.is_none_or(|c| "{};,>~(:".contains(c));
    for (k, (tk, _)) in toks.iter().enumerate() {
        let tk = tk.clone();
        match tk {
            // /*! … */ is a licence comment: it stays.
            Ct::Com(c) => {
                if c.starts_with("/*!") {
                    out.push_str(&c);
                }
            }
            Ct::Ws => pending = true,
            Ct::Str(s) => {
                if pending && !tight_after(out.chars().last()) {
                    out.push(' ');
                }
                pending = false;
                out.push_str(&s);
            }
            Ct::Ch(c) => {
                // "color : red": a space after the colon means a declaration, not "a :hover".
                let decl_colon = c == ':' && matches!(toks.get(k + 1), Some((Ct::Ws, _)));
                if pending && !decl_colon && !"{};,>~)".contains(c) && !tight_after(out.chars().last()) {
                    out.push(' ');
                }
                pending = false;
                if c == '}' && out.ends_with(';') {
                    out.pop();
                }
                // An empty declaration ("a;;b", "{;") is dropped.
                if c == ';' && (out.ends_with(';') || out.ends_with('{')) {
                    continue;
                }
                out.push(c);
            }
        }
    }
    Ok(out)
}

// ==================== JSON ====================

/// A JSON value that keeps the key order and the number text as written.
#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

struct Jp<'a> {
    s: &'a [char],
    i: usize,
}

impl Jp<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], ' ' | '\t' | '\n' | '\r' | '\u{feff}') {
            self.i += 1;
        }
    }

    fn err(&self, msg: impl Into<String>) -> FmtError {
        FmtError::at(self.s, self.i, msg)
    }

    fn value(&mut self, depth: usize) -> Result<J, FmtError> {
        if depth > 512 {
            return Err(self.err(t("JSON lồng quá sâu")));
        }
        self.ws();
        let Some(&c) = self.s.get(self.i) else { return Err(self.err(t("Thiếu giá trị JSON"))) };
        match c {
            '{' => {
                self.i += 1;
                let mut m: Vec<(String, J)> = Vec::new();
                // Where each key sits, so a big object is not O(n²) to read.
                let mut slots: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                self.ws();
                if self.s.get(self.i) == Some(&'}') {
                    self.i += 1;
                    return Ok(J::Obj(m));
                }
                loop {
                    self.ws();
                    if self.s.get(self.i) != Some(&'"') {
                        return Err(self.err(if self.s.get(self.i) == Some(&'}') { t("Dấu phẩy thừa trước }") } else { t("Cần tên khóa trong ngoặc kép") }));
                    }
                    let k = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&':') {
                        return Err(self.err(t("Thiếu dấu ':' sau tên khóa")));
                    }
                    self.i += 1;
                    let v = self.value(depth + 1)?;
                    // A repeated key keeps its first place and its last value, as JSON.parse does.
                    match slots.get(&k) {
                        Some(&at) => m[at].1 = v,
                        None => {
                            slots.insert(k.clone(), m.len());
                            m.push((k, v));
                        }
                    }
                    self.ws();
                    match self.s.get(self.i) {
                        Some(',') => self.i += 1,
                        Some('}') => {
                            self.i += 1;
                            return Ok(J::Obj(m));
                        }
                        _ => return Err(self.err(t("Cần ',' hoặc '}'"))),
                    }
                }
            }
            '[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&']') {
                    self.i += 1;
                    return Ok(J::Arr(a));
                }
                loop {
                    self.ws();
                    if self.s.get(self.i) == Some(&']') {
                        return Err(self.err(t("Dấu phẩy thừa trước ]")));
                    }
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(',') => self.i += 1,
                        Some(']') => {
                            self.i += 1;
                            return Ok(J::Arr(a));
                        }
                        _ => return Err(self.err(t("Cần ',' hoặc ']'"))),
                    }
                }
            }
            '"' => Ok(J::Str(self.string()?)),
            't' | 'f' | 'n' => {
                for (word, v) in [("true", J::Bool(true)), ("false", J::Bool(false)), ("null", J::Null)] {
                    if starts_at(self.s, self.i, word) {
                        self.i += word.len();
                        return Ok(v);
                    }
                }
                Err(self.err(t("Giá trị không hợp lệ (true, false hoặc null?)")))
            }
            '-' | '0'..='9' => {
                let st = self.i;
                let s = self.s;
                let digits = |i: &mut usize| {
                    let a = *i;
                    while *i < s.len() && s[*i].is_ascii_digit() {
                        *i += 1;
                    }
                    *i > a
                };
                let mut i = self.i;
                if s[i] == '-' {
                    i += 1;
                }
                if s.get(i) == Some(&'0') {
                    i += 1;
                } else if !digits(&mut i) {
                    return Err(FmtError::at(s, st, t("Số không hợp lệ")));
                }
                if s.get(i) == Some(&'.') {
                    i += 1;
                    if !digits(&mut i) {
                        return Err(FmtError::at(s, i, t("Số không hợp lệ: thiếu chữ số sau dấu chấm")));
                    }
                }
                if matches!(s.get(i), Some('e' | 'E')) {
                    i += 1;
                    if matches!(s.get(i), Some('+' | '-')) {
                        i += 1;
                    }
                    if !digits(&mut i) {
                        return Err(FmtError::at(s, i, t("Số không hợp lệ: thiếu số mũ")));
                    }
                }
                self.i = i;
                Ok(J::Num(s_of(s, st, i)))
            }
            _ => Err(self.err(tf(format!("Ký tự không mong đợi '{c}'")))),
        }
    }

    fn hex4(&mut self) -> Result<u32, FmtError> {
        let h = s_of(self.s, self.i, self.i + 4);
        if h.chars().count() != 4 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(self.err(t("Mã \\u cần 4 chữ số hex")));
        }
        self.i += 4;
        Ok(u32::from_str_radix(&h, 16).unwrap())
    }

    fn string(&mut self) -> Result<String, FmtError> {
        let st = self.i;
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(&c) = self.s.get(self.i) else { return Err(FmtError::at(self.s, st, t("Chuỗi chưa đóng dấu \""))) };
            self.i += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(&e) = self.s.get(self.i) else { return Err(FmtError::at(self.s, st, t("Chuỗi chưa đóng dấu \""))) };
                    self.i += 1;
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let hi = self.hex4()?;
                            let lo = if (0xD800..0xDC00).contains(&hi) && starts_at(self.s, self.i, "\\u") {
                                self.i += 2;
                                Some(self.hex4()?)
                            } else {
                                None
                            };
                            match lo {
                                Some(lo) if (0xDC00..0xE000).contains(&lo) => out.push(char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)).unwrap_or('\u{fffd}')),
                                // A high surrogate without its low half: a replacement character,
                                // then the next escape is read again on its own.
                                Some(_) => {
                                    out.push('\u{fffd}');
                                    self.i -= 6;
                                }
                                None => out.push(char::from_u32(hi).unwrap_or('\u{fffd}')),
                            }
                        }
                        _ => {
                            self.i -= 2;
                            return Err(self.err(tf(format!("Escape không hợp lệ \\{e}"))));
                        }
                    }
                }
                c if (c as u32) < 0x20 => {
                    self.i -= 1;
                    return Err(self.err(t("Ký tự điều khiển (xuống dòng, tab) trong chuỗi phải viết dạng escape")));
                }
                c => out.push(c),
            }
        }
    }
}

pub fn parse_json(src: &str) -> Result<J, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let mut p = Jp { s: &chars, i: 0 };
    let v = p.value(0)?;
    p.ws();
    if p.i < chars.len() {
        return Err(p.err(t("Thừa nội dung sau giá trị JSON")));
    }
    Ok(v)
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn write_json(v: &J, unit: &str, level: usize, out: &mut String) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => out.push_str(&json_str(s)),
        J::Arr(a) if a.is_empty() => out.push_str("[]"),
        J::Obj(m) if m.is_empty() => out.push_str("{}"),
        J::Arr(a) => {
            out.push('[');
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                }
                out.push('\n');
                push_indent(out, unit, level + 1);
                write_json(x, unit, level + 1, out);
            }
            out.push('\n');
            push_indent(out, unit, level);
            out.push(']');
        }
        J::Obj(m) => {
            out.push('{');
            for (k, (key, x)) in m.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                }
                out.push('\n');
                push_indent(out, unit, level + 1);
                out.push_str(&json_str(key));
                out.push_str(": ");
                write_json(x, unit, level + 1, out);
            }
            out.push('\n');
            push_indent(out, unit, level);
            out.push('}');
        }
    }
}

pub fn to_json(v: &J, indent: Indent) -> String {
    let mut out = String::new();
    write_json(v, indent.unit(), 0, &mut out);
    out.push('\n');
    out
}

// ==================== YAML ====================

struct YLine {
    no: usize,
    ind: usize,
    /// The line after its indentation, comments included.
    text: String,
}

struct Yp {
    ls: Vec<YLine>,
    i: usize,
    /// Char offset of each line in the source, for the cursor.
    starts: Vec<usize>,
    /// How many node() calls are open (see MAX_DEPTH).
    depth: usize,
}

fn insignificant(text: &str) -> bool {
    let tt = text.trim();
    tt.is_empty() || tt.starts_with('#')
}

/// The text without a trailing "# comment" (a # at the start or after whitespace, outside quotes).
fn strip_comment(s: &str) -> &str {
    let mut q: Option<char> = None;
    let mut prev = ' ';
    let mut it = s.char_indices().peekable();
    while let Some((k, c)) = it.next() {
        match q {
            Some('"') => {
                if c == '\\' {
                    it.next();
                } else if c == '"' {
                    q = None;
                }
            }
            Some(_) => {
                if c == '\'' {
                    if it.peek().map(|x| x.1) == Some('\'') {
                        it.next();
                    } else {
                        q = None;
                    }
                }
            }
            None => {
                if c == '#' && (k == 0 || prev.is_whitespace()) {
                    return &s[..k];
                }
                if (c == '"' || c == '\'') && (k == 0 || prev.is_whitespace() || "[{,:-".contains(prev)) {
                    q = Some(c);
                }
            }
        }
        prev = c;
    }
    s
}

fn is_dash(body: &str) -> bool {
    body == "-" || body.starts_with("- ")
}

/// The byte index of the ':' that ends a mapping key, if the text is a "key: value" entry.
fn map_colon(body: &str) -> Option<usize> {
    let b = body.as_bytes();
    let after_ok = |p: usize| p + 1 >= b.len() || b[p + 1] == b' ' || b[p + 1] == b'\t';
    if body.starts_with('"') || body.starts_with('\'') {
        let q = b[0];
        let mut k = 1;
        while k < b.len() {
            if q == b'"' && b[k] == b'\\' {
                k += 2;
                continue;
            }
            if b[k] == q {
                if q == b'\'' && b.get(k + 1) == Some(&b'\'') {
                    k += 2;
                    continue;
                }
                break;
            }
            k += 1;
        }
        let mut p = k + 1;
        while p < b.len() && b[p] == b' ' {
            p += 1;
        }
        return (p < b.len() && b[p] == b':' && after_ok(p)).then_some(p);
    }
    if body.starts_with('[') || body.starts_with('{') {
        return None;
    }
    (0..b.len()).find(|&p| b[p] == b':' && after_ok(p))
}

/// Plain YAML 1.2 numbers as JSON number text: "+1" → "1", ".5" → "0.5", "0x1F" → "31".
/// A leading zero ("007") stays a string.
fn yaml_num(s: &str) -> Option<String> {
    let (sign, body) = match s.as_bytes().first()? {
        b'-' => ("-", &s[1..]),
        b'+' => ("", &s[1..]),
        _ => ("", s),
    };
    if let Some(h) = body.strip_prefix("0x") {
        return u64::from_str_radix(h, 16).ok().map(|n| format!("{sign}{n}"));
    }
    if let Some(o) = body.strip_prefix("0o") {
        return u64::from_str_radix(o, 8).ok().map(|n| format!("{sign}{n}"));
    }
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int = &body[..i];
    let mut frac: Option<&str> = None;
    if i < b.len() && b[i] == b'.' {
        let a = i + 1;
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac = Some(&body[a..i]);
    }
    if int.is_empty() && frac.is_none_or(|f| f.is_empty()) {
        return None;
    }
    let mut exp = "";
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let a = i;
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let d = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == d {
            return None;
        }
        exp = &body[a..i];
    }
    if i != b.len() || (int.len() > 1 && int.starts_with('0')) {
        return None;
    }
    let int = if int.is_empty() { "0" } else { int };
    let frac = match frac {
        Some("") => ".0".to_string(),
        Some(f) => format!(".{f}"),
        None => String::new(),
    };
    Some(format!("{sign}{int}{frac}{exp}"))
}

fn plain_scalar(s: &str) -> J {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => J::Null,
        "true" | "True" | "TRUE" => J::Bool(true),
        "false" | "False" | "FALSE" => J::Bool(false),
        _ => yaml_num(s).map(J::Num).unwrap_or_else(|| J::Str(s.to_string())),
    }
}

/// A double-quoted scalar at the start of `s`: its value and the byte index after it.
fn yaml_dq(s: &str) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut it = s.char_indices().skip(1).peekable();
    while let Some((k, c)) = it.next() {
        match c {
            '"' => return Ok((out, k + 1)),
            '\\' => {
                let Some((_, e)) = it.next() else { break };
                let mut hex = |n: usize| -> Result<char, String> {
                    let h: String = (0..n).filter_map(|_| it.next().map(|x| x.1)).collect();
                    u32::from_str_radix(&h, 16).ok().filter(|_| h.len() == n).and_then(char::from_u32).ok_or_else(|| t("Mã escape hex không hợp lệ").to_string())
                };
                match e {
                    'n' => out.push('\n'),
                    't' | '\t' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    'a' => out.push('\u{7}'),
                    'b' => out.push('\u{8}'),
                    'e' => out.push('\u{1b}'),
                    'f' => out.push('\u{c}'),
                    'v' => out.push('\u{b}'),
                    '"' | '\\' | '/' | ' ' => out.push(e),
                    'N' => out.push('\u{85}'),
                    '_' => out.push('\u{a0}'),
                    'x' => out.push(hex(2)?),
                    'u' => {
                        // "😀": a UTF-16 surrogate pair is one character.
                        let hex4 = |it: &mut std::iter::Peekable<std::iter::Skip<std::str::CharIndices>>| -> Option<u32> {
                            let h: String = (0..4).filter_map(|_| it.next().map(|x| x.1)).collect();
                            // from_str_radix would take a "+": only four hex digits count.
                            (h.len() == 4 && h.chars().all(|c| c.is_ascii_hexdigit())).then(|| u32::from_str_radix(&h, 16).ok()).flatten()
                        };
                        let hi = hex4(&mut it).ok_or_else(|| t("Mã escape hex không hợp lệ").to_string())?;
                        let c = if (0xD800..0xDC00).contains(&hi) {
                            let mut look = it.clone();
                            let lo = (look.next().map(|x| x.1) == Some('\\') && look.next().map(|x| x.1) == Some('u')).then(|| hex4(&mut look)).flatten();
                            match lo {
                                Some(lo) if (0xDC00..0xE000).contains(&lo) => {
                                    it = look;
                                    char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))
                                }
                                _ => None,
                            }
                        } else {
                            char::from_u32(hi)
                        };
                        out.push(c.ok_or_else(|| t("Mã \\u không hợp lệ (nửa cặp surrogate)").to_string())?);
                    }
                    'U' => out.push(hex(8)?),
                    _ => return Err(tf(format!("Escape không hợp lệ \\{e}"))),
                }
            }
            c => out.push(c),
        }
    }
    Err(t("Chuỗi trong ngoặc kép chưa đóng (chuỗi nhiều dòng chưa hỗ trợ)").to_string())
}

fn yaml_sq(s: &str) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut it = s.char_indices().skip(1).peekable();
    while let Some((k, c)) = it.next() {
        if c == '\'' {
            if it.peek().map(|x| x.1) == Some('\'') {
                it.next();
                out.push('\'');
                continue;
            }
            return Ok((out, k + 1));
        }
        out.push(c);
    }
    Err(t("Chuỗi trong ngoặc đơn chưa đóng (chuỗi nhiều dòng chưa hỗ trợ)").to_string())
}

/// Why a value may not start with `c` here, if it may not.
fn yaml_unsupported(s: &str) -> Option<String> {
    let c = s.chars().next()?;
    Some(match c {
        '&' => t("Chưa hỗ trợ neo (anchor &)").to_string(),
        '*' => t("Chưa hỗ trợ tham chiếu (alias *)").to_string(),
        '!' => t("Chưa hỗ trợ thẻ kiểu (tag !)").to_string(),
        '%' | '@' | '`' => tf(format!("Ký tự '{c}' không được bắt đầu một giá trị")),
        '?' if s == "?" || s.starts_with("? ") => t("Chưa hỗ trợ khóa phức (?)").to_string(),
        '|' | '>' => t("Khối nhiều dòng (| hoặc >) chỉ dùng được sau 'khóa:' hoặc '- '").to_string(),
        _ => return None,
    })
}

impl Yp {
    fn err(&self, no: usize, col: usize, msg: impl Into<String>) -> FmtError {
        let index = self.starts.get(no.saturating_sub(1)).copied().unwrap_or(0) + col.saturating_sub(1);
        FmtError { line: no, col, index, msg: msg.into() }
    }

    fn skip(&mut self) {
        while self.i < self.ls.len() && insignificant(&self.ls[self.i].text) {
            self.i += 1;
        }
    }

    fn body(&self) -> String {
        strip_comment(&self.ls[self.i].text).trim_end().to_string()
    }

    /// A tab in the indentation of the current line (checked where a line is read as structure:
    /// inside a | or > block a tab is text).
    fn no_tab(&self) -> Result<(), FmtError> {
        let l = &self.ls[self.i];
        if l.text.starts_with('\t') {
            return Err(self.err(l.no, l.ind + 1, t("Thụt lề bằng tab — YAML chỉ cho phép dấu cách")));
        }
        Ok(())
    }

    /// Document markers, directives and tab indentation.
    fn prepare(&mut self) -> Result<(), FmtError> {
        let mut first = true;
        let mut k = 0;
        while k < self.ls.len() {
            let (no, ind) = (self.ls[k].no, self.ls[k].ind);
            let tt = self.ls[k].text.trim_end().to_string();
            if insignificant(&tt) {
                k += 1;
                continue;
            }
            if ind == 0 && tt.starts_with('%') {
                return Err(self.err(no, 1, t("Chưa hỗ trợ chỉ thị (%YAML, %TAG)")));
            }
            if ind == 0 && (tt == "---" || tt.starts_with("--- ")) {
                if !first {
                    return Err(self.err(no, 1, t("Chưa hỗ trợ nhiều tài liệu (---) trong một tệp")));
                }
                if tt != "---" && !insignificant(&tt[3..]) {
                    return Err(self.err(no, 5, t("Chưa hỗ trợ giá trị trên cùng dòng với ---")));
                }
                self.ls[k].text.clear();
                first = false;
                k += 1;
                continue;
            }
            if ind == 0 && tt == "..." {
                self.ls[k].text.clear();
                for j in k + 1..self.ls.len() {
                    if !insignificant(&self.ls[j].text) {
                        return Err(self.err(self.ls[j].no, 1, t("Chưa hỗ trợ nhiều tài liệu (---) trong một tệp")));
                    }
                }
                break;
            }
            first = false;
            k += 1;
        }
        Ok(())
    }

    fn node(&mut self, ind: usize) -> Result<J, FmtError> {
        if self.depth >= MAX_DEPTH {
            let l = &self.ls[self.i];
            return Err(self.err(l.no, l.ind + 1, t("Lồng quá sâu")));
        }
        self.depth += 1;
        let r = self.node_at(ind);
        self.depth -= 1;
        r
    }

    fn node_at(&mut self, ind: usize) -> Result<J, FmtError> {
        self.no_tab()?;
        let body = self.body();
        if is_dash(&body) {
            return self.seq(ind);
        }
        if map_colon(&body).is_some() {
            return self.map(ind);
        }
        let no = self.ls[self.i].no;
        if body.starts_with('|') || body.starts_with('>') {
            return self.block_scalar(&body, ind.saturating_sub(1), no, ind + 1);
        }
        let v = self.scalar(&body, no, ind + 1)?;
        self.i += 1;
        self.skip();
        if self.i < self.ls.len() && self.ls[self.i].ind > ind {
            let l = &self.ls[self.i];
            return Err(self.err(l.no, l.ind + 1, t("Giá trị nhiều dòng không có ngoặc chưa hỗ trợ — hãy đặt trong ngoặc kép hoặc dùng |")));
        }
        Ok(v)
    }

    fn seq(&mut self, ind: usize) -> Result<J, FmtError> {
        let mut items = Vec::new();
        loop {
            self.skip();
            if self.i >= self.ls.len() {
                break;
            }
            self.no_tab()?;
            let (no, lind) = (self.ls[self.i].no, self.ls[self.i].ind);
            if lind != ind {
                if lind > ind {
                    return Err(self.err(no, lind + 1, t("Thụt lề không đúng")));
                }
                break;
            }
            if !is_dash(&self.body()) {
                break;
            }
            let text = self.ls[self.i].text.clone();
            let rest_raw = &text[1..];
            let sp = rest_raw.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
            let rest: String = rest_raw.chars().skip(sp).collect();
            if strip_comment(&rest).trim().is_empty() {
                self.i += 1;
                self.skip();
                if self.i < self.ls.len() && self.ls[self.i].ind > ind {
                    let d = self.ls[self.i].ind;
                    items.push(self.node(d)?);
                } else {
                    items.push(J::Null);
                }
            } else {
                // "- key: v" or "- - x": the rest is a node at its own column.
                let d = ind + 1 + sp;
                self.ls[self.i].ind = d;
                self.ls[self.i].text = rest;
                items.push(self.node(d)?);
            }
        }
        Ok(J::Arr(items))
    }

    fn key(&self, raw: &str, no: usize, col: usize) -> Result<String, FmtError> {
        let raw = raw.trim();
        if raw.starts_with('"') || raw.starts_with('\'') {
            let r = if raw.starts_with('"') { yaml_dq(raw) } else { yaml_sq(raw) };
            let (k, end) = r.map_err(|m| self.err(no, col, m))?;
            if !raw[end..].trim().is_empty() {
                return Err(self.err(no, col + end, t("Thừa ký tự sau khóa trong ngoặc")));
            }
            return Ok(k);
        }
        if raw.starts_with('[') || raw.starts_with('{') {
            return Err(self.err(no, col, t("Chưa hỗ trợ khóa là danh sách / đối tượng")));
        }
        if let Some(m) = yaml_unsupported(raw) {
            return Err(self.err(no, col, m));
        }
        if raw.is_empty() {
            return Err(self.err(no, col, t("Thiếu tên khóa trước ':'")));
        }
        Ok(raw.to_string())
    }

    fn map(&mut self, ind: usize) -> Result<J, FmtError> {
        let mut m: Vec<(String, J)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        loop {
            self.skip();
            if self.i >= self.ls.len() {
                break;
            }
            self.no_tab()?;
            let (no, lind) = (self.ls[self.i].no, self.ls[self.i].ind);
            if lind != ind {
                if lind > ind {
                    return Err(self.err(no, lind + 1, t("Thụt lề không đúng")));
                }
                break;
            }
            let body = self.body();
            if is_dash(&body) {
                break;
            }
            let Some(c) = map_colon(&body) else {
                return Err(self.err(no, ind + 1, t("Thiếu dấu ':' sau khóa (hoặc thụt lề không đúng)")));
            };
            let key = self.key(&body[..c], no, ind + 1)?;
            if !seen.insert(key.clone()) {
                return Err(self.err(no, ind + 1, tf(format!("Khóa trùng: {key}"))));
            }
            let after = &body[c + 1..];
            let rest = after.trim();
            let vcol = ind + 1 + body[..c + 1].chars().count() + after.chars().take_while(|x| x.is_whitespace()).count();
            let v = if rest.is_empty() {
                self.i += 1;
                self.skip();
                if self.i < self.ls.len() && self.ls[self.i].ind > ind {
                    let d = self.ls[self.i].ind;
                    self.node(d)?
                } else if self.i < self.ls.len() && self.ls[self.i].ind == ind && is_dash(&self.body()) {
                    // A list may sit at its key's indentation.
                    self.seq(ind)?
                } else {
                    J::Null
                }
            } else if rest.starts_with('|') || rest.starts_with('>') {
                let rest = rest.to_string();
                self.block_scalar(&rest, ind, no, vcol)?
            } else {
                let v = self.scalar(rest, no, vcol)?;
                self.i += 1;
                self.skip();
                if self.i < self.ls.len() && self.ls[self.i].ind > ind {
                    let l = &self.ls[self.i];
                    return Err(self.err(l.no, l.ind + 1, t("Giá trị nhiều dòng không có ngoặc chưa hỗ trợ — hãy đặt trong ngoặc kép hoặc dùng |")));
                }
                v
            };
            m.push((key, v));
        }
        Ok(J::Obj(m))
    }

    fn scalar(&self, text: &str, no: usize, col: usize) -> Result<J, FmtError> {
        let text = text.trim();
        let check_tail = |end: usize| -> Result<(), FmtError> {
            if text[end..].trim().is_empty() {
                Ok(())
            } else {
                Err(self.err(no, col + text[..end].chars().count(), t("Thừa ký tự sau giá trị")))
            }
        };
        if text.starts_with('"') {
            let (s, end) = yaml_dq(text).map_err(|m| self.err(no, col, m))?;
            check_tail(end)?;
            return Ok(J::Str(s));
        }
        if text.starts_with('\'') {
            let (s, end) = yaml_sq(text).map_err(|m| self.err(no, col, m))?;
            check_tail(end)?;
            return Ok(J::Str(s));
        }
        if text.starts_with('[') || text.starts_with('{') {
            let chars: Vec<char> = text.chars().collect();
            let mut k = 0;
            let v = self.flow(&chars, &mut k, no, col, 0)?;
            while k < chars.len() && chars[k] == ' ' {
                k += 1;
            }
            if k < chars.len() {
                return Err(self.err(no, col + k, t("Thừa ký tự sau giá trị")));
            }
            return Ok(v);
        }
        if let Some(m) = yaml_unsupported(text) {
            return Err(self.err(no, col, m));
        }
        Ok(plain_scalar(text))
    }

    /// A flow collection or scalar ([a, b], {k: v}) on one line.
    fn flow(&self, s: &[char], k: &mut usize, no: usize, col: usize, depth: usize) -> Result<J, FmtError> {
        let skip = |k: &mut usize| {
            while *k < s.len() && s[*k] == ' ' {
                *k += 1;
            }
        };
        if depth > 200 {
            return Err(self.err(no, col + *k, t("Lồng quá sâu")));
        }
        skip(k);
        let unclosed = |k: usize, c: char| self.err(no, col + k, tf(format!("Thiếu '{c}' (khối [ ] hoặc ngoặc nhọn trải nhiều dòng chưa hỗ trợ)")));
        match s.get(*k) {
            Some('[') => {
                *k += 1;
                let mut a = Vec::new();
                loop {
                    skip(k);
                    match s.get(*k) {
                        None => return Err(unclosed(*k, ']')),
                        Some(']') => {
                            *k += 1;
                            return Ok(J::Arr(a));
                        }
                        _ => {}
                    }
                    a.push(self.flow(s, k, no, col, depth + 1)?);
                    skip(k);
                    match s.get(*k) {
                        Some(',') => *k += 1,
                        Some(']') => {
                            *k += 1;
                            return Ok(J::Arr(a));
                        }
                        None => return Err(unclosed(*k, ']')),
                        _ => return Err(self.err(no, col + *k, t("Cần ',' hoặc ']'"))),
                    }
                }
            }
            Some('{') => {
                *k += 1;
                let mut m: Vec<(String, J)> = Vec::new();
                loop {
                    skip(k);
                    match s.get(*k) {
                        None => return Err(unclosed(*k, '}')),
                        Some('}') => {
                            *k += 1;
                            return Ok(J::Obj(m));
                        }
                        _ => {}
                    }
                    let kcol = *k;
                    let key = match self.flow_scalar(s, k, no, col, true)? {
                        J::Str(x) => x,
                        J::Null => String::new(),
                        J::Bool(b) => b.to_string(),
                        J::Num(n) => n,
                        _ => unreachable!(),
                    };
                    skip(k);
                    let v = if s.get(*k) == Some(&':') {
                        *k += 1;
                        skip(k);
                        if matches!(s.get(*k), Some(',') | Some('}')) { J::Null } else { self.flow(s, k, no, col, depth + 1)? }
                    } else {
                        J::Null
                    };
                    if m.iter().any(|(x, _)| *x == key) {
                        return Err(self.err(no, col + kcol, tf(format!("Khóa trùng: {key}"))));
                    }
                    m.push((key, v));
                    skip(k);
                    match s.get(*k) {
                        Some(',') => *k += 1,
                        Some('}') => {
                            *k += 1;
                            return Ok(J::Obj(m));
                        }
                        None => return Err(unclosed(*k, '}')),
                        _ => return Err(self.err(no, col + *k, t("Cần ',' hoặc '}'"))),
                    }
                }
            }
            _ => self.flow_scalar(s, k, no, col, false),
        }
    }

    fn flow_scalar(&self, s: &[char], k: &mut usize, no: usize, col: usize, key: bool) -> Result<J, FmtError> {
        let rest: String = s[*k..].iter().collect();
        if rest.starts_with('"') || rest.starts_with('\'') {
            let (v, end) = if rest.starts_with('"') { yaml_dq(&rest) } else { yaml_sq(&rest) }.map_err(|m| self.err(no, col + *k, m))?;
            *k += rest[..end].chars().count();
            return Ok(J::Str(v));
        }
        let a = *k;
        while *k < s.len() {
            let c = s[*k];
            if c == ',' || c == ']' || c == '}' || (c == ':' && (key || s.get(*k + 1).is_none_or(|x| *x == ' ' || *x == ',' || *x == '}' || *x == ']'))) {
                break;
            }
            *k += 1;
        }
        let text: String = s[a..*k].iter().collect::<String>().trim().to_string();
        if text.starts_with('[') || text.starts_with('{') {
            return Err(self.err(no, col + a, t("Chưa hỗ trợ khóa là danh sách / đối tượng")));
        }
        if let Some(m) = yaml_unsupported(&text) {
            return Err(self.err(no, col + a, m));
        }
        Ok(if key { J::Str(text) } else { plain_scalar(&text) })
    }

    /// A literal (|) or folded (>) block: the lines indented deeper than `parent`.
    fn block_scalar(&mut self, header: &str, parent: usize, no: usize, col: usize) -> Result<J, FmtError> {
        let style = header.chars().next().unwrap();
        let mut keep = false;
        let mut strip = false;
        for c in header[1..].trim().chars() {
            match c {
                '-' => strip = true,
                '+' => keep = true,
                '0'..='9' => return Err(self.err(no, col, t("Chưa hỗ trợ chỉ số thụt lề trong khối | >"))),
                _ => return Err(self.err(no, col, t("Tiêu đề khối | > không hợp lệ"))),
            }
        }
        self.i += 1;
        let mut lines: Vec<String> = Vec::new();
        let mut cind: Option<usize> = None;
        while self.i < self.ls.len() {
            let l = &self.ls[self.i];
            if l.text.trim().is_empty() {
                lines.push(String::new());
                self.i += 1;
                continue;
            }
            if l.ind <= parent {
                break;
            }
            let ci = *cind.get_or_insert(l.ind);
            if l.ind < ci {
                return Err(self.err(l.no, l.ind + 1, t("Dòng trong khối nhiều dòng thụt lề ít hơn dòng đầu")));
            }
            lines.push(format!("{}{}", " ".repeat(l.ind - ci), l.text));
            self.i += 1;
        }
        let trailing = lines.iter().rev().take_while(|l| l.is_empty()).count();
        let body = &lines[..lines.len() - trailing];
        let mut s = if style == '|' {
            body.join("\n")
        } else {
            let mut o = String::new();
            let mut sep = false;
            for l in body {
                if l.is_empty() {
                    o.push('\n');
                    sep = false;
                } else {
                    if sep {
                        o.push(' ');
                    }
                    o.push_str(l);
                    sep = true;
                }
            }
            o
        };
        if !body.is_empty() && !strip {
            s.push('\n');
        }
        if keep {
            for _ in 0..trailing {
                s.push('\n');
            }
        }
        Ok(J::Str(s))
    }
}

/// Parses the YAML subset: block maps and lists, flow [ ] / { } on one line, plain / quoted
/// scalars, | and > blocks, comments. Anchors, aliases, tags, several documents, complex keys
/// and multi-line plain scalars are reported as not supported.
pub fn parse_yaml(src: &str) -> Result<J, FmtError> {
    let (ls, starts) = yaml_lines(src);
    Yp { ls, i: 0, starts, depth: 0 }.document()
}

/// The lines of a YAML text and the char offset each starts at.
fn yaml_lines(src: &str) -> (Vec<YLine>, Vec<usize>) {
    // The error index counts in the text as given, BOM included.
    let bom = src.chars().take_while(|&c| c == '\u{feff}').count();
    let src = src.trim_start_matches('\u{feff}');
    let mut starts = Vec::new();
    let mut ls = Vec::new();
    let mut off = bom;
    for (k, raw) in src.split('\n').enumerate() {
        starts.push(off);
        off += raw.chars().count() + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let ind = raw.chars().take_while(|&c| c == ' ').count();
        ls.push(YLine { no: k + 1, ind, text: raw[ind..].to_string() });
    }
    (ls, starts)
}

impl Yp {
    /// Reads the lines as one document.
    fn document(mut self) -> Result<J, FmtError> {
        self.prepare()?;
        self.skip();
        if self.i >= self.ls.len() {
            return Ok(J::Null);
        }
        let ind = self.ls[self.i].ind;
        let v = self.node(ind)?;
        self.skip();
        if self.i < self.ls.len() {
            self.no_tab()?;
            let l = &self.ls[self.i];
            return Err(self.err(l.no, l.ind + 1, t("Thụt lề không đúng")));
        }
        Ok(v)
    }
}

/// Like `parse_yaml`, but a stream of several documents ("---" between them, as in Kubernetes
/// manifests) becomes a JSON list with one item per document. One document reads as itself.
pub fn parse_yaml_stream(src: &str) -> Result<J, FmtError> {
    let (ls, starts) = yaml_lines(src);
    // Split at "---" and "..." in column 1; the marker lines stay with their document, where
    // `prepare` clears them (and reports "--- value" as before).
    let mut docs: Vec<(bool, Vec<YLine>)> = vec![(false, Vec::new())];
    for l in ls {
        let tt = l.text.trim_end();
        let start = l.ind == 0 && (tt == "---" || tt.starts_with("--- ") || tt.starts_with("---\t"));
        let end = l.ind == 0 && tt == "...";
        if start {
            docs.push((true, vec![l]));
        } else if end {
            docs.last_mut().unwrap().1.push(l);
            docs.push((false, Vec::new()));
        } else {
            docs.last_mut().unwrap().1.push(l);
        }
    }
    // A document is there when a "---" opened it or it has content.
    docs.retain(|(explicit, ls)| *explicit || ls.iter().any(|l| !insignificant(&l.text) && !(l.ind == 0 && l.text.trim_end() == "...")));
    if docs.len() <= 1 {
        let ls = docs.pop().map(|d| d.1).unwrap_or_default();
        return Yp { ls, i: 0, starts, depth: 0 }.document();
    }
    docs.into_iter().map(|(_, ls)| Yp { ls, i: 0, starts: starts.clone(), depth: 0 }.document()).collect::<Result<Vec<_>, _>>().map(J::Arr)
}

fn yaml_needs_quote(s: &str) -> bool {
    let first = match s.chars().next() {
        None => return true,
        Some(c) => c,
    };
    s.trim() != s
        || matches!(s.to_lowercase().as_str(), "null" | "~" | "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n")
        || first.is_ascii_digit()
        || yaml_num(s).is_some()
        || "-?:,[]{}#&*!|>'\"%@`.+".contains(first)
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
        || s.chars().any(|c| c.is_control())
}

fn yaml_scalar(v: &J, ind: usize, step: usize, out: &mut String) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => {
            // Multi-line text as a literal block when it reads back the same.
            let body = s.strip_suffix('\n').unwrap_or(s);
            let block = s.contains('\n')
                && !body.ends_with('\n')
                && !s.starts_with([' ', '\n'])
                && !s.chars().any(|c| c.is_control() && c != '\n')
                && body.split('\n').all(|l| l.is_empty() || !l.trim().is_empty());
            if block {
                out.push_str(if s.ends_with('\n') { "|" } else { "|-" });
                for l in body.split('\n') {
                    out.push('\n');
                    if !l.is_empty() {
                        out.push_str(&" ".repeat(ind + step));
                        out.push_str(l);
                    }
                }
            } else if yaml_needs_quote(s) {
                out.push_str(&json_str(s));
            } else {
                out.push_str(s);
            }
        }
        J::Arr(_) => out.push_str("[]"),
        J::Obj(_) => out.push_str("{}"),
    }
}

fn is_block(v: &J) -> bool {
    matches!(v, J::Arr(a) if !a.is_empty()) || matches!(v, J::Obj(m) if !m.is_empty())
}

/// Writes a node whose first line starts at the current position (already at column `ind`).
fn yaml_node(v: &J, ind: usize, step: usize, out: &mut String) {
    match v {
        J::Obj(m) if !m.is_empty() => {
            for (k, (key, x)) in m.iter().enumerate() {
                if k > 0 {
                    out.push('\n');
                    out.push_str(&" ".repeat(ind));
                }
                out.push_str(&if yaml_needs_quote(key) || key.contains('\n') { json_str(key) } else { key.clone() });
                out.push(':');
                if is_block(x) {
                    out.push('\n');
                    out.push_str(&" ".repeat(ind + step));
                    yaml_node(x, ind + step, step, out);
                } else {
                    out.push(' ');
                    yaml_scalar(x, ind, step, out);
                }
            }
        }
        J::Arr(a) if !a.is_empty() => {
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    out.push('\n');
                    out.push_str(&" ".repeat(ind));
                }
                out.push_str("- ");
                if is_block(x) {
                    yaml_node(x, ind + 2, step, out);
                } else {
                    yaml_scalar(x, ind, step, out);
                }
            }
        }
        _ => yaml_scalar(v, ind, step, out),
    }
}

pub fn to_yaml(v: &J) -> String {
    to_yaml_with(v, 2)
}

/// YAML with nested maps (and | blocks) `step` spaces deeper. List items under a "- " always
/// line up two columns in, after the dash.
pub fn to_yaml_with(v: &J, step: usize) -> String {
    let mut out = String::new();
    yaml_node(v, 0, step.max(1), &mut out);
    out.push('\n');
    out
}

/// YAML for a value; with `docs`, a top-level list is written as a stream of documents, one per
/// item, with "---" between them (what `parse_yaml_stream` reads back).
pub fn to_yaml_docs(v: &J, step: usize, docs: bool) -> String {
    match v {
        J::Arr(a) if docs && !a.is_empty() => a.iter().map(|x| to_yaml_with(x, step)).collect::<Vec<_>>().join("---\n"),
        _ => to_yaml_with(v, step),
    }
}

/// The YAML indentation for an indent option: YAML has no tabs, so a tab means 2.
fn yaml_step(indent: Indent) -> usize {
    if indent == Indent::Four { 4 } else { 2 }
}

pub fn yaml_to_json(src: &str, indent: Indent) -> Result<String, FmtError> {
    Ok(to_json(&parse_yaml(src)?, indent))
}

pub fn json_to_yaml(src: &str) -> Result<String, FmtError> {
    Ok(to_yaml(&parse_json(src)?))
}

/// Every object's keys in order (by Unicode code point), at every depth. Lists keep their order.
pub fn sort_keys(v: &mut J) {
    match v {
        J::Obj(m) => {
            m.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, x) in m.iter_mut() {
                sort_keys(x);
            }
        }
        J::Arr(a) => a.iter_mut().for_each(sort_keys),
        _ => {}
    }
}

// ==================== query string / form data ====================

fn pct_decode(all: &[char], a: usize, b: usize) -> Result<String, FmtError> {
    let mut bytes = Vec::new();
    let mut k = a;
    while k < b {
        let c = all[k];
        if c == '%' {
            let ok = k + 2 < b + 1 && all.get(k + 1).is_some_and(|x| x.is_ascii_hexdigit()) && all.get(k + 2).is_some_and(|x| x.is_ascii_hexdigit()) && k + 2 < b;
            if !ok {
                return Err(FmtError::at(all, k, t("Mã %XX không hợp lệ")));
            }
            bytes.push(u8::from_str_radix(&s_of(all, k + 1, k + 3), 16).unwrap());
            k += 3;
        } else if c == '+' {
            bytes.push(b' ');
            k += 1;
        } else {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            k += 1;
        }
    }
    String::from_utf8(bytes).map_err(|_| FmtError::at(all, a, t("Sau khi giải mã không phải UTF-8 hợp lệ")))
}

/// "a[b][]" → ["a", "b", ""]; a key with broken brackets stays whole.
fn key_path(k: &str) -> Vec<String> {
    if let Some(b) = k.find('[') {
        if b > 0 && k.ends_with(']') {
            let mut segs = vec![k[..b].to_string()];
            let mut rest = &k[b..];
            while let Some(r) = rest.strip_prefix('[') {
                let Some(e) = r.find(']') else { return vec![k.to_string()] };
                if r[..e].contains('[') {
                    return vec![k.to_string()];
                }
                segs.push(r[..e].to_string());
                rest = &r[e + 1..];
            }
            if rest.is_empty() {
                return segs;
            }
        }
    }
    vec![k.to_string()]
}

fn qs_insert(node: &mut J, path: &[String], val: J) {
    let (seg, rest) = (&path[0], &path[1..]);
    let index = seg.is_empty() || (seg.len() < 7 && seg.chars().all(|c| c.is_ascii_digit()) && matches!(node, J::Arr(_) | J::Null));
    if index {
        if matches!(node, J::Null) {
            *node = J::Arr(Vec::new());
        }
        if let J::Arr(items) = node {
            let idx = if seg.is_empty() { None } else { seg.parse::<usize>().ok() };
            if rest.is_empty() {
                match idx {
                    Some(n) if n < items.len() => items[n] = val,
                    _ => items.push(val),
                }
            } else {
                let target = match idx {
                    Some(n) if n < items.len() => n,
                    Some(_) => {
                        items.push(J::Null);
                        items.len() - 1
                    }
                    None => {
                        // a[][x]=1&a[][y]=2 fill one object until a key repeats.
                        let reuse = matches!(items.last(), Some(J::Obj(m)) if !m.iter().any(|(k, _)| *k == rest[0]));
                        if !reuse {
                            items.push(J::Null);
                        }
                        items.len() - 1
                    }
                };
                qs_insert(&mut items[target], rest, val);
            }
            return;
        }
    }
    match node {
        J::Obj(_) => {}
        J::Arr(items) => {
            let m = std::mem::take(items).into_iter().enumerate().map(|(k, v)| (k.to_string(), v)).collect();
            *node = J::Obj(m);
        }
        _ => *node = J::Obj(Vec::new()),
    }
    let J::Obj(m) = node else { unreachable!() };
    let pos = m.iter().position(|(k, _)| k == seg);
    if rest.is_empty() {
        match pos {
            None => m.push((seg.clone(), val)),
            Some(p) => {
                // A repeated key becomes a list.
                let slot = &mut m[p].1;
                match slot {
                    J::Arr(a) => a.push(val),
                    _ => {
                        let old = std::mem::replace(slot, J::Null);
                        *slot = J::Arr(vec![old, val]);
                    }
                }
            }
        }
    } else {
        let p = match pos {
            Some(p) => p,
            None => {
                m.push((seg.clone(), J::Null));
                m.len() - 1
            }
        };
        qs_insert(&mut m[p].1, rest, val);
    }
}

fn multipart_parse(src: &str) -> Result<J, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let lines: Vec<&str> = src.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut starts = Vec::new();
    let mut off = 0;
    for l in src.split('\n') {
        starts.push(off);
        off += l.chars().count() + 1;
    }
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0);
    let boundary = lines[first].trim().to_string();
    let end = format!("{boundary}--");
    let mut root = J::Obj(Vec::new());
    let mut k = first + 1;
    while k < lines.len() {
        let part_line = k;
        let mut name: Option<String> = None;
        let mut file: Option<String> = None;
        while k < lines.len() && !lines[k].is_empty() {
            let h = lines[k];
            if h.to_lowercase().starts_with("content-disposition:") {
                for p in h.split(';').skip(1) {
                    let p = p.trim();
                    let unq = |v: &str| v.trim().trim_matches('"').to_string();
                    if let Some(v) = p.strip_prefix("name=") {
                        name = Some(unq(v));
                    } else if let Some(v) = p.strip_prefix("filename=") {
                        file = Some(unq(v));
                    }
                }
            }
            k += 1;
        }
        k += 1;
        let mut body = Vec::new();
        while k < lines.len() && lines[k].trim() != boundary && lines[k].trim() != end {
            body.push(lines[k]);
            k += 1;
        }
        let Some(name) = name else {
            return Err(FmtError::at(&chars, starts[part_line], t("Phần dữ liệu thiếu Content-Disposition: name")));
        };
        let v = match file {
            Some(f) => J::Str(format!("@{f}")),
            None => J::Str(body.join("\n")),
        };
        let path = key_path(&name);
        if path.len() > MAX_DEPTH {
            return Err(FmtError::at(&chars, starts[part_line], t("Lồng quá sâu")));
        }
        qs_insert(&mut root, &path, v);
        if k < lines.len() && lines[k].trim() == end {
            break;
        }
        k += 1;
    }
    Ok(root)
}

/// A query string (also a whole URL, or one parameter per line) or a multipart/form-data body
/// as JSON. a[b]=1 nests, a[]=1 and repeated keys make lists; values stay strings.
pub fn qs_to_json(src: &str, indent: Indent) -> Result<String, FmtError> {
    qs_parse(src).map(|v| to_json(&v, indent))
}

/// The query string, URL or form data body as a JSON value (see `qs_to_json`).
pub fn qs_parse(src: &str) -> Result<J, FmtError> {
    let trimmed = src.trim();
    if trimmed.starts_with("--") && trimmed.to_lowercase().contains("content-disposition") {
        return multipart_parse(src);
    }
    let chars: Vec<char> = src.chars().collect();
    let lead = src.chars().take_while(|c| c.is_whitespace()).count();
    let mut start = lead;
    let mut end = chars.len();
    if trimmed.starts_with('?') {
        start = lead + 1;
    } else if trimmed.contains("://") || trimmed.starts_with('/') {
        start = match (lead..chars.len()).find(|&k| chars[k] == '?') {
            Some(q) => q + 1,
            None => chars.len(),
        };
    }
    if let Some(h) = (start..chars.len()).find(|&k| chars[k] == '#') {
        end = h;
    }
    let mut root = J::Obj(Vec::new());
    let mut a = start;
    while a < end {
        let mut b = a;
        while b < end && chars[b] != '&' && chars[b] != '\n' && chars[b] != '\r' {
            b += 1;
        }
        let (mut x, mut y) = (a, b);
        while x < y && chars[x].is_whitespace() {
            x += 1;
        }
        while y > x && chars[y - 1].is_whitespace() {
            y -= 1;
        }
        if x < y {
            let eq = (x..y).find(|&k| chars[k] == '=');
            let key = pct_decode(&chars, x, eq.unwrap_or(y))?;
            let val = match eq {
                Some(e) => pct_decode(&chars, e + 1, y)?,
                None => String::new(),
            };
            if key.is_empty() {
                return Err(FmtError::at(&chars, x, t("Thiếu tên tham số trước '='")));
            }
            let path = key_path(&key);
            if path.len() > MAX_DEPTH {
                return Err(FmtError::at(&chars, x, t("Lồng quá sâu")));
            }
            qs_insert(&mut root, &path, J::Str(val));
        }
        a = b + 1;
    }
    Ok(root)
}

fn pct_encode(s: &str, key: bool, plus: bool) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => o.push(b as char),
            b'[' | b']' if key => o.push(b as char),
            b' ' if plus => o.push('+'),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

fn qs_flatten(prefix: &str, v: &J, out: &mut Vec<(String, String)>) {
    match v {
        J::Obj(m) => {
            for (k, x) in m {
                qs_flatten(&format!("{prefix}[{k}]"), x, out);
            }
        }
        J::Arr(a) => {
            for (k, x) in a.iter().enumerate() {
                if is_block(x) {
                    qs_flatten(&format!("{prefix}[{k}]"), x, out);
                } else if !matches!(x, J::Arr(_) | J::Obj(_)) {
                    qs_flatten(&format!("{prefix}[]"), x, out);
                }
            }
        }
        J::Null => out.push((prefix.to_string(), String::new())),
        J::Bool(b) => out.push((prefix.to_string(), b.to_string())),
        J::Num(n) => out.push((prefix.to_string(), n.clone())),
        J::Str(s) => out.push((prefix.to_string(), s.clone())),
    }
}

/// A JSON object as a query string: nested objects as a[b]=, lists as a[]=.
pub fn json_to_qs(src: &str, plus: bool) -> Result<String, FmtError> {
    qs_from_json(parse_json(src)?, src, plus)
}

/// `json_to_qs` of a parsed value; `src` places the error when it is not an object.
fn qs_from_json(v: J, src: &str, plus: bool) -> Result<String, FmtError> {
    let J::Obj(m) = v else {
        let chars: Vec<char> = src.chars().collect();
        let first = chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
        return Err(FmtError::at(&chars, first, t("JSON phải là một đối tượng { … } để thành query string")));
    };
    let mut pairs = Vec::new();
    for (k, x) in &m {
        // Top-level keys are written as they are: brackets in them would read back as nesting.
        let mut list = Vec::new();
        qs_flatten("", x, &mut list);
        for (p, val) in list {
            pairs.push((format!("{k}{p}"), val));
        }
    }
    let mut out = pairs.iter().map(|(k, v)| format!("{}={}", pct_encode(k, true, plus), pct_encode(v, false, plus))).collect::<Vec<_>>().join("&");
    out.push('\n');
    Ok(out)
}

// ==================== minify (SQL, JSON) ====================

fn write_json_min(v: &J, out: &mut String) {
    match v {
        J::Arr(a) => {
            out.push('[');
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                }
                write_json_min(x, out);
            }
            out.push(']');
        }
        J::Obj(m) => {
            out.push('{');
            for (k, (key, x)) in m.iter().enumerate() {
                if k > 0 {
                    out.push(',');
                }
                out.push_str(&json_str(key));
                out.push(':');
                write_json_min(x, out);
            }
            out.push('}');
        }
        other => write_json(other, "", 0, out),
    }
}

/// JSON on one line, without any spaces outside strings.
pub fn to_json_min(v: &J) -> String {
    let mut out = String::new();
    write_json_min(v, &mut out);
    out.push('\n');
    out
}

/// SQL on one line: comments dropped (except MySQL /*! */ and optimizer /*+ */ hints), one space
/// between words, none around brackets, commas, dots and `::`. Keywords follow the case option.
pub fn sql_minify(src: &str, o: &SqlOpts) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let toks = sql_tokens(&chars, o.dialect)?;
    let mut out = String::new();
    let mut prev: Option<&Tk> = None;
    let cast = |k: &Tk| matches!(k, Tk::Op(s) if s == "::");
    for (i, tk) in toks.iter().enumerate() {
        // SQL Server's GO is a batch separator read by the client: it must stay alone on its line.
        if let Tk::Word(w) = &tk.k {
            if o.dialect == Dialect::SqlServer && tk.own_line && w.eq_ignore_ascii_case("go") {
                let shown = match o.case {
                    KwCase::Upper => w.to_uppercase(),
                    KwCase::Lower => w.to_lowercase(),
                    KwCase::Keep => w.clone(),
                };
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&shown);
                out.push('\n');
                prev = None;
                continue;
            }
        }
        let text = match &tk.k {
            Tk::LineCom(_) => continue,
            Tk::BlockCom(c) if !(c.starts_with("/*!") || c.starts_with("/*+")) => continue,
            Tk::BlockCom(c) => c.clone(),
            Tk::Word(w) => {
                let kw = !matches!(prev, Some(Tk::Dot)) && !matches!(toks.get(i + 1).map(|t| &t.k), Some(Tk::Dot)) && is_kw(&w.to_lowercase());
                match (kw, o.case) {
                    (true, KwCase::Upper) => w.to_uppercase(),
                    (true, KwCase::Lower) => w.to_lowercase(),
                    _ => w.clone(),
                }
            }
            Tk::Lit(s) | Tk::Num(s) | Tk::Param(s) | Tk::Op(s) => s.clone(),
            Tk::Open => "(".into(),
            Tk::Close => ")".into(),
            Tk::Comma => ",".into(),
            Tk::Semi => ";".into(),
            Tk::Dot => ".".into(),
        };
        if let Some(p) = prev {
            let tight = matches!(p, Tk::Open | Tk::Dot | Tk::Comma | Tk::Semi)
                || matches!(tk.k, Tk::Close | Tk::Comma | Tk::Semi | Tk::Dot)
                || (matches!(tk.k, Tk::Open) && matches!(p, Tk::Word(_) | Tk::Lit(_)))
                || cast(p)
                || cast(&tk.k)
                // Array brackets: a[1], ARRAY['x'].
                || matches!(p, Tk::Op(s) if s == "[")
                || matches!(&tk.k, Tk::Op(s) if s == "]")
                || (matches!(&tk.k, Tk::Op(s) if s == "[") && (matches!(p, Tk::Word(_) | Tk::Close | Tk::Lit(_) | Tk::Param(_)) || matches!(p, Tk::Op(s) if s == "]")));
            if !tight {
                out.push(' ');
            }
        }
        out.push_str(&text);
        prev = Some(&tk.k);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

// ==================== TOML ====================

/// Finds (or makes) the table at `path` under `m`; an array of tables means its last table.
/// On failure: the key that is not a table.
fn toml_table<'a>(m: &'a mut Vec<(String, J)>, path: &[String]) -> Result<&'a mut Vec<(String, J)>, String> {
    let mut cur = m;
    for k in path {
        let idx = match cur.iter().position(|(x, _)| x == k) {
            Some(i) => i,
            None => {
                cur.push((k.clone(), J::Obj(Vec::new())));
                cur.len() - 1
            }
        };
        cur = match &mut cur[idx].1 {
            J::Obj(o) => o,
            J::Arr(a) => match a.last_mut() {
                Some(J::Obj(o)) => o,
                _ => return Err(k.clone()),
            },
            _ => return Err(k.clone()),
        };
    }
    Ok(cur)
}

struct Tp<'a> {
    s: &'a [char],
    i: usize,
}

impl Tp<'_> {
    fn err(&self, at: usize, msg: impl Into<String>) -> FmtError {
        FmtError::at(self.s, at, msg)
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    /// Spaces and tabs.
    fn ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.i += 1;
        }
    }

    /// Whitespace, line breaks and comments (between lines, inside arrays).
    fn blank(&mut self) {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\n' | '\r' | '\u{feff}') => self.i += 1,
                Some('#') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                }
                _ => return,
            }
        }
    }

    /// After a key / value pair or a header: an optional comment, then the end of the line.
    fn end_line(&mut self) -> Result<(), FmtError> {
        self.ws();
        if self.peek() == Some('#') {
            while self.peek().is_some_and(|c| c != '\n') {
                self.i += 1;
            }
        }
        if self.peek() == Some('\r') && self.s.get(self.i + 1) == Some(&'\n') {
            self.i += 1;
        }
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.i += 1;
                Ok(())
            }
            Some(_) => Err(self.err(self.i, t("Cần xuống dòng sau giá trị"))),
        }
    }

    fn simple_key(&mut self) -> Result<String, FmtError> {
        match self.peek() {
            Some('"') => self.string(false, true),
            Some('\'') => self.string(false, false),
            _ => {
                let st = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                    self.i += 1;
                }
                if self.i == st {
                    return Err(self.err(st, t("Cần tên khóa")));
                }
                Ok(s_of(self.s, st, self.i))
            }
        }
    }

    /// A dotted key: a.b."c d".
    fn key(&mut self) -> Result<Vec<String>, FmtError> {
        let mut path = Vec::new();
        loop {
            self.ws();
            path.push(self.simple_key()?);
            self.ws();
            if self.peek() == Some('.') {
                self.i += 1;
                continue;
            }
            return Ok(path);
        }
    }

    fn hex(&mut self, n: usize, st: usize) -> Result<char, FmtError> {
        let h = s_of(self.s, self.i, self.i + n);
        if h.chars().count() != n || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(self.err(st, tf(format!("Mã escape cần {n} chữ số hex"))));
        }
        self.i += n;
        char::from_u32(u32::from_str_radix(&h, 16).unwrap_or(0xfffd)).ok_or_else(|| self.err(st, t("Mã Unicode không hợp lệ")))
    }

    /// A string at `i` (on its opening quote): basic ("…", escapes) or literal ('…').
    fn string(&mut self, multi_ok: bool, basic: bool) -> Result<String, FmtError> {
        let q = if basic { '"' } else { '\'' };
        let st = self.i;
        let triple: String = [q, q, q].iter().collect();
        let multi = multi_ok && starts_at(self.s, self.i, &triple);
        self.i += if multi { 3 } else { 1 };
        if multi {
            // A line break right after the opening quotes is not part of the string.
            if self.peek() == Some('\r') && self.s.get(self.i + 1) == Some(&'\n') {
                self.i += 2;
            } else if self.peek() == Some('\n') {
                self.i += 1;
            }
        }
        let open_err = || if basic { t("Chuỗi chưa đóng dấu \"") } else { t("Chuỗi chưa đóng dấu '") };
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else { return Err(self.err(st, open_err())) };
            if c == q {
                if !multi {
                    self.i += 1;
                    return Ok(out);
                }
                if starts_at(self.s, self.i, &triple) {
                    // Up to two quotes right before the closing three belong to the string.
                    let mut n = 0;
                    while self.s.get(self.i + n) == Some(&q) && n < 5 {
                        n += 1;
                    }
                    for _ in 3..n {
                        out.push(q);
                    }
                    self.i += n;
                    return Ok(out);
                }
                out.push(q);
                self.i += 1;
                continue;
            }
            if c == '\n' && !multi {
                return Err(self.err(st, open_err()));
            }
            self.i += 1;
            if c != '\\' || !basic {
                out.push(c);
                continue;
            }
            let at = self.i - 1;
            let Some(e) = self.peek() else { return Err(self.err(st, open_err())) };
            self.i += 1;
            match e {
                'b' => out.push('\u{8}'),
                't' => out.push('\t'),
                'n' => out.push('\n'),
                'f' => out.push('\u{c}'),
                'r' => out.push('\r'),
                'e' => out.push('\u{1b}'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'x' => out.push(self.hex(2, at)?),
                'u' => out.push(self.hex(4, at)?),
                'U' => out.push(self.hex(8, at)?),
                ' ' | '\t' | '\r' | '\n' if multi => {
                    // A backslash at the end of a line joins it with the next one.
                    self.i -= 1;
                    let mut j = self.i;
                    while matches!(self.s.get(j), Some(' ' | '\t')) {
                        j += 1;
                    }
                    if !matches!(self.s.get(j), Some('\n' | '\r')) {
                        return Err(self.err(at, t("Escape không hợp lệ \\ ")));
                    }
                    while matches!(self.s.get(j), Some(' ' | '\t' | '\n' | '\r')) {
                        j += 1;
                    }
                    self.i = j;
                }
                _ => return Err(self.err(at, tf(format!("Escape không hợp lệ \\{e}")))),
            }
        }
    }

    /// A number, a date / time, inf or nan. Dates and times stay text.
    fn scalar(&mut self) -> Result<J, FmtError> {
        let st = self.i;
        let stop = |c: char| c.is_whitespace() || matches!(c, ',' | ']' | '}' | '#');
        while self.peek().is_some_and(|c| !stop(c)) {
            self.i += 1;
        }
        let mut word = s_of(self.s, st, self.i);
        let is_date = |w: &str| w.len() >= 10 && w.as_bytes()[4] == b'-' && w.as_bytes()[7] == b'-' && w[..4].bytes().all(|b| b.is_ascii_digit());
        // "1979-05-27 07:32:00": a space may stand for the "T".
        if is_date(&word) && word.len() == 10 && self.peek() == Some(' ') && self.s.get(self.i + 1).is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
            while self.peek().is_some_and(|c| !stop(c)) {
                self.i += 1;
            }
            word = s_of(self.s, st, self.i);
        }
        let is_time = |w: &str| w.len() >= 5 && w.as_bytes()[2] == b':' && w[..2].bytes().all(|b| b.is_ascii_digit());
        if is_date(&word) || is_time(&word) {
            if word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '.' | '+' | ' ')) {
                return Ok(J::Str(word));
            }
            return Err(self.err(st, t("Ngày giờ không hợp lệ")));
        }
        let bad = || self.err(st, tf(format!("Giá trị không hợp lệ '{word}'")));
        let body = word.trim_start_matches(['+', '-']);
        if matches!(body, "inf" | "nan") && word.len() - body.len() <= 1 {
            // JSON has no infinity or NaN: kept as text.
            return Ok(J::Str(word.clone()));
        }
        // Underscores only between digits.
        let cs: Vec<char> = word.chars().collect();
        for (k, &c) in cs.iter().enumerate() {
            if c == '_' && !(k > 0 && cs[k - 1].is_ascii_alphanumeric() && cs.get(k + 1).is_some_and(|x| x.is_ascii_alphanumeric())) {
                return Err(bad());
            }
        }
        let clean: String = word.chars().filter(|&c| c != '_').collect();
        for (pre, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
            if let Some(d) = clean.strip_prefix(pre) {
                return u64::from_str_radix(d, radix).map(|n| J::Num(n.to_string())).map_err(|_| bad());
            }
        }
        let neg = clean.starts_with('-');
        let digits = clean.trim_start_matches(['+', '-']);
        if clean.len() - digits.len() > 1 || digits.is_empty() || !digits.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(bad());
        }
        if digits.chars().all(|c| c.is_ascii_digit()) {
            if digits.len() > 1 && digits.starts_with('0') {
                return Err(self.err(st, t("Số nguyên không được bắt đầu bằng 0")));
            }
            return Ok(J::Num(if neg { format!("-{digits}") } else { digits.to_string() }));
        }
        // A float: digits on both sides of the dot, an optional exponent.
        let (mant, exp) = match digits.find(['e', 'E']) {
            Some(k) => (&digits[..k], Some(&digits[k + 1..])),
            None => (digits, None),
        };
        let all_digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        let mant_ok = match mant.split_once('.') {
            Some((a, b)) => all_digits(a) && all_digits(b),
            None => all_digits(mant),
        };
        let exp_ok = exp.is_none_or(|e| all_digits(e.trim_start_matches(['+', '-'])) && e.len() - e.trim_start_matches(['+', '-']).len() <= 1);
        if !mant_ok || !exp_ok || (mant.len() > 1 && mant.starts_with('0') && !mant.starts_with("0.")) {
            return Err(bad());
        }
        Ok(J::Num(if neg { format!("-{digits}") } else { digits.to_string() }))
    }

    fn value(&mut self, depth: usize) -> Result<J, FmtError> {
        if depth > 512 {
            return Err(self.err(self.i, t("TOML lồng quá sâu")));
        }
        let st = self.i;
        match self.peek() {
            None | Some('\n' | '\r' | '#') => Err(self.err(st, t("Thiếu giá trị sau '='"))),
            Some('"') => Ok(J::Str(self.string(true, true)?)),
            Some('\'') => Ok(J::Str(self.string(true, false)?)),
            Some('t') if starts_at(self.s, st, "true") => {
                self.i += 4;
                Ok(J::Bool(true))
            }
            Some('f') if starts_at(self.s, st, "false") => {
                self.i += 5;
                Ok(J::Bool(false))
            }
            Some('[') => {
                self.i += 1;
                let mut a = Vec::new();
                loop {
                    self.blank();
                    if self.peek() == Some(']') {
                        self.i += 1;
                        return Ok(J::Arr(a));
                    }
                    if self.peek().is_none() {
                        return Err(self.err(st, t("Mảng chưa đóng ]")));
                    }
                    a.push(self.value(depth + 1)?);
                    self.blank();
                    match self.peek() {
                        Some(',') => self.i += 1,
                        Some(']') => {
                            self.i += 1;
                            return Ok(J::Arr(a));
                        }
                        _ => return Err(self.err(self.i, t("Cần ',' hoặc ']'"))),
                    }
                }
            }
            Some('{') => {
                self.i += 1;
                let mut m: Vec<(String, J)> = Vec::new();
                self.blank();
                if self.peek() == Some('}') {
                    self.i += 1;
                    return Ok(J::Obj(m));
                }
                loop {
                    self.blank();
                    let at = self.i;
                    let path = self.key()?;
                    self.toml_assign(&mut m, &path, at, depth)?;
                    self.blank();
                    match self.peek() {
                        Some(',') => self.i += 1,
                        Some('}') => {
                            self.i += 1;
                            return Ok(J::Obj(m));
                        }
                        _ => return Err(self.err(self.i, t("Cần ',' hoặc '}'"))),
                    }
                }
            }
            Some(_) => self.scalar(),
        }
    }

    /// After a key: "= value", put into `table` (dotted keys make the tables between).
    fn toml_assign(&mut self, table: &mut Vec<(String, J)>, path: &[String], at: usize, depth: usize) -> Result<(), FmtError> {
        self.ws();
        if self.peek() != Some('=') {
            return Err(self.err(self.i, t("Thiếu dấu '=' sau tên khóa")));
        }
        self.i += 1;
        self.ws();
        let v = self.value(depth + 1)?;
        let (last, parent) = path.split_last().expect("a key has a part");
        let m = toml_table(table, parent).map_err(|k| self.err(at, tf(format!("Khóa \"{k}\" đã là một giá trị, không phải bảng"))))?;
        if m.iter().any(|(x, _)| x == last) {
            return Err(self.err(at, tf(format!("Khóa \"{last}\" bị trùng"))));
        }
        m.push((last.clone(), v));
        Ok(())
    }
}

/// Parses TOML (1.0, plus the 1.1 \e and \x escapes) into JSON values. Dates and times become
/// strings, as do inf and nan.
pub fn parse_toml(src: &str) -> Result<J, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let mut p = Tp { s: &chars, i: 0 };
    let mut root: Vec<(String, J)> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut headers: std::collections::HashSet<Vec<String>> = std::collections::HashSet::new();
    loop {
        p.blank();
        let Some(c) = p.peek() else { break };
        let at = p.i;
        if c == '[' {
            let double = p.s.get(p.i + 1) == Some(&'[');
            p.i += if double { 2 } else { 1 };
            let path = p.key()?;
            let close = if double { "]]" } else { "]" };
            if !starts_at(p.s, p.i, close) {
                return Err(p.err(p.i, tf(format!("Thiếu '{close}' đóng tên bảng"))));
            }
            p.i += close.len();
            p.end_line()?;
            if double {
                let (last, parent) = path.split_last().expect("a key has a part");
                let m = toml_table(&mut root, parent).map_err(|k| p.err(at, tf(format!("Khóa \"{k}\" đã là một giá trị, không phải bảng"))))?;
                match m.iter_mut().find(|(x, _)| x == last) {
                    Some((_, J::Arr(a))) => a.push(J::Obj(Vec::new())),
                    Some(_) => return Err(p.err(at, tf(format!("Khóa \"{last}\" đã là một giá trị, không phải mảng bảng")))),
                    None => m.push((last.clone(), J::Arr(vec![J::Obj(Vec::new())]))),
                }
                // A new table of the array: its sub-tables may be declared again.
                headers.retain(|h| !h.starts_with(&path));
            } else {
                if !headers.insert(path.clone()) {
                    return Err(p.err(at, tf(format!("Bảng [{}] được khai báo hai lần", path.join(".")))));
                }
                toml_table(&mut root, &path).map_err(|k| p.err(at, tf(format!("Khóa \"{k}\" đã là một giá trị, không phải bảng"))))?;
            }
            cur = path;
        } else {
            let path = p.key()?;
            let full: Vec<String> = cur.iter().chain(path.iter()).cloned().collect();
            p.toml_assign(&mut root, &full, at, 0)?;
            p.end_line()?;
        }
    }
    Ok(J::Obj(root))
}

fn toml_key(k: &str) -> String {
    if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        k.to_string()
    } else {
        json_str(k)
    }
}

/// A list of tables, written as [[name]] blocks.
fn toml_aot(v: &J) -> bool {
    matches!(v, J::Arr(a) if !a.is_empty() && a.iter().all(|x| matches!(x, J::Obj(_))))
}

fn toml_inline(v: &J, key: &str, out: &mut String) -> Result<(), String> {
    match v {
        J::Null => return Err(key.to_string()),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(n),
        J::Str(s) => out.push_str(&json_str(s)),
        J::Arr(a) => {
            out.push('[');
            for (k, x) in a.iter().enumerate() {
                if k > 0 {
                    out.push_str(", ");
                }
                toml_inline(x, key, out)?;
            }
            out.push(']');
        }
        J::Obj(m) if m.is_empty() => out.push_str("{}"),
        J::Obj(m) => {
            out.push_str("{ ");
            for (k, (name, x)) in m.iter().enumerate() {
                if k > 0 {
                    out.push_str(", ");
                }
                out.push_str(&toml_key(name));
                out.push_str(" = ");
                toml_inline(x, &format!("{key}.{name}"), out)?;
            }
            out.push_str(" }");
        }
    }
    Ok(())
}

fn toml_body(path: &mut Vec<String>, m: &[(String, J)], out: &mut String) -> Result<(), String> {
    let dotted = |path: &[String]| path.iter().map(|k| toml_key(k)).collect::<Vec<_>>().join(".");
    for (k, v) in m {
        if matches!(v, J::Obj(_)) || toml_aot(v) {
            continue;
        }
        out.push_str(&toml_key(k));
        out.push_str(" = ");
        let mut full = path.clone();
        full.push(k.clone());
        toml_inline(v, &full.join("."), out)?;
        out.push('\n');
    }
    for (k, v) in m {
        path.push(k.clone());
        match v {
            J::Obj(sub) => {
                // A table holding only tables needs no header of its own.
                if sub.is_empty() || sub.iter().any(|(_, x)| !matches!(x, J::Obj(_)) && !toml_aot(x)) {
                    out.push_str(&format!("\n[{}]\n", dotted(path)));
                }
                toml_body(path, sub, out)?;
            }
            J::Arr(a) if toml_aot(v) => {
                for x in a {
                    out.push_str(&format!("\n[[{}]]\n", dotted(path)));
                    if let J::Obj(sub) = x {
                        toml_body(path, sub, out)?;
                    }
                }
            }
            _ => {}
        }
        path.pop();
    }
    Ok(())
}

/// A JSON object as TOML: plain keys first, then [tables] and [[arrays of tables]].
pub fn to_toml(v: &J) -> Result<String, String> {
    let J::Obj(m) = v else { return Err(t("TOML cần một đối tượng { … } ở gốc").to_string()) };
    let mut out = String::new();
    toml_body(&mut Vec::new(), m, &mut out).map_err(|k| tf(format!("TOML không có null (khóa {k})")))?;
    Ok(out.trim_start_matches('\n').to_string())
}

pub fn toml_to_json(src: &str, indent: Indent) -> Result<String, FmtError> {
    parse_toml(src).map(|v| to_json(&v, indent))
}

pub fn json_to_toml(src: &str) -> Result<String, FmtError> {
    let v = parse_json(src)?;
    to_toml(&v).map_err(|msg| FmtError { line: 1, col: 1, index: 0, msg })
}

/// Re-writes JSON on one line (for the converters' "minify" option).
pub fn minify_json(src: &str) -> Result<String, FmtError> {
    parse_json(src).map(|v| to_json_min(&v))
}

// ==================== the page's options ====================

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Fmt {
    #[default]
    Sql,
    Markup,
    Css,
    Yaml,
    Query,
    Toml,
}

impl Fmt {
    pub const ALL: [Fmt; 6] = [Fmt::Sql, Fmt::Markup, Fmt::Css, Fmt::Yaml, Fmt::Query, Fmt::Toml];

    /// The slot of the mode in per-mode settings.
    fn idx(self) -> usize {
        self as usize
    }
}

/// A conversion's direction: A2B is YAML → JSON / query → JSON / TOML → JSON.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Dir {
    #[default]
    A2B,
    B2A,
}

impl Dir {
    fn flip(self) -> Dir {
        if self == Dir::A2B { Dir::B2A } else { Dir::A2B }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Opts {
    pub fmt: Fmt,
    pub dialect: Dialect,
    pub case: KwCase,
    /// The indentation of each mode (see `Fmt::idx`), kept apart so SQL can use 4 and YAML 2.
    pub indents: [Indent; 6],
    pub one_col: bool,
    /// SQL on one line.
    pub sql_min: bool,
    pub markup: Markup,
    pub markup_min: bool,
    pub css_min: bool,
    pub yaml_dir: Dir,
    pub qs_dir: Dir,
    pub qs_plus: bool,
    pub toml_dir: Dir,
    /// JSON made by the converters on one line.
    pub json_min: bool,
    /// The converters write every object's keys in order.
    pub sort_keys: bool,
    /// JSON → YAML: a top-level list becomes one document per item ("---" between them).
    pub yaml_docs: bool,
    /// A paste into an empty input switches to the mode the text looks like.
    pub auto_detect: bool,
    /// Both panes wrap long lines to their width (a view setting: it does not re-run the job).
    pub wrap: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            fmt: Fmt::Sql,
            dialect: Dialect::MySql,
            case: KwCase::Upper,
            indents: [Indent::Two; 6],
            one_col: true,
            sql_min: false,
            markup: Markup::Xml,
            markup_min: false,
            css_min: false,
            yaml_dir: Dir::A2B,
            qs_dir: Dir::A2B,
            qs_plus: true,
            toml_dir: Dir::A2B,
            json_min: false,
            sort_keys: false,
            yaml_docs: false,
            auto_detect: true,
            wrap: false,
        }
    }
}

impl Opts {
    /// The indentation of the current mode.
    pub fn indent(&self) -> Indent {
        self.indents[self.fmt.idx()]
    }

    fn indent_mut(&mut self) -> &mut Indent {
        &mut self.indents[self.fmt.idx()]
    }

    /// The mode's output is JSON (a converter towards JSON).
    pub fn json_out(&self) -> bool {
        match self.fmt {
            Fmt::Yaml => self.yaml_dir == Dir::A2B,
            Fmt::Query => self.qs_dir == Dir::A2B,
            Fmt::Toml => self.toml_dir == Dir::A2B,
            _ => false,
        }
    }

    /// These options with the mode and direction of `m` (the indentation and the rest stay).
    fn with_mode_of(self, m: &Opts) -> Opts {
        Opts { fmt: m.fmt, markup: m.markup, markup_min: m.markup_min, css_min: m.css_min, sql_min: m.sql_min, yaml_dir: m.yaml_dir, qs_dir: m.qs_dir, toml_dir: m.toml_dir, ..self }
    }

    /// The mode writes its output on one line (or as small as it can).
    pub fn minified(&self) -> bool {
        match self.fmt {
            Fmt::Sql => self.sql_min,
            Fmt::Markup => self.markup_min,
            Fmt::Css => self.css_min,
            _ => self.json_out() && self.json_min,
        }
    }
}

/// Reads the saved settings. Files from before the per-mode indentation had one `indent` for all
/// modes: it becomes every mode's.
pub fn parse_opts(text: &str) -> Option<Opts> {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let mut o: Opts = serde_json::from_value(v.clone()).ok()?;
    if v.get("indents").is_none() {
        if let Some(old) = v.get("indent").and_then(|x| serde_json::from_value::<Indent>(x.clone()).ok()) {
            o.indents = [old; 6];
        }
    }
    Some(o)
}

/// Formats or converts `src` as the options say.
pub fn run(src: &str, o: &Opts) -> Result<String, FmtError> {
    if src.trim().is_empty() {
        return Ok(String::new());
    }
    let ind = o.indent();
    // A converter's value: keys sorted when asked; JSON pretty or on one line.
    let conv = |r: Result<J, FmtError>| {
        r.map(|mut v| {
            if o.sort_keys {
                sort_keys(&mut v);
            }
            v
        })
    };
    let json = |r: Result<J, FmtError>| conv(r).map(|v| if o.json_min { to_json_min(&v) } else { to_json(&v, ind) });
    match o.fmt {
        Fmt::Sql => {
            let so = SqlOpts { dialect: o.dialect, case: o.case, indent: ind, one_col: o.one_col };
            if o.sql_min { sql_minify(src, &so) } else { format_sql(src, &so) }
        }
        Fmt::Markup => {
            let html = o.markup == Markup::Html;
            if o.markup_min { markup_minify(src, html) } else { markup_pretty(src, html, ind) }
        }
        Fmt::Css => {
            if o.css_min { css_minify(src) } else { css_pretty(src, ind) }
        }
        Fmt::Yaml => match o.yaml_dir {
            Dir::A2B => json(parse_yaml_stream(src)),
            Dir::B2A => conv(parse_json(src)).map(|v| to_yaml_docs(&v, yaml_step(ind), o.yaml_docs)),
        },
        Fmt::Query => match o.qs_dir {
            Dir::A2B => json(qs_parse(src)),
            Dir::B2A => qs_from_json(conv(parse_json(src))?, src, o.qs_plus),
        },
        Fmt::Toml => match o.toml_dir {
            Dir::A2B => json(parse_toml(src)),
            Dir::B2A => to_toml(&conv(parse_json(src))?).map_err(|msg| FmtError { line: 1, col: 1, index: 0, msg }),
        },
    }
}

/// The syntax colours of the input and the output.
fn langs(o: &Opts) -> (syntax::Lang, syntax::Lang) {
    use syntax::Lang as L;
    let pair = |d: Dir, a: L, b: L| if d == Dir::A2B { (a, b) } else { (b, a) };
    match o.fmt {
        Fmt::Sql => (L::Sql, L::Sql),
        Fmt::Markup => {
            let l = if o.markup == Markup::Html { L::Html } else { L::Xml };
            (l, l)
        }
        Fmt::Css => (L::Css, L::Css),
        Fmt::Yaml => pair(o.yaml_dir, L::Yaml, L::Json),
        Fmt::Query => pair(o.qs_dir, L::Plain, L::Json),
        Fmt::Toml => pair(o.toml_dir, L::Toml, L::Json),
    }
}

/// The file extension of the output (for "save").
fn out_ext(o: &Opts) -> &'static str {
    match o.fmt {
        Fmt::Sql => "sql",
        Fmt::Markup if o.markup == Markup::Html => "html",
        Fmt::Markup => "xml",
        Fmt::Css => "css",
        Fmt::Yaml if o.yaml_dir == Dir::B2A => "yaml",
        Fmt::Toml if o.toml_dir == Dir::B2A => "toml",
        Fmt::Query if o.qs_dir == Dir::B2A => "txt",
        _ => "json",
    }
}

/// The options for a file opened from disk: the mode follows its extension; a .json file turns
/// the current converter (or YAML if none) towards YAML / TOML / query. None: keep the mode.
pub fn opts_for_ext(ext: &str, cur: &Opts) -> Option<Opts> {
    let mut o = *cur;
    match ext.to_ascii_lowercase().as_str() {
        "sql" => o.fmt = Fmt::Sql,
        "xml" | "svg" | "xsd" | "xsl" | "xslt" | "config" | "csproj" | "plist" => {
            o.fmt = Fmt::Markup;
            o.markup = Markup::Xml;
        }
        "html" | "htm" | "xhtml" => {
            o.fmt = Fmt::Markup;
            o.markup = Markup::Html;
        }
        "css" => o.fmt = Fmt::Css,
        "yaml" | "yml" => {
            o.fmt = Fmt::Yaml;
            o.yaml_dir = Dir::A2B;
        }
        "toml" => {
            o.fmt = Fmt::Toml;
            o.toml_dir = Dir::A2B;
        }
        "json" => match o.fmt {
            Fmt::Query => o.qs_dir = Dir::B2A,
            Fmt::Toml => o.toml_dir = Dir::B2A,
            _ => {
                o.fmt = Fmt::Yaml;
                o.yaml_dir = Dir::B2A;
            }
        },
        _ => return None,
    }
    Some(o)
}

/// The words a SQL statement starts with.
const SQL_START: &[&str] = &[
    "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "ALTER", "DROP", "WITH", "MERGE", "TRUNCATE", "REPLACE", "GRANT", "REVOKE", "EXPLAIN", "DECLARE", "BEGIN", "USE", "CALL", "EXEC", "EXECUTE", "SHOW", "DESCRIBE", "UPSERT", "VALUES",
];

/// Guesses the mode of a pasted or opened text (what a "detect" button sets): markup, JSON (the
/// current converter, or YAML, turned towards JSON's other side), SQL, URL / query, CSS, TOML
/// or YAML. Only the mode, the direction and XML / HTML change. None when it cannot tell.
pub fn detect(src: &str, cur: &Opts) -> Option<Opts> {
    let s = src.trim_start_matches('\u{feff}').trim();
    if s.is_empty() {
        return None;
    }
    let mut o = *cur;
    if s.starts_with('<') {
        let head = s.chars().take(2000).collect::<String>().to_ascii_lowercase();
        let html = head.starts_with("<!doctype html") || (!head.starts_with("<?xml") && ["<html", "<head", "<body", "<div", "<p>", "<p ", "<span", "<a ", "<ul", "<table", "<script", "<meta", "<br"].iter().any(|t| head.contains(t)));
        o.fmt = Fmt::Markup;
        o.markup = if html { Markup::Html } else { Markup::Xml };
        return Some(o);
    }
    if (s.starts_with('{') || s.starts_with('[')) && parse_json(s).is_ok() {
        return opts_for_ext("json", cur);
    }
    // multipart/form-data: "--boundary" then the part headers.
    if s.starts_with("--") && s.lines().take(3).any(|l| l.to_ascii_lowercase().starts_with("content-disposition:")) {
        o.fmt = Fmt::Query;
        o.qs_dir = Dir::A2B;
        return Some(o);
    }
    // The first line that is not blank or a comment.
    let first = s.lines().map(str::trim).find(|l| !(l.is_empty() || l.starts_with('#') || l.starts_with("--") || l.starts_with("//") || l.starts_with("/*") || l.starts_with('*')))?;
    let word = first.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("").to_ascii_uppercase();
    let single = !s.contains('\n');
    if SQL_START.contains(&word.as_str()) && !first.contains(": ") {
        o.fmt = Fmt::Sql;
        return Some(o);
    }
    let lf = first.to_ascii_lowercase();
    if lf.starts_with("http://") || lf.starts_with("https://") || (single && first.starts_with('?')) {
        o.fmt = Fmt::Query;
        o.qs_dir = Dir::A2B;
        return Some(o);
    }
    let css = |o: &mut Opts| {
        o.fmt = Fmt::Css;
        Some(*o)
    };
    if (first.starts_with('@') || first.starts_with(":root")) && s.contains('{') {
        return css(&mut o);
    }
    // TOML: a [table] header, or key = value.
    if (first.starts_with('[') && first.ends_with(']')) || first.split_once('=').is_some_and(|(k, v)| {
        let k = k.trim();
        !k.is_empty() && !v.trim().is_empty() && !(single && !first.contains(' ')) && k.chars().all(|c| c.is_alphanumeric() || "_-.\"' ".contains(c))
    }) {
        o.fmt = Fmt::Toml;
        o.toml_dir = Dir::A2B;
        return Some(o);
    }
    // YAML: a document marker, a list item or "key:" followed by a space or the line's end.
    let yaml_key = first.find(':').is_some_and(|i| {
        let (k, rest) = (&first[..i], &first[i + 1..]);
        !k.trim().is_empty() && (rest.is_empty() || rest.starts_with(' ')) && !k.contains(['{', '(', ';', '=', '<'])
    });
    if first == "---" || first.starts_with("- ") || yaml_key {
        o.fmt = Fmt::Yaml;
        o.yaml_dir = Dir::A2B;
        return Some(o);
    }
    if s.contains('{') && s.contains('}') {
        return css(&mut o);
    }
    if first.contains('=') && !first.contains(' ') {
        o.fmt = Fmt::Query;
        o.qs_dir = Dir::A2B;
        return Some(o);
    }
    None
}

/// The mode for a paste into an input that was blank: what the pasted text looks like, when the
/// option is on and that differs from the current mode.
pub fn paste_mode(was_blank: bool, after: &str, cur: &Opts) -> Option<Opts> {
    if !cur.auto_detect || !was_blank || after.trim().is_empty() {
        return None;
    }
    detect(after, cur).filter(|o| o != cur)
}

/// How the output's size differs from the input's, in whole percent (-42: 42 % smaller).
pub fn size_delta_pct(input: usize, output: usize) -> Option<i64> {
    if input == 0 {
        return None;
    }
    Some(((output as f64 - input as f64) / input as f64 * 100.0).round() as i64)
}

/// Lines and characters of a pane's text, as the pane header shows them (0 lines when empty;
/// a final newline does not start a line). Counts bytes for the lines: fast on 20 MB.
pub fn text_stats(s: &str) -> (usize, usize) {
    if s.is_empty() {
        return (0, 0);
    }
    let nl = s.bytes().filter(|&b| b == b'\n').count();
    (nl + usize::from(!s.ends_with('\n')), s.chars().count())
}

/// `text_stats` of a pane, recounted only when its text changed: the header is drawn every
/// frame and a 20 MB text took milliseconds to count each time.
#[derive(Default)]
struct Counts {
    rev: u64,
    len: usize,
    val: Option<(usize, usize)>,
}

impl Counts {
    fn get(&mut self, rev: u64, s: &str) -> (usize, usize) {
        match self.val {
            // The length too, in case an edit ever slips past the revision.
            Some(v) if self.rev == rev && self.len == s.len() => v,
            _ => {
                let v = text_stats(s);
                (self.rev, self.len, self.val) = (rev, s.len(), Some(v));
                v
            }
        }
    }
}

/// The line of an error for showing under it: at most `width` chars around the column (a
/// minified file is one long line), tabs as one space, with "…" where it was cut; and how many
/// chars in the caret goes.
pub fn error_excerpt(src: &str, e: &FmtError, width: usize) -> Option<(String, usize)> {
    let line = src.split('\n').nth(e.line.checked_sub(1)?)?;
    let line = line.strip_suffix('\r').unwrap_or(line);
    let chars: Vec<char> = line.chars().map(|c| if c == '\t' || c.is_control() { ' ' } else { c }).collect();
    if chars.iter().all(|c| c.is_whitespace()) && e.col > chars.len() {
        // The error is past the end of a blank line (often the end of the input).
        return None;
    }
    let col = e.col.saturating_sub(1).min(chars.len());
    let width = width.max(10);
    let start = if chars.len() <= width { 0 } else { col.saturating_sub(width / 2).min(chars.len() - width) };
    let end = (start + width).min(chars.len());
    let mut s = String::new();
    if start > 0 {
        s.push('…');
    }
    s.extend(&chars[start..end]);
    if end < chars.len() {
        s.push('…');
    }
    Some((s, col - start + usize::from(start > 0)))
}

/// The text to save for a file opened with Windows line ends: every line ends "\r\n" again (the
/// formatters write "\n"), so saving over the file does not change its line ends.
fn windows_lines(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Whether most lines of a file end "\r\n".
fn has_windows_lines(s: &str) -> bool {
    let crlf = s.matches("\r\n").count();
    crlf > 0 && crlf * 2 >= s.bytes().filter(|&b| b == b'\n').count()
}

/// The most characters of one line the diff draws: laying out a minified file's single line of
/// millions would freeze the window.
const DIFF_LINE_MAX: usize = 2000;

/// A line as the diff draws it: tabs as 4 spaces, cut at `DIFF_LINE_MAX` with "…".
fn diff_line(l: &str) -> String {
    let mut out = String::new();
    for (i, c) in l.chars().enumerate() {
        if i == DIFF_LINE_MAX {
            out.push('…');
            break;
        }
        if c == '\t' {
            out.push_str("    ");
        } else {
            out.push(c);
        }
    }
    out
}

/// How many characters wide `diff_line` draws a line.
fn diff_line_width(l: &str) -> usize {
    l.chars().take(DIFF_LINE_MAX + 1).enumerate().map(|(i, c)| if c == '\t' && i < DIFF_LINE_MAX { 4 } else { 1 }).sum()
}

/// The change to go to from `cur` (none yet: the first or the last), wrapping around.
fn step_change(cur: Option<usize>, n: usize, forward: bool) -> Option<usize> {
    if n == 0 {
        return None;
    }
    Some(match (cur.filter(|&c| c < n), forward) {
        (None, true) => 0,
        (None, false) => n - 1,
        (Some(c), true) => (c + 1) % n,
        (Some(c), false) => (c + n - 1) % n,
    })
}

/// How the toolbar's buttons fit a row `avail` wide, after the mode switch (`seg` wide): whether
/// they keep their labels, and whether they share the row with the switch. `full` and `compact`
/// are the buttons' width with and without labels.
fn tools_fit(avail: f32, seg: f32, full: f32, compact: f32) -> (bool, bool) {
    // The divider (13) and the spacing on both sides of it.
    let seg = seg + 29.0;
    if seg + full <= avail {
        (true, true)
    } else if seg + compact <= avail {
        (false, true)
    } else {
        (full <= avail, false)
    }
}

/// The name of a mode as the toolbar shows it.
fn fmt_name(o: &Opts) -> &'static str {
    match o.fmt {
        Fmt::Sql => "SQL",
        Fmt::Markup if o.markup == Markup::Html => "HTML",
        Fmt::Markup => "XML",
        Fmt::Css => "CSS",
        Fmt::Yaml if o.yaml_dir == Dir::B2A => "JSON → YAML",
        Fmt::Yaml => "YAML → JSON",
        Fmt::Toml if o.toml_dir == Dir::B2A => "JSON → TOML",
        Fmt::Toml => "TOML → JSON",
        Fmt::Query if o.qs_dir == Dir::B2A => "JSON → Query",
        Fmt::Query => "Query → JSON",
    }
}

fn sample(o: &Opts) -> &'static str {
    match o.fmt {
        Fmt::Sql => "-- Đơn hàng gần đây\nselect o.id, u.name as customer, sum(i.price * i.qty) as total from orders o inner join users u on u.id = o.user_id left join items i on i.order_id = o.id where o.status = 'paid' and o.created_at >= '2026-01-01' and u.id in (select user_id from vip where level > 2) group by o.id, u.name order by total desc limit 20;",
        Fmt::Markup if o.markup == Markup::Html => "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Demo</title><style>body { margin: 0 }</style></head><body><div class=\"card\"><h1>Xin chào</h1><p>Đây là <b>ví dụ</b> nhỏ.<br>Dòng hai</p><ul><li>Một</li><li>Hai</li></ul></div><script>if (a < b) { go(); }</script></body></html>",
        Fmt::Markup => "<?xml version=\"1.0\" encoding=\"UTF-8\"?><catalog><book id=\"b1\" lang=\"vi\"><title>Lập trình Rust</title><price currency=\"VND\">250000</price><note><![CDATA[Giá <đã> gồm VAT & phí]]></note><tags/></book><!-- hết danh sách --></catalog>",
        Fmt::Css => "@media (max-width: 600px){.card,.panel>h1{padding:8px 12px;color:#333}}a:hover{color:red;background:url(data:image/png;base64,iVBOR==)}/* nút */.btn::after{content:\"; }\"}",
        Fmt::Yaml if o.yaml_dir == Dir::B2A => "{\"name\":\"devsuite\",\"tags\":[\"a\",\"b\"],\"db\":{\"host\":\"localhost\",\"port\":5432},\"items\":[{\"id\":1,\"ok\":true},{\"id\":2,\"note\":null}],\"motd\":\"Xin chào\\nhẹn gặp lại\\n\"}",
        Fmt::Yaml => "# Cấu hình dịch vụ\nname: devsuite\nversion: 1.2\nenabled: true\nports: [8080, 8443]\nservers:\n  - host: a.local\n    roles: [web, api]\n  - host: b.local\n    weight: 0.5\ndescription: |\n  Dòng một\n  Dòng hai\n",
        Fmt::Query if o.qs_dir == Dir::B2A => "{\"q\": \"rust lang\", \"page\": 2, \"tags\": [\"a\", \"b\"], \"filter\": {\"status\": \"open\"}}",
        Fmt::Query => "https://example.com/search?q=r%C3%BAst+lang&page=2&tags[]=a&tags[]=b&filter[status]=open&filter[owner]=me",
        Fmt::Toml if o.toml_dir == Dir::B2A => "{\"title\":\"DevSuite\",\"version\":\"1.2.0\",\"owner\":{\"name\":\"Nguyễn Văn An\",\"since\":\"2024-05-01\"},\"database\":{\"ports\":[5432,5433],\"enabled\":true},\"servers\":[{\"name\":\"alpha\",\"ip\":\"10.0.0.1\"},{\"name\":\"beta\",\"ip\":\"10.0.0.2\",\"weight\":0.5}]}",
        Fmt::Toml => "# Cấu hình ứng dụng\ntitle = \"DevSuite\"\nversion = \"1.2.0\"\n\n[owner]\nname = \"Nguyễn Văn An\"\nsince = 2024-05-01\n\n[database]\nports = [ 5432, 5433 ]\nmax_conn = 1_000\nenabled = true\ntimeout.read = 2.5\n\n[[servers]]\nname = \"alpha\"\nip = \"10.0.0.1\"\n\n[[servers]]\nname = \"beta\"\nip = '10.0.0.2'\nnote = \"\"\"\nDòng một\nDòng hai\"\"\"\n",
    }
}

// ---- ui ----

struct Job {
    gen: u64,
    src: String,
    opts: Opts,
    ctx: egui::Context,
}

struct Done {
    gen: u64,
    res: Result<String, FmtError>,
    ms: f64,
}

/// The input a button replaced, with what belonged to it: putting back the text alone after a swap
/// left the converter pointing the wrong way.
struct Prev {
    text: String,
    opts: Opts,
    file_name: Option<String>,
    crlf: bool,
}

/// A finished diff of the input and the output.
struct Changes {
    /// The input and output revisions compared.
    key: (u64, u64),
    diff: crate::tb_diff::engine::Diff,
    /// The width of the widest line, in characters.
    longest: usize,
}

/// A comparison running on its own thread. Closed without a result: it panicked.
struct DiffJob {
    key: (u64, u64),
    rx: Receiver<Changes>,
    since: f64,
}

pub struct State {
    opts: Opts,
    saved: Opts,
    input: String,
    output: String,
    error: Option<FmtError>,
    ms: f64,
    key: Option<u64>,
    gen: u64,
    pending: bool,
    /// When the waiting began (egui time), to show the big loading card only for slow jobs.
    pending_since: f64,
    tx: Option<Sender<Job>>,
    rx: Option<Receiver<Done>>,
    hl_in: syntax::Cache,
    hl_out: syntax::Cache,
    goto: Option<usize>,
    /// The output pane shows the changes from the input instead of the output.
    show_diff: bool,
    /// The last finished diff, made on a thread when shown; kept on screen while a newer one runs.
    diff: Option<Changes>,
    diff_job: Option<DiffJob>,
    /// The revisions whose comparison failed, so it is not tried again every frame.
    diff_failed: Option<(u64, u64)>,
    /// The change F7 last went to, and the diff line to scroll to once.
    diff_at: Option<usize>,
    diff_scroll: Option<usize>,
    /// The name of the file last opened (a default for saving).
    file_name: Option<String>,
    /// The opened file had Windows line ends: the result is saved with them too.
    crlf: bool,
    files: Option<Receiver<FileMsg>>,
    /// The input before the last time a button replaced it (sample, clear, open, swap):
    /// "Hoàn tác" / Ctrl+Z puts it back.
    undo_input: Option<Prev>,
    /// The line of the current error, cut around the column, and where its caret goes.
    excerpt: Option<(String, usize)>,
    /// Text was just pasted into a blank input (see `paste_mode`).
    pasted: bool,
    /// Bumped on every change of the input / output, so per-frame work need not rescan them.
    in_rev: u64,
    out_rev: u64,
    in_counts: Counts,
    out_counts: Counts,
}

/// What an open / save dialog thread reports. An empty error means the dialog was cancelled.
enum FileMsg {
    Opened(String, Result<String, String>),
    Saved(Result<std::path::PathBuf, String>),
}

/// Files bigger than this are not opened (the formatters hold the text a few times over).
const MAX_OPEN: u64 = 20 * 1024 * 1024;

/// Reads a text file for the input: UTF-8 (a BOM is dropped), at most `MAX_OPEN` bytes.
fn read_text(path: &std::path::Path) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_OPEN {
        return Err(tf(format!("Tệp quá lớn ({} MB, tối đa 20 MB)", len / (1024 * 1024))));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode_text(bytes).ok_or_else(|| t("Tệp không phải văn bản UTF-8 hoặc UTF-16").to_string())
}

/// UTF-8, or UTF-16 with its BOM (SQL Server Management Studio and Windows tools save scripts
/// so), without the BOM. None for anything else: a UTF-16 decode must still look like text.
fn decode_text(bytes: Vec<u8>) -> Option<String> {
    let utf16 = |be: bool| -> Option<String> {
        let body = &bytes[2..];
        if body.len() % 2 != 0 {
            return None;
        }
        let units = body.chunks_exact(2).map(|p| if be { u16::from_be_bytes([p[0], p[1]]) } else { u16::from_le_bytes([p[0], p[1]]) });
        let s = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
        let n = s.chars().count();
        let ascii = s.chars().filter(char::is_ascii).count();
        let controls = s.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\u{c}'));
        // Code is mostly ASCII; binary read as UTF-16 rarely is.
        (!controls && ascii * 4 >= n && n > 0).then_some(s)
    };
    match bytes.get(..2) {
        Some([0xff, 0xfe]) => utf16(false),
        Some([0xfe, 0xff]) => utf16(true),
        _ => {
            let text = String::from_utf8(bytes).ok()?;
            Some(text.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(text))
        }
    }
}

/// The suggested name of the saved output: the opened file's name with the output's extension.
fn save_name(opened: Option<&str>, ext: &str) -> String {
    let stem = opened.and_then(|n| std::path::Path::new(n).file_stem()).and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("formatted");
    format!("{stem}.{ext}")
}

fn saved_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-format.json")
}

fn load_opts() -> Opts {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| parse_opts(&t)).unwrap_or_default()
}

fn save_opts(o: &Opts) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string(o) {
        let _ = crate::theme::write_atomic(&saved_path(), &t);
    }
}

impl Default for State {
    fn default() -> Self {
        let opts = load_opts();
        // Test switch DEVSUITE_NATIVE_FORMAT_DEMO=sample|diff|error: starts with the mode's sample
        // (screenshots only).
        let demo = std::env::var("DEVSUITE_NATIVE_FORMAT_DEMO").unwrap_or_default();
        let input = match demo.as_str() {
            "sample" | "diff" => sample(&opts).to_string(),
            "error" => format!("{}\n'((<a{{\"", sample(&opts)),
            _ => String::new(),
        };
        State {
            opts,
            saved: opts,
            input,
            output: String::new(),
            error: None,
            ms: 0.0,
            key: None,
            gen: 0,
            pending: false,
            pending_since: 0.0,
            tx: None,
            rx: None,
            hl_in: Default::default(),
            hl_out: Default::default(),
            goto: None,
            show_diff: demo == "diff",
            diff: None,
            diff_job: None,
            diff_failed: None,
            diff_at: None,
            diff_scroll: None,
            file_name: None,
            crlf: false,
            files: None,
            undo_input: None,
            excerpt: None,
            pasted: false,
            in_rev: 0,
            out_rev: 0,
            in_counts: Counts::default(),
            out_counts: Counts::default(),
        }
    }
}

const INPUT_ID: &str = "tb-format-input";

/// The width of a text in the proportional font.
fn text_w(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), egui::FontId::proportional(size), egui::Color32::WHITE).size().x)
}

/// The natural width of a `kit::seg` with these labels.
fn seg_w(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font = egui::FontId::new(12.5, crate::theme::semibold());
    6.0 + labels.iter().map(|l| 22.0 + ui.fonts_mut(|f| f.layout_no_wrap(l.to_string(), font.clone(), egui::Color32::WHITE).size().x)).sum::<f32>()
}

/// A label and the segmented control it names. In a wrapping row both go to the next line
/// together: on its own the label stayed behind at the end of the line.
fn named_seg<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, name: &str, tip: &str, value: &mut T, items: &[(T, &str)]) -> bool {
    let labels: Vec<&str> = items.iter().map(|i| i.1).collect();
    let need = text_w(ui, name, 12.0) + ui.spacing().item_spacing.x + seg_w(ui, &labels);
    if need > ui.available_size_before_wrap().x && ui.cursor().left() > ui.max_rect().left() + 1.0 {
        ui.end_row();
    }
    let r = ui.label(RichText::new(name).size(12.0).color(p.fg2));
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
    kit::seg(ui, p, value, items)
}

/// A hint at the end of an options row: whole when it fits what is left of the line, else an
/// info icon with the text on hover (wrapped, it took a line of its own in a small window).
fn hint(ui: &mut egui::Ui, p: &Palette, text: &str) {
    if text_w(ui, text, 12.0) <= ui.available_size_before_wrap().x {
        ui.label(RichText::new(text).size(12.0).color(p.fg2));
    } else {
        kit::icon_btn(ui, p, "info", text);
    }
}

/// A toolbar button, icon only when `label` is off; `off` is why it is disabled. Added with
/// `add_enabled`, not inside `add_enabled_ui`: a child ui does not wrap, so a button near the edge
/// of a wrapping row ran out of the window and made the whole page wider than it.
fn tool_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, name: &str, label: bool, tip: &str, off: Option<&str>) -> bool {
    let r = ui.add_enabled(off.is_none(), |ui: &mut egui::Ui| kit::btn(ui, p, icon, if label { name } else { "" }));
    r.on_hover_text(tip).on_disabled_hover_text(format!("{name}: {}", off.unwrap_or_default())).clicked()
}

/// Whether a job begun at `since` has run long enough for a loading card: quick ones would only
/// make it flash. Asks for a repaint when it is too early to tell.
fn is_slow(ui: &egui::Ui, since: f64) -> bool {
    let left = 0.25 - (ui.input(|i| i.time) - since);
    if left > 0.0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    left <= 0.0
}

/// The small text of a pane header, cut to the room left (in full on hover); nothing when there
/// is hardly any.
fn head_text(ui: &mut egui::Ui, text: &str, tip: &str, color: egui::Color32) {
    let room = ui.available_width() - 4.0;
    if room < 36.0 {
        return;
    }
    let short = kit::elide(ui, text, room, 11.5);
    let cut = short != text;
    let r = ui.label(RichText::new(short).size(11.5).color(color));
    if !tip.is_empty() {
        r.on_hover_text(tip);
    } else if cut {
        r.on_hover_text(text);
    }
}

impl State {
    /// One worker thread formats the latest job; older ones waiting behind it are dropped.
    fn worker(&mut self) -> &Sender<Job> {
        if self.tx.is_none() {
            let (tx, jobs) = channel::<Job>();
            let (done_tx, done) = channel::<Done>();
            std::thread::Builder::new()
                .name("tb-format".into())
                // Room for deep JSON (512 levels) and the other nested formats.
                .stack_size(8 * 1024 * 1024)
                .spawn(move || {
                    while let Ok(mut job) = jobs.recv() {
                        while let Ok(j) = jobs.try_recv() {
                            job = j;
                        }
                        let t0 = std::time::Instant::now();
                        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job.src, &job.opts)))
                            .unwrap_or_else(|_| Err(FmtError { line: 1, col: 1, index: 0, msg: t("Lỗi nội bộ của bộ định dạng").to_string() }));
                        let ms = t0.elapsed().as_secs_f64() * 1000.0;
                        if done_tx.send(Done { gen: job.gen, res, ms }).is_err() {
                            break;
                        }
                        job.ctx.request_repaint();
                    }
                })
                .ok();
            self.tx = Some(tx);
            self.rx = Some(done);
        }
        self.tx.as_ref().unwrap()
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        while let Ok(d) = rx.try_recv() {
            if d.gen != self.gen {
                continue;
            }
            self.pending = false;
            self.ms = d.ms;
            match d.res {
                Ok(s) => {
                    self.output = s;
                    self.out_rev += 1;
                    self.error = None;
                }
                Err(e) => {
                    // The job ran on this very input: a newer edit would have a newer gen.
                    self.excerpt = error_excerpt(&self.input, &e, 90);
                    self.error = Some(e);
                }
            }
        }
    }

    /// Reads a file into the input on a thread: `path` (a dropped file), or one picked in a dialog.
    fn open_file(&mut self, ctx: &egui::Context, path: Option<std::path::PathBuf>) {
        if self.files.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.files = Some(rx);
        let ctx = ctx.clone();
        let title = t("Mở tệp để định dạng");
        std::thread::spawn(move || {
            let pick = path.or_else(|| {
                rfd::FileDialog::new()
                    .set_title(title)
                    .add_filter("Code", &["sql", "xml", "html", "htm", "svg", "css", "yaml", "yml", "json", "toml", "txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
            });
            let msg = match pick {
                Some(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    FileMsg::Opened(name, read_text(&path))
                }
                None => FileMsg::Opened(String::new(), Err(String::new())),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Saves the output through a save dialog on a thread.
    fn save_file(&mut self, ctx: &egui::Context) {
        if self.files.is_some() || !self.has_output() {
            return;
        }
        let (tx, rx) = channel();
        self.files = Some(rx);
        let ext = out_ext(&self.opts);
        let name = save_name(self.file_name.as_deref(), ext);
        let text = if self.crlf { windows_lines(&self.output) } else { self.output.clone() };
        let ctx = ctx.clone();
        let title = t("Lưu kết quả");
        std::thread::spawn(move || {
            let pick = rfd::FileDialog::new().set_title(title).set_file_name(&name).add_filter(ext.to_uppercase(), &[ext]).add_filter("All files", &["*"]).save_file();
            let msg = match pick {
                // Through a temp file and a rename: a failed write never leaves half a file.
                Some(path) => FileMsg::Saved(crate::theme::write_atomic(&path, &text).map(|_| path)),
                None => FileMsg::Saved(Err(String::new())),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn poll_files(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.files else { return };
        let msg = match rx.try_recv() {
            Ok(m) => m,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.files = None;
                return;
            }
        };
        self.files = None;
        match msg {
            FileMsg::Opened(name, Ok(text)) => {
                let ext = std::path::Path::new(&name).extension().and_then(|e| e.to_str()).unwrap_or("");
                // The mode follows the extension, or the content when the extension says nothing.
                let mode = opts_for_ext(ext, &self.opts).or_else(|| detect(&text, &self.opts));
                let crlf = has_windows_lines(&text);
                // Before the mode changes: "undo" puts the old one back with the old input.
                self.replace_input(text);
                self.crlf = crlf;
                if let Some(o) = mode {
                    self.opts = o;
                }
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã mở {name}")));
                self.file_name = Some(name);
            }
            FileMsg::Opened(_, Err(e)) | FileMsg::Saved(Err(e)) => {
                if !e.is_empty() {
                    kit::toast(ctx, kit::Kind::Error, e);
                }
            }
            FileMsg::Saved(Ok(path)) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu vào {}", path.display()))),
        }
    }

    /// Sends a job when the text or the options changed since the last one.
    fn kick(&mut self, ctx: &egui::Context) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // The revision, not the text: hashing a 20 MB input every frame cost milliseconds.
        (self.in_rev, self.input.len()).hash(&mut h);
        Opts { wrap: false, ..self.opts }.hash(&mut h);
        let key = h.finish();
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.gen += 1;
        if self.input.trim().is_empty() {
            self.output.clear();
            self.out_rev += 1;
            self.error = None;
            self.pending = false;
            self.diff = None;
            self.diff_at = None;
            return;
        }
        let job = Job { gen: self.gen, src: self.input.clone(), opts: self.opts, ctx: ctx.clone() };
        if !self.pending {
            self.pending_since = ctx.input(|i| i.time);
        }
        self.pending = true;
        if self.worker().send(job).is_err() {
            // The worker thread could not start or is gone: say so instead of spinning forever,
            // and start a new one on the next edit.
            self.tx = None;
            self.rx = None;
            self.pending = false;
            self.excerpt = None;
            self.error = Some(FmtError { line: 1, col: 1, index: 0, msg: t("Không chạy được bộ định dạng, hãy thử sửa đầu vào lần nữa").to_string() });
        }
    }

    fn copy_output(&self, ctx: &egui::Context) {
        if !self.has_output() {
            return;
        }
        ctx.copy_text(self.output.clone());
        kit::toast(ctx, kit::Kind::Ok, t("Đã sao chép kết quả"));
    }

    /// Whether the output is the finished result of the current input and options.
    fn has_output(&self) -> bool {
        !self.output.is_empty() && self.error.is_none() && !self.pending
    }

    /// Replaces the input by a button's doing, remembering the old one and its mode for "Hoàn
    /// tác". Call it before changing the mode.
    fn replace_input(&mut self, text: String) {
        if text == self.input {
            return;
        }
        let old = std::mem::replace(&mut self.input, text);
        self.in_rev += 1;
        if !old.trim().is_empty() {
            self.undo_input = Some(Prev { text: old, opts: self.opts, file_name: self.file_name.clone(), crlf: self.crlf });
        }
    }

    /// Puts an example of the current mode in the input.
    fn load_sample(&mut self) {
        self.replace_input(sample(&self.opts).to_string());
        self.file_name = None;
        self.crlf = false;
    }

    /// Puts back the input from before the last replace; the current one can be put back in turn.
    fn undo_input(&mut self, ctx: &egui::Context) {
        let Some(old) = self.undo_input.take() else { return };
        self.replace_input(old.text);
        self.opts = self.opts.with_mode_of(&old.opts);
        self.file_name = old.file_name;
        self.crlf = old.crlf;
        kit::toast(ctx, kit::Kind::Info, t("Đã khôi phục đầu vào"));
    }

    /// Switches to the mode the input looks like.
    fn detect_mode(&mut self, ctx: &egui::Context) {
        match detect(&self.input, &self.opts) {
            Some(o) if o == self.opts => kit::toast(ctx, kit::Kind::Info, tf(format!("Đầu vào đã đúng chế độ {}", fmt_name(&o)))),
            Some(o) => {
                self.opts = o;
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã chuyển sang {}", fmt_name(&o))));
            }
            None => kit::toast(ctx, kit::Kind::Info, t("Không nhận ra định dạng của đầu vào")),
        }
    }

    /// Output becomes input; a conversion also turns around.
    fn swap(&mut self) {
        if !self.has_output() {
            return;
        }
        let out = std::mem::take(&mut self.output);
        self.out_rev += 1;
        self.replace_input(out);
        match self.opts.fmt {
            Fmt::Yaml => self.opts.yaml_dir = self.opts.yaml_dir.flip(),
            Fmt::Query => self.opts.qs_dir = self.opts.qs_dir.flip(),
            Fmt::Toml => self.opts.toml_dir = self.opts.toml_dir.flip(),
            Fmt::Markup => self.opts.markup_min = !self.opts.markup_min,
            Fmt::Css => self.opts.css_min = !self.opts.css_min,
            Fmt::Sql => self.opts.sql_min = !self.opts.sql_min,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.poll();
        self.poll_files(&ctx);
        // Ctrl+Z belongs to the text field while it has the keys (it keeps its own undo).
        let can_undo = self.undo_input.is_some() && !ctx.egui_wants_keyboard_input();
        let (copy, open, save, diff, find, undo, wrap) = ctx.input_mut(|i| {
            let sc = |m: egui::Modifiers, k: egui::Key| egui::KeyboardShortcut::new(m, k);
            (
                i.consume_shortcut(&sc(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)),
                i.consume_shortcut(&sc(egui::Modifiers::COMMAND, egui::Key::O)),
                i.consume_shortcut(&sc(egui::Modifiers::COMMAND, egui::Key::S)),
                i.consume_shortcut(&sc(egui::Modifiers::COMMAND, egui::Key::D)),
                i.consume_shortcut(&sc(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F)),
                can_undo && i.consume_shortcut(&sc(egui::Modifiers::COMMAND, egui::Key::Z)),
                i.consume_shortcut(&sc(egui::Modifiers::ALT, egui::Key::Z)),
            )
        });
        if wrap {
            self.opts.wrap = !self.opts.wrap;
        }
        if undo {
            self.undo_input(&ctx);
        }
        if find {
            self.detect_mode(&ctx);
        }
        // A file dropped on the window opens in the input.
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()));
        if let Some(path) = dropped {
            self.open_file(&ctx, Some(path));
        }
        if copy {
            self.copy_output(&ctx);
        }
        if (copy || save) && !self.has_output() && !self.pending {
            // The shortcuts did nothing at all here, as if broken.
            kit::toast(&ctx, kit::Kind::Info, if copy { t("Chưa có kết quả để sao chép") } else { t("Chưa có kết quả để lưu") });
        }
        if open {
            self.open_file(&ctx, None);
        }
        if save {
            self.save_file(&ctx);
        }
        if diff {
            self.show_diff = !self.show_diff;
        }
        // Taken before the toolbar: whatever it needs, the panes never get wider than the page.
        let page = ui.available_rect_before_wrap();
        self.toolbar(ui, p);
        self.panes(ui, p, page);
        if std::mem::take(&mut self.pasted) {
            if let Some(o) = paste_mode(true, &self.input, &self.opts) {
                self.opts = o;
                kit::toast(&ctx, kit::Kind::Info, tf(format!("Đã tự chuyển sang {} theo nội dung vừa dán", fmt_name(&o))));
            }
        }
        self.kick(&ctx);
        if self.opts != self.saved {
            save_opts(&self.opts);
            self.saved = self.opts;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            ui.horizontal_wrapped(|ui| {
                const MODES: [(Fmt, &str); 6] = [(Fmt::Sql, "SQL"), (Fmt::Markup, "XML / HTML"), (Fmt::Css, "CSS"), (Fmt::Yaml, "YAML ↔ JSON"), (Fmt::Toml, "TOML ↔ JSON"), (Fmt::Query, "Query ↔ JSON")];
                let names = [t("Nhận dạng"), t("Ví dụ"), t("Đảo"), t("Xoá đầu vào"), t("Hoàn tác"), t("Mở tệp…"), t("Lưu kết quả…")];
                let auto = t("Tự nhận dạng khi dán");
                // 7 buttons, the check box, a divider (13) and 2 icons (24), with 10 gaps of 8; a
                // labelled button is its text + 46 px, an icon-only one 30.
                let check_w = ui.spacing().icon_width + ui.spacing().icon_spacing + text_w(ui, auto, egui::TextStyle::Button.resolve(ui.style()).size) + 4.0;
                let fixed = check_w + 13.0 + 48.0 + 80.0;
                let full = fixed + names.iter().map(|n| text_w(ui, n, 13.0) + 46.0).sum::<f32>();
                let (labels, same_row) = tools_fit(ui.max_rect().width(), seg_w(ui, &MODES.map(|m| m.1)), full, fixed + names.len() as f32 * 30.0);

                let mut f = self.opts.fmt;
                if kit::seg(ui, p, &mut f, &MODES) {
                    self.opts.fmt = f;
                }
                if same_row {
                    kit::tb_sep(ui, p);
                } else {
                    ui.end_row();
                }
                let has_out = self.has_output();
                let empty = t("Đầu vào đang trống");
                if tool_btn(ui, p, "search", names[0], labels, t("Chọn chế độ theo nội dung đầu vào (Ctrl+Shift+F)"), self.input.trim().is_empty().then_some(empty)) {
                    self.detect_mode(&ctx);
                }
                ui.checkbox(&mut self.opts.auto_detect, auto).on_hover_text(t("Dán vào ô đầu vào trống sẽ tự chọn chế độ theo nội dung"));
                if tool_btn(ui, p, "snippet", names[1], labels, t("Nạp một đoạn mẫu cho chế độ này"), None) {
                    self.load_sample();
                }
                let swap_tip = match self.opts.fmt {
                    Fmt::Yaml | Fmt::Query | Fmt::Toml => t("Dùng kết quả làm đầu vào và đổi chiều chuyển đổi"),
                    Fmt::Markup | Fmt::Css | Fmt::Sql => t("Dùng kết quả làm đầu vào và đổi giữa định dạng đẹp / thu gọn"),
                };
                if tool_btn(ui, p, "swap", names[2], labels, swap_tip, (!has_out).then_some(t("Chưa có kết quả để đảo"))) {
                    self.swap();
                }
                if tool_btn(ui, p, "x", names[3], labels, t("Xoá ô đầu vào (Ctrl+Z để hoàn tác)"), self.input.is_empty().then_some(empty)) {
                    self.replace_input(String::new());
                    self.file_name = None;
                    self.crlf = false;
                }
                // Always there, so the buttons after it do not jump when it becomes possible.
                if tool_btn(ui, p, "history", names[4], labels, t("Khôi phục đầu vào trước lần thay gần nhất (Ctrl+Z)"), self.undo_input.is_none().then_some(t("Không có gì để hoàn tác"))) {
                    self.undo_input(&ctx);
                }
                kit::tb_sep(ui, p);
                let busy = self.files.is_some().then_some(t("Đang mở hoặc lưu một tệp"));
                if tool_btn(ui, p, "folder", names[5], labels, t("Mở tệp vào ô đầu vào, hoặc kéo thả tệp vào cửa sổ; chế độ theo đuôi tệp (Ctrl+O)"), busy) {
                    self.open_file(&ctx, None);
                }
                if tool_btn(ui, p, "save", names[6], labels, t("Lưu kết quả ra tệp (Ctrl+S)"), busy.or((!has_out).then_some(t("Chưa có kết quả để lưu")))) {
                    self.save_file(&ctx);
                }
                let wrap_tip = if self.opts.wrap { t("Bỏ ngắt dòng (Alt+Z)") } else { t("Ngắt dòng dài theo bề rộng khung (Alt+Z)") };
                if kit::icon_btn_on(ui, p, "wrap", wrap_tip, self.opts.wrap).clicked() {
                    self.opts.wrap = !self.opts.wrap;
                }
                kit::icon_btn(ui, p, "keyboard", "").on_hover_ui(|ui| {
                    ui.label(RichText::new(t("Phím tắt")).strong());
                    for (k, what) in [("Ctrl+O", t("Mở tệp")), ("Ctrl+S", t("Lưu kết quả")), ("Ctrl+Shift+C", t("Sao chép kết quả")), ("Ctrl+D", t("Bật / tắt xem khác biệt")), ("F7 / Shift+F7", t("Thay đổi kế tiếp / trước")), ("Ctrl+Shift+F", t("Nhận dạng chế độ")), ("Ctrl+Z", t("Khôi phục đầu vào vừa thay")), ("Alt+Z", t("Ngắt dòng"))] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(k).monospace().color(p.accent));
                            ui.label(what);
                        });
                    }
                });
            });
            ui.horizontal_wrapped(|ui| self.options(ui, p));
        });
        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom() - 0.5, Stroke::new(1.0, p.border));
    }

    fn indent_seg(&mut self, ui: &mut egui::Ui, p: &Palette) {
        named_seg(ui, p, t("Thụt lề"), t("Mỗi chế độ nhớ độ thụt lề riêng"), self.opts.indent_mut(), &[(Indent::Two, "2"), (Indent::Four, "4"), (Indent::Tab, "Tab")]);
    }

    /// "Pretty / minified" for the JSON a converter makes, then the indentation when pretty.
    fn json_out_opts(&mut self, ui: &mut egui::Ui, p: &Palette) {
        named_seg(ui, p, "JSON", "", &mut self.opts.json_min, &[(false, t("Định dạng đẹp")), (true, t("Rút gọn"))]);
        if !self.opts.json_min {
            self.indent_seg(ui, p);
        }
    }

    fn options(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let o = &mut self.opts;
        match o.fmt {
            Fmt::Sql => {
                kit::seg(ui, p, &mut o.dialect, &[(Dialect::MySql, "MySQL"), (Dialect::Postgres, "PostgreSQL"), (Dialect::SqlServer, "SQL Server")]);
                named_seg(ui, p, t("Từ khóa"), "", &mut o.case, &[(KwCase::Upper, "SELECT"), (KwCase::Lower, "select"), (KwCase::Keep, t("Giữ nguyên"))]);
                kit::seg(ui, p, &mut o.sql_min, &[(false, t("Định dạng đẹp")), (true, t("Rút gọn"))]);
                if !self.opts.sql_min {
                    self.indent_seg(ui, p);
                    ui.checkbox(&mut self.opts.one_col, t("Mỗi cột một dòng"));
                } else {
                    hint(ui, p, t("Một dòng, bỏ chú thích (giữ gợi ý /*! */ và /*+ */)"));
                }
            }
            Fmt::Markup => {
                kit::seg(ui, p, &mut o.markup, &[(Markup::Xml, "XML"), (Markup::Html, "HTML")]);
                kit::seg(ui, p, &mut o.markup_min, &[(false, t("Định dạng đẹp")), (true, t("Rút gọn"))]);
                if !self.opts.markup_min {
                    self.indent_seg(ui, p);
                }
            }
            Fmt::Css => {
                kit::seg(ui, p, &mut o.css_min, &[(false, t("Định dạng đẹp")), (true, t("Rút gọn"))]);
                if !self.opts.css_min {
                    self.indent_seg(ui, p);
                }
            }
            Fmt::Yaml => {
                kit::seg(ui, p, &mut o.yaml_dir, &[(Dir::A2B, "YAML → JSON"), (Dir::B2A, "JSON → YAML")]);
                if self.opts.yaml_dir == Dir::A2B {
                    self.json_out_opts(ui, p);
                } else {
                    // YAML has no tabs: 2 or 4 spaces (a tab chosen for JSON reads as 2).
                    let ind = self.opts.indent_mut();
                    let mut spaces = if *ind == Indent::Four { Indent::Four } else { Indent::Two };
                    if named_seg(ui, p, t("Thụt lề"), t("YAML chỉ thụt lề bằng dấu cách"), &mut spaces, &[(Indent::Two, "2"), (Indent::Four, "4")]) {
                        *ind = spaces;
                    }
                }
                self.sort_check(ui);
                if self.opts.yaml_dir == Dir::B2A {
                    ui.checkbox(&mut self.opts.yaml_docs, t("Mảng → nhiều tài liệu (---)")).on_hover_text(t("Mỗi phần tử của mảng gốc thành một tài liệu YAML, ngăn bằng ---, như tệp manifest Kubernetes"));
                } else {
                    hint(ui, p, t("Hỗ trợ: map, list, chuỗi, số, | >, [ ] { } một dòng, chú thích; nhiều tài liệu --- thành mảng"));
                }
            }
            Fmt::Toml => {
                kit::seg(ui, p, &mut o.toml_dir, &[(Dir::A2B, "TOML → JSON"), (Dir::B2A, "JSON → TOML")]);
                if self.opts.toml_dir == Dir::A2B {
                    self.json_out_opts(ui, p);
                    self.sort_check(ui);
                    hint(ui, p, t("Ngày giờ, inf và nan thành chuỗi"));
                } else {
                    self.sort_check(ui);
                    hint(ui, p, t("JSON phải là đối tượng; TOML không có null"));
                }
            }
            Fmt::Query => {
                kit::seg(ui, p, &mut o.qs_dir, &[(Dir::A2B, "Query → JSON"), (Dir::B2A, "JSON → Query")]);
                if self.opts.qs_dir == Dir::A2B {
                    self.json_out_opts(ui, p);
                    self.sort_check(ui);
                    hint(ui, p, t("Nhận URL, query string, mỗi tham số một dòng hoặc multipart/form-data"));
                } else {
                    ui.checkbox(&mut self.opts.qs_plus, t("Khoảng trắng thành +"));
                    self.sort_check(ui);
                }
            }
        }
    }

    /// "Sort keys" for the converters.
    fn sort_check(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.opts.sort_keys, t("Sắp xếp khóa")).on_hover_text(t("Xếp khóa của mọi đối tượng theo thứ tự chữ cái (danh sách giữ nguyên thứ tự)"));
    }

    fn panes(&mut self, ui: &mut egui::Ui, p: &Palette, page: egui::Rect) {
        let full = egui::Rect::from_min_max(egui::pos2(page.left(), ui.available_rect_before_wrap().top()), page.max);
        let area = egui::Rect::from_min_max(full.min + egui::vec2(12.0, 10.0), full.max - egui::vec2(12.0, 12.0));
        if area.width() < 60.0 || area.height() < 60.0 {
            return;
        }
        let gap = 10.0;
        let (a, b) = if area.width() >= 760.0 {
            let w = (area.width() - gap) / 2.0;
            (egui::Rect::from_min_size(area.min, egui::vec2(w, area.height())), egui::Rect::from_min_max(egui::pos2(area.min.x + w + gap, area.min.y), area.max))
        } else {
            let h = (area.height() - gap) / 2.0;
            (egui::Rect::from_min_size(area.min, egui::vec2(area.width(), h)), egui::Rect::from_min_max(egui::pos2(area.min.x, area.min.y + h + gap), area.max))
        };
        let (lin, lout) = langs(&self.opts);
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(a).layout(egui::Layout::top_down(egui::Align::Min)));
        self.input_pane(&mut left, p, a, lin);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(egui::Layout::top_down(egui::Align::Min)));
        self.output_pane(&mut right, p, b, lout);
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ui.painter().clone().with_layer_id(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("tb-format-drop")));
            painter.rect(area, 8.0, p.bg.gamma_multiply(0.9), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            painter.text(area.center(), egui::Align2::CENTER_CENTER, t("Thả tệp để mở vào ô đầu vào"), egui::FontId::proportional(15.0), p.accent);
        }
        ui.allocate_rect(full, egui::Sense::hover());
    }

    /// The card of a pane and its 34 px header row; gives the body rect.
    fn pane_frame(ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, title: &str, lang: syntax::Lang, right: impl FnOnce(&mut egui::Ui)) -> egui::Rect {
        ui.painter().rect(rect, 8.0, p.bg, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        let head = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 34.0));
        ui.painter().hline(head.x_range().shrink(1.0), head.bottom(), Stroke::new(1.0, p.border));
        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(egui::vec2(10.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.set_clip_rect(head.intersect(ui.clip_rect()));
        row.label(RichText::new(title).size(12.5).strong().color(p.fg));
        // Painted here at its own height: `kit::badge` is a frame, and a frame in a centred row
        // stretches to the row's full 34 px.
        let galley = row.fonts_mut(|f| f.layout_no_wrap(lang.name().to_string(), egui::FontId::proportional(11.0), p.fg2));
        let (pill, _) = row.allocate_exact_size(egui::vec2(galley.size().x + 12.0, 18.0), egui::Sense::hover());
        row.painter().rect_filled(pill, 9.0, p.bg3);
        row.painter().galley(pill.center() - galley.size() / 2.0, galley, p.fg2);
        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
        egui::Rect::from_min_max(egui::pos2(rect.min.x + 1.0, head.bottom() + 1.0), rect.max - egui::vec2(1.0, 1.0))
    }

    fn input_pane(&mut self, ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, lang: syntax::Lang) {
        let (lines, chars) = self.in_counts.get(self.in_rev, &self.input);
        let file = self.file_name.clone();
        let body = Self::pane_frame(ui, p, rect, t("Đầu vào"), lang, |ui| {
            head_text(ui, &tf(format!("{lines} dòng · {chars} ký tự")), "", p.fg3);
            if let Some(name) = file {
                head_text(ui, &name, &name, p.fg2);
            }
        });
        let ctx = ui.ctx().clone();
        let id = egui::Id::NULL.with(INPUT_ID);
        let goto = self.goto.take();
        if let Some(idx) = goto {
            let mut st = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
            st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(idx))));
            egui::TextEdit::store_state(&ctx, id, st);
            ctx.memory_mut(|m| m.request_focus(id));
        }
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink(6.0)).layout(egui::Layout::top_down(egui::Align::Min)));
        let font = egui::FontId::monospace(12.5);
        let (dark, fg) = (p.dark, p.fg);
        // The field may change its text while it is being shown, before the revision is bumped:
        // on a frame with any input but a moving pointer the cache compares the text itself.
        let quiet = ctx.input(|i| i.events.iter().all(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::PointerGone | egui::Event::MouseWheel { .. })));
        let rev = self.in_rev;
        let cache = &mut self.hl_in;
        let wrap = self.opts.wrap;
        let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_w: f32| {
            let mut job = if quiet { cache.get_versioned(rev, buf.as_str(), lang, dark, fg, &font) } else { cache.get(buf.as_str(), lang, dark, fg, &font) };
            job.wrap.max_width = if wrap { wrap_w } else { f32::INFINITY };
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let size = inner.available_size();
        let was_blank = self.input.trim().is_empty();
        let resp = egui::ScrollArea::new([!wrap, true]).id_salt("tb-format-in").auto_shrink(false).show(&mut inner, |ui| {
            let out = egui::TextEdit::multiline(&mut self.input)
                .id(id)
                .code_editor()
                .frame(egui::Frame::NONE)
                .desired_width(f32::INFINITY)
                .min_size(size - egui::vec2(12.0, 12.0))
                .hint_text(t("Dán hoặc gõ mã vào đây…"))
                .layouter(&mut lay)
                .show(ui);
            if let Some(idx) = goto {
                // egui follows the cursor only when a key or the mouse moved it, so an error
                // further down stayed out of sight.
                let at = out.galley.pos_from_cursor(CCursor::new(idx)).translate(out.galley_pos.to_vec2());
                ui.scroll_to_rect(at.expand2(egui::vec2(40.0, 0.0)), Some(egui::Align::Center));
            }
            out.response.response
        });
        if resp.inner.changed() {
            self.in_rev += 1;
        }
        // A paste into the blank input picks the mode (see `paste_mode`, run in `ui`).
        if was_blank && resp.inner.changed() && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))) {
            self.pasted = true;
        }
    }

    fn output_pane(&mut self, ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, lang: syntax::Lang) {
        let ctx = ui.ctx().clone();
        let ok = self.has_output();
        let (lines, chars) = self.out_counts.get(self.out_rev, &self.output);
        let (pending, ms) = (self.pending, self.ms);
        let (in_bytes, out_bytes) = (self.input.len(), self.output.len());
        let mut copy = false;
        let mut show_diff = self.show_diff;
        let title = if show_diff { t("Khác biệt") } else { t("Kết quả") };
        let body = Self::pane_frame(ui, p, rect, title, if show_diff { syntax::Lang::Diff } else { lang }, |ui| {
            if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", "")).on_hover_text(t("Sao chép kết quả (Ctrl+Shift+C)")).on_disabled_hover_text(t("Chưa có kết quả để sao chép")).clicked() {
                copy = true;
            }
            if kit::icon_btn_on(ui, p, "diff", t("Xem khác biệt giữa đầu vào và kết quả (Ctrl+D)"), show_diff).clicked() {
                show_diff = !show_diff;
            }
            if pending {
                kit::spinner(ui, 13.0, p.accent);
            } else if ok {
                head_text(ui, &tf(format!("{lines} dòng · {chars} ký tự · {ms:.1} ms")), "", p.fg3);
                // How much smaller (or bigger) the output is than the input.
                if let Some(pct) = size_delta_pct(in_bytes, out_bytes).filter(|&x| x != 0) {
                    let txt = format!("{}{}%", if pct < 0 { "−" } else { "+" }, pct.abs());
                    let col = if pct < 0 { crate::theme::readable(kit::GREEN, p.bg, p.fg, 4.5) } else { p.fg3 };
                    head_text(ui, &txt, &tf(format!("Kích thước: {} → {}", crate::tb_json::human_bytes(in_bytes), crate::tb_json::human_bytes(out_bytes))), col);
                }
            }
        });
        self.show_diff = show_diff;
        if copy {
            self.copy_output(&ctx);
        }
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink(6.0)).layout(egui::Layout::top_down(egui::Align::Min)));
        if self.input.trim().is_empty() {
            let mut load = false;
            let title = RichText::new(t("Chưa có gì để định dạng")).size(14.0).strong().color(p.fg);
            let help = t("Dán mã vào ô đầu vào — kết quả hiện ngay tại đây.");
            // The full empty state is about 220 px tall: in the stacked panes of a small window
            // its text and button fell out of the card, so there the icon is left out.
            if inner.available_height() >= 230.0 {
                kit::empty_state(&mut inner, p, "braces", title, help, |ui| {
                    load = kit::btn(ui, p, "snippet", t("Nạp ví dụ")).clicked();
                });
            } else {
                inner.vertical_centered(|ui| {
                    ui.add_space(((ui.available_height() - 88.0) / 2.0).max(0.0));
                    ui.label(title);
                    ui.label(RichText::new(help).color(p.fg2));
                    ui.add_space(6.0);
                    load = kit::btn(ui, p, "snippet", t("Nạp ví dụ")).clicked();
                });
            }
            if load {
                self.load_sample();
            }
            return;
        }
        if let Some(e) = self.error.clone() {
            let mut go = false;
            let red = crate::theme::readable(kit::RED, p.bg, p.fg, 4.5);
            let excerpt = self.excerpt.clone();
            egui::Frame::new().fill(kit::RED.gamma_multiply(if p.dark { 0.18 } else { 0.1 })).stroke(Stroke::new(1.0, kit::RED.gamma_multiply(0.6))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(&mut inner, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tf(format!("Dòng {}, cột {}", e.line, e.col))).strong().color(red));
                    ui.label(RichText::new(&e.msg).color(p.fg));
                    if kit::btn(ui, p, "arrow-left", t("Đến vị trí lỗi")).clicked() {
                        go = true;
                    }
                });
                // The line itself with a caret under the column.
                if let Some((line, caret)) = excerpt {
                    ui.add_space(4.0);
                    egui::ScrollArea::horizontal().id_salt("tb-format-err-line").show(ui, |ui| {
                        let mut job = egui::text::LayoutJob::default();
                        let font = egui::FontId::monospace(12.0);
                        job.append(&line, 0.0, egui::TextFormat::simple(font.clone(), p.fg2));
                        job.append(&format!("\n{}^", " ".repeat(caret)), 0.0, egui::TextFormat::simple(font, red));
                        ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                    });
                }
            });
            if go {
                self.goto = Some(e.index);
            }
            inner.add_space(6.0);
            if self.output.is_empty() {
                return;
            }
            inner.label(RichText::new(t("Kết quả lần trước:")).size(11.5).color(p.fg3));
        }
        if self.pending && self.output.is_empty() {
            if is_slow(&inner, self.pending_since) {
                kit::loading(&mut inner, p, t("Đang định dạng…"));
            }
            return;
        }
        let stale = self.error.is_some();
        if self.show_diff && !stale {
            self.diff_view(&mut inner, p);
            return;
        }
        let font = egui::FontId::monospace(12.5);
        let (dark, fg, dim) = (p.dark, p.fg, p.fg3);
        let rev = self.out_rev;
        let cache = &mut self.hl_out;
        let wrap = self.opts.wrap;
        let mut lay = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_w: f32| {
            let mut job = if stale { egui::text::LayoutJob::simple(buf.as_str().to_string(), font.clone(), dim, f32::INFINITY) } else { cache.get_versioned(rev, buf.as_str(), lang, dark, fg, &font) };
            job.wrap.max_width = if wrap { wrap_w } else { f32::INFINITY };
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let size = inner.available_size();
        let mut text = self.output.as_str();
        egui::ScrollArea::new([!wrap, true]).id_salt("tb-format-out").auto_shrink(false).show(&mut inner, |ui| {
            ui.add(egui::TextEdit::multiline(&mut text).code_editor().frame(egui::Frame::NONE).desired_width(f32::INFINITY).min_size(size - egui::vec2(12.0, 12.0)).layouter(&mut lay));
        });
    }

    /// Takes in a finished comparison and starts one when the texts changed since the last: on a
    /// thread, as two big texts with little in common take seconds. One runs at a time.
    fn update_diff(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        if let Some(job) = &self.diff_job {
            match job.rx.try_recv() {
                Ok(c) => {
                    self.diff = Some(c);
                    self.diff_at = None;
                    self.diff_job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.diff_failed = Some(job.key);
                    self.diff_job = None;
                }
                Err(TryRecvError::Empty) => return,
            }
        }
        let key = (self.in_rev, self.out_rev);
        // While a job runs the output is still that of an older input.
        if self.pending || self.diff_failed == Some(key) || self.diff.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        let (tx, rx) = channel();
        let (a, b, c) = (self.input.clone(), self.output.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("tb-format-diff".into()).spawn(move || {
            let made = std::panic::catch_unwind(|| {
                let diff = crate::tb_diff::engine::diff_texts(&a, &b, Default::default());
                let longest = diff.left.iter().chain(&diff.right).map(|l| diff_line_width(l)).max().unwrap_or(0);
                Changes { key, diff, longest }
            });
            if let Ok(made) = made {
                let _ = tx.send(made);
            }
            // Closed before the repaint, so a panic is seen then and not on some later frame.
            drop(tx);
            c.request_repaint();
        });
        match spawned {
            Ok(_) => self.diff_job = Some(DiffJob { key, rx, since: ctx.input(|i| i.time) }),
            Err(_) => self.diff_failed = Some(key),
        }
    }

    /// Moves to the next / previous change of the diff.
    fn go_change(&mut self, forward: bool) {
        let Some(c) = &self.diff else { return };
        self.diff_at = step_change(self.diff_at, c.diff.ublocks.len(), forward);
        self.diff_scroll = self.diff_at.map(|i| c.diff.ublocks[i].start as usize);
    }

    /// The input and the output as one unified diff: removed lines red, added lines green.
    fn diff_view(&mut self, ui: &mut egui::Ui, p: &Palette) {
        self.update_diff(&ui.ctx().clone());
        if self.diff_failed == Some((self.in_rev, self.out_rev)) {
            ui.label(RichText::new(t("Lỗi nội bộ của bộ định dạng")).color(crate::theme::readable(kit::RED, p.bg, p.fg, 4.5)));
            return;
        }
        if self.diff.is_none() {
            if self.diff_job.as_ref().is_some_and(|j| is_slow(ui, j.since)) {
                kit::loading(ui, p, t("Đang so sánh…"));
            }
            return;
        }
        let (next, prev) = ui.input_mut(|i| {
            // Shift+F7 first: F7 alone would match it too.
            let prev = i.consume_key(egui::Modifiers::SHIFT, egui::Key::F7);
            (i.consume_key(egui::Modifiers::NONE, egui::Key::F7), prev)
        });
        if next || prev {
            self.go_change(next);
        }
        let busy = self.diff_job.is_some();
        let Some(Changes { diff: d, longest, .. }) = &self.diff else { return };
        if d.added == 0 && d.removed == 0 {
            kit::empty_state(ui, p, "ok", RichText::new(t("Không có khác biệt")).size(14.0).strong().color(p.fg), t("Đầu vào đã đúng như kết quả định dạng."), |_| {});
            return;
        }
        let mut step = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("+{}", d.added)).size(12.0).strong().color(crate::theme::readable(kit::GREEN, p.bg, p.fg, 4.5)));
            ui.label(RichText::new(format!("−{}", d.removed)).size(12.0).strong().color(crate::theme::readable(kit::RED, p.bg, p.fg, 4.5)));
            let count = tf(format!("{} thay đổi", d.ublocks.len()));
            let count = match self.diff_at {
                Some(i) => format!("{}/{count}", i + 1),
                None => count,
            };
            ui.label(RichText::new(count).size(11.5).color(p.fg3));
            if kit::icon_btn(ui, p, "chevron-up", t("Thay đổi trước (Shift+F7)")).clicked() {
                step = Some(false);
            }
            if kit::icon_btn(ui, p, "chevron-down", t("Thay đổi kế tiếp (F7)")).clicked() {
                step = Some(true);
            }
            if busy {
                kit::spinner(ui, 13.0, p.accent);
            }
        });
        ui.add_space(4.0);
        let font = egui::FontId::monospace(12.5);
        let row_h = 18.0;
        let current = self.diff_at.and_then(|i| d.ublocks.get(i)).cloned();
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let nums = (d.left.len().max(d.right.len()).max(1) as f32).log10().floor() + 1.0;
        let num_w = nums * char_w + 8.0;
        let gutter = num_w * 2.0 + char_w * 2.0 + 6.0;
        let width = (gutter + *longest as f32 * char_w + 12.0).max(ui.available_width());
        let (add_bg, del_bg) = (kit::GREEN.gamma_multiply(if p.dark { 0.2 } else { 0.16 }), kit::RED.gamma_multiply(if p.dark { 0.2 } else { 0.14 }));
        // The coloured rows of a change touch: the usual spacing striped it.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::both().id_salt("tb-format-diff").auto_shrink(false);
        if let Some(line) = self.diff_scroll.take() {
            // A few lines of context stay above the change.
            area = area.vertical_scroll_offset(line.saturating_sub(3) as f32 * row_h);
        }
        area.show_rows(ui, row_h, d.ulines.len(), |ui, range| {
            for (k, u) in range.clone().zip(&d.ulines[range]) {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
                let painter = ui.painter();
                let (bg, sign_c) = match u.sign {
                    b'+' => (add_bg, kit::GREEN),
                    b'-' => (del_bg, kit::RED),
                    _ => (egui::Color32::TRANSPARENT, p.fg3),
                };
                if bg != egui::Color32::TRANSPARENT {
                    painter.rect_filled(rect, 0.0, bg);
                }
                if current.as_ref().is_some_and(|c| c.contains(&(k as u32))) {
                    // The change F7 is on: a bar at the visible left edge.
                    let x = ui.clip_rect().left().max(rect.left());
                    painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(x + 3.0, rect.bottom())), 0.0, p.accent);
                }
                let y = rect.center().y;
                let num = |n: Option<u32>| n.map(|n| (n + 1).to_string()).unwrap_or_default();
                painter.text(egui::pos2(rect.left() + num_w - 4.0, y), egui::Align2::RIGHT_CENTER, num(u.l), font.clone(), p.fg3);
                painter.text(egui::pos2(rect.left() + num_w * 2.0 - 4.0, y), egui::Align2::RIGHT_CENTER, num(u.r), font.clone(), p.fg3);
                painter.text(egui::pos2(rect.left() + num_w * 2.0 + 2.0, y), egui::Align2::LEFT_CENTER, (u.sign as char).to_string(), font.clone(), sign_c);
                let line = match (u.sign, u.l, u.r) {
                    (b'+', _, Some(r)) => d.right.get(r as usize),
                    (_, Some(l), _) => d.left.get(l as usize),
                    (_, _, Some(r)) => d.right.get(r as usize),
                    _ => None,
                };
                if let Some(line) = line {
                    painter.text(egui::pos2(rect.left() + gutter, y), egui::Align2::LEFT_CENTER, diff_line(line), font.clone(), p.fg);
                }
            }
        });
        if let Some(forward) = step {
            self.go_change(forward);
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql(s: &str) -> String {
        format_sql(s, &SqlOpts { dialect: Dialect::MySql, case: KwCase::Upper, indent: Indent::Two, one_col: true }).unwrap()
    }

    fn sql_d(s: &str, d: Dialect) -> Result<String, FmtError> {
        format_sql(s, &SqlOpts { dialect: d, case: KwCase::Upper, indent: Indent::Two, one_col: true })
    }

    #[test]
    fn sql_basic_clauses() {
        assert_eq!(sql("select a, b from t where x = 1 and y = 2 order by a desc"), "SELECT\n  a,\n  b\nFROM t\nWHERE x = 1\n  AND y = 2\nORDER BY a DESC\n");
    }

    #[test]
    fn sql_strings_with_keywords_untouched() {
        let out = sql("select 'select from where, and' as s, \"from\" from t where name = 'a; b'");
        assert!(out.contains("'select from where, and' AS s"), "{out}");
        assert!(out.contains("WHERE name = 'a; b'"), "{out}");
        assert_eq!(out.matches(";").count(), 1);
    }

    #[test]
    fn sql_one_column_off_and_lower_case() {
        let out = format_sql("SELECT a, b FROM t", &SqlOpts { dialect: Dialect::MySql, case: KwCase::Lower, indent: Indent::Four, one_col: false }).unwrap();
        assert_eq!(out, "select a, b\nfrom t\n");
    }

    #[test]
    fn sql_subquery_and_join() {
        let out = sql("select u.id from users u left outer join orders o on o.uid = u.id and o.ok = 1 where u.id in (select id from vip)");
        assert_eq!(out, "SELECT\n  u.id\nFROM users u\nLEFT OUTER JOIN orders o\n  ON o.uid = u.id\n  AND o.ok = 1\nWHERE u.id IN (\n  SELECT\n    id\n  FROM vip\n)\n");
    }

    #[test]
    fn sql_functions_between_and_signs() {
        let out = sql("select count(*), max(a) from t where a between 1 and 5 and b = -1");
        assert_eq!(out, "SELECT\n  COUNT(*),\n  MAX(a)\nFROM t\nWHERE a BETWEEN 1 AND 5\n  AND b = -1\n");
    }

    #[test]
    fn sql_postgres_dollar_quotes_casts_nested_comments() {
        let src = "/* outer /* inner; select */ still */ select $$ select 1; from $$ :: text, x::int, $1 from t; select 2";
        let out = sql_d(src, Dialect::Postgres).unwrap();
        assert!(out.starts_with("/* outer /* inner; select */ still */\nSELECT"), "{out}");
        assert!(out.contains("$$ select 1; from $$::text"), "{out}");
        assert!(out.contains("x::INT"), "{out}");
        assert!(out.contains("$1"), "{out}");
        assert!(out.contains(";\n\nSELECT\n  2\n"), "{out}");
        // A tagged dollar quote with $$ inside.
        let out = sql_d("select $fn$ a $$ b $fn$", Dialect::Postgres).unwrap();
        assert!(out.contains("$fn$ a $$ b $fn$"), "{out}");
    }

    #[test]
    fn sql_mysql_comments_and_backslash_strings() {
        // MySQL block comments do not nest: the first */ ends it.
        let out = sql("# note\nselect 'it\\'s' from `order` -- tail\nwhere /* a /* b */ x = 1");
        assert!(out.starts_with("# note\nSELECT\n  'it\\'s'\nFROM `order` -- tail\nWHERE /* a /* b */ x = 1"), "{out}");
    }

    #[test]
    fn sql_server_brackets_top_and_vars() {
        let out = sql_d("select top 10 [select], @id from dbo.[order table] where #tmp.x = @@rowcount", Dialect::SqlServer).unwrap();
        assert_eq!(out, "SELECT TOP 10\n  [select],\n  @id\nFROM dbo.[order table]\nWHERE #tmp.x = @@rowcount\n");
    }

    #[test]
    fn sql_insert_update_create() {
        assert_eq!(sql("insert into t (a, b) values (1, 'x'), (2, 'y')"), "INSERT INTO t (a, b)\nVALUES\n  (1, 'x'),\n  (2, 'y')\n");
        assert_eq!(sql("update t set a = 1, b = 2 where id = 3"), "UPDATE t\nSET\n  a = 1,\n  b = 2\nWHERE id = 3\n");
        assert_eq!(sql("create table t (id int primary key, name varchar(20) not null)"), "CREATE TABLE t (\n  id INT PRIMARY KEY,\n  name VARCHAR(20) NOT NULL\n)\n");
    }

    #[test]
    fn sql_errors_have_positions() {
        let e = sql_d("select 1\nfrom t where a = 'open", Dialect::MySql).unwrap_err();
        assert_eq!((e.line, e.col), (2, 18));
        let e = sql_d("select (1 from t", Dialect::MySql).unwrap_err();
        assert_eq!((e.line, e.col), (1, 8));
        let e = sql_d("select 1)", Dialect::MySql).unwrap_err();
        assert_eq!((e.line, e.col), (1, 9));
        let e = sql_d("select /* x", Dialect::Postgres).unwrap_err();
        assert_eq!((e.line, e.col), (1, 8));
        let e = sql_d("select $a$ x", Dialect::Postgres).unwrap_err();
        assert_eq!((e.line, e.col), (1, 8));
    }

    #[test]
    fn xml_pretty_keeps_cdata_comments_attrs() {
        let src = "<?xml version=\"1.0\"?><a x=\"1 > 0\"   y='q'><b>text</b><c><![CDATA[ <not> a tag ]]></c><!-- <d> --><e/></a>";
        let out = markup_pretty(src, false, Indent::Two).unwrap();
        assert_eq!(out, "<?xml version=\"1.0\"?>\n<a x=\"1 > 0\" y='q'>\n  <b>text</b>\n  <c><![CDATA[ <not> a tag ]]></c>\n  <!-- <d> -->\n  <e/>\n</a>\n");
    }

    #[test]
    fn xml_minify() {
        let src = "<a>\n  <b>  hi   there </b>\n  <!-- gone -->\n  <c><![CDATA[  keep  ]]></c>\n</a>\n";
        assert_eq!(markup_minify(src, false).unwrap(), "<a><b>hi there</b><c><![CDATA[  keep  ]]></c></a>");
    }

    #[test]
    fn xml_errors() {
        let e = markup_pretty("<a>\n  <b></c>\n</a>", false, Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (2, 6));
        let e = markup_pretty("<a>\n<b>", false, Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (2, 1));
        let e = markup_pretty("<a><![CDATA[ x </a>", false, Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 4));
        let e = markup_pretty("<a x=1/>", false, Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 6));
    }

    #[test]
    fn html_void_raw_and_inline() {
        let src = "<div><p>Hi <b>you</b>!<br>next</p><img src=x.png><script>if (a<b) s = \"</div>\";</script><ul><li>one<li>two</ul></div>";
        let out = markup_pretty(src, true, Indent::Two).unwrap();
        assert_eq!(
            out,
            "<div>\n  <p>Hi <b>you</b>!<br>next</p>\n  <img src=\"x.png\">\n  <script>if (a<b) s = \"</div>\";</script>\n  <ul>\n    <li>one</li>\n    <li>two</li>\n  </ul>\n</div>\n"
        );
        assert_eq!(markup_minify("<p>a <b>b</b> <i>c</i></p>\n<p> x </p>", true).unwrap(), "<p>a <b>b</b> <i>c</i></p><p>x</p>");
    }

    #[test]
    fn css_pretty_and_minify() {
        let src = "@media (max-width: 600px){.a,.b>h1{color:red;margin:0 auto}}a:hover{background:url(data:image/png;base64,xx);content:\"; } {\"}/* c */";
        let out = css_pretty(src, Indent::Two).unwrap();
        assert_eq!(
            out,
            "@media (max-width: 600px) {\n  .a,\n  .b>h1 {\n    color: red;\n    margin: 0 auto;\n  }\n}\n\na:hover {\n  background: url(data:image/png;base64,xx);\n  content: \"; } {\";\n}\n\n/* c */\n"
        );
        let min = css_minify(&out).unwrap();
        assert_eq!(min, "@media (max-width:600px){.a,.b>h1{color:red;margin:0 auto}}a:hover{background:url(data:image/png;base64,xx);content:\"; } {\"}");
        assert_eq!(css_minify("a :hover { width: calc(1px + 2px) ; }").unwrap(), "a :hover{width:calc(1px + 2px)}");
    }

    #[test]
    fn css_errors() {
        let e = css_pretty("a {\n  color: red;\n", Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 3));
        let e = css_pretty("a { }\n}", Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (2, 1));
        let e = css_pretty("a { content: \"x;\n}", Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 14));
    }

    #[test]
    fn yaml_maps_lists_scalars() {
        let src = "# top\nname: demo # trailing\ncount: 3\nratio: .5\nhex: 0x1F\nzip: 007\non: yes\nnothing:\nquoted: 'it''s # not a comment'\ndq: \"a\\tb\"\nurl: http://x.y/z\nlist:\n- a\n- 2\nflow: [1, \"two\", {k: v}]\n";
        let v = parse_yaml(src).unwrap();
        let J::Obj(m) = &v else { panic!() };
        let get = |k: &str| m.iter().find(|(x, _)| x == k).unwrap().1.clone();
        assert_eq!(get("name"), J::Str("demo".into()));
        assert_eq!(get("count"), J::Num("3".into()));
        assert_eq!(get("ratio"), J::Num("0.5".into()));
        assert_eq!(get("hex"), J::Num("31".into()));
        assert_eq!(get("zip"), J::Str("007".into()));
        assert_eq!(get("on"), J::Str("yes".into()));
        assert_eq!(get("nothing"), J::Null);
        assert_eq!(get("quoted"), J::Str("it's # not a comment".into()));
        assert_eq!(get("dq"), J::Str("a\tb".into()));
        assert_eq!(get("url"), J::Str("http://x.y/z".into()));
        assert_eq!(get("list"), J::Arr(vec![J::Str("a".into()), J::Num("2".into())]));
        assert_eq!(get("flow"), J::Arr(vec![J::Num("1".into()), J::Str("two".into()), J::Obj(vec![("k".into(), J::Str("v".into()))])]));
    }

    #[test]
    fn yaml_list_of_maps_and_nested() {
        let src = "---\nservers:\n  - host: a\n    ports:\n      - 80\n      - 443\n  -   host: b\n      tags: [x]\n  - - nested\n    - list\n  -\n    late: true\n";
        let json = yaml_to_json(src, Indent::Two).unwrap();
        assert_eq!(
            json,
            "{\n  \"servers\": [\n    {\n      \"host\": \"a\",\n      \"ports\": [\n        80,\n        443\n      ]\n    },\n    {\n      \"host\": \"b\",\n      \"tags\": [\n        \"x\"\n      ]\n    },\n    [\n      \"nested\",\n      \"list\"\n    ],\n    {\n      \"late\": true\n    }\n  ]\n}\n"
        );
    }

    #[test]
    fn yaml_block_scalars() {
        let src = "lit: |\n  line one\n    indented # kept\n\n  last\nfold: >-\n  a\n  b\n\n  c\nnext: 1\n";
        let v = parse_yaml(src).unwrap();
        assert_eq!(
            v,
            J::Obj(vec![("lit".into(), J::Str("line one\n  indented # kept\n\nlast\n".into())), ("fold".into(), J::Str("a b\nc".into())), ("next".into(), J::Num("1".into()))])
        );
    }

    #[test]
    fn yaml_unsupported_features_are_reported() {
        let e = parse_yaml("a: &x 1\nb: *x\n").unwrap_err();
        assert_eq!((e.line, e.col), (1, 4));
        assert!(e.msg.contains('&'));
        let e = parse_yaml("a: 1\nb: *x\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 4));
        assert!(e.msg.contains('*'));
        let e = parse_yaml("a: !!str 1\n").unwrap_err();
        assert!(e.msg.contains('!'));
        let e = parse_yaml("a: 1\n---\nb: 2\n").unwrap_err();
        assert_eq!(e.line, 2);
        let e = parse_yaml("a: plain\n  continued\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 3));
        let e = parse_yaml("a: [1, 2\nb: 3\n").unwrap_err();
        assert_eq!(e.line, 1);
        let e = parse_yaml("a:\n\tb: 1\n").unwrap_err();
        assert_eq!(e.line, 2);
        let e = parse_yaml("a: 1\na: 2\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 1));
        let e = parse_yaml("a: 1\n  b: 2\n").unwrap_err();
        assert_eq!(e.line, 2);
        let e = parse_yaml("? complex\n").unwrap_err();
        assert!(e.msg.contains('?'));
    }

    #[test]
    fn json_yaml_round_trip() {
        let src = r##"{"name":"x: y","n":-1.5e3,"empty":"","t":"true","list":[{"a":1,"b":[]},{"c":{}}],"multi":"one\ntwo\n","raw":"no\ttab","nested":[[1,2],[3]],"null":null,"#k":"v"}"##;
        let v = parse_json(src).unwrap();
        let y = to_yaml(&v);
        assert!(y.contains("name: \"x: y\""), "{y}");
        assert!(y.contains("multi: |\n  one\n  two"), "{y}");
        assert!(y.contains("list:\n  - a: 1\n    b: []\n  - c: {}"), "{y}");
        assert_eq!(parse_yaml(&y).unwrap(), v, "{y}");
    }

    #[test]
    fn json_errors_have_positions() {
        let e = parse_json("{\n  \"a\": 1,\n}").unwrap_err();
        assert_eq!((e.line, e.col), (3, 1));
        let e = parse_json("[1, 2 3]").unwrap_err();
        assert_eq!((e.line, e.col), (1, 7));
        let e = parse_json("{\"a\": tru}").unwrap_err();
        assert_eq!((e.line, e.col), (1, 7));
        let e = parse_json("\"abc").unwrap_err();
        assert_eq!((e.line, e.col), (1, 1));
        assert_eq!(parse_json("{\"a\":\"\\ud83d\\ude00\"}").unwrap(), J::Obj(vec![("a".into(), J::Str("😀".into()))]));
    }

    #[test]
    fn query_to_json() {
        let out = qs_to_json("https://x.io/p?q=r%C3%BAst+lang&tags[]=a&tags[]=b&f[s]=open&f[o][]=1&dup=1&dup=2&flag#frag", Indent::Two).unwrap();
        let v = parse_json(&out).unwrap();
        assert_eq!(
            v,
            J::Obj(vec![
                ("q".into(), J::Str("rúst lang".into())),
                ("tags".into(), J::Arr(vec![J::Str("a".into()), J::Str("b".into())])),
                ("f".into(), J::Obj(vec![("s".into(), J::Str("open".into())), ("o".into(), J::Arr(vec![J::Str("1".into())]))])),
                ("dup".into(), J::Arr(vec![J::Str("1".into()), J::Str("2".into())])),
                ("flag".into(), J::Str("".into())),
            ])
        );
        // List of objects, one parameter per line.
        let v = parse_json(&qs_to_json("a[0][x]=1\na[0][y]=2\na[1][x]=3", Indent::Two).unwrap()).unwrap();
        assert_eq!(
            v,
            J::Obj(vec![("a".into(), J::Arr(vec![J::Obj(vec![("x".into(), J::Str("1".into())), ("y".into(), J::Str("2".into()))]), J::Obj(vec![("x".into(), J::Str("3".into()))])]))])
        );
        let e = qs_to_json("a=1&b=%zz", Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 7));
    }

    #[test]
    fn json_to_query_and_back() {
        let src = r#"{"q":"rust lang & co","page":2,"tags":["a","b"],"f":{"s":"open"},"list":[{"x":1}],"none":null,"ok":true}"#;
        let qs = json_to_qs(src, true).unwrap();
        assert_eq!(qs, "q=rust+lang+%26+co&page=2&tags[]=a&tags[]=b&f[s]=open&list[0][x]=1&none=&ok=true\n");
        assert_eq!(json_to_qs(r#"{"a b":"c d"}"#, false).unwrap(), "a%20b=c%20d\n");
        let back = parse_json(&qs_to_json(&qs, Indent::Two).unwrap()).unwrap();
        let J::Obj(m) = back else { panic!() };
        assert_eq!(m[0].1, J::Str("rust lang & co".into()));
        assert!(json_to_qs("[1]", true).is_err());
    }

    #[test]
    fn multipart_to_json_works() {
        let body = "--XyZ\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello\r\nworld\r\n--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\ndata\r\n--XyZ--\r\n";
        let v = parse_json(&qs_to_json(body, Indent::Two).unwrap()).unwrap();
        assert_eq!(v, J::Obj(vec![("title".into(), J::Str("Hello\nworld".into())), ("file".into(), J::Str("@a.txt".into()))]));
    }

    #[test]
    fn run_dispatches_and_empty_is_empty() {
        let mut o = Opts::default();
        assert_eq!(run("   ", &o).unwrap(), "");
        o.fmt = Fmt::Yaml;
        o.yaml_dir = Dir::B2A;
        assert_eq!(run("{\"a\":[1,2]}", &o).unwrap(), "a:\n  - 1\n  - 2\n");
        o.fmt = Fmt::Css;
        o.css_min = true;
        assert_eq!(run("a { color : red ; }", &o).unwrap(), "a{color:red}");
        // Every sample formats without an error.
        for fmt in Fmt::ALL {
            for flip in [false, true] {
                let mut o = Opts { fmt, ..Opts::default() };
                if flip {
                    o.markup = Markup::Html;
                    o.yaml_dir = Dir::B2A;
                    o.qs_dir = Dir::B2A;
                    o.toml_dir = Dir::B2A;
                }
                assert!(run(sample(&o), &o).is_ok(), "{fmt:?} {flip}: {:?}", run(sample(&o), &o));
                // And minified.
                o.sql_min = true;
                o.markup_min = true;
                o.css_min = true;
                o.json_min = true;
                assert!(run(sample(&o), &o).is_ok(), "{fmt:?} {flip} min");
            }
        }
    }

    #[test]
    fn toml_to_json_basics() {
        let src = "# c\ntitle = \"T\" # trailing\nn = 1_000\nh = 0xff\nf = -2.5e3\nok = true\nd = 1979-05-27T07:32:00Z\nd2 = 1979-05-27 07:32:00\nt = 07:32:00\ninf = +inf\nlit = 'C:\\path'\nesc = \"a\\tb\\u00e9\"\narr = [\n  1, # one\n  2,\n]\ninl = { a = 1, b.c = \"x\" }\nsite.\"google.com\" = true\n";
        let v = parse_toml(src).unwrap();
        let J::Obj(m) = &v else { panic!() };
        let get = |k: &str| m.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("title"), J::Str("T".into()));
        assert_eq!(get("n"), J::Num("1000".into()));
        assert_eq!(get("h"), J::Num("255".into()));
        assert_eq!(get("f"), J::Num("-2.5e3".into()));
        assert_eq!(get("ok"), J::Bool(true));
        assert_eq!(get("d"), J::Str("1979-05-27T07:32:00Z".into()));
        assert_eq!(get("d2"), J::Str("1979-05-27 07:32:00".into()));
        assert_eq!(get("t"), J::Str("07:32:00".into()));
        assert_eq!(get("inf"), J::Str("+inf".into()));
        assert_eq!(get("lit"), J::Str("C:\\path".into()));
        assert_eq!(get("esc"), J::Str("a\tbé".into()));
        assert_eq!(get("arr"), J::Arr(vec![J::Num("1".into()), J::Num("2".into())]));
        assert_eq!(get("inl"), J::Obj(vec![("a".into(), J::Num("1".into())), ("b".into(), J::Obj(vec![("c".into(), J::Str("x".into()))]))]));
        assert_eq!(get("site"), J::Obj(vec![("google.com".into(), J::Bool(true))]));
    }

    #[test]
    fn toml_tables_arrays_of_tables_and_multiline_strings() {
        let src = "[a.b]\nx = 1\n[a]\ny = 2\n[[s]]\nn = \"p\"\n[s.sub]\nk = 1\n[[s]]\nn = \"q\"\n[s.sub]\nk = 2\n[m]\nbasic = \"\"\"\nl1\\\n   l2\"\"\"\nraw = '''\nx\\y'''\nq = \"\"\"say \"hi\\\"\"\"\"\n";
        let out = toml_to_json(src, Indent::Two).unwrap();
        let back = parse_json(&out).unwrap();
        let want = parse_json(r#"{"a":{"b":{"x":1},"y":2},"s":[{"n":"p","sub":{"k":1}},{"n":"q","sub":{"k":2}}],"m":{"basic":"l1l2","raw":"x\\y","q":"say \"hi\""}}"#).unwrap();
        assert_eq!(back, want);
    }

    #[test]
    fn toml_errors_have_positions() {
        let e = parse_toml("a = 1\na = 2\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 1));
        assert!(e.msg.contains("a"));
        let e = parse_toml("[t]\n[t]\n").unwrap_err();
        assert_eq!(e.line, 2);
        let e = parse_toml("x = \"open\n").unwrap_err();
        assert_eq!((e.line, e.col), (1, 5));
        let e = parse_toml("x = 1 2\n").unwrap_err();
        assert_eq!((e.line, e.col), (1, 7));
        assert!(parse_toml("x = 012\n").is_err());
        assert!(parse_toml("x = 1__0\n").is_err());
        assert!(parse_toml("x = .5\n").is_err());
        assert!(parse_toml("x =\n").is_err());
        assert!(parse_toml("a = 1\n[a]\n").is_err());
        assert!(parse_toml("x = [1, 2\n").is_err());
        assert!(parse_toml(&format!("x = {}{}", "[".repeat(600), "]".repeat(600))).is_err());
    }

    #[test]
    fn json_to_toml_and_back() {
        let src = r#"{"name":"x y","n":-3,"f":1.5,"ok":false,"tags":["a",1],"empty":{},"db":{"host":"h","inner":{"p":1}},"only":{"deep":{"k":"v"}},"srv":[{"id":1,"meta":{"z":true}},{"id":2}],"mixed":[{"a":1},2],"weird key":"q\"\n"}"#;
        let toml = json_to_toml(src).unwrap();
        assert!(toml.starts_with("name = \"x y\"\n"), "{toml}");
        assert!(toml.contains("\n[db]\nhost = \"h\"\n\n[db.inner]\np = 1\n"), "{toml}");
        assert!(toml.contains("\n[only.deep]\n") && !toml.contains("[only]\n"), "{toml}");
        assert!(toml.contains("\n[[srv]]\nid = 1\n\n[srv.meta]\nz = true\n\n[[srv]]\nid = 2\n"), "{toml}");
        assert!(toml.contains("mixed = [{ a = 1 }, 2]"), "{toml}");
        assert!(toml.contains("\"weird key\" = \"q\\\"\\n\""), "{toml}");
        fn sorted(v: J) -> J {
            match v {
                J::Obj(mut m) => {
                    m.sort_by(|a, b| a.0.cmp(&b.0));
                    J::Obj(m.into_iter().map(|(k, x)| (k, sorted(x))).collect())
                }
                J::Arr(a) => J::Arr(a.into_iter().map(sorted).collect()),
                x => x,
            }
        }
        assert_eq!(sorted(parse_toml(&toml).unwrap()), sorted(parse_json(src).unwrap()));
        // No null in TOML, and the root must be an object.
        assert!(json_to_toml(r#"{"a":{"b":null}}"#).unwrap_err().msg.contains("a.b"));
        assert!(json_to_toml("[1]").is_err());
    }

    #[test]
    fn minify_sql_and_json() {
        let o = SqlOpts { dialect: Dialect::Postgres, case: KwCase::Upper, indent: Indent::Two, one_col: true };
        let out = sql_minify("-- note\nselect a.id , count( * ) /* c */ from t a\nwhere x::int in ( 1 , 2 ) and s = 'a  -- b';\n", &o).unwrap();
        assert_eq!(out, "SELECT a.id,COUNT(*) FROM t a WHERE x::INT IN(1,2) AND s = 'a  -- b';\n");
        let my = SqlOpts { dialect: Dialect::MySql, ..o };
        assert_eq!(sql_minify("select /*+ INDEX(t i) */ 'a' 'b' from t", &my).unwrap(), "SELECT /*+ INDEX(t i) */ 'a' 'b' FROM t\n");
        assert_eq!(sql_minify("select a - -1", &my).unwrap(), "SELECT a - - 1\n");
        assert_eq!(minify_json("{ \"a\" : [ 1, { \"b\" : \"x y\" } ] }").unwrap(), "{\"a\":[1,{\"b\":\"x y\"}]}\n");
        let mut opts = Opts { fmt: Fmt::Yaml, json_min: true, ..Opts::default() };
        assert_eq!(run("a: [1, 2]\n", &opts).unwrap(), "{\"a\":[1,2]}\n");
        opts.fmt = Fmt::Toml;
        assert_eq!(run("a = 1\n[b]\nc = 'x'\n", &opts).unwrap(), "{\"a\":1,\"b\":{\"c\":\"x\"}}\n");
        assert!(opts.minified() && opts.json_out());
        opts.toml_dir = Dir::B2A;
        assert!(!opts.minified());
    }

    #[test]
    fn indentation_is_kept_per_mode_and_old_files_migrate() {
        let mut o = Opts::default();
        *o.indent_mut() = Indent::Four;
        o.fmt = Fmt::Css;
        assert_eq!(o.indent(), Indent::Two);
        *o.indent_mut() = Indent::Tab;
        o.fmt = Fmt::Sql;
        assert_eq!(o.indent(), Indent::Four);
        assert!(run("select a, b from t", &o).unwrap().contains("\n    a,"));
        let text = serde_json::to_string(&o).unwrap();
        assert_eq!(parse_opts(&text), Some(o));
        // A file from before: one "indent" for every mode.
        let old = parse_opts("{\"fmt\":\"Css\",\"indent\":\"Four\",\"css_min\":true}").unwrap();
        assert_eq!(old.indents, [Indent::Four; 6]);
        assert!(old.css_min && old.fmt == Fmt::Css);
        assert_eq!(parse_opts("\u{feff}{}").unwrap(), Opts::default());
        assert!(parse_opts("nope").is_none());
    }

    #[test]
    fn opened_files_pick_the_mode_and_saved_names_follow() {
        let cur = Opts::default();
        assert_eq!(opts_for_ext("SQL", &cur).unwrap().fmt, Fmt::Sql);
        let h = opts_for_ext("htm", &cur).unwrap();
        assert_eq!((h.fmt, h.markup), (Fmt::Markup, Markup::Html));
        let y = opts_for_ext("yml", &cur).unwrap();
        assert_eq!((y.fmt, y.yaml_dir), (Fmt::Yaml, Dir::A2B));
        let j = opts_for_ext("json", &cur).unwrap();
        assert_eq!((j.fmt, j.yaml_dir), (Fmt::Yaml, Dir::B2A));
        let tj = opts_for_ext("json", &Opts { fmt: Fmt::Toml, ..cur }).unwrap();
        assert_eq!((tj.fmt, tj.toml_dir), (Fmt::Toml, Dir::B2A));
        assert_eq!(opts_for_ext("toml", &cur).unwrap().fmt, Fmt::Toml);
        assert!(opts_for_ext("txt", &cur).is_none());
        assert_eq!(save_name(Some("query.sql"), "sql"), "query.sql");
        assert_eq!(save_name(Some("Cargo.toml"), "json"), "Cargo.json");
        assert_eq!(save_name(None, "css"), "formatted.css");
        assert_eq!(out_ext(&Opts { fmt: Fmt::Toml, toml_dir: Dir::B2A, ..cur }), "toml");
        assert_eq!(out_ext(&Opts { fmt: Fmt::Query, ..cur }), "json");
    }

    #[test]
    fn read_text_drops_bom_and_refuses_binary() {
        let dir = std::env::temp_dir().join(format!("tb-format-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.sql");
        std::fs::write(&a, "\u{feff}select 1").unwrap();
        assert_eq!(read_text(&a).unwrap(), "select 1");
        let b = dir.join("b.bin");
        std::fs::write(&b, [0xff, 0xfe, 0x00, 0x80]).unwrap();
        assert!(read_text(&b).is_err());
        assert!(read_text(&dir.join("missing.txt")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn deep_nesting_is_an_error_not_a_stack_overflow() {
        let deep = |e: Result<String, FmtError>| e.unwrap_err().msg == t("Lồng quá sâu");
        // YAML: a long "- - - …" line, and keys nested one space deeper on each line.
        assert!(deep(yaml_to_json(&"- ".repeat(50_000), Indent::Two)));
        let stairs: String = (0..5_000).map(|k| format!("{}k:
", " ".repeat(k))).collect();
        assert!(deep(yaml_to_json(&stairs, Indent::Two)));
        assert!(yaml_to_json(&format!("{}x", "- ".repeat(150)), Indent::Two).is_ok());
        // XML / HTML: unclosed tags.
        let tags = "<b>".repeat(20_000);
        assert!(deep(markup_pretty(&tags, true, Indent::Two)));
        assert!(deep(markup_minify(&tags, true)));
        assert!(deep(markup_pretty(&format!("{}x{}", "<a>".repeat(20_000), "</a>".repeat(20_000)), false, Indent::Two)));
        assert!(markup_pretty(&format!("{}x{}", "<a>".repeat(150), "</a>".repeat(150)), false, Indent::Two).is_ok());
        // Query string and form data keys.
        assert!(deep(qs_to_json(&format!("a{}=1", "[x]".repeat(50_000)), Indent::Two)));
        let body = format!("--B\r\nContent-Disposition: form-data; name=\"a{}\"\r\n\r\nv\r\n--B--\r\n", "[x]".repeat(50_000));
        assert!(deep(qs_to_json(&body, Indent::Two)));
        assert!(qs_to_json(&format!("a{}=1", "[x]".repeat(150)), Indent::Two).is_ok());
    }

    #[test]
    fn detect_picks_the_mode_from_the_content() {
        let cur = Opts::default();
        let mode = |src: &str| detect(src, &cur).map(|o| fmt_name(&o));
        assert_eq!(mode("  select * from t"), Some("SQL"));
        assert_eq!(mode("-- c
WITH x AS (select 1) select * from x"), Some("SQL"));
        assert_eq!(mode("<?xml version=\"1.0\"?><a/>"), Some("XML"));
        assert_eq!(mode("<!DOCTYPE html><html></html>"), Some("HTML"));
        assert_eq!(mode("<div><p>x</p></div>"), Some("HTML"));
        assert_eq!(mode("<catalog><book/></catalog>"), Some("XML"));
        assert_eq!(mode("{\"a\": 1}"), Some("JSON → YAML"));
        assert_eq!(mode("[1, 2]"), Some("JSON → YAML"));
        assert_eq!(mode("https://x.com/?a=1"), Some("Query → JSON"));
        assert_eq!(mode("a=1&b=2"), Some("Query → JSON"));
        assert_eq!(mode("?a=1"), Some("Query → JSON"));
        assert_eq!(mode("--B
Content-Disposition: form-data; name=\"a\"

v
--B--"), Some("Query → JSON"));
        assert_eq!(mode("[owner]
name = \"x\""), Some("TOML → JSON"));
        assert_eq!(mode("# c
title = \"T\"
n = 1"), Some("TOML → JSON"));
        assert_eq!(mode("name: x
list:
  - 1"), Some("YAML → JSON"));
        assert_eq!(mode("---
a: 1"), Some("YAML → JSON"));
        assert_eq!(mode("- a
- b"), Some("YAML → JSON"));
        assert_eq!(mode("a:hover{color:red}"), Some("CSS"));
        assert_eq!(mode(".card,
.panel { padding: 0 }"), Some("CSS"));
        assert_eq!(mode("@media (max-width: 600px){a{b:c}}"), Some("CSS"));
        assert_eq!(mode(""), None);
        assert_eq!(mode("just words"), None);
        // A converter keeps its mode for JSON and turns towards it.
        let q = Opts { fmt: Fmt::Toml, ..Opts::default() };
        assert_eq!(detect("{\"a\":1}", &q).map(|o| (o.fmt, o.toml_dir)), Some((Fmt::Toml, Dir::B2A)));
        // Every sample is detected as its own mode.
        for fmt in Fmt::ALL {
            for flip in [false, true] {
                let mut o = Opts { fmt, ..Opts::default() };
                if flip {
                    o.markup = Markup::Html;
                    o.yaml_dir = Dir::B2A;
                    o.qs_dir = Dir::B2A;
                    o.toml_dir = Dir::B2A;
                }
                let got = detect(sample(&o), &o).expect("detected");
                assert_eq!(fmt_name(&got), fmt_name(&o), "{fmt:?} {flip}");
            }
        }
    }

    #[test]
    fn sql_semicolon_after_line_comment_and_go_in_minify() {
        // The ";" stays outside the -- comment.
        assert_eq!(sql("select 1 -- c\n;\nselect 2"), "SELECT\n  1 -- c\n;\n\nSELECT\n  2\n");
        assert_eq!(sql("select 1; -- c"), "SELECT\n  1;\n\n-- c\n");
        let ss = SqlOpts { dialect: Dialect::SqlServer, case: KwCase::Upper, indent: Indent::Two, one_col: true };
        // GO keeps its own line when minified; elsewhere it is a word like any other.
        assert_eq!(sql_minify("select 1\ngo\nselect go from t\nGO", &ss).unwrap(), "SELECT 1\nGO\nSELECT GO FROM t\nGO\n");
    }

    #[test]
    fn markup_keeps_non_ascii_spaces_and_raw_end_tags_need_a_boundary() {
        assert_eq!(markup_pretty("<p>\u{a0}x\u{a0}</p>", true, Indent::Two).unwrap(), "<p>\u{a0}x\u{a0}</p>\n");
        assert_eq!(markup_minify("<p>a\u{a0} <b>x</b>\u{3000}</p>", true).unwrap(), "<p>a\u{a0} <b>x</b>\u{3000}</p>");
        assert_eq!(markup_pretty("<pre>a</prefix>b</pre>", true, Indent::Two).unwrap(), "<pre>a</prefix>b</pre>\n");
        assert_eq!(markup_pretty("<script>x</SCRIPT ><p>y</p>", true, Indent::Two).unwrap(), "<script>x</script>\n<p>y</p>\n");
        assert_eq!(css_minify(".a\u{a0}b { color : red }").unwrap(), ".a\u{a0}b{color:red}");
    }

    #[test]
    fn json_surrogates_and_big_objects() {
        // A high surrogate without its low half: U+FFFD, and the next escape on its own.
        assert_eq!(parse_json("\"\\ud800\\u0041\"").unwrap(), J::Str("\u{fffd}A".into()));
        assert_eq!(parse_json("\"\\ud800\\ud83d\\ude00\"").unwrap(), J::Str("\u{fffd}😀".into()));
        assert_eq!(parse_json("\"\\udc00x\"").unwrap(), J::Str("\u{fffd}x".into()));
        // A repeated key keeps its first place and its last value.
        assert_eq!(parse_json("{\"a\":1,\"b\":2,\"a\":3}").unwrap(), J::Obj(vec![("a".into(), J::Num("3".into())), ("b".into(), J::Num("2".into()))]));
        // 100 000 keys read in well under the time an O(n²) scan takes.
        let big = format!("{{{}}}", (0..100_000).map(|k| format!("\"k{k}\":{k}")).collect::<Vec<_>>().join(","));
        let t0 = std::time::Instant::now();
        let J::Obj(m) = parse_json(&big).unwrap() else { panic!() };
        assert_eq!(m.len(), 100_000);
        assert!(t0.elapsed().as_secs() < 5);
    }

    #[test]
    fn yaml_tabs_in_blocks_surrogates_and_bom_positions() {
        // A tab inside a | block is text; a tab as indentation is still an error.
        assert_eq!(parse_yaml("a: |\n  x\n  \ttab\nb: 1\n").unwrap(), J::Obj(vec![("a".into(), J::Str("x\n\ttab\n".into())), ("b".into(), J::Num("1".into()))]));
        assert_eq!(parse_yaml("a:\n\tb: 1\n").unwrap_err().line, 2);
        assert_eq!(parse_yaml("a: 1\n\tb: 2\n").unwrap_err().line, 2);
        assert_eq!(parse_yaml("- a\n\t- b\n").unwrap_err().line, 2);
        assert_eq!(parse_yaml("a: \"\\ud83d\\ude00 \\u00e9\"").unwrap(), J::Obj(vec![("a".into(), J::Str("😀 é".into()))]));
        assert!(parse_yaml("a: \"\\ud83d\"").is_err());
        // The cursor index counts the BOM the input still has.
        let e = parse_yaml("\u{feff}a: [1,\n").unwrap_err();
        assert_eq!(e.index, 7);
    }

    #[test]
    fn yaml_output_indent_and_sorted_keys() {
        let v = parse_json(r#"{"b":{"w":[1,{"q":1,"p":"l1\nl2\n"}],"x":2},"a":true}"#).unwrap();
        let four = to_yaml_with(&v, 4);
        assert_eq!(four, "b:\n    w:\n        - 1\n        - q: 1\n          p: |\n              l1\n              l2\n    x: 2\na: true\n");
        assert_eq!(parse_yaml(&four).unwrap(), v);
        let mut s = v.clone();
        sort_keys(&mut s);
        assert_eq!(to_json_min(&s), "{\"a\":true,\"b\":{\"w\":[1,{\"p\":\"l1\\nl2\\n\",\"q\":1}],\"x\":2}}\n");
        // Through run(): every converter honours the option, and YAML takes 2 or 4 spaces.
        let mut o = Opts { fmt: Fmt::Yaml, yaml_dir: Dir::B2A, sort_keys: true, ..Opts::default() };
        o.indents[Fmt::Yaml.idx()] = Indent::Four;
        assert_eq!(run("{\"b\":{\"d\":1,\"c\":2},\"a\":1}", &o).unwrap(), "a: 1\nb:\n    c: 2\n    d: 1\n");
        o.indents[Fmt::Yaml.idx()] = Indent::Tab;
        assert_eq!(run("{\"b\":{\"d\":1}}", &o).unwrap(), "b:\n  d: 1\n");
        o.yaml_dir = Dir::A2B;
        o.json_min = true;
        assert_eq!(run("z: 1\na: 2\n", &o).unwrap(), "{\"a\":2,\"z\":1}\n");
        let o = Opts { fmt: Fmt::Toml, toml_dir: Dir::B2A, sort_keys: true, ..Opts::default() };
        assert_eq!(run("{\"z\":1,\"a\":2}", &o).unwrap(), "a = 2\nz = 1\n");
        let o = Opts { fmt: Fmt::Query, qs_dir: Dir::B2A, sort_keys: true, ..Opts::default() };
        assert_eq!(run("{\"z\":1,\"a\":2}", &o).unwrap(), "a=2&z=1\n");
        let o = Opts { fmt: Fmt::Query, json_min: true, sort_keys: true, ..Opts::default() };
        assert_eq!(run("z=1&a=2", &o).unwrap(), "{\"a\":\"2\",\"z\":\"1\"}\n");
        // Old settings files have no sort_keys: it is off.
        assert!(!parse_opts("{\"fmt\":\"Yaml\"}").unwrap().sort_keys);
    }

    #[test]
    fn error_excerpt_cuts_long_lines_around_the_column() {
        let e = |line, col| FmtError { line, col, index: 0, msg: String::new() };
        assert_eq!(error_excerpt("a\n\tbc = 1\n", &e(2, 3), 80), Some((" bc = 1".into(), 2)));
        assert_eq!(error_excerpt("abc\r\n", &e(1, 4), 80), Some(("abc".into(), 3)));
        assert_eq!(error_excerpt("x\n", &e(2, 1), 80), None);
        assert_eq!(error_excerpt("x", &e(5, 1), 80), None);
        // A 1 000-char line: a window around the column, "…" on both cut sides.
        let long: String = (0..1000).map(|k| char::from(b'a' + (k % 26) as u8)).collect();
        let (s, caret) = error_excerpt(&long, &e(1, 501), 20).unwrap();
        assert_eq!(s.chars().count(), 22);
        assert!(s.starts_with('…') && s.ends_with('…'));
        assert_eq!(s.chars().nth(caret), long.chars().nth(500));
        // Near the end: no "…" after.
        let (s, caret) = error_excerpt(&long, &e(1, 1000), 20).unwrap();
        assert!(s.starts_with('…') && !s.ends_with('…'));
        assert_eq!(s.chars().nth(caret), long.chars().nth(999));
        // Wide characters count as one.
        assert_eq!(error_excerpt("é😀x", &e(1, 3), 80), Some(("é😀x".into(), 2)));
    }

    #[test]
    fn yaml_streams_become_lists_and_lists_become_streams() {
        let n = |x: &str| J::Num(x.into());
        let obj = |k: &str, v: J| J::Obj(vec![(k.into(), v)]);
        // Kubernetes style: "---" between documents, a comment before the first.
        let src = "# manifests\n---\na: 1\n---\nb: 2\n...\n---\n- x\n";
        assert_eq!(parse_yaml_stream(src).unwrap(), J::Arr(vec![obj("a", n("1")), obj("b", n("2")), J::Arr(vec![J::Str("x".into())])]));
        // One document (with or without markers) reads as itself; an empty "---" is a null.
        assert_eq!(parse_yaml_stream("---\na: 1\n...\n").unwrap(), obj("a", n("1")));
        assert_eq!(parse_yaml_stream("a: 1\n---\n").unwrap(), J::Arr(vec![obj("a", n("1")), J::Null]));
        assert_eq!(parse_yaml_stream("").unwrap(), J::Null);
        // A bare document after "..." starts a new one.
        assert_eq!(parse_yaml_stream("a: 1\n...\nb: 2\n").unwrap(), J::Arr(vec![obj("a", n("1")), obj("b", n("2"))]));
        // Errors keep their place in the whole text.
        let e = parse_yaml_stream("a: 1\n---\nb: [1,\n").unwrap_err();
        assert_eq!(e.line, 3);
        assert_eq!(e.index, "a: 1\n---\n".len() + e.col - 1);
        assert_eq!(parse_yaml_stream("a: 1\n--- x\n").unwrap_err().line, 2);
        // parse_yaml itself still reads one document.
        assert!(parse_yaml("a: 1\n---\nb: 2\n").is_err());
        // JSON → YAML: a list as documents, and back through run().
        let v = parse_json(r#"[{"kind":"A"},{"kind":"B","m":[1]}]"#).unwrap();
        assert_eq!(to_yaml_docs(&v, 2, true), "kind: A\n---\nkind: B\nm:\n  - 1\n");
        assert_eq!(to_yaml_docs(&v, 2, false), to_yaml_with(&v, 2));
        assert_eq!(to_yaml_docs(&J::Arr(vec![]), 2, true), "[]\n");
        let o = Opts { fmt: Fmt::Yaml, yaml_dir: Dir::B2A, yaml_docs: true, ..Opts::default() };
        let y = run(r#"[{"kind":"A"},{"kind":"B"}]"#, &o).unwrap();
        let back = run(&y, &Opts { yaml_dir: Dir::A2B, json_min: true, ..o }).unwrap();
        assert_eq!(back, "[{\"kind\":\"A\"},{\"kind\":\"B\"}]\n");
        // Old settings files: the new options take their defaults.
        let old = parse_opts("{\"fmt\":\"Yaml\"}").unwrap();
        assert!(!old.yaml_docs && old.auto_detect);
    }

    #[test]
    fn pasting_into_a_blank_input_picks_the_mode_and_sizes_compare() {
        let cur = Opts::default();
        let got = paste_mode(true, "name: x\nlist:\n  - 1\n", &cur).unwrap();
        assert_eq!((got.fmt, got.yaml_dir), (Fmt::Yaml, Dir::A2B));
        // Not when the input had text, the paste is blank, the mode is already right or the option is off.
        assert!(paste_mode(false, "name: x\n", &cur).is_none());
        assert!(paste_mode(true, "  \n", &cur).is_none());
        assert!(paste_mode(true, "select 1", &cur).is_none());
        assert!(paste_mode(true, "just words", &cur).is_none());
        assert!(paste_mode(true, "name: x\n", &Opts { auto_detect: false, ..cur }).is_none());
        assert_eq!(size_delta_pct(200, 116), Some(-42));
        assert_eq!(size_delta_pct(100, 115), Some(15));
        assert_eq!(size_delta_pct(3, 3), Some(0));
        assert_eq!(size_delta_pct(0, 10), None);
    }

    #[test]
    fn malformed_input_never_panics() {
        // Random soups of the tokens every formatter cares about, through every mode and option.
        let atoms = [
            "<", ">", "/", "\"", "'", "`", "[", "]", "{", "}", "(", ")", ":", ";", ",", "=", "&", "%", "#", "-", "--", "/*", "*/", "$$", "$a$", "\\", "\n", "\r\n", "\t", " ", "é", "😀", "\u{a0}", "\u{feff}", "a", "1", ".", "|", ">-", "- ", "<!--", "-->", "<![CDATA[", "]]>", "<?", "?>", "'''", "\"\"\"", "0x", "e", "+", "@", "?", "!", "*", "N'", "go", "select", "from", "<a>", "</a>", "<br>", "<pre>", "</pre>", "[[", "]]", "\\u", "d83d",
        ];
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..1500 {
            let len = rnd(25);
            let s: String = (0..len).map(|_| atoms[rnd(atoms.len())]).collect();
            for fmt in Fmt::ALL {
                for flip in [false, true] {
                    let mut o = Opts { fmt, dialect: [Dialect::MySql, Dialect::Postgres, Dialect::SqlServer][rnd(3)], sort_keys: flip, ..Opts::default() };
                    if flip {
                        o.markup = Markup::Html;
                        o.yaml_dir = Dir::B2A;
                        o.qs_dir = Dir::B2A;
                        o.toml_dir = Dir::B2A;
                    }
                    let min = rnd(2) == 0;
                    (o.sql_min, o.markup_min, o.css_min, o.json_min) = (min, min, min, min);
                    o.indents = [[Indent::Two, Indent::Four, Indent::Tab][rnd(3)]; 6];
                    if let Err(e) = run(&s, &o) {
                        assert!(e.index <= s.chars().count() && e.line >= 1 && e.col >= 1, "{s:?} {o:?} {e:?}");
                        let _ = error_excerpt(&s, &e, 40);
                    }
                }
            }
            let _ = detect(&s, &Opts::default());
        }
    }

    #[test]
    fn sql_trailing_comments_arrays_and_empty_lists() {
        // A -- comment after a comma or an opening keyword stays on its line.
        assert_eq!(sql("select id, -- the id\n name from t"), "SELECT\n  id, -- the id\n  name\nFROM t\n");
        assert_eq!(sql("create table t ( -- users\n id int, -- pk\n name text\n)"), "CREATE TABLE t ( -- users\n  id INT, -- pk\n  name text\n)\n");
        assert_eq!(sql("update t set -- why\n a = 1, -- one\n b = 2;"), "UPDATE t\nSET -- why\n  a = 1, -- one\n  b = 2;\n");
        assert_eq!(sql("select a, -- c\n;"), "SELECT\n  a, -- c\n;\n");
        // PostgreSQL arrays: no spaces inside, commas keep the line, slices stay tight.
        let pg = sql_d("select arr[1], array['a', 'b'], x[1:2], y[1] - 2 from t", Dialect::Postgres).unwrap();
        assert_eq!(pg, "SELECT\n  arr[1],\n  array['a', 'b'],\n  x[1:2],\n  y[1] - 2\nFROM t\n");
        let e = sql_d("select a[1", Dialect::Postgres).unwrap_err();
        assert_eq!((e.col, e.msg.as_str()), (9, t("Dấu [ chưa đóng")));
        assert_eq!(sql_d("select (a[1)", Dialect::Postgres).unwrap_err().col, 10);
        let o = SqlOpts { dialect: Dialect::Postgres, case: KwCase::Upper, indent: Indent::Two, one_col: true };
        assert_eq!(sql_minify("select a [ 1 ], array[1, 2] from t", &o).unwrap(), "SELECT a[1],array[1,2] FROM t\n");
        // An empty list after CREATE stays "()".
        assert_eq!(sql_d("create function f() returns int", Dialect::Postgres).unwrap(), "CREATE FUNCTION f() returns INT\n");
    }

    #[test]
    fn markup_long_inline_text_wraps_at_spaces_only() {
        let src = "<div><p>This is a <strong>long</strong> paragraph with <a href=\"#\">a link</a>, some <em>emphasis</em>, and enough text to go past one hundred chars.</p></div>";
        let out = markup_pretty(src, true, Indent::Two).unwrap();
        assert_eq!(out, "<div>\n  <p>\n    This is a <strong>long</strong> paragraph with <a href=\"#\">a link</a>, some <em>emphasis</em>, and\n    enough text to go past one hundred chars.\n  </p>\n</div>\n");
        // Nothing but spaces changed: the same text once whitespace is collapsed.
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(flat(&out), flat(src).replace("<div><p>", "<div> <p> ").replace("</p></div>", " </p> </div>"));
        // An attribute value with spaces is never cut.
        let attr = format!("<p><span title=\"{}\">x</span> {}</p>", "a b ".repeat(30), "word ".repeat(30));
        let out = markup_pretty(&attr, true, Indent::Two).unwrap();
        assert!(out.lines().any(|l| l.contains(&format!("title=\"{}\"", "a b ".repeat(30)))), "{out}");
        assert!(out.lines().all(|l| l.chars().count() <= 102 || l.contains("title=")), "{out}");
        // XML text never gets space added around it, however long.
        let long = "x ".repeat(80);
        let xml = format!("<a><d>{}</d></a>", long.trim());
        assert_eq!(markup_pretty(&xml, false, Indent::Two).unwrap(), format!("<a>\n  <d>{}</d>\n</a>\n", long.trim()));
        assert_eq!(wrap_run("aa\u{1}bb\u{1}cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(wrap_run("toolongword\u{1}x", 3), vec!["toolongword", "x"]);
    }

    #[test]
    fn css_minify_drops_empty_declarations() {
        assert_eq!(css_minify("a { ; color : red ;; }").unwrap(), "a{color:red}");
        assert_eq!(css_minify("a{color:red;;b:c}").unwrap(), "a{color:red;b:c}");
    }

    #[test]
    fn utf16_files_with_a_bom_are_read() {
        let le: Vec<u8> = [0xff, 0xfe].into_iter().chain("select N'Hà Nội'\r\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode_text(le).as_deref(), Some("select N'Hà Nội'\r\n"));
        let be: Vec<u8> = [0xfe, 0xff].into_iter().chain("<a/>".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        assert_eq!(decode_text(be).as_deref(), Some("<a/>"));
        assert_eq!(decode_text(b"\xef\xbb\xbfx = 1".to_vec()).as_deref(), Some("x = 1"));
        // Binary behind a BOM, an odd length or a lone surrogate is refused.
        assert_eq!(decode_text(vec![0xff, 0xfe, 0x00, 0x80]), None);
        assert_eq!(decode_text(vec![0xff, 0xfe, 0x61, 0x00, 0x62]), None);
        assert_eq!(decode_text(vec![0xff, 0xfe, 0x00, 0xd8, 0x61, 0x00]), None);
        assert_eq!(decode_text(vec![0xff, 0xfe, 0x01, 0x00, 0x61, 0x00]), None);
        assert_eq!(decode_text(vec![0x80]), None);
    }

    #[test]
    fn text_stats_match_lines_and_chars() {
        for s in ["", "a", "a\n", "\n", "\n\n", "a\nb", "a\r\nb\r\n", "é😀\nx", "  \n  "] {
            assert_eq!(text_stats(s), (s.lines().count(), s.chars().count()), "{s:?}");
        }
        // Recounted only when the revision or the length changes.
        let mut c = Counts::default();
        assert_eq!(c.get(1, "ab\nc"), (2, 4));
        assert_eq!(c.get(1, "xy\nz"), (2, 4));
        assert_eq!(c.get(2, "xyz"), (1, 3));
        assert_eq!(c.get(2, "xyzw"), (1, 4));
        // 20 MB of short lines.
        let big = "select 1;\n".repeat(2 * 1024 * 1024);
        assert_eq!(text_stats(&big), (2 * 1024 * 1024, 20 * 1024 * 1024));
    }

    #[test]
    fn windows_line_ends_come_back_on_save() {
        assert!(has_windows_lines("a\r\nb\r\n"));
        assert!(has_windows_lines("a\r\nb\n"));
        assert!(!has_windows_lines("a\r\nb\nc\nd"));
        assert!(!has_windows_lines("a\nb") && !has_windows_lines("") && !has_windows_lines("a\rb"));
        assert_eq!(windows_lines("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn diff_lines_expand_tabs_and_are_cut() {
        assert_eq!(diff_line("\ta"), "    a");
        assert_eq!(diff_line_width("\ta"), 5);
        let long = "é".repeat(DIFF_LINE_MAX + 5);
        assert_eq!(diff_line(&long).chars().count(), DIFF_LINE_MAX + 1);
        assert!(diff_line(&long).ends_with('…'));
        let tabs = "\t".repeat(DIFF_LINE_MAX + 5);
        for s in ["", "x", "a\tb", &long, &tabs] {
            assert_eq!(diff_line_width(s), diff_line(s).chars().count());
        }
    }

    #[test]
    fn changes_are_stepped_through_in_a_ring() {
        assert_eq!(step_change(None, 0, true), None);
        assert_eq!(step_change(None, 3, true), Some(0));
        assert_eq!(step_change(None, 3, false), Some(2));
        assert_eq!(step_change(Some(2), 3, true), Some(0));
        assert_eq!(step_change(Some(0), 3, false), Some(2));
        // A change number left from a longer diff starts over.
        assert_eq!(step_change(Some(9), 3, true), Some(0));
    }

    #[test]
    fn toolbar_drops_labels_before_it_takes_a_second_row() {
        assert_eq!(tools_fit(1600.0, 500.0, 900.0, 500.0), (true, true));
        assert_eq!(tools_fit(1076.0, 500.0, 900.0, 500.0), (false, true));
        assert_eq!(tools_fit(1000.0, 500.0, 900.0, 500.0), (true, false));
        assert_eq!(tools_fit(560.0, 500.0, 900.0, 500.0), (false, false));
    }

    #[test]
    fn undo_brings_back_the_mode_but_keeps_the_settings() {
        let old = Opts { fmt: Fmt::Yaml, ..Opts::default() };
        let mut now = Opts { yaml_dir: Dir::B2A, sort_keys: true, ..old };
        now.indents[Fmt::Yaml.idx()] = Indent::Four;
        let back = now.with_mode_of(&old);
        assert_eq!((back.fmt, back.yaml_dir), (Fmt::Yaml, Dir::A2B));
        assert!(back.sort_keys);
        assert_eq!(back.indent(), Indent::Four);
    }

    #[test]
    fn sql_minus_signs_never_become_a_comment() {
        assert_eq!(sql("select - -1, a - -b, 1 - - 2"), "SELECT\n  - -1,\n  a - -b,\n  1 - -2\n");
        // MySQL: no space after "--" inside an expression is two signs, not a comment.
        assert_eq!(sql("select 5--1, a--(b)"), "SELECT\n  5 - -1,\n  a - -(b)\n");
        assert_eq!(sql_minify("select 5--1, 2", &SqlOpts { dialect: Dialect::MySql, case: KwCase::Upper, indent: Indent::Two, one_col: true }).unwrap(), "SELECT 5 - - 1,2\n");
        assert_eq!(sql_d("select 5--1", Dialect::Postgres).unwrap(), "SELECT\n  5 --1\n");
        assert_eq!(sql("select a --note\nfrom t"), "SELECT\n  a --note\nFROM t\n");
    }

    #[test]
    fn sql_block_comments_before_an_item_stay_on_its_line() {
        let out = sql("select /* c */ a, b from t");
        assert_eq!(out, "SELECT\n  /* c */ a,\n  b\nFROM t\n");
        assert_eq!(sql(&out), out);
        // Alone on its line it stays alone.
        assert_eq!(sql("select\n/* c */\na"), "SELECT\n  /* c */\n  a\n");
    }
}
