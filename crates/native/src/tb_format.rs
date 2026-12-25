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
    /// A line for the client program, verbatim on its own line: MySQL's DELIMITER, psql's \commands,
    /// and the rows after COPY … FROM stdin.
    Client(String),
    /// The statement end chosen by DELIMITER (//, $$).
    Delim(String),
}

struct STok {
    k: Tk,
    pos: usize,
    /// No whitespace before it in the source.
    glued: bool,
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

const SQL_OPS: &[&str] = &[
    "->>", "#>>", "<=>", "::", "<>", "<=", ">=", "!=", "||", "->", "#>", "@>", "<@", ":=", "=>", "**", "&&", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "!<", "!>",
    // How Python drivers write a plain %.
    "%%",
];

/// Those of SQL_OPS that only PostgreSQL has: elsewhere "a<@b" is a < @b.
const PG_ONLY_OPS: &[&str] = &["#>>", "#>", "@>", "<@"];

/// PostgreSQL's operators that a driver's parameter may directly follow: "=@id" and "=%s" are no
/// operators of its own.
const PG_BEFORE_PARAM: &[&str] = &["=", "<", ">", "<=", ">=", "<>", "!=", "+", "-", "*", "/", "||", "~", "!~", "~*", "!~*", "->", "->>", "#>", "#>>", "@>", "&&", "<<", ">>"];

/// The end of a Python driver's parameter at `i`: %s or %(name)s.
fn py_param(src: &[char], i: usize) -> Option<usize> {
    if src.get(i) != Some(&'%') {
        return None;
    }
    let mut j = i + 1;
    if src.get(j) == Some(&'(') {
        let len = src[j + 1..].iter().position(|c| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.')))?;
        if len == 0 || src[j + 1 + len] != ')' {
            return None;
        }
        j += len + 2;
    }
    (src.get(j) == Some(&'s') && !src.get(j + 1).is_some_and(|c| c.is_alphanumeric() || *c == '_')).then_some(j + 1)
}

/// The end of a template tag at `i`: {{ … }}, {% … %}, {# … #}, <% … %> or <? … ?>. Its text belongs to
/// Jinja, Twig, ERB, PHP…: a space or a line break more in it can break the page.
fn template_end(src: &[char], i: usize) -> Option<usize> {
    let close = match (src.get(i)?, src.get(i + 1)?) {
        ('{', '{') => ['}', '}'],
        ('{', '%') | ('<', '%') => ['%', if src[i] == '{' { '}' } else { '>' }],
        ('{', '#') => ['#', '}'],
        ('<', '?') => ['?', '>'],
        _ => return None,
    };
    // Far enough for any real tag; without a limit many unclosed ones took quadratic time.
    let body = &src[i + 2..src.len().min(i + 20_000)];
    let len = body.windows(2).position(|w| w == close)?;
    // "{#" is also how Svelte's {#if} begins, which has no "#}" of its own.
    (src[i + 1] != '#' || !body[..len].contains(&'\n')).then_some(i + len + 4)
}

/// The end of a placeholder at `i` that a program fills in before the server sees the SQL: ${x} and
/// #{x} (MyBatis, shells), {x} and {} (Python), and Jinja's tags (dbt).
fn sql_template(src: &[char], i: usize) -> Option<usize> {
    let open = match src.get(i)? {
        '{' => i,
        '$' | '#' if src.get(i + 1) == Some(&'{') => i + 1,
        _ => return None,
    };
    if let Some(e) = template_end(src, open).filter(|_| open == i) {
        return Some(e);
    }
    let end = open + 1 + src[open + 1..].iter().position(|c| match src[i] {
        '$' => matches!(c, '{' | '}' | '\n'),
        '#' => !(c.is_alphanumeric() || " _.:,=[]-".contains(*c)),
        // ODBC's {d '2020-01-01'} has a space or a quote in it.
        _ => !(c.is_alphanumeric() || "_.:[]!".contains(*c)),
    })?;
    (src[end] == '}' && (open == i || end > open + 1)).then_some(end + 1)
}

/// The end of the "$(name)" at `i`, which sqlcmd and SSDT replace before SQL Server reads the text.
fn sqlcmd_var(src: &[char], i: usize) -> Option<usize> {
    if !starts_at(src, i, "$(") {
        return None;
    }
    let len = src[i + 2..].iter().position(|c| !(c.is_alphanumeric() || matches!(c, '_' | '-')))?;
    (len > 0 && src[i + 2 + len] == ')').then_some(i + len + 3)
}

/// The end of a "%%physloc%%" at `i`, one of SQL Server's hidden columns.
fn tsql_pseudo(src: &[char], i: usize) -> Option<usize> {
    if !starts_at(src, i, "%%") {
        return None;
    }
    let len = src[i + 2..].iter().take_while(|c| c.is_ascii_alphabetic()).count();
    (len > 0 && starts_at(src, i + 2 + len, "%%")).then_some(i + len + 4)
}

/// Whether a word or a parameter may be a value that ends here, so that a "%" after it is modulo.
fn sql_operand(k: Option<&Tk>) -> bool {
    match k {
        None | Some(Tk::Open | Tk::Comma | Tk::Semi | Tk::Client(_) | Tk::Delim(_)) => false,
        Some(Tk::Op(x)) => x == "]",
        Some(Tk::Word(w)) => {
            let l = w.to_lowercase();
            !is_kw(&l) || SQL_NAMES.contains(&l.as_str()) || matches!(l.as_str(), "go" | "end" | "commit" | "rollback" | "null" | "asc" | "desc")
        }
        _ => true,
    }
}

/// Whether a line of a SQL Server script is a command for sqlcmd (":setvar A 1", "!!dir"). A line may
/// also begin with a driver's parameter (:id), so only real commands count, and ":r" or ":out" not
/// where a value is missing.
fn sqlcmd_line(line: &str, prev: Option<&Tk>) -> bool {
    if line.starts_with("!!") {
        return true;
    }
    let Some(l) = line.strip_prefix(':') else { return false };
    let end = l.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(l.len());
    let (name, rest) = (l[..end].to_ascii_lowercase(), &l[end..]);
    let arg = rest.starts_with([' ', '\t']) && !rest.trim().is_empty();
    let clean = matches!(prev, None | Some(Tk::Semi | Tk::Client(_))) || matches!(prev, Some(Tk::Word(w)) if w.eq_ignore_ascii_case("go"));
    match name.as_str() {
        "setvar" | "connect" => arg,
        "on" => arg && rest.trim_start().to_ascii_lowercase().starts_with("error"),
        "r" | "out" | "error" | "perftrace" | "xml" => arg && (clean || sql_operand(prev)),
        "exit" => clean && (rest.trim().is_empty() || rest.starts_with('(')),
        "reset" | "quit" | "ed" | "list" | "listvar" | "serverlist" | "help" => clean && rest.trim().is_empty(),
        _ => rest.starts_with("!!") && end == 0,
    }
}

/// The length of the PostgreSQL operator at `i`, by its own rule: a run of operator characters that
/// stops at a comment and ends in + or - only when it holds one of ~!@#%^&|`? (so "=-1" is = and -1,
/// while !~*, <-> and @? stay whole). A "?" after another operator is a driver's parameter.
fn pg_op_len(src: &[char], i: usize) -> usize {
    let mut j = i;
    while j < src.len() && "+-*/<>=~!@#%^&|`?".contains(src[j]) {
        if starts_at(src, j, "--") || starts_at(src, j, "/*") || (src[j] == '?' && j > i && src[i..j] != ['@'] && src[j - 1] != '?') || (j > i && sql_template(src, j).is_some()) {
            break;
        }
        // JDBC writes the operators ?, ?| and @? as ??, ??| and @??.
        // "=@id" and "=%s" of a driver. "<@b" may be PostgreSQL's own: see `sql_at_host`.
        if j > i && (py_param(src, j).is_some() || (src[j] == '@' && src.get(j + 1).is_some_and(|c| c.is_alphabetic() || *c == '_'))) && PG_BEFORE_PARAM.contains(&s_of(src, i, j).as_str()) {
            break;
        }
        j += 1;
    }
    while j > i + 1 && matches!(src[j - 1], '+' | '-') && !src[i..j].iter().any(|c| "~!@#%^&|`?".contains(*c)) {
        j -= 1;
    }
    j - i
}

/// Keywords that are just as often the name of a table or a column.
const SQL_NAMES: &[&str] = &[
    "column", "conflict", "database", "duplicate", "end", "escape", "first", "following", "function", "identity", "index", "key", "last", "next", "nothing", "offset", "percent", "preceding", "procedure",
    "range", "rank", "row", "rows", "serial", "ties", "timestamp", "transaction", "trigger", "uuid", "view",
];

/// What follows the name in the definition of a column.
const SQL_TYPES: &[&str] = &[
    "int", "integer", "bigint", "smallint", "tinyint", "mediumint", "decimal", "numeric", "float", "real", "double", "varchar", "nvarchar", "char", "nchar", "text", "ntext", "mediumtext", "longtext", "boolean",
    "bool", "bit", "date", "time", "datetime", "datetime2", "timestamp", "timestamptz", "json", "jsonb", "uuid", "uniqueidentifier", "varbinary", "bytea", "blob", "money", "enum",
];

/// Whether token `i` is a keyword or a function's name used for a table that a "(" follows: "CREATE TABLE
/// count (…)". Without the space MySQL reads it as a call and refuses it.
fn sql_table_name(toks: &[STok], i: usize) -> bool {
    let word = |k: usize| if let Some(Tk::Word(w)) = toks.get(k).map(|t| &t.k) { w.to_lowercase() } else { String::new() };
    let l = word(i);
    i > 0
        && matches!(toks.get(i + 1).map(|t| &t.k), Some(Tk::Open))
        && matches!(word(i - 1).as_str(), "into" | "table" | "exists")
        && (SQL_NAMES.contains(&l.as_str()) || SQL_FUNCS.iter().take_while(|f| **f != "left").any(|f| *f == l))
}

/// Whether token `i`, a word, is a keyword here and may change case. A name must not: MySQL returns
/// `select count, last` with those very labels, and its table names are case-sensitive on Linux.
fn sql_kw(toks: &[STok], i: usize) -> bool {
    let Tk::Word(w) = &toks[i].k else { return false };
    let l = w.to_lowercase();
    let prev = i.checked_sub(1).map(|k| &toks[k].k);
    let next = toks.get(i + 1).map(|t| &t.k);
    if matches!(prev, Some(Tk::Dot)) || matches!(next, Some(Tk::Dot)) {
        return false;
    }
    let is = |k: Option<&Tk>, list: &[&str]| matches!(k, Some(Tk::Word(x)) if list.contains(&x.to_lowercase().as_str()));
    // CURRENT ROW and … ) FILTER (WHERE …): elsewhere both are names.
    if (l == "current" && is(next, &["row"])) || (l == "filter" && matches!((prev, next), (Some(Tk::Close), Some(Tk::Open)))) {
        return true;
    }
    if !is_kw(&l) {
        return false;
    }
    if sql_table_name(toks, i) {
        return false;
    }
    // Function names count only in a call; those from "left" on are also words of their own.
    if SQL_FUNCS.iter().take_while(|f| **f != "left").any(|f| *f == l) {
        return matches!(next, Some(Tk::Open));
    }
    if SQL_NAMES.contains(&l.as_str()) && !matches!(next, Some(Tk::Open)) {
        let table = is(prev, &["from", "join", "into", "update", "table"]);
        let label = is(prev, &["as"]) && !matches!(next, Some(Tk::Close));
        let item = (matches!(prev, Some(Tk::Comma | Tk::Open)) || is(prev, &["select", "distinct"])) && (matches!(next, None | Some(Tk::Comma | Tk::Close | Tk::Semi)) || is(next, &["from", "as"]));
        // "(offset int, …": the name of a new column, or of a JSON key in OPENJSON … WITH.
        let new = (matches!(prev, Some(Tk::Comma | Tk::Open)) || is(prev, &["add", "column"])) && is(next, SQL_TYPES);
        // "select a first, b last from": a label without AS.
        let after_value = matches!(prev, Some(Tk::Word(x)) if !is_kw(&x.to_lowercase())) || matches!(prev, Some(Tk::Lit(_)));
        let bare = after_value && !SQL_TYPES.contains(&l.as_str()) && !matches!(l.as_str(), "end" | "serial") && (matches!(next, Some(Tk::Comma)) || is(next, &["from"]));
        return !(table || label || item || new || bare);
    }
    true
}

/// Two strings on different lines are one string in PostgreSQL, but an error on the same line.
fn sql_string_goes_on(prev: Option<&Tk>, tk: &STok, d: Dialect) -> bool {
    d == Dialect::Postgres && tk.own_line && matches!((prev, &tk.k), (Some(Tk::Lit(a)), Tk::Lit(b)) if a.ends_with('\'') && b.starts_with('\''))
}

/// The host part of 'user'@'host', and other "@…" written right after a name: no space may come between.
/// Nor before the "%s" of "log_%s", nor in "a<@b" and "a<%s", which PostgreSQL reads as operators of its
/// own and its drivers as < and a parameter.
fn sql_at_host(prev: Option<&Tk>, tk: &STok, d: Dialect) -> bool {
    let Tk::Param(s) = &tk.k else { return false };
    let (at, py) = (s.starts_with('@'), s.starts_with('%'));
    tk.glued
        && (at || py)
        && match prev {
            Some(Tk::Lit(_)) => true,
            Some(Tk::Word(x)) => py || !is_kw(&x.to_lowercase()),
            Some(Tk::Num(_) | Tk::Param(_) | Tk::Close) => py,
            Some(Tk::Op(x)) => d == Dialect::Postgres && (x == "<" || x == "<<"),
            _ => false,
        }
}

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
    // What DELIMITER set, when not ";".
    let mut delim: Option<String> = None;
    // Any other non-ASCII char is part of a name too: "ê" may be written as e and a combining mark.
    let letter = |c: char| c.is_alphabetic() || c == '_' || (!c.is_ascii() && !c.is_whitespace() && c != '\u{feff}');
    let word_char = |c: char| letter(c) || c.is_alphanumeric() || c == '$' || (c == '#' && d == Dialect::SqlServer);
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
        let glued = i > 0 && !src[i - 1].is_whitespace();
        let at_delim = |k: usize| delim.as_ref().is_some_and(|x| starts_at(src, k, x));
        if at_delim(i) {
            let text = delim.clone().unwrap_or_default();
            i += text.chars().count();
            out.push(STok { k: Tk::Delim(text), pos: st, own_line: nl, glued });
            nl = false;
            continue;
        }
        // The end of the word that goes on at `k`; for sqlcmd, "$(name)" is a part of it.
        let run = |mut k: usize| {
            while k < n && !at_delim(k) {
                match sql_template(src, k).or_else(|| sqlcmd_var(src, k).filter(|_| d == Dialect::SqlServer)) {
                    Some(e) => k = e,
                    None if word_char(src[k]) => k += 1,
                    None => break,
                }
            }
            k
        };
        let last = || out.iter().rev().map(|t: &STok| &t.k).find(|k| !matches!(k, Tk::LineCom(_) | Tk::BlockCom(_)));
        // psql's "\;" and mysql's "\G" and "\g" end a statement.
        if c == '\\' && ((d == Dialect::Postgres && next == Some(';')) || (d == Dialect::MySql && matches!(next, Some('G' | 'g')))) {
            i += 2;
            out.push(STok { k: Tk::Delim(s_of(src, st, i)), pos: st, own_line: nl, glued });
            nl = false;
            continue;
        }
        // Other commands of the client go on to the end of the line. MySQL's \N is NULL.
        let command = match d {
            Dialect::Postgres => c == '\\' && (nl || next.is_some_and(|x| x.is_ascii_alphabetic() || matches!(x, '?' | '!'))),
            Dialect::MySql => c == '\\' && nl && next.is_some_and(|x| (x.is_ascii_alphabetic() && x != 'N') || matches!(x, '.' | '!' | '?')),
            Dialect::SqlServer => nl && matches!(c, ':' | '!') && sqlcmd_line(&src[i..].iter().take_while(|x| **x != '\n').collect::<String>(), last()),
        };
        let delimiter = d == Dialect::MySql && nl && s_of(src, i, i + 9).eq_ignore_ascii_case("delimiter") && src.get(i + 9).is_some_and(|x| matches!(x, ' ' | '\t'));
        if delimiter || command {
            while i < n && src[i] != '\n' {
                i += 1;
            }
            let text = s_of(src, st, i).trim_end().to_string();
            if delimiter {
                delim = text[9..].split_whitespace().next().filter(|x| *x != ";").map(str::to_string);
            }
            out.push(STok { k: Tk::Client(text), pos: st, own_line: true, glued: false });
            continue;
        }
        // In MySQL "--" needs a space after it to be a comment, so 5--1 is 6. Most people leave the
        // space out of comments all the same: only "--" inside an expression reads as two signs.
        let signs = d == Dialect::MySql && i > 0 && (word_char(src[i - 1]) || src[i - 1] == ')') && src.get(i + 2).is_some_and(|x| x.is_ascii_digit() || matches!(x, '(' | '@'));
        let k = if sql_template(src, i).is_some() {
            i = run(i);
            Tk::Param(s_of(src, st, i))
        } else if (c == '-' && next == Some('-') && !signs) || (c == '#' && d == Dialect::MySql) {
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
        } else if d == Dialect::Postgres && c == ':' && matches!(next, Some('\'' | '"')) && !(i > 0 && src[i - 1] == ':') && {
            let len = src[i + 2..].iter().take_while(|x| x.is_alphanumeric() || **x == '_').count();
            len > 0 && src.get(i + 2 + len) == src.get(i + 1)
        } {
            // psql's :'name' and :"name".
            i += 3 + src[i + 2..].iter().take_while(|x| x.is_alphanumeric() || **x == '_').count();
            Tk::Param(s_of(src, st, i))
        } else if d == Dialect::MySql && c == '\\' && next == Some('N') {
            i += 2;
            Tk::Param(s_of(src, st, i))
        } else if d == Dialect::SqlServer && (c == '$' || matches!(c, '\u{a2}'..='\u{a5}' | '\u{20a0}'..='\u{20b1}')) {
            // $action, $(Var), and money: $5, $-5.20, and $ alone, which is 0.
            let digit = |k: usize| src.get(k).is_some_and(char::is_ascii_digit);
            let num = i + 1 + usize::from(matches!(next, Some('+' | '-')) && digit(i + 2));
            if digit(num) || (src.get(num) == Some(&'.') && digit(num + 1)) {
                i = num;
                while digit(i) || (src.get(i) == Some(&'.') && src.get(i + 1) != Some(&'.')) {
                    i += 1;
                }
                i = run(i);
                Tk::Num(s_of(src, st, i))
            } else {
                i = if sqlcmd_var(src, i).is_some() { run(i) } else { run(i + 1) };
                let text = s_of(src, st, i);
                if text.chars().count() == 1 { Tk::Num(text) } else { Tk::Param(text) }
            }
        } else if c == '$' && d == Dialect::MySql {
            // A name may begin with it.
            i = run(i + 1);
            Tk::Word(s_of(src, st, i))
        } else if c == '$' && next.is_some_and(|x| x.is_alphabetic() || x == '_') {
            i = run(i + 1);
            Tk::Param(s_of(src, st, i))
        } else if let Some(e) = tsql_pseudo(src, i).filter(|_| d == Dialect::SqlServer) {
            i = e;
            Tk::Param(s_of(src, st, i))
        } else if let Some(e) = py_param(src, i) {
            i = e;
            Tk::Param(s_of(src, st, i))
        } else if c == '%' && next.is_some_and(char::is_alphabetic) && !sql_operand(last()) {
            // "from %s_log": no modulo without a value before it.
            i = run(i + 1);
            Tk::Param(s_of(src, st, i))
        } else if c.is_ascii_digit() || (c == '.' && next.is_some_and(|x| x.is_ascii_digit()) && !(i > 0 && (word_char(src[i - 1]) || matches!(src[i - 1], '`' | '"' | ']' | '.')))) {
            if c == '0' && matches!(next, Some('x' | 'X')) {
                i += 2;
                while i < n && src[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                // "1..n" in PL/pgSQL's FOR is a range, not a number.
                while i < n && (src[i].is_ascii_digit() || (src[i] == '.' && src.get(i + 1) != Some(&'.'))) {
                    i += 1;
                }
                if i < n && matches!(src[i], 'e' | 'E') && src.get(i + 1).is_some_and(|x| x.is_ascii_digit() || ((*x == '-' || *x == '+') && src.get(i + 2).is_some_and(|y| y.is_ascii_digit()))) {
                    i += 2;
                    while i < n && src[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            // MySQL names may begin with a digit (2fa_codes), and 1_000 is a number.
            i = run(i);
            Tk::Num(s_of(src, st, i))
        } else if c == '@' && d == Dialect::MySql && matches!(next, Some('\'' | '"' | '`')) {
            // @'host' of an account, @`user variable`.
            let q = src[i + 1];
            i = quoted_end(src, i + 1, q, q != '`').ok_or_else(|| FmtError::at(src, st + 1, tf(format!("Chuỗi chưa đóng dấu {q}"))))?;
            Tk::Param(s_of(src, st, i))
        } else if c == '@' && d == Dialect::Postgres && next.is_some_and(|x| x.is_alphabetic() || x == '_') {
            // A .NET driver's @name; as PostgreSQL's own "absolute value" it reads the same.
            i = run(i + 1);
            Tk::Param(s_of(src, st, i))
        } else if c == '@' && d != Dialect::Postgres && next.is_some_and(|x| x == '@' || x.is_alphanumeric() || x == '_') {
            i = run(i + 1);
            while src.get(i) == Some(&'@') && !at_delim(i) {
                i = run(i + 1);
            }
            Tk::Param(s_of(src, st, i))
        } else if c == ':' && next.is_some_and(|x| x.is_alphabetic() || x == '_') && !(i > 0 && (src[i - 1] == ':' || (d == Dialect::MySql && word_char(src[i - 1])))) {
            i = run(i + 1);
            Tk::Param(s_of(src, st, i))
        } else if c == '?' && next.is_some_and(|x| x.is_ascii_digit()) {
            // JPA's ?1.
            i += 1;
            while i < n && src[i].is_ascii_digit() {
                i += 1;
            }
            Tk::Param(s_of(src, st, i))
        } else if c == '?' && d != Dialect::Postgres {
            // "??" is a name for the Node.js driver of MySQL.
            i += if next == Some('?') { 2 } else { 1 };
            Tk::Param(s_of(src, st, i))
        } else if letter(c) || (c == '#' && d == Dialect::SqlServer) {
            i = run(i);
            let w = s_of(src, st, i);
            // N'…', E'…', X'…', B'…': a string with a prefix.
            if src.get(i) == Some(&'\'') && w.chars().count() == 1 && "nNeExXbB".contains(w.as_str()) {
                let bs = d == Dialect::MySql || w.eq_ignore_ascii_case("e");
                i = quoted_end(src, i, '\'', bs).ok_or_else(|| FmtError::at(src, st, t("Chuỗi chưa đóng dấu '")))?;
                Tk::Lit(s_of(src, st, i))
            } else if d == Dialect::Postgres && w.eq_ignore_ascii_case("u") && src.get(i) == Some(&'&') && matches!(src.get(i + 1), Some('\'' | '"')) {
                // U&'…' and U&"…": Unicode escapes.
                i = quoted_end(src, i + 1, src[i + 1], false).ok_or_else(|| FmtError::at(src, st, t("Chuỗi chưa đóng dấu '")))?;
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
                _ if d == Dialect::Postgres && pg_op_len(src, st) > 0 => {
                    i = st + pg_op_len(src, st);
                    Tk::Op(s_of(src, st, i))
                }
                _ => {
                    i -= 1;
                    let op = SQL_OPS.iter().find(|op| starts_at(src, i, op) && (d == Dialect::Postgres || !PG_ONLY_OPS.contains(op))).map(|s| s.to_string()).unwrap_or_else(|| c.to_string());
                    i += op.chars().count();
                    Tk::Op(op)
                }
            }
        };
        out.push(STok { k, pos: st, own_line: nl, glued });
        nl = false;
        // COPY t FROM stdin; is followed by rows of data up to "\.": not SQL at all.
        if d == Dialect::Postgres && matches!(out.last(), Some(STok { k: Tk::Semi, .. })) {
            let words: Vec<&str> = out[..out.len() - 1].iter().rev().take_while(|t| !matches!(t.k, Tk::Semi | Tk::Client(_))).filter_map(|t| if let Tk::Word(w) = &t.k { Some(w.as_str()) } else { None }).collect();
            let copy = words.last().is_some_and(|w| w.eq_ignore_ascii_case("copy")) && words.windows(2).any(|p| p[0].eq_ignore_ascii_case("stdin") && p[1].eq_ignore_ascii_case("from"));
            if copy {
                if let Some(a) = find_from(src, i, "\n") {
                    if let Some(e) = find_from(src, a, "\n\\.") {
                        out.push(STok { k: Tk::Client(s_of(src, a + 1, e + 3)), pos: a + 1, own_line: true, glued: false });
                        i = e + 3;
                    }
                }
            }
        }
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
    /// A BETWEEN whose AND has not come yet.
    between: bool,
    /// A CASE with several WHENs: one per line.
    multi: bool,
}

impl Level {
    fn new(kind: PKind, base: usize, ret: usize, clause: &str, pos: usize) -> Self {
        Level { kind, base, ret, clause: clause.into(), pos, between: false, multi: false }
    }
}

/// How many WHENs the CASE at token `i` has of its own.
fn case_whens(toks: &[STok], i: usize) -> usize {
    let (mut cases, mut brackets, mut whens) = (1usize, 0usize, 0);
    for tk in &toks[i + 1..] {
        match &tk.k {
            Tk::Open => brackets += 1,
            Tk::Close if brackets == 0 => break,
            Tk::Close => brackets -= 1,
            Tk::Semi | Tk::Delim(_) => break,
            Tk::Word(w) if w.eq_ignore_ascii_case("case") => cases += 1,
            Tk::Word(w) if w.eq_ignore_ascii_case("end") => {
                cases -= 1;
                if cases == 0 {
                    break;
                }
            }
            Tk::Word(w) if cases == 1 && w.eq_ignore_ascii_case("when") => whens += 1,
            _ => {}
        }
    }
    whens
}

/// Words that start a statement in T-SQL, where ";" is optional: at the start of a source line they
/// start one in the output too.
const TSQL_START: &[&str] = &[
    "alter", "begin", "break", "close", "commit", "continue", "create", "deallocate", "declare", "delete", "drop", "else", "exec", "execute", "if", "insert", "merge", "open", "print", "raiserror", "return",
    "rollback", "save", "set", "throw", "truncate", "update", "waitfor", "while",
];

/// Whether `l`, first on its line, starts a new T-SQL statement after the word `prev` in a statement
/// of kind `stmt`.
fn tsql_starts(l: &str, prev: &str, stmt: &str, clause: &str) -> bool {
    if !TSQL_START.contains(&l) || matches!(prev, "or" | "then" | "for" | "on" | "after" | "of" | "with" | "table" | "view" | "procedure" | "proc" | "function" | "trigger" | "index" | "database" | "schema" | "user" | "role" | "type" | "sequence") {
        return false;
    }
    match l {
        "set" => !matches!(clause, "update") && !matches!(stmt, "alter"),
        // INSERT INTO t EXEC p; WITH x AS (…) INSERT / UPDATE / DELETE.
        "exec" | "execute" => clause != "insert",
        "insert" | "update" | "delete" | "merge" => stmt != "with",
        _ => true,
    }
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

/// Closes the CASE expressions left open on top of the stack (a missing END is not our error).
fn pop_cases(st: &mut Vec<Level>) {
    while st.len() > 1 && st.last().is_some_and(|l| l.clause == "case") {
        st.pop();
    }
}

/// The body of the PostgreSQL function, procedure or DO block that token `i` is, laid out. None when
/// it is no such body, is in another language, or would not read back the same: then it is copied.
fn pg_body(toks: &[STok], i: usize, stmt: &str, o: &SqlOpts) -> Option<String> {
    let Tk::Lit(s) = &toks[i].k else { return None };
    let is = |k: usize, w: &str| matches!(toks.get(k).map(|t| &t.k), Some(Tk::Word(x)) if x.eq_ignore_ascii_case(w));
    if o.dialect != Dialect::Postgres || !s.starts_with('$') || i == 0 || !(stmt == "do" || (stmt == "create" && is(i - 1, "as"))) {
        return None;
    }
    let ends = |t: &STok| matches!(t.k, Tk::Semi | Tk::Client(_));
    let from = toks[..i].iter().rposition(ends).map_or(0, |k| k + 1);
    let to = toks[i..].iter().position(ends).map_or(toks.len(), |k| i + k);
    // CREATE [OR REPLACE] FUNCTION, after any comments.
    if stmt == "create" && !(from..i).any(|k| is(k, "function") || is(k, "procedure")) {
        return None;
    }
    let lang = (from..to).find(|&k| is(k, "language")).and_then(|k| match toks.get(k + 1).map(|t| &t.k) {
        Some(Tk::Word(x) | Tk::Lit(x)) => Some(x.trim_matches(['\'', '"']).to_lowercase()),
        _ => None,
    });
    let pl = match lang.as_deref() {
        Some("plpgsql") => true,
        Some("sql") => false,
        None if stmt == "do" => true,
        _ => return None,
    };
    let (open, rest) = s.split_at(s[1..].find('$')? + 2);
    let body = rest.strip_suffix(open)?;
    // "#variable_conflict …" is a line of its own.
    if body.lines().any(|l| l.trim_start().starts_with('#')) {
        return None;
    }
    let out = sql_layout(body, o, Some(pl)).ok()?;
    let kinds = |x: &str| -> Option<Vec<Tk>> {
        let chars: Vec<char> = x.chars().collect();
        Some(sql_tokens(&chars, o.dialect).ok()?.into_iter().map(|t| if let Tk::Word(w) = t.k { Tk::Word(w.to_lowercase()) } else { t.k }).collect())
    };
    (!out.is_empty() && !out.contains(open) && kinds(&out)? == kinds(body)?).then(|| format!("{open}\n{out}{open}"))
}

/// Formats SQL: clauses on their own lines, subqueries indented, keywords in the chosen case.
/// Strings, quoted names and comments are copied as they are, and so are dollar quotes unless they
/// hold the body of a function in SQL or PL/pgSQL.
pub fn format_sql(src: &str, o: &SqlOpts) -> Result<String, FmtError> {
    sql_layout(src, o, None)
}

/// `format_sql`; `body` is set inside a PostgreSQL function body: true for PL/pgSQL, false for SQL.
fn sql_layout(src: &str, o: &SqlOpts, body: Option<bool>) -> Result<String, FmtError> {
    let pl = body == Some(true);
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
    let mut st = vec![Level::new(PKind::Block, 0, 0, "", 0)];
    let mut stmt = String::new();
    // In a PostgreSQL CREATE FUNCTION / PROCEDURE with its body in dollar quotes.
    let mut func = false;
    // The open BEGIN / IF / LOOP / CASE blocks of a procedure; their number is the indentation.
    let mut blocks: Vec<&'static str> = Vec::new();
    let mut prev: Option<Tk> = None;
    // The output's last line ends in a -- comment (or is the client's): a ";" must not be written into it.
    let mut line_com = false;
    let mut i = 0;
    while i < toks.len() {
        let tk = &toks[i];
        let (kind, mut base) = {
            let l = st.last().unwrap();
            (l.kind, l.base)
        };
        let mut clause = st.last().unwrap().clause.clone();
        match &tk.k {
            Tk::Client(c) => {
                pop_cases(&mut st);
                if st.len() > 1 {
                    return Err(sql_unclosed(&chars, st.last().unwrap()));
                }
                blocks.clear();
                w.nl(0);
                if c.ends_with("\\.") {
                    // COPY's rows begin right under it: a blank line would be a row.
                    while w.out.ends_with("\n\n") {
                        w.out.pop();
                    }
                }
                w.out.push_str(c);
                w.out.push_str(if c.starts_with(['\\', ':', '!']) && !c.ends_with("\\.") { "\n" } else { "\n\n" });
                w.space = false;
                stmt.clear();
                st[0] = Level::new(PKind::Block, 0, 0, "", 0);
                // Nor may a ";" be written into the client's line.
                line_com = true;
                prev = Some(Tk::Semi);
                i += 1;
                continue;
            }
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
                let mut kw = sql_kw(&toks, i);
                let mut at_start = matches!(prev, None | Some(Tk::Semi)) && st.len() == 1;
                let prev_word = match &prev {
                    Some(Tk::Word(x)) => x.to_lowercase(),
                    _ => String::new(),
                };
                let next = toks.get(i + 1).map(|t| &t.k);
                let next_word = word(i + 1);
                let (my, ss) = (o.dialect == Dialect::MySql, o.dialect == Dialect::SqlServer);
                // "WHEN -1 THEN": a sign, not something done with a column of that name.
                let sign = matches!(next, Some(Tk::Op(x)) if x == "-" || x == "+") && matches!(l.as_str(), "when" | "if" | "while" | "until" | "elseif" | "elsif" | "return")
                    // "BEGIN <<label>>".
                    || pl && matches!(next, Some(Tk::Op(x)) if x == "<<") && matches!(l.as_str(), "begin" | "then" | "else" | "loop");
                let named = matches!(&prev, Some(Tk::Dot | Tk::Comma)) || matches!(&prev, Some(Tk::Op(x)) if x != ":") || (matches!(next, Some(Tk::Dot | Tk::Comma | Tk::Op(_))) && !sign);
                if ss && st.len() == 1 && tk.own_line && !at_start && !named && tsql_starts(&l, &prev_word, &stmt, &clause) {
                    // Not under the query of a DECLARE … CURSOR FOR before it.
                    base = blocks.len();
                    st[0].base = base;
                    w.nl(base);
                    stmt.clear();
                    clause.clear();
                    st[0].clause.clear();
                    at_start = true;
                }
                if at_start && matches!(l.as_str(), "while" | "loop" | "repeat" | "call" | "print" | "return" | "elseif" | "elsif" | "until" | "leave" | "iterate" | "open" | "close" | "execute" | "throw" | "raiserror") && !named {
                    kw = true;
                }
                let pl_word = pl
                    && !named
                    && match prev_word.as_str() {
                        "return" => matches!(l.as_str(), "query" | "next"),
                        "raise" => matches!(l.as_str(), "exception" | "notice" | "warning" | "info" | "debug" | "log"),
                        "get" => l == "diagnostics",
                        "in" => stmt == "for" && l == "execute" || stmt == "foreach" && l == "array",
                        _ if l == "cursor" => next_word == "for",
                        _ => at_start && matches!(l.as_str(), "perform" | "raise" | "exception" | "exit" | "continue" | "foreach" | "get" | "assert"),
                    };
                // The words between a function's name and its body.
                let head_word = func && blocks.is_empty() && st.len() == 1 && clause.is_empty() && !named && !matches!(prev_word.as_str(), "function" | "procedure" | "exists" | "language")
                    && matches!(l.as_str(), "returns" | "language" | "setof" | "immutable" | "stable" | "volatile" | "strict" | "security" | "definer" | "invoker" | "parallel");
                if pl_word || head_word {
                    kw = true;
                }
                if stmt.is_empty() {
                    stmt = l.clone();
                }
                if stmt == "create" && clause.is_empty() && matches!(l.as_str(), "function" | "procedure") {
                    func = o.dialect == Dialect::Postgres && toks[i..].iter().take_while(|t| !matches!(t.k, Tk::Semi)).any(|t| matches!(&t.k, Tk::Lit(s) if s.starts_with('$')));
                }
                let shown = if kw { case(text) } else { text.clone() };
                // CASE … END, one WHEN per line when it has several.
                let in_case = st.last().is_some_and(|x| x.clause == "case");
                if kw && l == "case" && !(at_start && (my || pl) && !blocks.is_empty()) {
                    w.put(&shown, true);
                    let mut lv = Level::new(PKind::Inline, base, w.cur, "case", tk.pos);
                    lv.multi = case_whens(&toks, i) > 1;
                    st.push(lv);
                    prev = Some(this);
                    i += 1;
                    continue;
                }
                if kw && in_case && matches!(l.as_str(), "when" | "else" | "end") {
                    let (multi, ret) = st.last().map(|x| (x.multi, x.ret)).unwrap_or_default();
                    if multi {
                        w.nl(if l == "end" { ret } else { ret + 1 });
                    }
                    w.put(&shown, true);
                    if l == "end" {
                        st.pop();
                    }
                    prev = Some(this);
                    i += 1;
                    continue;
                }
                // The blocks of procedures, functions and triggers. `opens`: the body that follows is
                // one level deeper.
                if st.len() == 1 && !named {
                    let last = blocks.last().copied().unwrap_or("");
                    let mut opens: Option<&'static str> = None;
                    let mut done = true;
                    match l.as_str() {
                        "declare" if pl && at_start => {
                            if last == "declare" {
                                blocks.pop();
                            }
                            w.nl(blocks.len());
                            w.put(&shown, true);
                            opens = Some("declare");
                        }
                        "exception" if pl && at_start && last == "begin" => {
                            // Its WHENs are laid out like those of a CASE.
                            blocks.pop();
                            w.nl(blocks.len());
                            w.put(&shown, true);
                            blocks.push("case");
                        }
                        "begin"
                            if next.is_some_and(|k| !matches!(k, Tk::Semi | Tk::Close | Tk::Delim(_)))
                                && !matches!(next_word.as_str(), "tran" | "transaction" | "work" | "isolation" | "read" | "deferred" | "immediate" | "exclusive" | "dialog" | "distributed")
                                && match o.dialect {
                                    Dialect::MySql => clause.is_empty(),
                                    Dialect::Postgres => next_word == "atomic" || (pl && at_start),
                                    Dialect::SqlServer => true,
                                } =>
                        {
                            if last == "declare" {
                                blocks.pop();
                                base = blocks.len();
                            }
                            w.nl(base);
                            w.put(&shown, true);
                            if matches!(next_word.as_str(), "try" | "catch" | "atomic") {
                                w.put(&case(&next_word), true);
                                i += 1;
                            }
                            opens = Some("begin");
                        }
                        "end" if !blocks.is_empty() && prev_word != "select" && next_word != "from" => {
                            if last == "when" {
                                blocks.pop();
                            }
                            blocks.pop();
                            w.nl(blocks.len());
                            w.put(&shown, true);
                            if ((my || pl) && matches!(next_word.as_str(), "if" | "loop" | "while" | "repeat" | "case")) || (ss && matches!(next_word.as_str(), "try" | "catch")) {
                                w.put(&case(&next_word), true);
                                i += 1;
                            }
                        }
                        "then" if (my || pl) && (matches!(stmt.as_str(), "if" | "elseif" | "elsif") || (stmt == "when" && last == "case")) => {
                            w.put(&case(text), true);
                            opens = Some(if stmt == "when" { "when" } else { "if" });
                        }
                        "elseif" | "elsif" if last == "if" => {
                            blocks.pop();
                            w.nl(blocks.len());
                            w.put(&case(text), true);
                        }
                        "else" if matches!(last, "if" | "when" | "case") => {
                            if last != "case" {
                                blocks.pop();
                            }
                            w.nl(blocks.len());
                            w.put(&shown, true);
                            opens = Some(if last == "if" { "if" } else { "when" });
                        }
                        "else" if ss => {
                            w.nl(base);
                            w.put(&shown, true);
                            // What follows is a statement of its own.
                            stmt.clear();
                            st[0].clause.clear();
                            prev = Some(Tk::Semi);
                            i += 1;
                            continue;
                        }
                        "case" if (my || pl) && at_start && !blocks.is_empty() => {
                            w.put(&shown, true);
                            blocks.push("case");
                        }
                        // EXIT WHEN / CONTINUE WHEN inside a CASE has its own WHEN.
                        "when" if matches!(last, "when" | "case") && !matches!(prev_word.as_str(), "exit" | "continue") && !matches!(stmt.as_str(), "exit" | "continue") => {
                            if last == "when" {
                                blocks.pop();
                            }
                            w.nl(blocks.len());
                            w.put(&shown, true);
                        }
                        "loop" if ((my && clause.is_empty()) || pl) && stmt != "end" => {
                            if !clause.is_empty() {
                                // After the query of FOR r IN SELECT ….
                                w.nl(blocks.len());
                            }
                            w.put(&case(text), true);
                            opens = Some("loop");
                        }
                        "repeat" if my && clause.is_empty() && stmt != "end" && !matches!(next, Some(Tk::Open)) => {
                            w.put(&case(text), true);
                            opens = Some("loop");
                        }
                        "do" if my && stmt == "while" => {
                            w.put(&shown, true);
                            opens = Some("loop");
                        }
                        "until" if last == "loop" => {
                            w.nl(blocks.len() - 1);
                            w.put(&case(text), true);
                        }
                        _ => done = false,
                    }
                    if done {
                        st[0].clause.clear();
                        st[0].between = false;
                        prev = Some(this);
                        stmt = if matches!(l.as_str(), "elsif" | "elseif" | "when" | "until" | "case" | "end") { l.clone() } else { String::new() };
                        if let Some(kind) = opens {
                            blocks.push(kind);
                            if sql_keep_trailing(&toks, i + 1, &mut w) {
                                i += 1;
                                line_com = true;
                            }
                            w.cur = blocks.len();
                            w.force_nl = true;
                            prev = Some(Tk::Semi);
                        }
                        st[0].base = blocks.len();
                        i += 1;
                        continue;
                    }
                }
                // The query of RETURN QUERY, FOR r IN and CURSOR FOR stands deeper than its statement.
                let query = kw && st.len() == 1 && clause.is_empty() && matches!(l.as_str(), "select" | "with" | "insert" | "update" | "delete" | "values");
                if query && (stmt == "declare" && prev_word == "for" || pl && (matches!(prev_word.as_str(), "query" | "for") || (stmt == "for" && prev_word == "in"))) {
                    base = blocks.len() + 1;
                    st[0].base = base;
                }
                let mut handled = true;
                if kw && kind == PKind::Block {
                    match l.as_str() {
                        // RAISE … USING, EXECUTE … USING.
                        "using" if pl && clause.is_empty() => handled = false,
                        // GRANT SELECT, INSERT ON t: privileges, not statements.
                        "select" | "insert" | "update" | "delete" | "truncate" | "references" if matches!(stmt.as_str(), "grant" | "revoke" | "deny") => handled = false,
                        // CREATE TRIGGER … BEFORE INSERT OR UPDATE ON t; ON DELETE CASCADE.
                        "insert" | "update" | "delete" if matches!(prev_word.as_str(), "before" | "after" | "of" | "on") || (stmt == "create" && (matches!(prev_word.as_str(), "or" | "for") || matches!(prev, Some(Tk::Comma)))) => handled = false,
                        // a IS DISTINCT FROM b.
                        "from" if prev_word == "distinct" && matches!(word(i.saturating_sub(2)).as_str(), "is" | "not") => handled = false,
                        "when" if stmt == "merge" => {
                            w.nl(base);
                            w.put(&shown, true);
                        }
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
                        "set" if stmt != "update" && clause != "update" => handled = false,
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
                        "and" if st.last().is_some_and(|x| x.between) => {
                            st.last_mut().unwrap().between = false;
                            handled = false;
                        }
                        "and" | "or" if matches!(clause.as_str(), "where" | "having" | "join") => {
                            w.nl(base + 1);
                            w.put(&shown, true);
                        }
                        "go" if o.dialect == Dialect::SqlServer && tk.own_line => {
                            w.nl(0);
                            w.put(&shown, false);
                            // "GO 5" runs the batch five times: the count stays on its line.
                            if let Some(STok { k: Tk::Num(n), own_line: false, .. }) = toks.get(i + 1) {
                                w.put(n, true);
                                i += 1;
                            }
                            w.out.push_str("\n\n");
                            blocks.clear();
                            st[0].base = 0;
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
                        st.last_mut().unwrap().between = true;
                    }
                    w.put(&shown, true);
                }
                i += 1;
            }
            Tk::Lit(s) | Tk::Num(s) | Tk::Param(s) => {
                if sql_string_goes_on(prev.as_ref(), tk, o.dialect) {
                    let c = w.cur;
                    w.nl(c);
                }
                if !tk.glued && matches!(&prev, Some(Tk::Op(x)) if x == "-" || x == "+") && (s.starts_with('%') || (o.dialect == Dialect::Postgres && s.starts_with('@'))) {
                    // "- %s" with -5 in it would be "--5"; "-@x" is another operator.
                    w.space = true;
                }
                match pg_body(&toks, i, &stmt, o).filter(|_| body.is_none() && st.len() == 1) {
                    Some(b) => w.put(&b, true),
                    None => w.put(s, !sql_at_host(prev.as_ref(), tk, o.dialect)),
                }
                i += 1;
            }
            Tk::Op(op) => {
                if matches!(&prev, Some(Tk::Op(x)) if !matches!(x.as_str(), "[" | "]" | "::" | ":")) && !w.out.ends_with([' ', '\t', '\n']) {
                    // "- @x" is a sign and an operator, "-@" would be one.
                    w.space = true;
                }
                let label = match (toks.get(i + 1).map(|t| &t.k), toks.get(i + 2).map(|t| &t.k)) {
                    (Some(Tk::Word(x)), Some(Tk::Op(e))) if pl && op == "<<" && e == ">>" && st.len() == 1 && matches!(prev, None | Some(Tk::Semi)) => Some(format!("<<{x}>>")),
                    _ => None,
                };
                if let Some(label) = label {
                    // <<outer>> names the loop or block under it.
                    w.put(&label, true);
                    w.force_nl = true;
                    prev = Some(Tk::Semi);
                    i += 3;
                    continue;
                }
                if op == "%" && o.dialect == Dialect::Postgres && matches!(word(i + 1).as_str(), "type" | "rowtype") {
                    // t.x%TYPE
                    w.put("%", false);
                    w.space = false;
                } else if op == "[" {
                    // An array subscript or literal (a[1], ARRAY['x']): no spaces inside, and its
                    // commas never break the line.
                    let tight = matches!(prev, Some(Tk::Word(_) | Tk::Close | Tk::Lit(_) | Tk::Param(_))) || matches!(&prev, Some(Tk::Op(x)) if x == "]");
                    w.put("[", !tight);
                    w.space = false;
                    st.push(Level::new(PKind::Inline, base, w.cur, "[", tk.pos));
                } else if op == "]" {
                    pop_cases(&mut st);
                    if st.len() > 1 && st.last().is_some_and(|l| l.clause == "[") {
                        st.pop();
                    }
                    w.put("]", false);
                } else if op == ":" && st.last().is_some_and(|l| l.clause == "[") {
                    // A slice: a[1:2].
                    w.put(":", false);
                    w.space = false;
                } else if op == ":" && o.dialect != Dialect::Postgres && st.len() == 1 && matches!(prev, Some(Tk::Word(_) | Tk::Lit(_))) {
                    // A label: read_loop: LOOP, and T-SQL's retry: for GOTO.
                    w.put(":", false);
                } else if op == "::" {
                    w.put("::", false);
                    w.space = false;
                } else if (op == "-" || op == "+") && match &prev {
                    None | Some(Tk::Open) | Some(Tk::Comma) | Some(Tk::Semi) => true,
                    Some(Tk::Op(x)) => x != "]",
                    Some(Tk::Word(x)) => (is_kw(&x.to_lowercase()) && !SQL_FUNCS.contains(&x.to_lowercase().as_str())) || (!blocks.is_empty() && ["return", "elsif", "elseif", "while", "until"].iter().any(|k| x.eq_ignore_ascii_case(k))),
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
                            // MySQL's IF(a, b, c) inside an expression is a call.
                            let call = SQL_FUNCS.contains(&lx.as_str()) || (lx == "if" && o.dialect == Dialect::MySql && !clause.is_empty());
                            !call || lx == "values" && sub || sql_table_name(&toks, i - 1)
                        } else {
                            // A function call, or a table name before its column list.
                            i >= 2 && (matches!(word(i - 2).as_str(), "into" | "table" | "exists" | "using") || (lx == "filter" && matches!(toks[i - 2].k, Tk::Close)))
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
                    st.push(Level::new(PKind::Block, ret + 1, ret, "", tk.pos));
                } else if stmt == "create"
                    && st.len() == 1
                    // Not the calls in the body of a view or a function.
                    && clause.is_empty()
                    && matches!(prev, Some(Tk::Word(_)) | Some(Tk::Lit(_)))
                    && (sql_table_name(&toks, i - 1) || !matches!(&prev, Some(Tk::Word(x)) if SQL_FUNCS.contains(&x.to_lowercase().as_str())))
                    // "CREATE FUNCTION f()": an empty list stays "()".
                    && !matches!(toks.get(i + 1).map(|t| &t.k), Some(Tk::Close))
                {
                    st.push(Level::new(PKind::List, ret + 1, ret, "", tk.pos));
                    if sql_keep_trailing(&toks, i + 1, &mut w) {
                        i += 1;
                        line_com = true;
                    }
                    w.nl(ret + 1);
                } else {
                    st.push(Level::new(PKind::Inline, base, ret, "", tk.pos));
                }
                i += 1;
            }
            Tk::Close => {
                pop_cases(&mut st);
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
            Tk::Semi | Tk::Delim(_) => {
                pop_cases(&mut st);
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
                stmt.clear();
                func = false;
                st[0].clause.clear();
                st[0].between = false;
                st[0].base = blocks.len();
                if let Tk::Delim(d) = &tk.k {
                    if !w.out.is_empty() && !w.out.ends_with('\n') {
                        w.out.push(' ');
                    }
                    w.out.push_str(d);
                    blocks.clear();
                    st[0].base = 0;
                    prev = Some(Tk::Semi);
                } else {
                    w.out.push(';');
                    prev = Some(this);
                }
                w.space = false;
                w.cur = blocks.len();
                if blocks.is_empty() {
                    w.out.push_str("\n\n");
                } else {
                    // Inside a block the statements follow each other without a blank line.
                    if sql_keep_trailing(&toks, i + 1, &mut w) {
                        i += 1;
                        line_com = true;
                    }
                    w.force_nl = true;
                }
                i += 1;
                continue;
            }
            Tk::LineCom(_) | Tk::BlockCom(_) | Tk::Client(_) => unreachable!(),
        }
        prev = Some(this);
    }
    pop_cases(&mut st);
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
    /// HTML that ends before its end tag: often half a page (a header.php), so none is written.
    open: bool,
}

const HTML_VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const HTML_RAW: &[&str] = &["script", "style", "pre", "textarea"];
const HTML_INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "bdo", "br", "cite", "code", "data", "dfn", "em", "i", "img", "kbd", "label", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "u", "var",
    "acronym", "big", "del", "font", "ins", "map", "nobr", "rp", "rt", "ruby", "slot", "strike", "tspan", "tt", "wbr",
];
/// Shown in the line like a word, with a box of their own inside: space around them shows, space at
/// their inner edges does not.
const HTML_ATOM: &[&str] = &["audio", "button", "canvas", "embed", "iframe", "input", "marquee", "math", "meter", "object", "output", "picture", "progress", "select", "svg", "textarea", "video"];
/// Take no place on the page: text on their two sides touches.
const HTML_HIDDEN: &[&str] = &["link", "meta", "noscript", "script", "style", "template"];

/// Opening `tag` ends an open <p>, <li>, <td>… whose end tag may be left out: how many elements of
/// the stack stay open. Nesting them instead would move the end tags the output writes.
fn implied_end(stack: &[(El, usize)], tag: &str) -> usize {
    let closes: &[&str] = match tag {
        "li" => &["li"],
        "dt" | "dd" => &["dt", "dd"],
        "option" => &["option"],
        "optgroup" => &["option", "optgroup"],
        "td" | "th" => &["td", "th"],
        "tr" => &["tr", "td", "th", "caption", "colgroup"],
        "thead" | "tbody" | "tfoot" => &["thead", "tbody", "tfoot", "tr", "td", "th", "caption", "colgroup"],
        "body" => &["head"],
        "address" | "article" | "aside" | "blockquote" | "details" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "main" | "menu"
        | "nav" | "ol" | "p" | "pre" | "search" | "section" | "table" | "ul" => &["p"],
        _ => return stack.len(),
    };
    let mut keep = stack.len();
    for (k, (e, _)) in stack.iter().enumerate().rev() {
        let n = e.name.to_ascii_lowercase();
        if closes.contains(&n.as_str()) {
            keep = k;
        } else if n != "p" {
            break;
        }
    }
    keep
}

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
        let kids = match stack.last_mut() {
            Some((e, _)) => &mut e.kids,
            None => root,
        };
        // A stray "<" between two texts leaves one text.
        if let (Some(XN::Text(a)), XN::Text(b)) = (kids.last_mut(), &node) {
            a.push_str(b);
        } else {
            kids.push(node);
        }
    }
    let same = |a: &str, b: &str| if html { a.eq_ignore_ascii_case(b) } else { a == b };
    let tag_end = |k: usize| template_end(src, k).filter(|_| html);
    while i < n {
        if let Some(e) = tag_end(i).filter(|_| !starts_at(src, i, "<?")) {
            add(&mut stack, &mut root, XN::CData(s_of(src, i, e)));
            i = e;
            continue;
        }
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
                // An internal subset holds entity values and comments: copied as it is.
                let text = s_of(src, i, j + 1);
                add(&mut stack, &mut root, XN::Decl(if text.contains('[') { text } else { collapse_ws(&text) }));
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
                    // With nothing to close it stays: "</p>" alone makes an empty paragraph, and a footer.php
                    // closes what another file opened.
                    _ if html => add(&mut stack, &mut root, XN::CData(s_of(src, i, e + 1))),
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
                    j = tag_end(j).unwrap_or(j + 1);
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
                        j = tag_end(j).unwrap_or(j + 1);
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
                            // href="{% url "home" %}": the quotes inside a template tag are its own.
                            let mut x = k + 1;
                            while x < n && src[x] != q {
                                x = tag_end(x).unwrap_or(x + 1);
                            }
                            let e = Some(x).filter(|x| *x < n).or_else(|| (k + 1..n).find(|&x| src[x] == q)).ok_or_else(|| FmtError::at(src, k, t("Giá trị thuộc tính chưa đóng ngoặc")))?;
                            attrs.push(format!("{aname}={}", s_of(src, k, e + 1)));
                            j = e + 1;
                        } else {
                            if !html {
                                return Err(FmtError::at(src, k, tf(format!("Giá trị của thuộc tính {aname} phải nằm trong ngoặc kép"))));
                            }
                            let v0 = k;
                            let mut tpl = false;
                            while k < n && !src[k].is_whitespace() && src[k] != '>' {
                                tpl |= tag_end(k).is_some();
                                k = tag_end(k).unwrap_or(k + 1);
                            }
                            let v = s_of(src, v0, k);
                            attrs.push(match (v.contains('"'), v.contains('\'')) {
                                _ if tpl => format!("{aname}={v}"),
                                (false, _) => format!("{aname}=\"{v}\""),
                                (true, false) => format!("{aname}='{v}'"),
                                (true, true) => format!("{aname}={v}"),
                            });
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
                if html {
                    let keep = implied_end(&stack, &lname);
                    while stack.len() > keep {
                        let (done, _) = stack.pop().unwrap();
                        add(&mut stack, &mut root, XN::El(done));
                    }
                }
                let mut el = El { name: name.clone(), attrs, kids: Vec::new(), empty_tag, void, raw: None, open: false };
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
        while i < n && src[i] != '<' && tag_end(i).is_none() {
            i += 1;
        }
        add(&mut stack, &mut root, XN::Text(s_of(src, a, i)));
    }
    if let Some((el, pos)) = stack.last() {
        if !html {
            return Err(FmtError::at(src, *pos, tf(format!("Thẻ <{}> chưa đóng", el.name))));
        }
    }
    while let Some((mut el, _)) = stack.pop() {
        el.open = true;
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

/// Marks a space of the text in a run: a place a long run may break, unlike a space inside a tag or
/// an attribute value.
const TEXT_SP: char = '\u{1}';
/// A line break the source had between two elements of a run: it stays one.
const TEXT_NL: char = '\u{2}';

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    Block,
    /// Part of the text around it: every space at its edges, inside and out, shows.
    Inline,
    Atom,
}

fn flow_of(e: &El) -> Flow {
    let n = e.name.to_ascii_lowercase();
    if HTML_ATOM.contains(&n.as_str()) {
        Flow::Atom
    } else if HTML_INLINE.contains(&n.as_str()) || n.contains('-') {
        // A custom element is inline unless its style says otherwise.
        Flow::Inline
    } else {
        Flow::Block
    }
}

fn is_blank(x: &str) -> bool {
    x.chars().all(|c| c.is_ascii_whitespace())
}

/// Whether node `k` belongs to a line of text (else it is a block on lines of its own).
fn in_flow(nodes: &[XN], k: usize) -> bool {
    let touches = |n: Option<&XN>, before: bool| match n {
        Some(XN::Text(x)) => !(if before { x.ends_with(|c: char| c.is_ascii_whitespace()) } else { x.starts_with(|c: char| c.is_ascii_whitespace()) }),
        Some(XN::El(e)) => flow_of(e) != Flow::Block,
        Some(XN::CData(_)) => true,
        _ => false,
    };
    match &nodes[k] {
        XN::Text(_) | XN::Comment(_) | XN::CData(_) => true,
        // <?php … ?> prints text; <!DOCTYPE> does not.
        XN::Decl(x) => x.starts_with("<?"),
        XN::El(e) if HTML_HIDDEN.contains(&e.name.to_ascii_lowercase().as_str()) => k > 0 && touches(nodes.get(k - 1), true) && touches(nodes.get(k + 1), false),
        XN::El(e) => flow_of(e) != Flow::Block,
    }
}

/// An inline element with a block inside, such as a link around a card.
fn has_block(e: &El) -> bool {
    e.kids.iter().enumerate().any(|(k, n)| !in_flow(&e.kids, k) || matches!(n, XN::El(c) if flow_of(c) == Flow::Inline && has_block(c)))
}

/// Text and inline elements as one run whose text spaces are `TEXT_SP` / `TEXT_NL`; whatever takes
/// several lines is indented for `depth`.
fn run_str(nodes: &[XN], depth: usize, unit: &str) -> String {
    let mut s = String::new();
    for (k, node) in nodes.iter().enumerate() {
        match node {
            XN::Text(x) if is_blank(x) && x.contains('\n') && k > 0 && k + 1 < nodes.len() => s.push(TEXT_NL),
            XN::Text(x) => {
                // A line break next to a control, a comment or a template tag stays one too.
                let own = |n: Option<&XN>| matches!(n, Some(XN::Comment(_) | XN::CData(_))) || matches!(n, Some(XN::El(e)) if flow_of(e) == Flow::Atom);
                let body = x.trim_matches(|c: char| c.is_ascii_whitespace());
                let at = body.as_ptr() as usize - x.as_ptr() as usize;
                let (head, tail) = (&x[..at], &x[at + body.len()..]);
                let gap = |ws: &str, n: Option<&XN>| if ws.is_empty() { "" } else if !body.is_empty() && ws.contains('\n') && own(n) { "\u{2}" } else { "\u{1}" };
                s.push_str(gap(head, k.checked_sub(1).map(|j| &nodes[j])));
                s.push_str(&collapse_ws(body).replace(' ', "\u{1}"));
                s.push_str(gap(tail, nodes.get(k + 1)));
            }
            XN::Comment(x) | XN::CData(x) | XN::Decl(x) => s.push_str(x),
            XN::El(e) => s.push_str(&html_el(e, depth, unit)),
        }
    }
    s
}

/// The lines of a run, without the spaces at its ends.
fn run_lines(run: &str) -> Vec<String> {
    run.split(TEXT_NL).flat_map(|part| wrap_run(part, 100)).collect()
}

/// One HTML element; its first line starts where the caller is, the others are indented for `depth`.
fn html_el(e: &El, depth: usize, unit: &str) -> String {
    if e.name.eq_ignore_ascii_case("style") {
        if let Some(css) = e.raw.as_deref().filter(|_| plain_css(e)).and_then(|r| css_pretty_unit(r, unit).ok()) {
            let mut s = format!("{}>", open_tag(e));
            for l in css.trim_end().lines() {
                s.push('\n');
                if !l.is_empty() {
                    push_indent(&mut s, unit, depth + 1);
                    s.push_str(l);
                }
            }
            if !css.trim().is_empty() {
                s.push('\n');
                push_indent(&mut s, unit, depth);
            }
            return s + &format!("</{}>", e.name);
        }
    }
    // A script is copied, but its end tag on a line of its own stands under the start tag.
    if let Some((body, last)) = e.raw.as_deref().filter(|_| e.name.eq_ignore_ascii_case("script")).and_then(|r| r.rsplit_once('\n')) {
        if !body.trim().is_empty() && last.trim().is_empty() {
            let mut s = format!("{}>{body}\n", open_tag(e));
            push_indent(&mut s, unit, depth);
            return s + &format!("</{}>", e.name);
        }
    }
    if let Some(l) = leaf_str(e) {
        return l;
    }
    let (open, close) = (format!("{}>", open_tag(e)), if e.open { String::new() } else { format!("</{}>", e.name) });
    if e.kids.is_empty() {
        return open + &close;
    }
    let block = has_block(e);
    if flow_of(e) == Flow::Inline && !block {
        return open + &run_str(&e.kids, depth, unit) + &close;
    }
    let mut s = open;
    if block {
        html_pp(&e.kids, depth + 1, unit, &mut s);
    } else {
        let run = run_str(&e.kids, depth + 1, unit);
        let run = run.trim_matches([TEXT_SP, TEXT_NL]);
        if !run.contains(['\n', TEXT_NL]) && run.chars().count() <= 100 {
            return s + &run.replace(TEXT_SP, " ") + &close;
        }
        // Long text with inline tags: wrapped at its spaces, never split at a tag.
        for l in run_lines(run) {
            s.push('\n');
            push_indent(&mut s, unit, depth + 1);
            s.push_str(&l);
        }
    }
    s.push('\n');
    push_indent(&mut s, unit, depth);
    s + &close
}

/// HTML nodes, each block and each run of text between blocks on lines of its own. Space is only
/// added or dropped beside a block, where a browser shows none.
fn html_pp(nodes: &[XN], depth: usize, unit: &str, out: &mut String) {
    let line = |out: &mut String| {
        if !out.is_empty() {
            out.push('\n');
        }
        push_indent(out, unit, depth);
    };
    let mut k = 0;
    while k < nodes.len() {
        let from = k;
        while k < nodes.len() && in_flow(nodes, k) {
            k += 1;
        }
        for l in run_lines(&run_str(&nodes[from..k], depth, unit)) {
            line(out);
            out.push_str(&l);
        }
        match nodes.get(k) {
            Some(XN::El(e)) => {
                line(out);
                out.push_str(&html_el(e, depth, unit));
            }
            Some(XN::Decl(x)) => {
                line(out);
                out.push_str(x);
            }
            _ => {}
        }
        k += 1;
    }
}

/// Whether a <style> holds plain CSS that can be laid out anew: no other language, no template
/// tags, no comment or string over several lines (their inner lines would move on every run).
fn plain_css(e: &El) -> bool {
    let Some(raw) = &e.raw else { return false };
    let attrs = e.attrs.iter().all(|a| {
        let a = a.to_ascii_lowercase();
        !a.starts_with("lang") && (!a.starts_with("type") || a.contains("text/css"))
    });
    let long_comment = raw.split("/*").skip(1).any(|c| c.split("*/").next().is_some_and(|c| c.contains('\n')));
    attrs && !long_comment && !["{{", "{%", "<%", "<?", "<!--", "\\\n", "\\\r", "//"].iter().any(|x| raw.contains(x))
}

/// The nodes exactly as they were written.
fn verbatim(nodes: &[XN], out: &mut String) {
    for n in nodes {
        match n {
            XN::Text(x) | XN::Comment(x) | XN::CData(x) | XN::Decl(x) => out.push_str(x),
            XN::El(e) => match leaf_str(e) {
                Some(l) => out.push_str(&l),
                None => {
                    out.push_str(&open_tag(e));
                    out.push('>');
                    verbatim(&e.kids, out);
                    out.push_str(&format!("</{}>", e.name));
                }
            },
        }
    }
}

/// XML content whose whitespace is part of the data: text, alone or between elements, and anything
/// under xml:space="preserve".
fn xml_text(e: &El) -> bool {
    e.attrs.iter().any(|a| a.starts_with("xml:space=") && a.contains("preserve"))
        || e.kids.iter().any(|k| matches!(k, XN::CData(_)) || matches!(k, XN::Text(x) if !is_blank(x)))
        || matches!(e.kids.as_slice(), [XN::Text(x)] if !x.contains('\n'))
}

/// A long run cut into lines of about `width` chars, only where the text had a space: there a
/// line break shows the same as the space did (breaking next to a tag could add a space).
fn wrap_run(run: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut len = 0;
    for word in run.split(TEXT_SP).filter(|w| !w.is_empty()) {
        // An element over several lines counts with its first line before it, its last after it.
        let wl = word.split('\n').next().unwrap_or("").chars().count();
        if len > 0 && len + 1 + wl > width {
            lines.push(std::mem::take(&mut cur));
            len = 0;
        }
        if len > 0 {
            cur.push(' ');
            len += 1;
        }
        cur.push_str(word);
        len = match word.rsplit_once('\n') {
            Some((_, last)) => last.chars().count(),
            None => len + wl,
        };
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// XML nodes, one element per line where only elements are; text is never touched.
fn xml_pp(nodes: &[XN], depth: usize, unit: &str, out: &mut String) {
    for node in nodes {
        if matches!(node, XN::Text(x) if is_blank(x)) {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        push_indent(out, unit, depth);
        match node {
            XN::Text(x) => out.push_str(x.trim_matches(|c: char| c.is_ascii_whitespace())),
            XN::Comment(x) | XN::CData(x) | XN::Decl(x) => out.push_str(x),
            XN::El(e) => {
                if let Some(l) = leaf_str(e) {
                    out.push_str(&l);
                    continue;
                }
                out.push_str(&open_tag(e));
                out.push('>');
                if xml_text(e) {
                    verbatim(&e.kids, out);
                } else if e.kids.iter().any(|k| !matches!(k, XN::Text(_))) {
                    xml_pp(&e.kids, depth + 1, unit, out);
                    out.push('\n');
                    push_indent(out, unit, depth);
                }
                out.push_str(&format!("</{}>", e.name));
            }
        }
    }
}

fn xml_min(nodes: &[XN], out: &mut String) {
    for node in nodes {
        match node {
            // The line breaks of a text over several lines are data: a script, an address, a "-- note" in SQL.
            XN::Text(x) => match x.trim_matches(|c: char| c.is_ascii_whitespace()) {
                body if body.contains('\n') => out.push_str(body),
                body => out.push_str(&collapse_ws(body)),
            },
            XN::Comment(_) => {}
            XN::CData(x) | XN::Decl(x) => out.push_str(x),
            XN::El(e) => {
                if let Some(l) = leaf_str(e) {
                    out.push_str(&l);
                    continue;
                }
                out.push_str(&open_tag(e));
                out.push('>');
                // Text beside anything else ("a <b>b</b> c", "a <!-- b --> c") keeps its spaces; text alone
                // is trimmed.
                let mixed = e.kids.iter().any(|k| !matches!(k, XN::Text(_))) || matches!(e.kids.as_slice(), [XN::Text(x)] if is_blank(x)) || e.attrs.iter().any(|a| a.starts_with("xml:space="));
                if mixed && xml_text(e) {
                    verbatim(&e.kids, out);
                } else {
                    xml_min(&e.kids, out);
                }
                out.push_str(&format!("</{}>", e.name));
            }
        }
    }
}

/// HTML with the whitespace that shows nowhere left out. `edges`: the parent is a box, so spaces at
/// both ends of its content do not show.
fn html_min(nodes: &[XN], edges: bool, out: &mut String) {
    // Whether text on that side of node `k` is on the same line; what takes no place is passed over.
    let beside = |k: usize, back: bool| {
        let mut j = k;
        loop {
            if back && j == 0 || !back && j + 1 >= nodes.len() {
                return !edges;
            }
            j = if back { j - 1 } else { j + 1 };
            match &nodes[j] {
                XN::Comment(_) => {}
                XN::El(e) if HTML_HIDDEN.contains(&e.name.to_ascii_lowercase().as_str()) => {}
                XN::El(e) => return flow_of(e) != Flow::Block,
                XN::Decl(x) => return x.starts_with("<?"),
                XN::Text(x) if is_blank(x) => {}
                XN::Text(_) | XN::CData(_) => return true,
            }
        }
    };
    for (k, node) in nodes.iter().enumerate() {
        match node {
            XN::Text(x) => {
                let c = collapse_ws(x);
                let mut c = c.as_str();
                if out.ends_with(' ') || !beside(k, true) {
                    c = c.trim_start_matches(' ');
                }
                if !beside(k, false) {
                    c = c.trim_end_matches(' ');
                }
                out.push_str(c);
            }
            // Comments go, except IE conditional comments and the end of a "not IE" block, <!--<![endif]-->.
            XN::Comment(x) => {
                // Server-side includes and Knockout's bindings are code.
                let code = x.starts_with("<!--#") || ["ko ", "/ko"].iter().any(|k| x[4..].trim_start().starts_with(k));
                if code || x.starts_with("<!--[if") || x.to_ascii_lowercase().contains("<![endif]") {
                    out.push_str(x);
                }
            }
            XN::CData(x) | XN::Decl(x) => out.push_str(x),
            XN::El(e) => {
                if let Some(css) = e.raw.as_deref().filter(|_| e.name.eq_ignore_ascii_case("style") && plain_css(e)).and_then(|r| css_minify(r).ok()) {
                    out.push_str(&format!("{}>{css}</{}>", open_tag(e), e.name));
                } else if let Some(l) = leaf_str(e) {
                    out.push_str(&l);
                } else {
                    out.push_str(&open_tag(e));
                    out.push('>');
                    html_min(&e.kids, flow_of(e) != Flow::Inline, out);
                    if !e.open {
                        out.push_str(&format!("</{}>", e.name));
                    }
                }
            }
        }
    }
}

pub fn markup_pretty(src: &str, html: bool, indent: Indent) -> Result<String, FmtError> {
    // Space at the end would join the text of an element that is still open there.
    let chars: Vec<char> = src.trim_end_matches(|c: char| c.is_ascii_whitespace()).chars().collect();
    let nodes = parse_markup(&chars, html)?;
    let mut out = String::new();
    if html {
        html_pp(&nodes, 0, indent.unit(), &mut out);
        // Elements still open leave the line of their end tag empty.
        out.truncate(out.trim_end_matches(|c: char| c.is_ascii_whitespace()).len());
    } else {
        xml_pp(&nodes, 0, indent.unit(), &mut out);
    }
    out.push('\n');
    Ok(out)
}

pub fn markup_minify(src: &str, html: bool) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let nodes = parse_markup(&chars, html)?;
    let mut out = String::new();
    if html {
        html_min(&nodes, true, &mut out);
    } else {
        xml_min(&nodes, &mut out);
    }
    Ok(out)
}

// ==================== CSS ====================

#[derive(Debug, Clone, PartialEq)]
enum Ct {
    /// A string, a url(…) without quotes, an escape (\:), an SCSS #{…} or a Less @{…}: copied as written.
    Str(String),
    Com(String),
    /// An SCSS / Less comment to the end of the line.
    Line(String),
    Ws,
    Ch(char),
}

fn css_tokens(src: &[char]) -> Result<Vec<(Ct, usize)>, FmtError> {
    let n = src.len();
    let mut out = Vec::new();
    let mut i = 0;
    // The open { and (.
    let mut depth: Vec<usize> = Vec::new();
    while i < n {
        let c = src[i];
        let st = i;
        let in_paren = depth.last().is_some_and(|&p| src[p] == '(');
        // url(…) without quotes ends at the first ")", whatever is in it.
        let url = (matches!(c, 'u' | 'U') && s_of(src, i, i + 4).eq_ignore_ascii_case("url(") && !(i > 0 && (src[i - 1].is_alphanumeric() || matches!(src[i - 1], '-' | '_'))))
            .then(|| (i + 4..n).find(|&k| src[k] == ')'))
            .flatten()
            .filter(|&e| !src[i + 4..e].iter().any(|x| matches!(x, '"' | '\'' | '(' | '{' | '\\' | '\n')));
        // #{…} of SCSS, on one line.
        let interp = starts_at(src, i, "#{").then(|| (i..n).take_while(|&k| src[k] != '\n').find(|&k| src[k] == '}')).flatten();
        // @{name} of Less.
        let interp = interp.or_else(|| {
            let e = if starts_at(src, i, "@{") { (i + 2..n).find(|&k| !(src[k].is_alphanumeric() || matches!(src[k], '-' | '_')))? } else { return None };
            (e > i + 2 && src[e] == '}').then_some(e)
        });
        if let Some(e) = url {
            i = e + 1;
            out.push((Ct::Str(format!("{}({})", s_of(src, st, st + 3), s_of(src, st + 4, e).trim())), st));
        } else if let Some(e) = interp {
            i = e + 1;
            out.push((Ct::Str(s_of(src, st, i)), st));
        } else if c == '\\' && src.get(i + 1).is_some_and(|x| *x != '\n' && *x != '\r') {
            i += 2;
            out.push((Ct::Str(s_of(src, st, i)), st));
        } else if c == '/' && src.get(i + 1) == Some(&'/') && !in_paren && (i == 0 || src[i - 1].is_ascii_whitespace() || matches!(src[i - 1], ';' | '{' | '}')) {
            while i < n && src[i] != '\n' {
                i += 1;
            }
            out.push((Ct::Line(s_of(src, st, i).trim_end().to_string()), st));
        } else if c == '/' && src.get(i + 1) == Some(&'*') {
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
            if c == '{' || c == '(' {
                depth.push(i);
            } else if c == ')' && in_paren {
                depth.pop();
            } else if c == '}' {
                if in_paren {
                    return Err(FmtError::at(src, depth[depth.len() - 1], t("Dấu ( chưa đóng")));
                }
                if depth.pop().is_none() {
                    return Err(FmtError::at(src, i, t("Dấu } thừa, không có { tương ứng")));
                }
            }
            out.push((Ct::Ch(c), st));
            i += 1;
        }
    }
    if let Some(p) = depth.last() {
        return Err(FmtError::at(src, *p, if src[*p] == '(' { t("Dấu ( chưa đóng") } else { t("Dấu { chưa đóng") }));
    }
    Ok(out)
}

/// Splits at commas outside parentheses, brackets and quotes.
fn split_top(s: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut q: Option<char> = None;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            // An escaped character (.a\,b, "\"") separates nothing.
            cur.push(c);
            cur.extend(it.next());
            continue;
        }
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
    // "&:extend(.a);" and ".a:hover;" of Less are selectors: a space would change them.
    if d.starts_with(['@', '&', '.', '#']) && !d.starts_with("#{") {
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
    css_pretty_unit(src, indent.unit())
}

fn css_pretty_unit(src: &str, unit: &str) -> Result<String, FmtError> {
    let chars: Vec<char> = src.chars().collect();
    let toks = css_tokens(&chars)?;
    // A comment on the line of the declaration before it.
    let trails = |pos: usize, out: &str| out.ends_with(';') && !chars[..pos].iter().rev().take_while(|c| c.is_ascii_whitespace()).any(|c| *c == '\n');
    // Braces open in a custom property's value (--x: { … }), which is not a rule.
    let mut value = 0usize;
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
    for (tk, pos) in toks {
        match tk {
            Ct::Line(c) if !buf.trim().is_empty() => {
                // In the middle of a statement it would swallow what follows on the joined line.
                buf.push_str(&format!("/*{} */", c[2..].replace("*/", "* /")));
            }
            Ct::Com(c) | Ct::Line(c) => {
                if buf.trim().is_empty() {
                    buf.clear();
                    if trails(pos, &out) {
                        out.push(' ');
                    } else {
                        line(&mut out, depth);
                    }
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
            Ct::Ch('{') if value > 0 || (paren == 0 && buf.trim_start().starts_with("--") && buf.contains(':')) => {
                value += 1;
                buf.push('{');
            }
            Ct::Ch('}') if value > 0 => {
                value -= 1;
                buf.push('}');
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
            Ct::Ch(';') if paren == 0 && value == 0 => {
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
    // The output ends in a string or an escape: the ":" of ".sm\: a" is part of the name.
    let mut lit = false;
    for (k, (tk, _)) in toks.iter().enumerate() {
        let tk = tk.clone();
        match tk {
            // /*! … */ is a licence comment: it stays.
            Ct::Com(c) => {
                if c.starts_with("/*!") {
                    out.push_str(&c);
                    lit = false;
                } else if !pending && (lit || !tight_after(out.chars().last())) && toks.get(k + 1).is_some_and(|(n, _)| !matches!(n, Ct::Ws) && !matches!(n, Ct::Ch(x) if "{};,>~)".contains(*x))) {
                    // "1px/**/2px" are two values, "a/**/.b" is one selector: an empty comment is right in both.
                    out.push_str("/**/");
                    lit = false;
                }
            }
            Ct::Line(_) => pending = true,
            Ct::Ws => pending = true,
            Ct::Str(s) => {
                if pending && (lit || !tight_after(out.chars().last())) {
                    out.push(' ');
                }
                pending = false;
                lit = true;
                out.push_str(&s);
            }
            Ct::Ch(c) => {
                // "color : red": a space after the colon means a declaration, not "a :hover".
                let decl_colon = c == ':' && matches!(toks.get(k + 1), Some((Ct::Ws, _)));
                if pending && !decl_colon && !"{};,>~)".contains(c) && (lit || !tight_after(out.chars().last())) {
                    out.push(' ');
                }
                pending = false;
                let lit = std::mem::take(&mut lit);
                if c == '}' && !lit && out.ends_with(';') {
                    out.pop();
                }
                // An empty declaration ("a;;b", "{;") is dropped.
                if c == ';' && !lit && (out.ends_with(';') || out.ends_with('{')) {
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
    /// Also read anchors, aliases, << and values over several lines.
    full: bool,
    /// The least indentation of the lines that go on with the next node, when not its own column.
    lo: Option<usize>,
    /// The values of the anchors read so far, with their sizes.
    anchors: std::cell::RefCell<std::collections::HashMap<String, (J, usize)>>,
    /// How much the aliases added.
    spent: std::cell::Cell<usize>,
    /// The next plain value is text whatever it looks like (see `raw_tag`).
    raw: std::cell::Cell<bool>,
}

/// The aliases of one document may add this many bytes: "a billion laughs" stops here.
const ALIAS_MAX: usize = 64 * 1024 * 1024;

/// About how much memory a value takes, and how many levels deep it is.
fn weight(v: &J) -> (usize, usize) {
    let sum = |(size, depth): (usize, usize), (s, d): (usize, usize)| (size + s, depth.max(d + 1));
    match v {
        J::Null | J::Bool(_) => (32, 0),
        J::Num(s) | J::Str(s) => (32 + s.len(), 0),
        J::Arr(a) => a.iter().map(weight).fold((32, 1), sum),
        J::Obj(m) => m.iter().map(|(k, v)| (k.len(), weight(v))).fold((32, 1), |t, (k, w)| sum(t, (k + w.0, w.1))),
    }
}

/// "&name rest" → the name and the rest.
fn split_anchor(s: &str) -> Option<(&str, &str)> {
    let s = s.strip_prefix('&')?;
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    (end > 0).then(|| (&s[..end], s[end..].trim_start()))
}

/// The tag and the anchor a value begins with ("!Sub &a x"), in either order, and the rest.
fn split_props(s: &str) -> (Option<&str>, Option<&str>, &str) {
    let (mut tag, mut name, mut rest) = (None, None, s);
    loop {
        if tag.is_none() && rest.starts_with('!') {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            tag = Some(&rest[..end]);
            rest = rest[end..].trim_start();
        } else if let Some((n, r)) = split_anchor(rest).filter(|_| name.is_none()) {
            name = Some(n);
            rest = r;
        } else {
            return (tag, name, rest);
        }
    }
}

/// The name of one of YAML's own tags: !!str or !<tag:yaml.org,2002:str> → "str".
fn core_tag(tag: &str) -> Option<&str> {
    tag.strip_prefix("!!").or_else(|| tag.strip_prefix("!<tag:yaml.org,2002:")?.strip_suffix('>'))
}

/// Whether a plain value with this tag is read as text first: "!!str 007", "!!str 1.50".
fn raw_tag(tag: &str) -> bool {
    tag == "!" || matches!(core_tag(tag), Some("str" | "int" | "float" | "bool" | "null" | "binary" | "timestamp"))
}

/// CloudFormation's short forms that stand for {"Fn::Name": …}.
const CFN_TAGS: &[&str] = &[
    "And", "Base64", "Cidr", "Equals", "FindInMap", "GetAtt", "GetAZs", "If", "ImportValue", "Join", "Length", "Not", "Or", "Select", "Split", "Sub", "ToJsonString", "Transform",
];

/// Puts the keys of `v` (a map, or a list of maps) in `m` at `at`, as "<<" does: keys `m` has win,
/// then earlier maps. False when `v` is something else.
fn yaml_merge(m: &mut Vec<(String, J)>, at: usize, v: J) -> bool {
    let maps = match v {
        J::Obj(o) => vec![o],
        J::Arr(a) if a.iter().all(|x| matches!(x, J::Obj(_))) => a.into_iter().filter_map(|x| if let J::Obj(o) = x { Some(o) } else { None }).collect(),
        _ => return false,
    };
    let mut seen: std::collections::HashSet<String> = m.iter().map(|x| x.0.clone()).collect();
    let new: Vec<(String, J)> = maps.into_iter().flatten().filter(|(k, _)| seen.insert(k.clone())).collect();
    m.splice(at..at, new);
    true
}

fn insignificant(text: &str) -> bool {
    let tt = text.trim();
    tt.is_empty() || tt.starts_with('#')
}

/// Reads YAML char by char and knows where a quote opens a string: only where a key or a value
/// begins. Inside a plain value ("Rock 'n roll") it is a character like any other.
#[derive(Clone)]
struct YScan {
    q: Option<char>,
    /// The next char belongs to this one: \" and ''.
    skip: bool,
    /// How many [ ] and { } are open.
    flow: usize,
    /// A key or a value may begin here.
    start: bool,
    /// In a tag or an anchor.
    prop: bool,
}

impl YScan {
    fn new(start: bool) -> Self {
        YScan { q: None, skip: false, flow: 0, start, prop: false }
    }

    fn step(&mut self, c: char, next: Option<char>) {
        if std::mem::take(&mut self.skip) {
            return;
        }
        if let Some(q) = self.q {
            if (q == '"' && c == '\\') || (q == '\'' && c == q && next == Some(q)) {
                self.skip = true;
            } else if c == q {
                self.q = None;
            }
            return;
        }
        if self.prop && !(c.is_whitespace() || (self.flow > 0 && ",[]{}".contains(c))) {
            return;
        }
        self.prop = false;
        let end = next.is_none_or(char::is_whitespace);
        match c {
            _ if c.is_whitespace() => {}
            '"' | '\'' if self.start => {
                self.q = Some(c);
                self.start = false;
            }
            '!' | '&' if self.start => self.prop = true,
            '[' | '{' if self.start || self.flow > 0 => {
                self.flow += 1;
                self.start = true;
            }
            ']' | '}' if self.flow > 0 => {
                self.flow -= 1;
                self.start = false;
            }
            ',' if self.flow > 0 => self.start = true,
            ':' if self.flow > 0 || end => self.start = true,
            '-' | '?' if self.start && self.flow == 0 && end => {}
            _ => self.start = false,
        }
    }
}

/// The text without a trailing "# comment" (a # at the start or after whitespace, outside quotes).
fn strip_comment(s: &str) -> &str {
    strip_from(YScan::new(true), s)
}

/// `strip_comment` of a line that goes on where `y` stands.
fn strip_from(mut y: YScan, s: &str) -> &str {
    y.skip = false;
    let mut prev = ' ';
    let mut it = s.char_indices().peekable();
    while let Some((k, c)) = it.next() {
        if c == '#' && y.q.is_none() && prev.is_whitespace() {
            return &s[..k];
        }
        y.step(c, it.peek().map(|x| x.1));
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
    // from_str_radix would take another sign: "0x+1".
    if body.get(2..3) == Some("+") {
        return None;
    }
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
    Some(format!("{sign}{int}{frac}{}", exp.replace('+', "")))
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
                    u32::from_str_radix(&h, 16).ok().filter(|_| h.len() == n && !h.starts_with('+')).and_then(char::from_u32).ok_or_else(|| t("Mã escape hex không hợp lệ").to_string())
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
    Err(t("Chuỗi chưa đóng dấu \"").to_string())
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
    Err(t("Chuỗi chưa đóng dấu '").to_string())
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
    fn new(ls: Vec<YLine>, starts: Vec<usize>, full: bool) -> Self {
        Yp { ls, i: 0, starts, depth: 0, full, lo: None, anchors: Default::default(), spent: Default::default(), raw: Default::default() }
    }

    /// Keeps the value of an anchor. One that aliases made too deep is refused: each anchor could
    /// nest the one before it, and walking such a value overflows the stack, which ends the app.
    fn set_anchor(&self, name: &str, v: &J, no: usize, col: usize) -> Result<(), FmtError> {
        let (size, depth) = weight(v);
        if depth > MAX_DEPTH {
            return Err(self.err(no, col, t("Lồng quá sâu")));
        }
        self.anchors.borrow_mut().insert(name.to_string(), (v.clone(), size));
        Ok(())
    }

    /// `v` as its tag says. YAML's own tags set the type and CloudFormation's short forms become the
    /// long ones; JSON has no place for any other tag, so it becomes a key: {"!include": "a.yaml"}.
    fn tagged(&self, tag: Option<&str>, v: J, no: usize, col: usize) -> Result<J, FmtError> {
        let Some(tag) = tag else { return Ok(v) };
        self.raw.set(false);
        let text = |v: &J| match v {
            J::Str(s) | J::Num(s) => Some(s.clone()),
            J::Bool(b) => Some(b.to_string()),
            J::Null => Some(String::new()),
            _ => None,
        };
        let core = if tag == "!" { Some("") } else { core_tag(tag) };
        let made = match core {
            Some("") => Some(text(&v).map_or(v, J::Str)),
            Some("str" | "timestamp") => text(&v).map(J::Str),
            Some("binary") => text(&v).map(|s| J::Str(s.split_whitespace().collect())),
            Some("int") => text(&v).and_then(|s| yaml_num(s.trim())).filter(|n| !n.contains(['.', 'e', 'E'])).map(J::Num),
            // JSON has no infinity or NaN: they stay text, as without the tag.
            Some("float") => text(&v).and_then(|s| match s.trim().trim_start_matches(['-', '+']).to_lowercase().as_str() {
                ".inf" | ".nan" => Some(J::Str(s)),
                _ => yaml_num(s.trim()).map(J::Num),
            }),
            Some("bool") => text(&v).map(|s| plain_scalar(s.trim())).filter(|b| matches!(b, J::Bool(_))),
            Some("null") => text(&v).map(|s| plain_scalar(s.trim())).filter(|b| matches!(b, J::Null)),
            Some("map" | "set") => Some(v).filter(|v| matches!(v, J::Obj(_))),
            Some("seq" | "omap" | "pairs") => Some(v).filter(|v| matches!(v, J::Arr(_))),
            _ => {
                let short = &tag[1..];
                let key = if matches!(short, "Ref" | "Condition") {
                    short.to_string()
                } else if CFN_TAGS.contains(&short) {
                    format!("Fn::{short}")
                } else {
                    tag.to_string()
                };
                let v = match v {
                    // !GetAtt Queue.Arn
                    J::Str(s) if short == "GetAtt" => match s.split_once('.') {
                        Some((a, b)) => J::Arr(vec![J::Str(a.into()), J::Str(b.into())]),
                        None => J::Str(s),
                    },
                    v => v,
                };
                Some(J::Obj(vec![(key, v)]))
            }
        };
        made.ok_or_else(|| self.err(no, col, tf(format!("Giá trị không hợp với thẻ {tag}"))))
    }

    /// A value without quotes.
    fn plain(&self, s: &str) -> J {
        if self.raw.take() { J::Str(s.to_string()) } else { plain_scalar(s) }
    }

    fn alias(&self, name: &str, no: usize, col: usize) -> Result<J, FmtError> {
        let anchors = self.anchors.borrow();
        let Some((v, size)) = anchors.get(name) else {
            return Err(self.err(no, col, tf(format!("Không có neo &{name} phía trước tham chiếu này"))));
        };
        self.spent.set(self.spent.get() + size);
        if self.spent.get() > ALIAS_MAX {
            return Err(self.err(no, col, t("Các tham chiếu * làm tài liệu phình quá lớn")));
        }
        Ok(v.clone())
    }

    /// The value that starts with `rest` on the current line and may go on over the next lines
    /// (indented `lo` or more). Leaves `i` at its last line.
    fn value(&mut self, rest: &str, lo: usize, no: usize, col: usize) -> Result<J, FmtError> {
        if !self.full {
            return self.scalar(rest, no, col);
        }
        if rest.starts_with(['[', '{', '"', '\'']) {
            // Where each joined line starts: char offset, line, column.
            let mut parts = vec![(0, no, col)];
            let text = self.join_lines(rest, lo, &mut parts).unwrap_or_else(|| rest.to_string());
            return self.scalar(&text, no, col).map_err(|e| {
                let off = e.col.saturating_sub(col);
                let (a, l, c) = parts.iter().rev().find(|p| p.0 <= off).copied().unwrap_or((0, no, col));
                self.err(l, c + off - a, e.msg)
            });
        }
        // A plain value: the next deeper lines belong to it, joined by spaces.
        let mut text = rest.to_string();
        // A comment ends it.
        if self.ls[self.i].text.trim_end().ends_with(rest) && yaml_unsupported(rest).is_none() {
            let mut k = self.i + 1;
            let mut blank = 0;
            while let Some(l) = self.ls.get(k) {
                let tt = l.text.trim();
                if tt.is_empty() {
                    blank += 1;
                    k += 1;
                    continue;
                }
                let part = strip_from(YScan::new(false), tt).trim_end();
                if l.ind < lo || l.text.starts_with('\t') || part.is_empty() || map_colon(part).is_some() {
                    break;
                }
                text.push_str(&if blank > 0 { "\n".repeat(blank) } else { " ".into() });
                text.push_str(part);
                self.i = k;
                if part.len() < tt.len() {
                    break;
                }
                blank = 0;
                k += 1;
            }
        }
        self.scalar(&text, no, col)
    }

    /// The text of a [ ], { } or quoted value that ends on a later line, on one line. None when it
    /// ends on this one, or nowhere.
    fn join_lines(&mut self, rest: &str, lo: usize, parts: &mut Vec<(usize, usize, usize)>) -> Option<String> {
        let quoted = rest.starts_with(['"', '\'']);
        let mut y = YScan::new(true);
        // Reads on; true once the value is complete.
        let scan = |y: &mut YScan, s: &str| -> bool {
            y.skip = false;
            let mut it = s.chars().peekable();
            while let Some(c) = it.next() {
                let (q, flow) = (y.q, y.flow);
                y.step(c, it.peek().copied());
                if y.q.is_none() && if quoted { q.is_some() } else { flow > 0 && y.flow == 0 } {
                    return true;
                }
            }
            false
        };
        if scan(&mut y, rest) {
            return None;
        }
        let mut text = rest.to_string();
        let mut n = rest.chars().count();
        let mut blank = 0;
        let mut k = self.i + 1;
        while k < self.ls.len() {
            let l = &self.ls[k];
            let tt = l.text.trim();
            if tt.is_empty() {
                blank += 1;
                k += 1;
                continue;
            }
            if !quoted {
                // A closing bracket often stands under its key; a new entry there means it is missing.
                let part = strip_from(y.clone(), tt).trim_end();
                if l.ind < lo && (is_dash(part) || map_colon(part).is_some()) {
                    return None;
                }
                if part.is_empty() {
                    k += 1;
                    continue;
                }
                text.push(' ');
                n += 1;
                parts.push((n, l.no, l.ind + 1));
                text.push_str(part);
                n += part.chars().count();
                if scan(&mut y, part) {
                    self.i = k;
                    return Some(text);
                }
                // A string over several lines inside brackets is left to the error message.
                if y.q.is_some() {
                    return None;
                }
            } else {
                let odd = rest.starts_with('"') && text.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1;
                if odd {
                    // "\" at the end of the line: joined with nothing between.
                    text.pop();
                    n -= 1;
                }
                let gap = if blank > 0 { "\n".repeat(blank) } else if odd { String::new() } else { " ".to_string() };
                n += gap.chars().count();
                text.push_str(&gap);
                parts.push((n, l.no, l.ind + 1 + l.text.chars().take_while(|c| c.is_whitespace()).count()));
                text.push_str(tt);
                n += tt.chars().count();
                if scan(&mut y, tt) {
                    self.i = k;
                    return Some(strip_comment(&text).trim_end().to_string());
                }
            }
            blank = 0;
            k += 1;
        }
        None
    }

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
        let lo = self.lo.take().unwrap_or(ind);
        self.no_tab()?;
        let body = self.body();
        // "&name value", "!tag value"; before a "key: value" they belong to the key: not supported.
        let (tag, name, rest) = split_props(&body);
        if self.full && (tag.is_some() || name.is_some()) && map_colon(rest).is_none() && !is_dash(rest) {
            let at = self.ls[self.i].no;
            self.raw.set(tag.is_some_and(raw_tag));
            let v = if rest.is_empty() {
                self.i += 1;
                self.skip();
                match self.ls.get(self.i).map(|l| l.ind) {
                    Some(d) if d >= lo => self.node(d)?,
                    _ => J::Null,
                }
            } else {
                let d = ind + body[..body.len() - rest.len()].chars().count();
                let l = &mut self.ls[self.i];
                l.ind = d;
                l.text = l.text[body.len() - rest.len()..].to_string();
                self.lo = Some(lo);
                self.node(d)?
            };
            let v = self.tagged(tag, v, at, ind + 1)?;
            if let Some(name) = name {
                self.set_anchor(name, &v, at, ind + 1)?;
            }
            return Ok(v);
        }
        if is_dash(&body) {
            return self.seq(ind);
        }
        if map_colon(&body).is_some() {
            return self.map(ind);
        }
        let no = self.ls[self.i].no;
        if body.starts_with('|') || body.starts_with('>') {
            return self.block_scalar(&body, lo.saturating_sub(1), no, ind + 1);
        }
        let v = self.value(&body, lo, no, ind + 1)?;
        self.i += 1;
        self.skip();
        if self.i < self.ls.len() && (self.ls[self.i].ind > ind || (self.full && self.ls[self.i].ind >= lo)) {
            let l = &self.ls[self.i];
            return Err(self.err(l.no, l.ind + 1, t("Giá trị nhiều dòng không có ngoặc chưa hỗ trợ — hãy đặt trong ngoặc kép hoặc dùng |")));
        }
        Ok(v)
    }

    fn seq(&mut self, ind: usize) -> Result<J, FmtError> {
        let mut items = Vec::new();
        self.raw.set(false);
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
                self.lo = Some(ind + 1);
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
        // "<<": where it stood, its value and its place for an error.
        let mut merge: Option<(usize, J, usize, usize)> = None;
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
            let mut rest = after.trim();
            let mut vcol = ind + 1 + body[..c + 1].chars().count() + after.chars().take_while(|x| x.is_whitespace()).count();
            let (mut tag, mut anchor, tcol) = (None, None, vcol);
            if self.full {
                let r;
                (tag, anchor, r) = split_props(rest);
                vcol += rest[..rest.len() - r.len()].chars().count();
                rest = r;
                self.raw.set(tag.is_some_and(raw_tag));
            }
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
                let v = self.value(rest, ind + 1, no, vcol)?;
                self.i += 1;
                self.skip();
                if self.i < self.ls.len() && self.ls[self.i].ind > ind {
                    let l = &self.ls[self.i];
                    return Err(self.err(l.no, l.ind + 1, t("Giá trị nhiều dòng không có ngoặc chưa hỗ trợ — hãy đặt trong ngoặc kép hoặc dùng |")));
                }
                v
            };
            let v = self.tagged(tag, v, no, tcol)?;
            if let Some(name) = anchor {
                self.set_anchor(name, &v, no, tcol)?;
            }
            if self.full && body[..c].trim() == "<<" {
                merge = Some((m.len(), v, no, vcol));
            } else {
                m.push((key, v));
            }
        }
        if let Some((at, v, no, col)) = merge {
            if !yaml_merge(&mut m, at, v) {
                return Err(self.err(no, col, t("<< cần một đối tượng hoặc danh sách đối tượng")));
            }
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
        if let Some(name) = text.strip_prefix('*').filter(|n| self.full && !n.is_empty() && !n.contains(char::is_whitespace)) {
            return self.alias(name, no, col);
        }
        if let Some(m) = yaml_unsupported(text) {
            return Err(self.err(no, col, m));
        }
        Ok(self.plain(text))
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
        if matches!(s.get(*k), Some('[' | '{')) {
            // The tag of a list is not the tag of its first item: "! [1, 2]".
            self.raw.set(false);
        }
        let unclosed = |k: usize, c: char| self.err(no, col + k, tf(format!("Thiếu '{c}' đóng khối")));
        if self.full && matches!(s.get(*k), Some('&' | '!')) {
            let at = *k;
            let (mut tag, mut anchor) = (None::<String>, None::<String>);
            while let Some(c) = s.get(*k).copied() {
                let word: String = s[*k..].iter().take_while(|c| !c.is_whitespace() && !",[]{}".contains(**c)).collect();
                match c {
                    '!' if tag.is_none() => tag = Some(word.clone()),
                    '&' if anchor.is_none() && word.len() > 1 => anchor = Some(word[1..].to_string()),
                    _ => break,
                }
                *k += word.chars().count();
                skip(k);
            }
            if tag.is_some() || anchor.is_some() {
                self.raw.set(tag.as_deref().is_some_and(raw_tag));
                let v = if matches!(s.get(*k), Some(',' | ']' | '}')) { J::Null } else { self.flow(s, k, no, col, depth + 1)? };
                let v = self.tagged(tag.as_deref(), v, no, col + at)?;
                if let Some(name) = anchor {
                    self.set_anchor(&name, &v, no, col + at)?;
                }
                return Ok(v);
            }
        }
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
                let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
                let mut merge: Option<(usize, J, usize)> = None;
                let done = |mut m: Vec<(String, J)>, merge: Option<(usize, J, usize)>| {
                    if let Some((at, v, k)) = merge {
                        if !yaml_merge(&mut m, at, v) {
                            return Err(self.err(no, col + k, t("<< cần một đối tượng hoặc danh sách đối tượng")));
                        }
                    }
                    Ok(J::Obj(m))
                };
                loop {
                    skip(k);
                    match s.get(*k) {
                        None => return Err(unclosed(*k, '}')),
                        Some('}') => {
                            *k += 1;
                            return done(m, merge);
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
                    if !seen.insert(key.clone()) {
                        return Err(self.err(no, col + kcol, tf(format!("Khóa trùng: {key}"))));
                    }
                    if self.full && key == "<<" && s[kcol] == '<' {
                        merge = Some((m.len(), v, kcol));
                    } else {
                        m.push((key, v));
                    }
                    skip(k);
                    match s.get(*k) {
                        Some(',') => *k += 1,
                        Some('}') => {
                            *k += 1;
                            return done(m, merge);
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
        if let Some(q) = s.get(*k).copied().filter(|c| matches!(c, '"' | '\'')) {
            // Only up to its end: copying all that follows for each value took quadratic time.
            let mut y = YScan::new(true);
            let mut e = *k;
            while e < s.len() {
                y.step(s[e], s.get(e + 1).copied());
                e += 1;
                if y.q.is_none() {
                    break;
                }
            }
            let rest = s_of(s, *k, e);
            let (v, end) = if q == '"' { yaml_dq(&rest) } else { yaml_sq(&rest) }.map_err(|m| self.err(no, col + *k, m))?;
            *k += rest[..end].chars().count();
            return Ok(J::Str(v));
        }
        let a = *k;
        while *k < s.len() {
            let c = s[*k];
            if c == ',' || c == ']' || c == '}' || (c == ':' && s.get(*k + 1).is_none_or(|x| " ,[]{}".contains(*x))) {
                break;
            }
            *k += 1;
        }
        let text: String = s[a..*k].iter().collect::<String>().trim().to_string();
        if text.starts_with('[') || text.starts_with('{') {
            return Err(self.err(no, col + a, t("Chưa hỗ trợ khóa là danh sách / đối tượng")));
        }
        if let Some(name) = text.strip_prefix('*').filter(|n| self.full && !key && !n.is_empty() && !n.contains(char::is_whitespace)) {
            return self.alias(name, no, col + a);
        }
        if let Some(m) = yaml_unsupported(&text) {
            return Err(self.err(no, col + a, m));
        }
        Ok(if key { J::Str(text) } else { self.plain(&text) })
    }

    /// A literal (|) or folded (>) block: the lines indented deeper than `parent`.
    fn block_scalar(&mut self, header: &str, parent: usize, no: usize, col: usize) -> Result<J, FmtError> {
        let style = header.chars().next().unwrap();
        let mut keep = false;
        let mut strip = false;
        let mut cind: Option<usize> = None;
        for c in header[1..].trim().chars() {
            match c {
                '-' => strip = true,
                '+' => keep = true,
                // The indentation in digits, for text that itself starts with spaces.
                '1'..='9' => cind = Some(parent + (c as usize - '0' as usize)),
                _ => return Err(self.err(no, col, t("Tiêu đề khối | > không hợp lệ"))),
            }
        }
        self.i += 1;
        let mut lines: Vec<String> = Vec::new();
        while self.i < self.ls.len() {
            let l = &self.ls[self.i];
            if l.text.trim().is_empty() {
                // Spaces beyond the indentation are text, even alone on a line.
                lines.push(cind.filter(|ci| l.ind >= *ci).map_or_else(String::new, |ci| format!("{}{}", " ".repeat(l.ind - ci), l.text)));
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
            let mut blank = 0;
            // Whether the line before was indented further: such lines keep their line breaks.
            let mut prev: Option<bool> = None;
            for l in body {
                if l.is_empty() {
                    blank += 1;
                    continue;
                }
                let more = l.starts_with([' ', '\t']);
                let breaks = blank + usize::from(prev.is_some_and(|p| p || more));
                if breaks > 0 {
                    o.push_str(&"\n".repeat(breaks));
                } else if prev.is_some() {
                    o.push(' ');
                }
                o.push_str(l);
                prev = Some(more);
                blank = 0;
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
    Yp::new(ls, starts, false).document()
}

/// The lines of a YAML text and the char offset each starts at.
fn yaml_lines(src: &str) -> (Vec<YLine>, Vec<usize>) {
    // The error index counts in the text as given, BOM included.
    let bom = src.chars().take_while(|&c| c == '\u{feff}').count();
    let src = src.trim_start_matches('\u{feff}');
    let mut starts = Vec::new();
    let mut ls = Vec::new();
    let mut off = bom;
    // What follows the last line break is no line of its own.
    for (k, raw) in src.strip_suffix('\n').unwrap_or(src).split('\n').enumerate() {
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
        let no = self.ls[self.i].no;
        let v = self.node(ind)?;
        // Aliases put whole values deeper than the nesting the parser counts.
        if self.spent.get() > 0 && weight(&v).1 > MAX_DEPTH {
            return Err(self.err(no, ind + 1, t("Lồng quá sâu")));
        }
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
/// manifests) becomes a JSON list with one item per document. One document reads as itself. It also
/// reads what `parse_yaml` refuses: tags, anchors, aliases, "<<" merges, and [ ], { }, quoted and plain
/// values that go over several lines.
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
        return Yp::new(ls, starts, true).document();
    }
    docs.into_iter().map(|(_, ls)| Yp::new(ls, starts.clone(), true).document()).collect::<Result<Vec<_>, _>>().map(J::Arr)
}

fn yaml_needs_quote(s: &str) -> bool {
    let first = match s.chars().next() {
        None => return true,
        Some(c) => c,
    };
    s.trim() != s
        || matches!(s.to_lowercase().as_str(), "<<" | "=" | "null" | "~" | "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n")
        || first.is_ascii_digit()
        || yaml_num(s).is_some()
        || "-?:,[]{}#&*!|>'\"%@`.+".contains(first)
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
        || s.chars().any(yaml_escaped)
}

/// Chars that YAML allows only as an escape, or that a YAML 1.1 reader takes for a line break.
fn yaml_escaped(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
}

/// Text in double quotes: JSON's, with those chars written as escapes too.
fn yaml_quoted(s: &str) -> String {
    json_str(s).chars().map(|c| if yaml_escaped(c) { format!("\\u{:04x}", c as u32) } else { c.to_string() }).collect()
}

/// A JSON number in YAML. PyYAML and other 1.1 readers take 1e3 and 1.5e3 for text: they want
/// 1.0e+3 and 1.5e+3.
fn yaml_number(n: &str) -> String {
    let Some((num, exp)) = n.split_once(['e', 'E']) else { return n.to_string() };
    let dot = if num.contains('.') { "" } else { ".0" };
    let sign = if exp.starts_with(['+', '-']) { "" } else { "+" };
    format!("{num}{dot}e{sign}{exp}")
}

fn yaml_scalar(v: &J, ind: usize, step: usize, out: &mut String) {
    match v {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(&yaml_number(n)),
        J::Str(s) => {
            // Multi-line text as a literal block when it reads back the same.
            let body = s.strip_suffix('\n').unwrap_or(s);
            let block = s.contains('\n')
                && !body.ends_with('\n')
                && !s.starts_with([' ', '\n'])
                && !s.chars().any(|c| yaml_escaped(c) && c != '\n')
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
                out.push_str(&yaml_quoted(s));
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
                out.push_str(&if yaml_needs_quote(key) || key.contains('\n') { yaml_quoted(key) } else { key.clone() });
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

/// A repeated key becomes a list.
fn qs_repeat(slot: &mut J, val: J) {
    match slot {
        J::Arr(a) => a.push(val),
        _ => {
            let old = std::mem::replace(slot, J::Null);
            *slot = J::Arr(vec![old, val]);
        }
    }
}

fn qs_insert(node: &mut J, path: &[String], val: J) {
    let (seg, rest) = (&path[0], &path[1..]);
    if matches!(node, J::Str(_)) {
        // "a=1&a[]=2": the first value stays, as the first of a list.
        *node = J::Arr(vec![std::mem::replace(node, J::Null)]);
    }
    // A number counts as a place in a list only when it is there or the next one; else ("a[5]=x",
    // "a[1]=x&a[0]=y") the numbers are the keys of an object, so that nothing moves.
    let len = match node {
        J::Arr(items) => Some(items.len()),
        J::Null => Some(0),
        _ => None,
    };
    let index = seg.is_empty() || len.is_some_and(|len| seg.parse::<usize>().is_ok_and(|n| n <= len && n.to_string() == *seg));
    if index {
        if matches!(node, J::Null) {
            *node = J::Arr(Vec::new());
        }
        if let J::Arr(items) = node {
            let idx = if seg.is_empty() { None } else { seg.parse::<usize>().ok() };
            if rest.is_empty() {
                match idx {
                    // Given twice: both, as for a name.
                    Some(n) if n < items.len() => qs_repeat(&mut items[n], val),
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
            Some(p) => qs_repeat(&mut m[p].1, val),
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
    // "url=https://x.vn/a&id=5" holds a URL but is none: that begins with its scheme.
    let scheme = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    let mut form = false;
    if trimmed.starts_with('?') {
        start = lead + 1;
    } else if trimmed.starts_with('/') || trimmed.split_once("://").is_some_and(|(s, _)| scheme(s)) {
        start = match (lead..chars.len()).find(|&k| chars[k] == '?') {
            Some(q) => q + 1,
            None => chars.len(),
        };
    } else {
        form = true;
    }
    // A "#" ends a URL. In other text it does so only in the last value, and not as "color=#fff".
    if let Some(h) = (start..chars.len()).find(|&k| chars[k] == '#') {
        if !form || (h > start && chars[h - 1] != '=' && !src.trim_end().chars().skip(h).any(|c| matches!(c, '&' | '\n' | '\r'))) {
            end = h;
        }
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
    let mut go_count = false;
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
                match toks.get(i + 1) {
                    // "GO 5": the count comes next and ends the line.
                    Some(STok { k: Tk::Num(_), own_line: false, .. }) => {
                        out.push(' ');
                        go_count = true;
                    }
                    _ => out.push('\n'),
                }
                prev = None;
                continue;
            }
        }
        if let Tk::Client(c) | Tk::Delim(c) = &tk.k {
            // Lines the client reads: alone on theirs (a delimiter ends one).
            if matches!(tk.k, Tk::Client(_)) && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            } else if matches!(tk.k, Tk::Delim(_)) && !out.is_empty() {
                out.push(' ');
            }
            out.push_str(c);
            out.push('\n');
            prev = None;
            continue;
        }
        let text = match &tk.k {
            // MySQL reads "5 --1" as 5 + 1, and people write "--1. note" for a comment: such a line stays,
            // which is right either way.
            Tk::LineCom(c) if o.dialect == Dialect::MySql && c.strip_prefix("--").is_some_and(|x| x.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '(' | '@'))) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push(' ');
                }
                out.push_str(c);
                out.push('\n');
                prev = None;
                continue;
            }
            Tk::LineCom(_) => continue,
            Tk::BlockCom(c) if !["/*!", "/*M!", "/*+"].iter().any(|x| c.starts_with(x)) => continue,
            Tk::BlockCom(c) => c.clone(),
            Tk::Word(w) => {
                match (sql_kw(&toks, i), o.case) {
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
            Tk::Client(_) | Tk::Delim(_) => continue,
        };
        if sql_string_goes_on(prev, tk, o.dialect) {
            out.push('\n');
        } else if let Some(p) = prev {
            let tight = matches!(p, Tk::Open | Tk::Dot | Tk::Comma | Tk::Semi)
                || matches!(tk.k, Tk::Close | Tk::Comma | Tk::Semi | Tk::Dot)
                || (matches!(tk.k, Tk::Open) && matches!(p, Tk::Word(_) | Tk::Lit(_)) && !(i > 0 && sql_table_name(&toks, i - 1)))
                || cast(p)
                || cast(&tk.k)
                || sql_at_host(prev, tk, o.dialect)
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
        if std::mem::take(&mut go_count) {
            out.push('\n');
            prev = None;
        }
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
    /// Screenshots only: the options menu is open.
    demo_menu: bool,
    /// Screenshots only: the shortcuts menu is open.
    demo_keys: bool,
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
        // Test switches (screenshots only): DEVSUITE_NATIVE_FORMAT_DEMO=sample|diff|error|menu|keys starts
        // with the mode's sample, DEVSUITE_NATIVE_FORMAT_FILE=<path> with a file.
        let demo = std::env::var("DEVSUITE_NATIVE_FORMAT_DEMO").unwrap_or_default();
        let input = match demo.as_str() {
            "sample" | "diff" | "menu" | "keys" => sample(&opts).to_string(),
            "error" => format!("{}\n'((<a{{\"", sample(&opts)),
            _ => String::new(),
        };
        let file = std::env::var_os("DEVSUITE_NATIVE_FORMAT_FILE").filter(|_| std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some());
        let input = file.and_then(|f| read_text(std::path::Path::new(&f)).ok()).unwrap_or(input);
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
            demo_menu: demo == "menu",
            demo_keys: demo == "keys",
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
/// together: on its own the label stayed behind at the end of the line. In the options menu the
/// labels take `name_w`, so the controls under each other line up.
#[allow(clippy::too_many_arguments)]
fn named_seg<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, name: &str, name_w: f32, tip: &str, value: &mut T, items: &[(T, &str)]) -> bool {
    let labels: Vec<&str> = items.iter().map(|i| i.1).collect();
    let need = text_w(ui, name, 12.0) + ui.spacing().item_spacing.x + seg_w(ui, &labels);
    if need > ui.available_size_before_wrap().x && ui.cursor().left() > ui.max_rect().left() + 1.0 {
        ui.end_row();
    }
    let r = ui.label(RichText::new(name).size(12.0).color(p.fg2));
    if name_w > r.rect.width() {
        ui.add_space(name_w - r.rect.width());
    }
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
    kit::seg(ui, p, value, items)
}

/// A hint at the end of an options row: whole when it fits what is left of the line, else an
/// info icon with the text on hover (wrapped, it took a line of its own in a small window). In the
/// options menu it is wrapped text.
fn hint(ui: &mut egui::Ui, p: &Palette, text: &str, menu: bool) {
    let label = RichText::new(text).size(12.0).color(p.fg2);
    if menu {
        // A menu is justified, which stretched the spaces of the first line.
        ui.add(egui::Label::new(label).halign(egui::Align::LEFT));
    } else if text_w(ui, text, 12.0) <= ui.available_size_before_wrap().x {
        ui.label(label);
    } else {
        kit::icon_btn(ui, p, "info", text);
    }
}

/// A button of a pane header; `off` is why it is disabled.
fn head_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str, off: Option<&str>) -> bool {
    let r = ui.add_enabled(off.is_none(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, icon, tip));
    match off {
        Some(why) => r.on_disabled_hover_text(why).clicked(),
        None => r.clicked(),
    }
}

/// What a button of a pane header asks for; done once both panes are drawn.
#[derive(Clone, Copy)]
enum Act {
    Open,
    Sample,
    Detect,
    Undo,
    Clear,
    Swap,
    Save,
    Copy,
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

/// The counts of a pane header: when they do not all fit only the first ("12 lines"), with all of
/// them on hover, rather than "12 lines · 131 ch…".
fn head_stats(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let room = ui.available_width() - 4.0;
    let first = text.split(" · ").next().unwrap_or(text);
    if text_w(ui, text, 11.5) <= room {
        ui.label(RichText::new(text).size(11.5).color(color));
    } else if text_w(ui, first, 11.5) <= room {
        ui.label(RichText::new(first).size(11.5).color(color)).on_hover_text(text);
    }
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

    /// The mode, then its options. The buttons that act on a text are in the headers of the panes:
    /// all of it up here took four rows of a small window.
    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            const MODES: [(Fmt, &str); 6] = [(Fmt::Sql, "SQL"), (Fmt::Markup, "XML / HTML"), (Fmt::Css, "CSS"), (Fmt::Yaml, "YAML ↔ JSON"), (Fmt::Toml, "TOML ↔ JSON"), (Fmt::Query, "Query ↔ JSON")];
            // For a pane too narrow for the full names, which would be cut to "YAML ↔…".
            const SHORT: [(Fmt, &str); 6] = [(Fmt::Sql, "SQL"), (Fmt::Markup, "XML"), (Fmt::Css, "CSS"), (Fmt::Yaml, "YAML"), (Fmt::Toml, "TOML"), (Fmt::Query, "Query")];
            // The two view buttons and the gap before each.
            let view_w = 2.0 * (24.0 + 8.0);
            let narrow = seg_w(ui, &MODES.map(|m| m.1)) + view_w > ui.available_width();
            ui.horizontal_wrapped(|ui| {
                let mut f = self.opts.fmt;
                if kit::seg(ui, p, &mut f, if narrow { &SHORT } else { &MODES }) {
                    self.opts.fmt = f;
                }
                if !narrow {
                    self.view_buttons(ui, p);
                }
            });
            ui.horizontal_wrapped(|ui| {
                let room = ui.max_rect().width() - if narrow { view_w } else { 0.0 };
                let main = self.main_options(ui, p);
                let more = self.more_width(ui);
                if more == 0.0 || main + more <= room {
                    self.more_options(ui, p, false);
                } else {
                    // Not enough room for all: the rest goes in a menu instead of another row.
                    let tip = t("Các tuỳ chọn khác của chế độ này");
                    let b = if narrow { kit::icon_btn(ui, p, "sliders", tip) } else { kit::btn(ui, p, "sliders", t("Tuỳ chọn")).on_hover_text(tip) };
                    let mut menu = egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                    if self.demo_menu {
                        menu = menu.open(true);
                    }
                    menu.show(|ui| {
                        ui.set_max_width(320.0);
                        ui.spacing_mut().interact_size.y = 30.0;
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                        self.more_options(ui, p, true);
                    });
                }
                if narrow {
                    // In a row of their own they would cost another 38 px.
                    self.view_buttons(ui, p);
                }
            });
        });
        ui.painter().hline(ui.min_rect().x_range(), ui.min_rect().bottom() - 0.5, Stroke::new(1.0, p.border));
    }

    /// Line wrapping, and the menu of auto-detection and shortcuts.
    fn view_buttons(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let wrap_tip = if self.opts.wrap { t("Bỏ ngắt dòng (Alt+Z)") } else { t("Ngắt dòng dài theo bề rộng khung (Alt+Z)") };
        if kit::icon_btn_on(ui, p, "wrap", wrap_tip, self.opts.wrap).clicked() {
            self.opts.wrap = !self.opts.wrap;
        }
        let more = kit::icon_btn(ui, p, "more", t("Tự nhận dạng và phím tắt"));
        let mut menu = egui::Popup::menu(&more).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        if self.demo_keys {
            menu = menu.open(true);
        }
        menu.show(|ui| {
            ui.checkbox(&mut self.opts.auto_detect, t("Tự nhận dạng khi dán")).on_hover_text(t("Dán vào ô đầu vào trống sẽ tự chọn chế độ theo nội dung"));
            ui.separator();
            ui.label(RichText::new(t("Phím tắt")).strong());
            egui::Grid::new("tb-format-keys").num_columns(2).spacing(egui::vec2(16.0, 6.0)).show(ui, |ui| {
                for (k, what) in [("Ctrl+O", t("Mở tệp")), ("Ctrl+S", t("Lưu kết quả")), ("Ctrl+Shift+C", t("Sao chép kết quả")), ("Ctrl+D", t("Bật / tắt xem khác biệt")), ("F7 / Shift+F7", t("Thay đổi kế tiếp / trước")), ("Ctrl+Shift+F", t("Nhận dạng chế độ")), ("Ctrl+Z", t("Khôi phục đầu vào vừa thay")), ("Alt+Z", t("Ngắt dòng"))] {
                    ui.label(RichText::new(k).monospace().color(p.accent));
                    ui.label(what);
                    ui.end_row();
                }
            });
        });
    }

    /// The options every mode shows in the row: what comes in, and pretty or minified. Returns their
    /// width with the gap after each.
    fn main_options(&mut self, ui: &mut egui::Ui, p: &Palette) -> f32 {
        let gap = ui.spacing().item_spacing.x;
        let mut w = 0.0;
        fn one<T: PartialEq + Copy>(ui: &mut egui::Ui, p: &Palette, w: &mut f32, gap: f32, v: &mut T, items: &[(T, &str)]) {
            *w += seg_w(ui, &items.iter().map(|i| i.1).collect::<Vec<_>>()) + gap;
            kit::seg(ui, p, v, items);
        }
        let pretty = [(false, t("Định dạng đẹp")), (true, t("Rút gọn"))];
        let o = &mut self.opts;
        match o.fmt {
            Fmt::Sql => {
                one(ui, p, &mut w, gap, &mut o.dialect, &[(Dialect::MySql, "MySQL"), (Dialect::Postgres, "PostgreSQL"), (Dialect::SqlServer, "SQL Server")]);
                one(ui, p, &mut w, gap, &mut o.sql_min, &pretty);
            }
            Fmt::Markup => {
                one(ui, p, &mut w, gap, &mut o.markup, &[(Markup::Xml, "XML"), (Markup::Html, "HTML")]);
                one(ui, p, &mut w, gap, &mut o.markup_min, &pretty);
            }
            Fmt::Css => one(ui, p, &mut w, gap, &mut o.css_min, &pretty),
            Fmt::Yaml => one(ui, p, &mut w, gap, &mut o.yaml_dir, &[(Dir::A2B, "YAML → JSON"), (Dir::B2A, "JSON → YAML")]),
            Fmt::Toml => one(ui, p, &mut w, gap, &mut o.toml_dir, &[(Dir::A2B, "TOML → JSON"), (Dir::B2A, "JSON → TOML")]),
            Fmt::Query => one(ui, p, &mut w, gap, &mut o.qs_dir, &[(Dir::A2B, "Query → JSON"), (Dir::B2A, "JSON → Query")]),
        }
        if o.json_out() {
            one(ui, p, &mut w, gap, &mut o.json_min, &pretty);
        }
        w
    }

    /// The width `more_options` takes in the row, without its hint (which can shrink to an icon).
    fn more_width(&self, ui: &egui::Ui) -> f32 {
        let gap = ui.spacing().item_spacing.x;
        let named = |name: &str, labels: &[&str]| text_w(ui, name, 12.0) + gap + seg_w(ui, labels) + gap;
        let check = |label: &str| ui.spacing().icon_width + ui.spacing().icon_spacing + text_w(ui, label, egui::TextStyle::Button.resolve(ui.style()).size) + 4.0 + gap;
        let indent = || named(t("Thụt lề"), &["2", "4", "Tab"]);
        let info = 24.0 + gap;
        let o = &self.opts;
        let w = match o.fmt {
            Fmt::Sql => named(t("Từ khóa"), &["SELECT", "select", t("Giữ nguyên")]) + if o.sql_min { info } else { indent() + check(t("Mỗi cột một dòng")) },
            Fmt::Markup | Fmt::Css => if o.minified() { 0.0 } else { indent() },
            Fmt::Yaml if o.yaml_dir == Dir::B2A => named(t("Thụt lề"), &["2", "4"]) + check(t("Sắp xếp khóa")) + check(t("Mảng → nhiều tài liệu (---)")),
            Fmt::Toml if o.toml_dir == Dir::B2A => check(t("Sắp xếp khóa")) + info,
            Fmt::Query if o.qs_dir == Dir::B2A => check(t("Khoảng trắng thành +")) + check(t("Sắp xếp khóa")),
            Fmt::Yaml | Fmt::Toml | Fmt::Query => check(t("Sắp xếp khóa")) + info + if o.json_min { 0.0 } else { indent() },
        };
        // The last gap is not used.
        (w - gap).max(0.0)
    }

    /// The other options of the mode, in the row or (`menu`) one under the other.
    fn more_options(&mut self, ui: &mut egui::Ui, p: &Palette, menu: bool) {
        fn row(ui: &mut egui::Ui, menu: bool, add: impl FnOnce(&mut egui::Ui)) {
            if menu {
                ui.horizontal(add);
            } else {
                add(ui);
            }
        }
        let o = &mut self.opts;
        let name_w = if menu && o.fmt == Fmt::Sql { text_w(ui, t("Từ khóa"), 12.0).max(text_w(ui, t("Thụt lề"), 12.0)) } else { 0.0 };
        if o.fmt == Fmt::Sql {
            row(ui, menu, |ui| {
                named_seg(ui, p, t("Từ khóa"), name_w, "", &mut o.case, &[(KwCase::Upper, "SELECT"), (KwCase::Lower, "select"), (KwCase::Keep, t("Giữ nguyên"))]);
            });
        }
        if o.fmt == Fmt::Yaml && o.yaml_dir == Dir::B2A {
            // YAML has no tabs: 2 or 4 spaces (a tab chosen for JSON reads as 2).
            let ind = o.indent_mut();
            let mut spaces = if *ind == Indent::Four { Indent::Four } else { Indent::Two };
            row(ui, menu, |ui| {
                if named_seg(ui, p, t("Thụt lề"), name_w, t("YAML chỉ thụt lề bằng dấu cách"), &mut spaces, &[(Indent::Two, "2"), (Indent::Four, "4")]) {
                    *ind = spaces;
                }
            });
        } else if !o.minified() && (o.json_out() || matches!(o.fmt, Fmt::Sql | Fmt::Markup | Fmt::Css)) {
            row(ui, menu, |ui| {
                named_seg(ui, p, t("Thụt lề"), name_w, t("Mỗi chế độ nhớ độ thụt lề riêng"), o.indent_mut(), &[(Indent::Two, "2"), (Indent::Four, "4"), (Indent::Tab, "Tab")]);
            });
        }
        match o.fmt {
            Fmt::Sql if o.sql_min => hint(ui, p, t("Một dòng, bỏ chú thích (giữ gợi ý /*! */ và /*+ */)"), menu),
            Fmt::Sql => {
                ui.checkbox(&mut o.one_col, t("Mỗi cột một dòng"));
            }
            Fmt::Markup | Fmt::Css => {}
            Fmt::Yaml | Fmt::Toml | Fmt::Query => {
                if o.fmt == Fmt::Query && o.qs_dir == Dir::B2A {
                    ui.checkbox(&mut o.qs_plus, t("Khoảng trắng thành +"));
                }
                ui.checkbox(&mut o.sort_keys, t("Sắp xếp khóa")).on_hover_text(t("Xếp khóa của mọi đối tượng theo thứ tự chữ cái (danh sách giữ nguyên thứ tự)"));
                match (o.fmt, o.json_out()) {
                    (Fmt::Yaml, true) => hint(ui, p, t("Hỗ trợ: map, list, neo & và *, gộp <<, thẻ !Ref !!str, khối | >, [ ] { }, chú thích; nhiều tài liệu --- thành mảng"), menu),
                    (Fmt::Yaml, false) => {
                        ui.checkbox(&mut o.yaml_docs, t("Mảng → nhiều tài liệu (---)")).on_hover_text(t("Mỗi phần tử của mảng gốc thành một tài liệu YAML, ngăn bằng ---, như tệp manifest Kubernetes"));
                    }
                    (Fmt::Toml, true) => hint(ui, p, t("Ngày giờ, inf và nan thành chuỗi"), menu),
                    (Fmt::Toml, false) => hint(ui, p, t("JSON phải là đối tượng; TOML không có null"), menu),
                    (Fmt::Query, true) => hint(ui, p, t("Nhận URL, query string, mỗi tham số một dòng hoặc multipart/form-data"), menu),
                    _ => {}
                }
            }
        }
    }

    /// Does what a pane header's button asked for.
    fn act(&mut self, ctx: &egui::Context, act: Act) {
        match act {
            Act::Open => self.open_file(ctx, None),
            Act::Sample => self.load_sample(),
            Act::Detect => self.detect_mode(ctx),
            Act::Undo => self.undo_input(ctx),
            Act::Clear => {
                self.replace_input(String::new());
                self.file_name = None;
                self.crlf = false;
            }
            Act::Swap => self.swap(),
            Act::Save => self.save_file(ctx),
            Act::Copy => self.copy_output(ctx),
        }
    }

    fn panes(&mut self, ui: &mut egui::Ui, p: &Palette, page: egui::Rect) {
        let full = egui::Rect::from_min_max(egui::pos2(page.left(), ui.available_rect_before_wrap().top()), page.max);
        // 12 px on every side, the top one from the toolbar's line (without the spacing after it).
        let area = egui::Rect::from_min_max(egui::pos2(full.left() + 12.0, ui.min_rect().bottom() + 12.0), full.max - egui::vec2(12.0, 12.0));
        if area.width() < 60.0 || area.height() < 60.0 {
            return;
        }
        let gap = 10.0;
        let (a, b) = if area.width() >= 760.0 {
            let w = (area.width() - gap) / 2.0;
            (egui::Rect::from_min_size(area.min, egui::vec2(w, area.height())), egui::Rect::from_min_max(egui::pos2(area.min.x + w + gap, area.min.y), area.max))
        } else {
            // Stacked, the result gets the larger part: it has more lines than what was pasted.
            let h = ((area.height() - gap) * 0.42).round();
            (egui::Rect::from_min_size(area.min, egui::vec2(area.width(), h)), egui::Rect::from_min_max(egui::pos2(area.min.x, area.min.y + h + gap), area.max))
        };
        let (lin, lout) = langs(&self.opts);
        let mut left = ui.new_child(egui::UiBuilder::new().max_rect(a).layout(egui::Layout::top_down(egui::Align::Min)));
        let mut act = self.input_pane(&mut left, p, a, lin);
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(egui::Layout::top_down(egui::Align::Min)));
        act = self.output_pane(&mut right, p, b, lout).or(act);
        if let Some(act) = act {
            self.act(&ui.ctx().clone(), act);
        }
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
        row.spacing_mut().item_spacing.x = 6.0;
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

    fn input_pane(&mut self, ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, lang: syntax::Lang) -> Option<Act> {
        let (lines, chars) = self.in_counts.get(self.in_rev, &self.input);
        let file = self.file_name.clone();
        let mut act = None;
        let blank = self.input.trim().is_empty().then_some(t("Đầu vào đang trống"));
        let no_undo = self.undo_input.is_none().then_some(t("Không có gì để hoàn tác"));
        let busy = self.files.is_some().then_some(t("Đang mở hoặc lưu một tệp"));
        let body = Self::pane_frame(ui, p, rect, t("Đầu vào"), lang, |ui| {
            // From the right edge.
            for (icon, tip, off, what) in [
                ("x", t("Xoá ô đầu vào (Ctrl+Z để hoàn tác)"), self.input.is_empty().then_some(t("Đầu vào đang trống")), Act::Clear),
                ("history", t("Khôi phục đầu vào trước lần thay gần nhất (Ctrl+Z)"), no_undo, Act::Undo),
                ("search", t("Chọn chế độ theo nội dung đầu vào (Ctrl+Shift+F)"), blank, Act::Detect),
                ("snippet", t("Nạp một đoạn mẫu cho chế độ này"), None, Act::Sample),
                ("folder", t("Mở tệp vào ô đầu vào, hoặc kéo thả tệp vào cửa sổ; chế độ theo đuôi tệp (Ctrl+O)"), busy, Act::Open),
            ] {
                if head_btn(ui, p, icon, tip, off) {
                    act = Some(what);
                }
            }
            if chars > 0 {
                head_stats(ui, &tf(format!("{lines} dòng · {chars} ký tự")), p.fg3);
            }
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
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink2(egui::vec2(9.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)));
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
        act
    }

    fn output_pane(&mut self, ui: &mut egui::Ui, p: &Palette, rect: egui::Rect, lang: syntax::Lang) -> Option<Act> {
        let ok = self.has_output();
        let (lines, chars) = self.out_counts.get(self.out_rev, &self.output);
        let (pending, ms) = (self.pending, self.ms);
        let (in_bytes, out_bytes) = (self.input.len(), self.output.len());
        let mut act = None;
        let busy = self.files.is_some().then_some(t("Đang mở hoặc lưu một tệp"));
        let swap_tip = match self.opts.fmt {
            Fmt::Yaml | Fmt::Query | Fmt::Toml => t("Dùng kết quả làm đầu vào và đổi chiều chuyển đổi"),
            Fmt::Markup | Fmt::Css | Fmt::Sql => t("Dùng kết quả làm đầu vào và đổi giữa định dạng đẹp / thu gọn"),
        };
        let mut show_diff = self.show_diff;
        let title = if show_diff { t("Khác biệt") } else { t("Kết quả") };
        let body = Self::pane_frame(ui, p, rect, title, lang, |ui| {
            for (icon, tip, off, what) in [
                ("copy", t("Sao chép kết quả (Ctrl+Shift+C)"), (!ok).then_some(t("Chưa có kết quả để sao chép")), Act::Copy),
                ("save", t("Lưu kết quả ra tệp (Ctrl+S)"), busy.or((!ok).then_some(t("Chưa có kết quả để lưu"))), Act::Save),
                ("swap", swap_tip, (!ok).then_some(t("Chưa có kết quả để đảo")), Act::Swap),
            ] {
                if head_btn(ui, p, icon, tip, off) {
                    act = Some(what);
                }
            }
            // Off like the buttons beside it while there is no result; once on, it can always be left.
            let toggle = ui.add_enabled(ok || show_diff, |ui: &mut egui::Ui| kit::icon_btn_on(ui, p, "diff", t("Xem khác biệt giữa đầu vào và kết quả (Ctrl+D)"), show_diff));
            if toggle.on_disabled_hover_text(t("Chưa có kết quả để so sánh")).clicked() {
                show_diff = !show_diff;
            }
            if pending {
                kit::spinner(ui, 13.0, p.accent);
            } else if ok {
                head_stats(ui, &tf(format!("{lines} dòng · {chars} ký tự · {ms:.1} ms")), p.fg3);
                // How much smaller (or bigger) the output is than the input.
                if let Some(pct) = size_delta_pct(in_bytes, out_bytes).filter(|&x| x != 0) {
                    let txt = format!("{}{}%", if pct < 0 { "−" } else { "+" }, pct.abs());
                    let col = if pct < 0 { crate::theme::readable(kit::GREEN, p.bg, p.fg, 4.5) } else { p.fg3 };
                    if ui.available_width() > text_w(ui, &txt, 11.5) + 20.0 {
                        ui.label(RichText::new("·").size(11.5).color(p.fg3));
                    }
                    head_text(ui, &txt, &tf(format!("Kích thước: {} → {}", crate::tb_json::human_bytes(in_bytes), crate::tb_json::human_bytes(out_bytes))), col);
                }
            }
        });
        self.show_diff = show_diff;
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink2(egui::vec2(9.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)));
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
            return act;
        }
        if let Some(e) = self.error.clone() {
            let mut go = false;
            let red = crate::theme::readable(kit::RED, p.bg, p.fg, 4.5);
            let excerpt = self.excerpt.clone();
            egui::Frame::new().fill(kit::RED.gamma_multiply(if p.dark { 0.18 } else { 0.1 })).stroke(Stroke::new(1.0, kit::RED.gamma_multiply(0.6))).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 8)).show(&mut inner, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    // The text is centred on the button from the start of the row.
                    ui.spacing_mut().interact_size.y = 30.0;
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
                return act;
            }
            inner.label(RichText::new(t("Kết quả lần trước:")).size(11.5).color(p.fg3));
        }
        if self.pending && self.output.is_empty() {
            if is_slow(&inner, self.pending_since) {
                kit::loading(&mut inner, p, t("Đang định dạng…"));
            }
            return act;
        }
        let stale = self.error.is_some();
        if self.show_diff && !stale {
            self.diff_view(&mut inner, p);
            return act;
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
        act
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
    fn undo_brings_back_the_mode_but_keeps_the_settings() {
        let old = Opts { fmt: Fmt::Yaml, ..Opts::default() };
        let mut now = Opts { yaml_dir: Dir::B2A, sort_keys: true, ..old };
        now.indents[Fmt::Yaml.idx()] = Indent::Four;
        let back = now.with_mode_of(&old);
        assert_eq!((back.fmt, back.yaml_dir), (Fmt::Yaml, Dir::A2B));
        assert!(back.sort_keys);
        assert_eq!(back.indent(), Indent::Four);
    }

    /// Random texts made of `atoms`.
    fn soups(atoms: &[&str], n: usize, len: usize, mut each: impl FnMut(&str)) {
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..n {
            let k = 1 + rnd(len);
            each(&(0..k).map(|_| atoms[rnd(atoms.len())]).collect::<String>());
        }
    }

    #[test]
    fn sql_formatting_keeps_every_token_and_is_stable() {
        let atoms = [
            "select ", "from ", "where ", "and ", "or ", "between ", "case ", "when ", "then ", "else ", "end ", "begin ", "if ", "loop ", "while ", "do ", "end if;", "repeat ", "until ", "declare ", "set ", "update ", "insert ", "into ",
            "values ", "delete ", "with ", "as ", "join ", "on ", "union ", "all ", "create ", "table ", "order ", "by ", "go\n", "last ", "count", "merge ", "try ", "catch ", "distinct ", "is ", "grant ", "a", " b ", "t.x ", "1", " 2.5 ", "'s'",
            "\"q\"", "@v", ":p", "?", "(", ")", "(", ")", ",", ",", ";", ";", "[1]", "=", "-", "+", "*", "<", ">", "!", "~", "|", "::", "-- c\n", "/* d */", "\n", "\n", " ",
        ];
        let kinds = |src: &str, d: Dialect| -> Vec<Tk> {
            let chars: Vec<char> = src.chars().collect();
            sql_tokens(&chars, d).unwrap().into_iter().map(|t| if let Tk::Word(w) = t.k { Tk::Word(w.to_lowercase()) } else { t.k }).collect()
        };
        let mut done = 0;
        soups(&atoms, 6000, 40, |src| {
            for d in [Dialect::MySql, Dialect::Postgres, Dialect::SqlServer] {
                let Ok(out) = sql_d(src, d) else { continue };
                done += 1;
                assert_eq!(kinds(&out, d), kinds(src, d), "{d:?} {src:?}\n{out}");
            }
        });
        assert!(done > 1000, "{done}");
        // Real statements with their spaces turned into line breaks and comments at random.
        let real = [
            (Dialect::MySql, "create procedure p(in a int, out b int) begin declare n int default 0; l1: loop if a = 1 and b < 2 then leave l1; elseif a > 2 then set n = n + 1; else update t set x = case when a then 1 when b then 2 else 3 end, y = 2 where i = -1; end if; end loop; case n when 1 then select 1; else select 2; end case; while n > 0 do set n = n - 1; end while; repeat set n = 2; until n > 1 end repeat; end"),
            (Dialect::MySql, "insert into t (a, b) values (1, 'x'), (2, 'y') on duplicate key update a = values(a), b = if(a > 1, 2, 3); delete from t where a between 1 and 2 and b = 3 limit 5; grant select, insert on x.* to 'u'@'h'"),
            (Dialect::Postgres, "with a as (select x, sum(y) over (partition by x order by z rows between 1 preceding and current row) from t where y is distinct from 1), b as (select 1) select a.x, case when a.x !~* 'k' then 1 when a.x is null then (select max(q) from u) end as last, y::int from a left join lateral (select 2) l on true and l.a <-> 3 where a.x in (1, 2) or a.y = -1 order by 1 desc limit 5; update t set a = 1, b = 2 returning *"),
            (Dialect::SqlServer, "declare @a int = 1; if @a > 0 begin set @a = 2; select top (5) a, b from t where a = 1 and b between 1 and 2; end else begin update t set a += 1 where b = 2; end; begin try begin transaction; exec p @a; commit; end try begin catch rollback; end catch; merge into t using s on t.i = s.i when matched then update set t.a = s.a when not matched then insert (a) values (s.a);"),
        ];
        let mut seed = 7usize;
        for (d, src) in real {
            for _ in 0..400 {
                let src: String = src
                    .split_inclusive(' ')
                    .map(|w| {
                        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
                        match (seed >> 8) % 12 {
                            0 | 1 => format!("{}\n", w.trim_end()),
                            2 if (seed >> 16) % 3 == 0 => format!("{w}-- c\n"),
                            3 if (seed >> 16) % 3 == 0 => format!("{w}/* d */ "),
                            4 if (seed >> 16) % 3 == 0 => format!("{w}\n-- own\n"),
                            _ => w.to_string(),
                        }
                    })
                    .collect();
                let out = sql_d(&src, d).unwrap();
                assert_eq!(kinds(&out, d), kinds(&src, d), "{src}\n{out}");
                assert_eq!(sql_d(&out, d).unwrap(), out, "{src}");
            }
        }
    }

    #[test]
    fn css_and_markup_formatting_change_no_meaning_and_are_stable() {
        let css = ["a", ".b", " ", "\n", "{", "}", "{", "}", ";", ":", ",", ">", "~", "&", "(", ")", "@media ", "--x:", "url(//a;b)", "\"s;}\"", "\\,", "/* c */", "1px", "+", "#{$i}"];
        soups(&css, 6000, 24, |src| {
            let Ok(out) = css_pretty(src, Indent::Two) else { return };
            assert_eq!(css_pretty(&out, Indent::Two).unwrap(), out, "{src:?}");
        });
        let html = ["<p>", "</p>", "<div>", "</div>", "<b>", "</b>", "<b>", "</b>", "<br>", "<li>", "<td>", "<tr>", "<table>", "</table>", "<button>", "</button>", "<pre> x\n y</pre>", "<!-- c -->", "<script>s</script>", "<script>\n s\n </script>", "<x-y>", "</x-y>", "word", "word", " ", " ", "\n", "\n", "<input>", "<?php e ?>"];
        soups(&html, 6000, 24, |src| {
            let out = markup_pretty(src, true, Indent::Two).unwrap();
            assert_eq!(markup_pretty(&out, true, Indent::Two).unwrap(), out, "{src:?}");
        });
        let xml = ["<a>", "</a>", "<b k=\"1\">", "</b>", "<c/>", "text", " ", "\n", "<!-- c -->", "<![CDATA[ x ]]>"];
        soups(&xml, 6000, 12, |src| {
            let src = format!("<r>{src}</r>");
            let Ok(out) = markup_pretty(&src, false, Indent::Two) else { return };
            assert_eq!(markup_pretty(&out, false, Indent::Two).unwrap(), out, "{src:?}");
            assert_eq!(markup_minify(&out, false).unwrap(), markup_minify(&src, false).unwrap(), "{src:?}");
        });
    }

    #[test]
    fn sql_names_operators_and_client_lines_survive() {
        // Column and table names keep their case: MySQL gives them back as written.
        assert_eq!(sql("select count, last, max(rank) from Transaction as First"), "SELECT\n  count,\n  last,\n  MAX(rank)\nFROM Transaction AS First\n");
        assert_eq!(sql("select a<=>b, @`x y`, 2fa.code from t"), "SELECT\n  a <=> b,\n  @`x y`,\n  2fa.code\nFROM t\n");
        assert_eq!(sql("grant select, insert on x.* to 'u'@'%'"), "GRANT SELECT, INSERT ON x.* TO 'u'@'%'\n");
        let pg = |s: &str| sql_d(s, Dialect::Postgres).unwrap();
        assert_eq!(pg("select a!~*'x', b <-> c, d=-1"), "SELECT\n  a !~* 'x',\n  b <-> c,\n  d = -1\n");
        assert_eq!(pg("select 'a'\n'b'"), "SELECT\n  'a'\n  'b'\n");
        assert_eq!(pg("copy t from stdin;\n1\tit's\n\\.\nselect 1"), "copy t\nFROM stdin;\n1\tit's\n\\.\n\nSELECT\n  1\n");
        assert_eq!(sql_d("select 1\ngo 5\nselect 2", Dialect::SqlServer).unwrap(), "SELECT\n  1\nGO 5\n\nSELECT\n  2\n");
        assert_eq!(sql_d("set @a += 1", Dialect::SqlServer).unwrap(), "SET @a += 1\n");
    }

    #[test]
    fn sql_blocks_and_cases_are_indented() {
        let src = "delimiter //\ncreate procedure p() begin l: loop if a then leave l; else set x = 1; end if; end loop; end//\ndelimiter ;";
        assert_eq!(
            sql(src),
            "delimiter //\n\nCREATE PROCEDURE p()\nBEGIN\n  l: LOOP\n    IF a THEN\n      LEAVE l;\n    ELSE\n      SET x = 1;\n    END IF;\n  END LOOP;\nEND //\n\ndelimiter ;\n"
        );
        assert_eq!(sql("select case when a then 1 end, case when a then 1 when b then 2 end from t"), "SELECT\n  CASE WHEN a THEN 1 END,\n  CASE\n    WHEN a THEN 1\n    WHEN b THEN 2\n  END\nFROM t\n");
        // The query of a cursor stands under its DECLARE; the next statement does not.
        assert_eq!(sql_d("declare c cursor for select a from t\nset @a = 1", Dialect::SqlServer).unwrap(), "DECLARE c cursor FOR\n  SELECT\n    a\n  FROM t\nSET @a = 1\n");
        // BEGIN alone starts a transaction, not a block.
        assert_eq!(sql("begin; select 1; end"), "BEGIN;\n\nSELECT\n  1;\n\nEND\n");
        // A BETWEEN inside brackets does not swallow the next AND of the WHERE.
        assert_eq!(sql("select 1 from t where f(a between 1 and 2) and b and c"), "SELECT\n  1\nFROM t\nWHERE f(a BETWEEN 1 AND 2)\n  AND b\n  AND c\n");
    }

    #[test]
    fn html_and_xml_keep_the_space_that_shows() {
        let h = |s: &str| markup_pretty(s, true, Indent::Two).unwrap();
        // No space appears between glued words, none is lost inside an inline tag.
        assert_eq!(h("<div>a<b> b </b>c<div>d</div>e</div>"), "<div>\n  a<b> b </b>c\n  <div>d</div>\n  e\n</div>\n");
        assert_eq!(markup_minify("<p>a<b> b</b> <button> x </button></p>", true).unwrap(), "<p>a<b> b</b> <button>x</button></p>");
        // End tags that may be left out come where a browser puts them.
        assert_eq!(markup_minify("<table><tr><td>1<td>2<tr><td>3</table><p>a<div>b</div>", true).unwrap(), "<table><tr><td>1</td><td>2</td></tr><tr><td>3</td></tr></table><p>a</p><div>b</div>");
        assert_eq!(h("<div><script>\n  a;\n</script></div>"), "<div>\n  <script>\n  a;\n  </script>\n</div>\n");
        // <style> is laid out as CSS; a template language in it leaves it alone.
        assert_eq!(h("<style>a{b:c}</style>"), "<style>\n  a {\n    b: c;\n  }\n</style>\n");
        assert_eq!(h("<style>a{b:{{c}}}</style>"), "<style>a{b:{{c}}}</style>\n");
        let x = |s: &str| markup_pretty(s, false, Indent::Two).unwrap();
        assert_eq!(x("<a><p>x <b>y</b> z</p><c> </c><d><![CDATA[1\n2]]></d></a>"), "<a>\n  <p>x <b>y</b> z</p>\n  <c> </c>\n  <d><![CDATA[1\n2]]></d>\n</a>\n");
    }

    #[test]
    fn css_escapes_comments_and_urls_are_copied() {
        let c = |s: &str| css_pretty(s, Indent::Two).unwrap();
        assert_eq!(c(".w-\\(1\\,2\\){a:b;/* why */c:url(//x/;y)}"), ".w-\\(1\\,2\\) {\n  a: b; /* why */\n  c: url(//x/;y);\n}\n");
        assert_eq!(c("a{// it's\nb:c}"), "a {\n  // it's\n  b: c;\n}\n");
        assert_eq!(c("a{--x:{b:c;d:e};f:g}"), "a {\n  --x: {b:c;d:e};\n  f: g;\n}\n");
        assert_eq!(css_minify("a{margin:1px/**/2px/* x */;}").unwrap(), "a{margin:1px/**/2px}");
        let e = css_pretty("a { width: calc(1px;\n}", Indent::Two).unwrap_err();
        assert_eq!((e.line, e.col), (1, 16));
    }

    #[test]
    fn yaml_anchors_merges_and_long_values() {
        let j = |s: &str| parse_yaml_stream(s).map(|v| to_json_min(&v).trim_end().to_string());
        assert_eq!(j("b: &b\n  x: 1\n  y: 2\nc:\n  <<: *b\n  y: 3\n").unwrap(), r#"{"b":{"x":1,"y":2},"c":{"x":1,"y":3}}"#);
        assert_eq!(j("- &a one\n- *a\n- &m\n  k: v\n- {<<: *m, z: [*a]}\n").unwrap(), r#"["one","one",{"k":"v"},{"k":"v","z":["one"]}]"#);
        assert_eq!(j("a: [\n  1, # c\n  'x'\n]\nb: 2\n").unwrap(), r#"{"a":[1,"x"],"b":2}"#);
        assert_eq!(j("a: one\n  two\n\n  three\nb: \"p\n  q\"\n").unwrap(), r#"{"a":"one two\nthree","b":"p q"}"#);
        assert_eq!(j("a: >\n  x\n    y\n  z\nb: |1\n  p\n").unwrap(), r#"{"a":"x\n  y\nz\n","b":" p\n"}"#);
        // Errors point at the line they are on.
        let e = parse_yaml_stream("a: [\n  1,\n  2 3: 4\n]\n").unwrap_err();
        assert_eq!(e.line, 3);
        assert_eq!((parse_yaml_stream("a: 1\nb: *no\n").unwrap_err().line, parse_yaml_stream("a: &x 1\nb:\n  <<: *x\n").unwrap_err().line), (2, 3));
        // Aliases of aliases that would fill the memory are refused.
        let mut bomb = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
        for k in 1..12 {
            bomb.push_str(&format!("a{k}: &a{k} [{}]\n", vec![format!("*a{}", k - 1); 10].join(", ")));
        }
        assert!(parse_yaml_stream(&bomb).is_err());
        // So are aliases that nest each other thousands of levels deep, which overflowed the stack.
        let chain = |open: &str, close: &str, merge: &str| {
            let mut s = format!("a0: &a0 {}1{}\n", open.repeat(150), close.repeat(150));
            for k in 1..140 {
                s.push_str(&format!("a{k}: &a{k} {merge}{}*a{}{}\n", open.repeat(150), k - 1, close.repeat(150)));
            }
            s
        };
        let e = parse_yaml_stream(&chain("[", "]", "")).unwrap_err();
        // 150 levels a line: the second passes MAX_DEPTH.
        assert_eq!((e.line, e.col), (2, 5));
        assert!(parse_yaml_stream(&chain("{k: ", "}", "")).is_err());
        assert!(parse_yaml_stream(&chain("[", "]", "!Sub ")).is_err());
        let mut merged = String::from("a0: &a0 {k: 1}\n");
        for k in 1..3000 {
            merged.push_str(&format!("a{k}: &a{k}\n  <<: {{k: *a{}}}\n", k - 1));
        }
        assert!(parse_yaml_stream(&merged).is_err());
        assert!(parse_yaml_stream("a: &a [[1]]\nb: &b [*a]\nc: [*b, *a]\n").is_ok());
        // A key "<<" from JSON stays a key.
        assert_eq!(to_yaml(&parse_json(r#"{"<<":1}"#).unwrap()), "\"<<\": 1\n");
    }

    #[test]
    fn yaml_tags_set_the_type_or_become_a_key() {
        let j = |s: &str| parse_yaml_stream(s).map(|v| to_json_min(&v).trim_end().to_string());
        assert_eq!(j("a: !!str 007\nb: !!str 1.50\nc: !!int '5'\nd: !!float 2\ne: !!str\nf: 1.5\n").unwrap(), r#"{"a":"007","b":"1.50","c":5,"d":2,"e":"","f":1.5}"#);
        assert_eq!(j("q: !Ref Queue\narn: !GetAtt Queue.Arn\nn: !Sub |\n  a ${b}\nl: !Join\n  - ','\n  - [!Ref A, !Sub '${B}', !!str 1, 2]\n").unwrap(), r#"{"q":{"Ref":"Queue"},"arn":{"Fn::GetAtt":["Queue","Arn"]},"n":{"Fn::Sub":"a ${b}\n"},"l":{"Fn::Join":[",",[{"Ref":"A"},{"Fn::Sub":"${B}"},"1",2]]}}"#);
        assert_eq!(j("- !include a.yaml\n- !vault\n  k: 1\n- &x !!str 1\n- *x\n- !!map {a: 1}\n").unwrap(), r#"[{"!include":"a.yaml"},{"!vault":{"k":1}},"1","1",{"a":1}]"#);
        let e = parse_yaml_stream("a: 1\nb: !!int x\n").unwrap_err();
        assert_eq!((e.line, e.col), (2, 4));
        assert!(parse_yaml_stream("a: !!str [1]\n").is_err());
        assert_eq!(j("a: ! [1, 2]\nb: !\n  - 3\nc: ! 4\n").unwrap(), r#"{"a":[1,2],"b":[3],"c":"4"}"#);
    }

    #[test]
    fn sql_postgres_function_bodies_are_laid_out() {
        let pg = |s: &str| sql_d(s, Dialect::Postgres).unwrap();
        let src = "create function f(a int) returns int as $$ declare n t.x%type := 0; r record; begin <<l>> for r in select x from t where y=1 loop if r.x > 1 then n := n+1; elsif r.x = 0 then continue l; else exit when n > 5; end if; end loop; for i in 1..10 loop null; end loop; return n; exception when others then raise notice 'x %', n; return -1; end; $$ language plpgsql;";
        let out = pg(src);
        assert_eq!(out, "CREATE FUNCTION f(\n  a INT\n) RETURNS INT AS $$\nDECLARE\n  n t.x%type := 0;\n  r record;\nBEGIN\n  <<l>>\n  FOR r IN\n    SELECT\n      x\n    FROM t\n    WHERE y = 1\n  LOOP\n    IF r.x > 1 THEN\n      n := n + 1;\n    ELSIF r.x = 0 THEN\n      CONTINUE l;\n    ELSE\n      EXIT WHEN n > 5;\n    END IF;\n  END LOOP;\n  FOR i IN 1..10 LOOP\n    NULL;\n  END LOOP;\n  RETURN n;\nEXCEPTION\n  WHEN others THEN\n    RAISE NOTICE 'x %', n;\n    RETURN -1;\nEND;\n$$ LANGUAGE plpgsql;\n");
        assert_eq!(pg(&out), out);
        assert_eq!(pg("create function g() returns setof t language sql as $q$ select * from t $q$"), "CREATE FUNCTION g() RETURNS SETOF t LANGUAGE sql AS $q$\nSELECT\n  *\nFROM t\n$q$\n");
        assert_eq!(pg("do $$ begin return query select 1; end $$"), "DO $$\nBEGIN\n  RETURN QUERY\n    SELECT\n      1;\nEND\n$$\n");
        // Another language, a broken body and a plain string are copied.
        for s in ["CREATE FUNCTION f() RETURNS INT AS $$ return  1 $$ LANGUAGE plpython3u\n", "DO $$ begin  ( $$\n", "SELECT\n  $$ select  1 $$\n"] {
            assert_eq!(pg(s), s);
        }
        // Nothing panics, and a laid out body stays as it is.
        let atoms = ["begin ", "end ", "end if;", "end loop;", "if ", "then ", "elsif ", "else ", "case ", "when ", "loop ", "for ", "in ", "select ", "from ", "declare ", "exception ", "return ", "query ", "a ", "<<b>>", "1..2 ", "-", "x%type ", "; ", ";", "(", ")", ", ", "-- c\n", "/* d */"];
        soups(&atoms, 4000, 25, |body| {
            if let Ok(out) = sql_d(&format!("do $$ {body} $$"), Dialect::Postgres) {
                assert_eq!(sql_d(&out, Dialect::Postgres).as_ref(), Ok(&out), "{body:?}");
            }
        });
        soups(&["!!str ", "!Ref ", "&a ", "*a ", "a: ", "- ", "[", "]", "{", "}", ", ", "1", "x.y", "\n", "\n  ", "|", "!", "'q'", "ư"], 6000, 20, |y| drop(parse_yaml_stream(y)));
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

    #[test]
    fn sql_variables_and_parameters_stay_whole() {
        use Dialect::{MySql, Postgres, SqlServer};
        let o = |d| SqlOpts { dialect: d, case: KwCase::Upper, indent: Indent::Two, one_col: false };
        let f = |s: &str, d| {
            let out = format_sql(s, &o(d)).unwrap();
            assert_eq!(format_sql(&out, &o(d)).unwrap(), out, "{s}");
            out
        };
        let m = |s: &str, d| sql_minify(s, &o(d)).unwrap();
        // "<@" is an operator of PostgreSQL only.
        assert_eq!(f("while @i<@n set @i += 1", SqlServer), "WHILE @i < @n SET @i += 1\n");
        assert_eq!(m("select * from t where a<@b", MySql), "SELECT * FROM t WHERE a < @b\n");
        assert_eq!(f("select a<@b, c <@ d, e @> f, g<%s", Postgres), "SELECT a <@b, c <@ d, e @> f, g <%s\n");
        assert_eq!(m("select a<@b, c <@ d", Postgres), "SELECT a <@b,c <@ d\n");
        // SQL Server's $ names, money and sqlcmd variables.
        assert_eq!(f("select $action, $identity, $partition.f(x), $5, $-1.50, -$5, 2*$, \u{a3}3 from $(Db).dbo.t_$(Env)", SqlServer), "SELECT $action, $identity, $partition.f(x), $5, $-1.50, -$5, 2 * $, \u{a3}3\nFROM $(Db).dbo.t_$(Env)\n");
        assert_eq!(m("select $ - 5, $rowguid from [a]", SqlServer), "SELECT $ - 5,$rowguid FROM [a]\n");
        assert_eq!(f("select %%physloc%%, $x", SqlServer), "SELECT %%physloc%%, $x\n");
        assert_eq!(f("select $x, $1, \\N from $t", MySql), "SELECT $x, $1, \\N\nFROM $t\n");
        // Drivers.
        for d in [MySql, Postgres, SqlServer] {
            assert_eq!(f("select a from log_%s where id=%s and b=%(b-1)s or c in (%s,%s) limit %s", d), "SELECT a\nFROM log_%s\nWHERE id = %s\n  AND b = %(b-1)s\n  OR c IN (%s, %s)\nLIMIT %s\n");
            assert_eq!(f("select a%s, a % s, a%%2, - %s, -%s, a%b from %s_log", d), "SELECT a%s, a % s, a %% 2, - %s, -%s, a % b\nFROM %s_log\n");
        }
        assert_eq!(f("select a from t where id=@id and x->>@k = @v and - @y > 1", Postgres), "SELECT a\nFROM t\nWHERE id = @id\n  AND x ->> @k = @v\n  AND - @y > 1\n");
        assert_eq!(f("select t.x where a = :'v' and :\"c\"=1 and b::\"T\" = c[1:2]", Postgres), "SELECT t.x\nWHERE a = :'v'\n  AND :\"c\" = 1\n  AND b::\"T\" = c[1:2]\n");
    }

    #[test]
    fn sql_client_commands_keep_their_lines() {
        use Dialect::{MySql, Postgres, SqlServer};
        let o = |d| SqlOpts { dialect: d, case: KwCase::Upper, indent: Indent::Two, one_col: false };
        let f = |s: &str, d| {
            let out = format_sql(s, &o(d)).unwrap();
            assert_eq!(format_sql(&out, &o(d)).unwrap(), out, "{s}");
            out
        };
        assert_eq!(f("select 1 as a \\gset p_\nselect 2\\; select 3;", Postgres), "SELECT 1 AS a\n\\gset p_\nSELECT 2 \\;\n\nSELECT 3;\n");
        assert_eq!(f("select * from t\\G\nselect 2\\g", MySql), "SELECT *\nFROM t \\G\n\nSELECT 2 \\g\n");
        assert_eq!(sql_minify("select * from t\\G\nselect 2", &o(MySql)).unwrap(), "SELECT * FROM t \\G\nSELECT 2\n");
        assert_eq!(f(":setvar A \"1\"\n:setvar B \"2\"\ngo\n:on error exit\nselect 1\n:r .\\b.sql\n", SqlServer), ":setvar A \"1\"\n:setvar B \"2\"\nGO\n\n:on error exit\nSELECT 1\n:r .\\b.sql\n");
        // A parameter at the start of a line is none.
        assert_eq!(f("select\n:id,\n:list\nfrom t where a =\n:r and b = 1", SqlServer), "SELECT :id, :list\nFROM t\nWHERE a = :r\n  AND b = 1\n");
    }

    #[test]
    fn sql_driver_soups_keep_every_token() {
        let atoms = [
            "select ", "from ", "where ", "a", " b ", "1", "'s'", "@v", "@v", "%s", "%(n)s", "%", "%%", "$", "$a", "$(b)", "$5", ":p", ":'v'", "\\G", "\\g x\n", "\\;", "\n:r x\n", "(", ")", ",", ";", "=", "-", "+", "*", "<", ">", "<<", "@",
            "/* d */", "-- c\n", "\n", " ", " ",
        ];
        let kinds = |src: &str, d: Dialect| -> Vec<Tk> {
            let chars: Vec<char> = src.chars().collect();
            sql_tokens(&chars, d).unwrap().into_iter().map(|t| if let Tk::Word(w) = t.k { Tk::Word(w.to_lowercase()) } else { t.k }).collect()
        };
        soups(&atoms, 6000, 16, |src| {
            for d in [Dialect::MySql, Dialect::Postgres, Dialect::SqlServer] {
                let Ok(out) = sql_d(src, d) else { continue };
                assert_eq!(kinds(&out, d), kinds(src, d), "{d:?} {src:?}\n{out}");
            }
        });
    }

    #[test]
    fn query_values_are_never_lost() {
        let j = |s: &str| to_json_min(&qs_parse(s).unwrap()).trim_end().to_string();
        assert_eq!(j("a[1]=x&a[0]=y"), r#"{"a":{"1":"x","0":"y"}}"#);
        assert_eq!(j("items[5][id]=1&items[5][qty]=2"), r#"{"items":{"5":{"id":"1","qty":"2"}}}"#);
        assert_eq!(j("a[0]=x&a[1]=y&a[7]=z"), r#"{"a":{"0":"x","1":"y","7":"z"}}"#);
        assert_eq!(j("a[0]=x&a[0]=y&b=1&b[]=2&c=1&c[k]=2"), r#"{"a":[["x","y"]],"b":["1","2"],"c":{"0":"1","k":"2"}}"#);
        // A value that holds a URL.
        assert_eq!(j("url=https://x.vn/a&id=5"), r#"{"url":"https://x.vn/a","id":"5"}"#);
        assert_eq!(j("next=https://x.vn/p?a=1&id=5"), r#"{"next":"https://x.vn/p?a=1","id":"5"}"#);
        assert_eq!(j("url=https://x.vn/#top&id=5"), r##"{"url":"https://x.vn/#top","id":"5"}"##);
        assert_eq!(j("color=#fff"), r##"{"color":"#fff"}"##);
        assert_eq!(j("a=1&b=2#frag"), r#"{"a":"1","b":"2"}"#);
        assert_eq!(j("https://x.vn/p?u=http://y&id=5#f"), r#"{"u":"http://y","id":"5"}"#);
        assert_eq!(j("https://x.vn/p"), "{}");
    }

    #[test]
    fn yaml_quotes_open_only_where_a_value_begins() {
        let j = |s: &str| parse_yaml_stream(s).map(|v| to_json_min(&v).trim_end().to_string()).unwrap();
        assert_eq!(j("title: Rock 'n roll  # old name\nera: the '90s # todo\n"), r#"{"title":"Rock 'n roll","era":"the '90s"}"#);
        assert_eq!(j("- 'a # b' # c\n- - \"x # \\\" # y\" # z\n- k: 'it''s # q' # r\n- !!str 'a # b' # c\n- &n 'd # e' # f\n"), r##"["a # b",["x # \" # y"],{"k":"it's # q"},"a # b","d # e"]"##);
        assert_eq!(j("a: [it 'n, 'x # y', {\"k\":'v # w'}] # c\nb: [Rock 'n roll, # c\n  'x # y', # it's\n  \"z\"\n] # d\n"), r##"{"a":["it 'n","x # y",{"k":"v # w"}],"b":["Rock 'n roll","x # y","z"]}"##);
        assert_eq!(j("a: one\n  'two # c\nb: 'p''\n  q' # c\n"), r#"{"a":"one 'two","b":"p' q"}"#);
        // The line break that ends the file is not a line.
        assert_eq!(j("a: |+\n  x\n"), r#"{"a":"x\n"}"#);
        assert_eq!(j("a: >+\n  x\n\n"), r#"{"a":"x\n\n"}"#);
        assert_eq!(j("a: |+\n  x\n\nb: 1"), r#"{"a":"x\n\n","b":1}"#);
    }

    #[test]
    fn yaml_long_flow_values_are_read_in_one_pass() {
        let n = 60_000;
        let src = format!("{{{}}}\n", (0..n).map(|k| format!("\"k{k}\": 'v, {k}'")).collect::<Vec<_>>().join(", "));
        let start = std::time::Instant::now();
        let J::Obj(m) = parse_yaml_stream(&src).unwrap() else { panic!() };
        assert_eq!((m.len(), &m[n - 1].1), (n, &J::Str(format!("v, {}", n - 1))));
        assert!(start.elapsed().as_secs() < 10);
        assert_eq!(parse_yaml_stream("{a: 1, b: 2, a: 3}").unwrap_err().col, 14);
        assert!(parse_yaml_stream("{a: 'x}").is_err());
    }

    #[test]
    fn markup_minify_keeps_words_apart_and_conditional_ends() {
        let x = |s: &str| markup_minify(s, false).unwrap();
        assert_eq!(x("<p>Fish <!-- c -->and chips</p>"), "<p>Fish <!-- c -->and chips</p>");
        assert_eq!(x("<m>Hello <![CDATA[<b>]]> you</m>"), "<m>Hello <![CDATA[<b>]]> you</m>");
        assert_eq!(x("<a>\n  <!-- c -->\n</a>"), "<a></a>");
        let s = "<!--[if !mso]><!--><p>a</p><!--<![endif]--><p>b</p>";
        assert_eq!(markup_minify(s, true).unwrap(), s);
        assert_eq!(markup_minify("<p>a</p><!-- c --><p>b</p>", true).unwrap(), "<p>a</p><p>b</p>");
    }

    #[test]
    fn sql_placeholders_and_names_are_not_changed() {
        use Dialect::{MySql, Postgres, SqlServer};
        let o = |d| SqlOpts { dialect: d, case: KwCase::Upper, indent: Indent::Two, one_col: false };
        let f = |s: &str, d| {
            let out = format_sql(s, &o(d)).unwrap();
            assert_eq!(format_sql(&out, &o(d)).unwrap(), out, "{s}");
            out
        };
        let m = |s: &str, d| sql_minify(s, &o(d)).unwrap();
        for d in [MySql, Postgres, SqlServer] {
            // MyBatis, Python and dbt.
            assert_eq!(f("select a from t_${env} where id=#{id} and b = #{b, jdbcType=INT} and c={c} and d in ({})", d), "SELECT a\nFROM t_${env}\nWHERE id = #{id}\n  AND b = #{b, jdbcType=INT}\n  AND c = {c}\n  AND d IN ({})\n");
            assert_eq!(f("select a from {{ ref('x  y') }} where {% if a %} b = 1 {% endif %}", d), "SELECT a\nFROM {{ ref('x  y') }}\nWHERE {% if a %} b = 1 {% endif %}\n");
            // JPA.
            assert_eq!(f("select a from t where b = ?1 and c=?2", d), "SELECT a\nFROM t\nWHERE b = ?1\n  AND c = ?2\n");
        }
        assert_eq!(m("select ?? from ?? where a = ?", MySql), "SELECT ?? FROM ?? WHERE a = ?\n");
        assert_eq!(f("select a ??| b, c @?? d, e = ?", Postgres), "SELECT a ??| b, c @?? d, e = ?\n");
        // "ê" as e and a combining mark.
        assert_eq!(f("select te\u{302}n from t", Postgres), "SELECT te\u{302}n\nFROM t\n");
        // Names that are keywords elsewhere keep their case, and a table its space before "(".
        assert_eq!(f("select offset, id next from t", MySql), "SELECT offset, id next\nFROM t\n");
        assert_eq!(f("create table count (offset int, end datetime)", MySql), "CREATE TABLE count (\n  offset INT,\n  end DATETIME\n)\n");
        assert_eq!(m("insert into rank (a) values (1)", MySql), "INSERT INTO rank (a) VALUES(1)\n");
        assert_eq!(f("select case when a then b end, c from t limit 5 offset 2", MySql), "SELECT CASE WHEN a THEN b END, c\nFROM t\nLIMIT 5\nOFFSET 2\n");
        assert_eq!(f("retry:\nselect 1", SqlServer), "retry:\nSELECT 1\n");
        // Maybe a comment, maybe 5 + 1: kept.
        assert_eq!(m("select 5 --1\nfrom t -- c", MySql), "SELECT 5 --1\nFROM t\n");
    }

    #[test]
    fn html_templates_and_halves_of_a_page_are_kept() {
        let h = |s: &str| {
            let out = markup_pretty(s, true, Indent::Two).unwrap();
            assert_eq!(markup_pretty(&out, true, Indent::Two).unwrap(), out, "{s}");
            out
        };
        let m = |s: &str| markup_minify(s, true).unwrap();
        assert_eq!(h("<option {% if a == 1 %}selected{% endif %}>x</option>"), "<option {% if a == 1 %}selected{% endif %}>x</option>\n");
        assert_eq!(h("<a href=\"{% url \"home\" %}\" class={{ c | d(\"x\") }}>y</a>"), "<a href=\"{% url \"home\" %}\" class={{ c | d(\"x\") }}>y</a>\n");
        assert_eq!(h("<p <?php if ($a==1) echo 'x  y'; ?>>z</p>"), "<p <?php if ($a==1) echo 'x  y'; ?>>z</p>\n");
        assert_eq!(h("<h{{ n }}>a</h{{ n }}>"), "<h{{ n }}>a</h{{ n }}>\n");
        assert_eq!(h("{% load a %}\n{% load b %}\n<p>{{ a < b }}</p>"), "{% load a %}\n{% load b %}\n<p>{{ a < b }}</p>\n");
        // A tag of Django may not go over two lines.
        let long = format!("{{% if {} %}}", "a and ".repeat(40));
        assert!(h(&format!("<p>x {long} y</p>")).contains(&long));
        // What another file closes or opened.
        assert_eq!(h("<body><div class=\"a\">\n"), "<body>\n  <div class=\"a\">\n");
        assert_eq!(h("</div></body>"), "</div></body>\n");
        assert_eq!(m("<div/>a</div> b"), "<div/>a</div> b");
        assert_eq!(m("<div><!--#include file=\"a\" --><!-- ko if: b --><!-- c --></div>"), "<div><!--#include file=\"a\" --><!-- ko if: b --></div>");
        // The lines of a text in XML are data.
        assert_eq!(markup_minify("<a>\n  <q>\n select 1 -- x\n from t\n</q>\n</a>", false).unwrap(), "<a><q>select 1 -- x\n from t</q></a>");
    }

    #[test]
    fn less_and_escapes_survive() {
        let c = |s: &str| css_pretty(s, Indent::Two).unwrap();
        assert_eq!(c(".a-@{n}{&:extend(.b all);.m:hover;c:@{d}}"), ".a-@{n} {\n  &:extend(.b all);\n  .m:hover;\n  c: @{d};\n}\n");
        assert_eq!(css_minify(".a-@{n} .b { c : d }").unwrap(), ".a-@{n} .b{c:d}");
        // The ":" of the name is no reason to drop the space after it.
        assert_eq!(css_minify(".sm\\: .b { c : d }").unwrap(), ".sm\\: .b{c:d}");
    }

    #[test]
    fn yaml_numbers_spaces_and_odd_chars_read_the_same_elsewhere() {
        let y = |s: &str| to_yaml(&parse_json(s).unwrap());
        // YAML 1.1 takes 1e3 for text.
        assert_eq!(y(r#"{"a":1e3,"b":-1.5E-7,"c":2.5e+3,"d":10}"#), "a: 1.0e+3\nb: -1.5e-7\nc: 2.5e+3\nd: 10\n");
        assert_eq!(y("{\"a\":\"x\u{2028}y\",\"b\":\"\u{85}\"}"), "a: \"x\\u2028y\"\nb: \"\\u0085\"\n");
        let j = |s: &str| to_json_min(&parse_yaml_stream(s).unwrap()).trim_end().to_string();
        assert_eq!(j("a: |\n  x\n     \n  y\n"), r#"{"a":"x\n   \ny\n"}"#);
        // Without a space "a:1" is a key; a ":" before a bracket still ends one.
        assert_eq!(j("[{a:1}, {b:[2]}, {\"c\":3}, {d: 4}]"), r#"[{"a:1":null},{"b":[2]},{"c":3},{"d":4}]"#);
    }
}
