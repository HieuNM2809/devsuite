//! Syntax colors for the Code editor: one fast hand-written lexer, configured per language.
//! It runs on every edit of the whole file, so it is a single pass over the bytes with no regex
//! and no allocation per token (a few ms for 10k lines). Colors follow VS Code's Dark+ / Light+.

use eframe::egui::{text::LayoutJob, text::LayoutSection, Color32, FontId, TextFormat};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    Plain,
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Go,
    Java,
    Kotlin,
    C,
    Cpp,
    CSharp,
    Php,
    Ruby,
    Lua,
    Shell,
    PowerShell,
    Batch,
    Sql,
    Json,
    Yaml,
    Toml,
    Ini,
    Css,
    Html,
    Xml,
    Markdown,
    Dockerfile,
    Mermaid,
}

impl Lang {
    pub const ALL: [Lang; 28] = [
        Lang::Plain, Lang::Rust, Lang::JavaScript, Lang::TypeScript, Lang::Python, Lang::Go, Lang::Java, Lang::Kotlin, Lang::C, Lang::Cpp, Lang::CSharp, Lang::Php, Lang::Ruby, Lang::Lua,
        Lang::Shell, Lang::PowerShell, Lang::Batch, Lang::Sql, Lang::Json, Lang::Yaml, Lang::Toml, Lang::Ini, Lang::Css, Lang::Html, Lang::Xml, Lang::Markdown, Lang::Dockerfile, Lang::Mermaid,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "Plain Text",
            Lang::Rust => "Rust",
            Lang::JavaScript => "JavaScript",
            Lang::TypeScript => "TypeScript",
            Lang::Python => "Python",
            Lang::Go => "Go",
            Lang::Java => "Java",
            Lang::Kotlin => "Kotlin",
            Lang::C => "C",
            Lang::Cpp => "C++",
            Lang::CSharp => "C#",
            Lang::Php => "PHP",
            Lang::Ruby => "Ruby",
            Lang::Lua => "Lua",
            Lang::Shell => "Shell",
            Lang::PowerShell => "PowerShell",
            Lang::Batch => "Batch",
            Lang::Sql => "SQL",
            Lang::Json => "JSON",
            Lang::Yaml => "YAML",
            Lang::Toml => "TOML",
            Lang::Ini => "INI",
            Lang::Css => "CSS",
            Lang::Html => "HTML",
            Lang::Xml => "XML",
            Lang::Markdown => "Markdown",
            Lang::Dockerfile => "Dockerfile",
            Lang::Mermaid => "Mermaid",
        }
    }

    pub fn from_path(path: &std::path::Path) -> Lang {
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name == "dockerfile" || name.starts_with("dockerfile.") {
            return Lang::Dockerfile;
        }
        if name == "makefile" || name == ".bashrc" || name == ".profile" || name == ".zshrc" {
            return Lang::Shell;
        }
        if name == ".gitignore" || name == ".env" || name.starts_with(".env.") || name == ".editorconfig" || name == ".gitattributes" {
            return Lang::Ini;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "rs" => Lang::Rust,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "ts" | "tsx" | "mts" | "cts" => Lang::TypeScript,
            "py" | "pyw" => Lang::Python,
            "go" => Lang::Go,
            "java" => Lang::Java,
            "kt" | "kts" => Lang::Kotlin,
            "c" | "h" => Lang::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Lang::Cpp,
            "cs" => Lang::CSharp,
            "php" => Lang::Php,
            "rb" => Lang::Ruby,
            "lua" => Lang::Lua,
            "sh" | "bash" | "zsh" => Lang::Shell,
            "ps1" | "psm1" | "psd1" => Lang::PowerShell,
            "bat" | "cmd" => Lang::Batch,
            "sql" => Lang::Sql,
            "json" | "jsonc" | "json5" | "code-workspace" => Lang::Json,
            "yml" | "yaml" => Lang::Yaml,
            "toml" | "lock" if ext == "toml" || name == "cargo.lock" => Lang::Toml,
            "ini" | "cfg" | "conf" | "properties" | "env" => Lang::Ini,
            "css" | "scss" | "less" => Lang::Css,
            "html" | "htm" | "vue" | "svelte" => Lang::Html,
            "xml" | "svg" | "xaml" | "csproj" | "props" | "targets" | "plist" => Lang::Xml,
            "md" | "markdown" => Lang::Markdown,
            "mmd" | "mermaid" => Lang::Mermaid,
            _ => Lang::Plain,
        }
    }

    /// The token that starts a line comment, for "Toggle line comment".
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::JavaScript | Lang::TypeScript | Lang::Go | Lang::Java | Lang::Kotlin | Lang::C | Lang::Cpp | Lang::CSharp | Lang::Php | Lang::Json => Some("//"),
            Lang::Python | Lang::Ruby | Lang::Shell | Lang::PowerShell | Lang::Yaml | Lang::Toml | Lang::Ini | Lang::Dockerfile => Some("#"),
            Lang::Lua | Lang::Sql => Some("--"),
            Lang::Batch => Some("REM "),
            Lang::Mermaid => Some("%%"),
            _ => None,
        }
    }
}

pub struct Colors {
    plain: Color32,
    kw: Color32,
    ctl: Color32,
    string: Color32,
    comment: Color32,
    number: Color32,
    typ: Color32,
    func: Color32,
    key: Color32,
    tag: Color32,
    attr: Color32,
    punct: Color32,
}

impl Colors {
    pub fn new(dark: bool, fg: Color32) -> Self {
        let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        if dark {
            Colors { plain: fg, kw: h(0x569cd6), ctl: h(0xc586c0), string: h(0xce9178), comment: h(0x6a9955), number: h(0xb5cea8), typ: h(0x4ec9b0), func: h(0xdcdcaa), key: h(0x9cdcfe), tag: h(0x569cd6), attr: h(0x9cdcfe), punct: h(0xa8acb3) }
        } else {
            Colors { plain: fg, kw: h(0x0000ff), ctl: h(0xaf00db), string: h(0xa31515), comment: h(0x008000), number: h(0x098658), typ: h(0x267f99), func: h(0x795e26), key: h(0x0451a5), tag: h(0x800000), attr: h(0xe50000), punct: h(0x57606a) }
        }
    }
}

const CONTROL: &[&str] = &[
    "if", "else", "elif", "elsif", "for", "foreach", "while", "do", "loop", "return", "break", "continue", "match", "switch", "case", "default", "try", "catch", "except", "finally", "throw", "throws", "raise",
    "yield", "await", "import", "from", "export", "use", "goto", "when", "then", "fi", "done", "esac", "end", "unless", "until", "in", "with", "pass", "select",
];

struct Spec {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [u8],
    kw: &'static [&'static str],
    /// Keywords match regardless of case (SQL, Batch, PowerShell).
    ci: bool,
    /// `$name` is a variable (shells, PHP, PowerShell).
    dollar_vars: bool,
    /// Strings may span lines.
    multiline_strings: bool,
    /// Capitalized words are types.
    types: bool,
}

const C_KW: &[&str] = &["auto", "char", "const", "double", "enum", "extern", "float", "inline", "int", "long", "register", "short", "signed", "sizeof", "static", "struct", "typedef", "union", "unsigned", "void", "volatile", "bool", "true", "false", "NULL", "nullptr", "class", "namespace", "template", "typename", "public", "private", "protected", "virtual", "override", "new", "delete", "this", "operator", "using", "constexpr", "auto", "include", "define", "ifdef", "ifndef", "endif", "pragma"];

fn spec(lang: Lang) -> Spec {
    const SLASH: &[&str] = &["//"];
    const HASH: &[&str] = &["#"];
    const CBLOCK: Option<(&str, &str)> = Some(("/*", "*/"));
    let base = Spec { line: SLASH, block: CBLOCK, quotes: b"\"'", kw: &[], ci: false, dollar_vars: false, multiline_strings: false, types: true };
    match lang {
        Lang::Rust => Spec {
            kw: &["as", "async", "const", "crate", "dyn", "enum", "extern", "false", "fn", "impl", "let", "mod", "move", "mut", "pub", "ref", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "where", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "bool", "char", "str"],
            quotes: b"\"",
            multiline_strings: true,
            ..base
        },
        Lang::JavaScript | Lang::TypeScript => Spec {
            kw: &["var", "let", "const", "function", "class", "extends", "new", "this", "super", "typeof", "instanceof", "delete", "void", "async", "of", "true", "false", "null", "undefined", "static", "get", "set", "interface", "type", "enum", "implements", "public", "private", "protected", "readonly", "declare", "namespace", "abstract", "as", "keyof", "any", "string", "number", "boolean", "never", "unknown"],
            quotes: b"\"'`",
            ..base
        },
        Lang::Python => Spec {
            line: HASH,
            block: None,
            kw: &["and", "as", "assert", "async", "class", "def", "del", "global", "is", "lambda", "nonlocal", "not", "or", "None", "True", "False", "self", "print"],
            ..base
        },
        Lang::Go => Spec { kw: &["chan", "const", "defer", "func", "go", "interface", "map", "package", "range", "struct", "type", "var", "nil", "true", "false", "string", "int", "int64", "int32", "uint", "byte", "rune", "bool", "error", "float64", "any", "fallthrough"], quotes: b"\"'`", ..base },
        Lang::Java | Lang::Kotlin | Lang::CSharp => Spec {
            kw: &["abstract", "boolean", "byte", "char", "class", "const", "double", "enum", "extends", "final", "float", "implements", "instanceof", "int", "interface", "long", "native", "new", "package", "private", "protected", "public", "short", "static", "super", "synchronized", "this", "transient", "void", "volatile", "true", "false", "null", "var", "val", "fun", "object", "data", "override", "open", "namespace", "using", "string", "bool", "decimal", "async", "readonly", "virtual", "sealed", "internal", "is", "as", "get", "set", "out", "ref", "params", "base", "record", "struct", "lateinit", "companion", "suspend"],
            ..base
        },
        Lang::C | Lang::Cpp => Spec { kw: C_KW, ..base },
        Lang::Php => Spec { line: &["//", "#"], kw: &["abstract", "array", "as", "class", "clone", "const", "declare", "echo", "extends", "final", "function", "global", "implements", "include", "include_once", "instanceof", "interface", "isset", "list", "namespace", "new", "null", "print", "private", "protected", "public", "require", "require_once", "static", "trait", "true", "false", "unset", "var", "fn", "self", "parent", "php"], dollar_vars: true, ..base },
        Lang::Ruby => Spec { line: HASH, block: None, kw: &["alias", "and", "begin", "class", "def", "defined?", "module", "next", "nil", "not", "or", "redo", "rescue", "retry", "self", "super", "true", "false", "undef", "ensure", "require", "attr_accessor", "puts"], ..base },
        Lang::Lua => Spec { line: &["--"], block: Some(("--[[", "]]")), kw: &["and", "function", "local", "nil", "not", "or", "repeat", "true", "false", "self", "require"], types: false, ..base },
        Lang::Shell | Lang::Dockerfile => Spec {
            line: HASH,
            block: None,
            kw: &["function", "local", "export", "readonly", "declare", "echo", "cd", "set", "unset", "source", "alias", "exit", "true", "false", "FROM", "RUN", "CMD", "COPY", "ADD", "ENV", "ARG", "WORKDIR", "EXPOSE", "ENTRYPOINT", "VOLUME", "USER", "LABEL", "AS"],
            dollar_vars: true,
            multiline_strings: true,
            types: false,
            ..base
        },
        Lang::PowerShell => Spec {
            line: HASH,
            block: Some(("<#", "#>")),
            kw: &["function", "param", "begin", "process", "class", "enum", "filter", "trap", "exit", "$true", "$false", "$null", "-eq", "-ne", "-gt", "-lt", "-ge", "-le", "-and", "-or", "-not", "-like", "-match"],
            ci: true,
            dollar_vars: true,
            multiline_strings: true,
            types: false,
            ..base
        },
        Lang::Batch => Spec { line: &["::", "rem ", "REM "], block: None, quotes: b"\"", kw: &["echo", "set", "call", "exit", "setlocal", "endlocal", "not", "exist", "defined", "errorlevel", "off", "on", "shift", "pause", "title", "cd", "start"], ci: true, types: false, ..base },
        Lang::Sql => Spec {
            line: &["--", "#"],
            kw: &["select", "insert", "update", "delete", "into", "values", "where", "and", "or", "not", "null", "is", "as", "on", "join", "left", "right", "inner", "outer", "full", "cross", "group", "by", "order", "having", "limit", "offset", "create", "table", "alter", "drop", "index", "view", "primary", "key", "foreign", "references", "unique", "default", "set", "distinct", "union", "all", "exists", "between", "like", "asc", "desc", "count", "sum", "avg", "min", "max", "int", "integer", "varchar", "text", "bigint", "decimal", "datetime", "timestamp", "date", "boolean", "true", "false", "begin", "commit", "rollback", "database", "use", "show", "with", "returning", "auto_increment", "engine", "if"],
            ci: true,
            types: false,
            ..base
        },
        Lang::Mermaid => Spec { line: &["%%"], block: None, quotes: b"\"", kw: &["flowchart", "graph", "sequenceDiagram", "classDiagram", "stateDiagram-v2", "stateDiagram", "erDiagram", "gantt", "pie", "mindmap", "gitGraph", "timeline", "journey", "subgraph", "participant", "actor", "autonumber", "class", "section", "title", "dateFormat", "alt", "opt", "note", "commit", "branch", "checkout", "merge", "LR", "TB", "TD", "RL", "BT"], types: false, ..base },
        _ => Spec { line: &[], block: None, quotes: b"", types: false, ..base },
    }
}

/// Files bigger than this are shown without colors (the editor stays responsive).
pub const MAX_HIGHLIGHT: usize = 2 * 1024 * 1024;

struct Out<'a> {
    sections: Vec<LayoutSection>,
    font: &'a FontId,
    run: (usize, Color32),
}

impl Out<'_> {
    fn push(&mut self, start: usize, end: usize, color: Color32) {
        if start >= end {
            return;
        }
        if color != self.run.1 {
            self.flush(start);
            self.run = (start, color);
        }
    }
    fn flush(&mut self, at: usize) {
        if at > self.run.0 {
            self.sections.push(LayoutSection { leading_space: 0.0, wrap_indent: 0.0, byte_range: self.run.0.into()..at.into(), format: TextFormat { font_id: self.font.clone(), color: self.run.1, ..Default::default() } });
        }
        self.run.0 = at;
    }
}

fn ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// Builds the colored layout for `text` (no wrapping; the caller sets `wrap`).
pub fn job(text: &str, lang: Lang, c: &Colors, font: &FontId) -> LayoutJob {
    let mut out = Out { sections: Vec::with_capacity(text.len() / 6 + 1), font, run: (0, c.plain) };
    if text.len() <= MAX_HIGHLIGHT {
        match lang {
            Lang::Plain => {}
            Lang::Json => data(text, c, &mut out, b'/'),
            Lang::Yaml | Lang::Toml | Lang::Ini => data(text, c, &mut out, b'#'),
            Lang::Html | Lang::Xml => markup(text, c, &mut out),
            Lang::Markdown => markdown(text, c, &mut out),
            Lang::Css => css(text, c, &mut out),
            _ => code(text, &spec(lang), c, &mut out),
        }
    }
    out.push(text.len(), text.len(), c.plain);
    out.flush(text.len());
    let mut job = LayoutJob { text: text.to_string(), sections: out.sections, ..Default::default() };
    if job.sections.is_empty() {
        job.sections.push(LayoutSection { leading_space: 0.0, wrap_indent: 0.0, byte_range: 0.into()..0.into(), format: TextFormat { font_id: font.clone(), color: c.plain, ..Default::default() } });
    }
    job
}

fn code(t: &str, s: &Spec, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        let ch = b[i];
        // Block comment.
        if let Some((open, close)) = s.block {
            if b[i..].starts_with(open.as_bytes()) {
                let end = t[i + open.len()..].find(close).map(|k| i + open.len() + k + close.len()).unwrap_or(n);
                o.push(i, end, c.comment);
                i = end;
                continue;
            }
        }
        // Line comment (not inside a word, so `a#b` in shells stays plain).
        if s.line.iter().any(|l| b[i..].starts_with(l.as_bytes())) && (i == 0 || !ident_byte(b[i - 1]) || ch == b'/') {
            let end = t[i..].find('\n').map(|k| i + k).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if s.quotes.contains(&ch) {
            // Python triple quotes.
            let triple = (ch == b'"' || ch == b'\'') && b[i..].starts_with(&[ch, ch, ch]);
            let mut j = i + if triple { 3 } else { 1 };
            loop {
                if j >= n {
                    break;
                }
                let x = b[j];
                if x == b'\\' {
                    j += 2;
                    continue;
                }
                if triple {
                    if b[j..].starts_with(&[ch, ch, ch]) {
                        j += 3;
                        break;
                    }
                } else if x == ch {
                    j += 1;
                    break;
                } else if x == b'\n' && !s.multiline_strings && ch != b'`' {
                    break;
                }
                j += 1;
            }
            let j = j.min(n);
            o.push(i, j, c.string);
            i = j;
            continue;
        }
        // Rust char literals ('a', '\n'); a lone ' is a lifetime.
        if ch == b'\'' && !s.quotes.contains(&b'\'') {
            if i + 2 < n && b[i + 1] != b'\\' && b[i + 2] == b'\'' {
                o.push(i, i + 3, c.string);
                i += 3;
                continue;
            }
            if i + 1 < n && b[i + 1] == b'\\' {
                let end = t[i + 2..].find('\'').map(|k| i + 2 + k + 1).filter(|&e| e - i <= 12).unwrap_or(i + 1);
                o.push(i, end, c.string);
                i = end;
                continue;
            }
            let mut j = i + 1;
            while j < n && ident_byte(b[j]) {
                j += 1;
            }
            o.push(i, j, c.kw);
            i = j;
            continue;
        }
        if ch.is_ascii_digit() && (i == 0 || !ident_byte(b[i - 1])) {
            let mut j = i + 1;
            while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') {
                if b[j] == b'.' && !(j + 1 < n && b[j + 1].is_ascii_digit()) {
                    break;
                }
                j += 1;
            }
            o.push(i, j, c.number);
            i = j;
            continue;
        }
        if s.dollar_vars && ch == b'$' {
            let mut j = i + 1;
            if j < n && b[j] == b'{' {
                j = t[j..].find('}').map(|k| j + k + 1).unwrap_or(j + 1);
            } else {
                while j < n && (ident_byte(b[j]) || b[j] == b':') {
                    j += 1;
                }
            }
            let word = &t[i..j];
            let color = if s.ci && s.kw.iter().any(|k| k.eq_ignore_ascii_case(word)) { c.kw } else { c.key };
            o.push(i, j, color);
            i = j.max(i + 1);
            continue;
        }
        if s.ci && ch == b'-' && i + 1 < n && b[i + 1].is_ascii_alphabetic() && (i == 0 || b[i - 1] == b' ') {
            let mut j = i + 1;
            while j < n && ident_byte(b[j]) {
                j += 1;
            }
            let word = &t[i..j];
            o.push(i, j, if s.kw.iter().any(|k| k.eq_ignore_ascii_case(word)) { c.kw } else { c.attr });
            i = j;
            continue;
        }
        if ident_byte(ch) || (ch == b'@' && i + 1 < n && b[i + 1].is_ascii_alphabetic()) {
            let mut j = i + 1;
            while j < n && (ident_byte(b[j]) || (s.ci && b[j] == b'-' && j + 1 < n && b[j + 1].is_ascii_alphabetic())) {
                j += 1;
            }
            let word = &t[i..j];
            let is = |list: &[&str]| if s.ci { list.iter().any(|k| k.eq_ignore_ascii_case(word)) } else { list.contains(&word) };
            let color = if ch == b'@' {
                c.func
            } else if is(s.kw) {
                c.kw
            } else if is(CONTROL) && !s.kw.is_empty() {
                c.ctl
            } else {
                let mut k = j;
                while k < n && b[k] == b' ' {
                    k += 1;
                }
                if k < n && (b[k] == b'(' || (b[k] == b'!' && k + 1 < n && (b[k + 1] == b'(' || b[k + 1] == b'['))) {
                    c.func
                } else if s.types && word.as_bytes()[0].is_ascii_uppercase() {
                    c.typ
                } else {
                    c.plain
                }
            };
            o.push(i, j, color);
            i = j;
            continue;
        }
        // Rust/C attributes and preprocessor lines.
        if ch == b'#' && s.line == ["//"] && (b.get(i + 1) == Some(&b'[') || b.get(i + 1) == Some(&b'!') || b.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic())) {
            let end = if b.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic()) { t[i..].find('\n').map(|k| i + k).unwrap_or(n) } else { t[i..].find(']').map(|k| i + k + 1).unwrap_or(n) };
            o.push(i, end, c.typ);
            i = end;
            continue;
        }
        let w = utf8_len(ch);
        o.push(i, (i + w).min(n), if ch.is_ascii_punctuation() { c.punct } else { c.plain });
        i += w;
    }
}

fn utf8_len(b: u8) -> usize {
    match b {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

/// JSON / YAML / TOML / INI: keys, strings, numbers, true/false/null, comments, [sections].
fn data(t: &str, c: &Colors, o: &mut Out, comment: u8) {
    let b = t.as_bytes();
    let n = b.len();
    let mut line_start = true;
    let mut i = 0;
    while i < n {
        let ch = b[i];
        if ch == b'\n' {
            line_start = true;
            o.push(i, i + 1, c.plain);
            i += 1;
            continue;
        }
        if ch == b' ' || ch == b'\t' || ch == b'\r' {
            o.push(i, i + 1, c.plain);
            i += 1;
            continue;
        }
        let at_line_start = std::mem::replace(&mut line_start, false);
        if (comment == b'#' && (ch == b'#' || (ch == b';' && at_line_start))) || (comment == b'/' && b[i..].starts_with(b"//")) {
            let end = t[i..].find('\n').map(|k| i + k).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if ch == b'[' && at_line_start && comment == b'#' {
            let end = t[i..].find('\n').map(|k| i + k).unwrap_or(n);
            let close = t[i..end].rfind(']').map(|k| i + k + 1).unwrap_or(end);
            o.push(i, close, c.tag);
            i = close;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            let mut j = i + 1;
            while j < n && b[j] != ch && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let j = (j + 1).min(n);
            let mut k = j;
            while k < n && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            let is_key = k < n && (b[k] == b':' || (b[k] == b'=' && comment == b'#'));
            o.push(i, j, if is_key { c.key } else { c.string });
            i = j;
            continue;
        }
        if ch == b'-' && at_line_start {
            o.push(i, i + 1, c.punct);
            i += 1;
            line_start = true;
            continue;
        }
        // Bare word: a key when followed by ':' (YAML) or '=' (TOML/INI) on a line start.
        let mut j = i;
        while j < n && !b" \t\r\n,:=[]{}\"'".contains(&b[j]) {
            j += 1;
        }
        if j == i {
            o.push(i, i + 1, c.punct);
            i += 1;
            continue;
        }
        let word = &t[i..j];
        let mut k = j;
        while k < n && (b[k] == b' ' || b[k] == b'\t') {
            k += 1;
        }
        let color = if at_line_start && comment == b'#' && k < n && (b[k] == b'=' || (b[k] == b':' && (k + 1 >= n || b" \r\n".contains(&b[k + 1])))) {
            c.key
        } else if matches!(word, "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~") {
            c.kw
        } else if word.as_bytes()[0].is_ascii_digit() || (word.len() > 1 && word.as_bytes()[0] == b'-' && word.as_bytes()[1].is_ascii_digit()) {
            c.number
        } else if comment == b'#' {
            c.string
        } else {
            c.plain
        };
        o.push(i, j, color);
        i = j;
    }
}

fn markup(t: &str, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = 0;
    while i < n {
        if b[i..].starts_with(b"<!--") {
            let end = t[i..].find("-->").map(|k| i + k + 3).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if b[i] == b'<' {
            o.push(i, i + 1, c.punct);
            let mut j = i + 1;
            if j < n && (b[j] == b'/' || b[j] == b'!' || b[j] == b'?') {
                j += 1;
            }
            let ns = j;
            while j < n && (ident_byte(b[j]) || b[j] == b'-' || b[j] == b':' || b[j] == b'.') {
                j += 1;
            }
            o.push(i + 1, ns, c.punct);
            o.push(ns, j, c.tag);
            // Attributes until '>'.
            while j < n && b[j] != b'>' {
                let x = b[j];
                if x == b'"' || x == b'\'' {
                    let e = t[j + 1..].find(x as char).map(|k| j + 1 + k + 1).unwrap_or(n);
                    o.push(j, e, c.string);
                    j = e;
                } else if ident_byte(x) || x == b'-' || x == b':' || x == b'@' {
                    let s = j;
                    while j < n && (ident_byte(b[j]) || b[j] == b'-' || b[j] == b':' || b[j] == b'@' || b[j] == b'.') {
                        j += 1;
                    }
                    o.push(s, j, c.attr);
                } else {
                    let w = utf8_len(x);
                    o.push(j, (j + w).min(n), c.punct);
                    j += w;
                }
            }
            let e = (j + 1).min(n);
            o.push(j, e, c.punct);
            i = e;
            continue;
        }
        if b[i] == b'&' {
            let end = t[i..].find(';').map(|k| i + k + 1).filter(|&e| e - i <= 10).unwrap_or(i + 1);
            o.push(i, end, c.kw);
            i = end;
            continue;
        }
        let w = utf8_len(b[i]);
        o.push(i, (i + w).min(n), c.plain);
        i += w;
    }
}

fn markdown(t: &str, c: &Colors, o: &mut Out) {
    let mut pos = 0;
    let mut fence = false;
    for line in t.split_inclusive('\n') {
        let start = pos;
        pos += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = !fence;
            o.push(start, pos, c.string);
            continue;
        }
        if fence {
            o.push(start, pos, c.string);
            continue;
        }
        if trimmed.starts_with('#') {
            o.push(start, pos, c.kw);
            continue;
        }
        if trimmed.starts_with('>') {
            o.push(start, pos, c.comment);
            continue;
        }
        let b = line.as_bytes();
        let mut i = 0;
        let indent = line.len() - trimmed.len();
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
            o.push(start, start + indent + 1, c.ctl);
            i = indent + 1;
        } else {
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && trimmed.as_bytes().get(digits) == Some(&b'.') {
                o.push(start, start + indent + digits + 1, c.ctl);
                i = indent + digits + 1;
            }
        }
        while i < b.len() {
            if b[i] == b'`' {
                let end = line[i + 1..].find('`').map(|k| i + 1 + k + 1).unwrap_or(b.len());
                o.push(start + i, start + end, c.string);
                i = end;
                continue;
            }
            if b[i] == b'[' {
                if let Some(close) = line[i..].find("](") {
                    let close = i + close;
                    if let Some(end) = line[close..].find(')') {
                        let end = close + end + 1;
                        o.push(start + i, start + close + 1, c.key);
                        o.push(start + close + 1, start + end, c.func);
                        i = end;
                        continue;
                    }
                }
            }
            if b[i..].starts_with(b"**") || b[i..].starts_with(b"__") {
                let m = &line[i..i + 2];
                if let Some(end) = line[i + 2..].find(m) {
                    let end = i + 2 + end + 2;
                    o.push(start + i, start + end, c.typ);
                    i = end;
                    continue;
                }
            }
            let w = utf8_len(b[i]);
            o.push(start + i, (start + i + w).min(start + b.len()), c.plain);
            i += w;
        }
    }
}

fn css(t: &str, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    let mut depth = 0i32;
    let mut i = 0;
    while i < n {
        let ch = b[i];
        if b[i..].starts_with(b"/*") {
            let end = t[i + 2..].find("*/").map(|k| i + 2 + k + 2).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if b[i..].starts_with(b"//") {
            let end = t[i..].find('\n').map(|k| i + k).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            let end = t[i + 1..].find(ch as char).map(|k| i + 1 + k + 1).unwrap_or(n);
            o.push(i, end, c.string);
            i = end;
            continue;
        }
        if ch == b'{' || ch == b'}' {
            depth += if ch == b'{' { 1 } else { -1 };
            o.push(i, i + 1, c.punct);
            i += 1;
            continue;
        }
        if ch == b'@' {
            let mut j = i + 1;
            while j < n && (ident_byte(b[j]) || b[j] == b'-') {
                j += 1;
            }
            o.push(i, j, c.ctl);
            i = j;
            continue;
        }
        if depth > 0 && (ch.is_ascii_digit() || (ch == b'#' && i + 1 < n && b[i + 1].is_ascii_hexdigit())) {
            let mut j = i + 1;
            while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'%') {
                j += 1;
            }
            o.push(i, j, c.number);
            i = j;
            continue;
        }
        if ident_byte(ch) || ch == b'-' || ch == b'.' || ch == b'#' || ch == b'$' {
            let mut j = i + 1;
            while j < n && (ident_byte(b[j]) || b[j] == b'-') {
                j += 1;
            }
            let mut k = j;
            while k < n && b[k] == b' ' {
                k += 1;
            }
            let color = if depth > 0 && k < n && b[k] == b':' {
                c.key
            } else if depth > 0 {
                if k < n && b[k] == b'(' { c.func } else { c.string }
            } else {
                c.tag
            };
            o.push(i, j, color);
            i = j;
            continue;
        }
        let w = utf8_len(ch);
        o.push(i, (i + w).min(n), c.punct);
        i += w;
    }
}

/// A cached highlighted layout: rebuilt only when the text, theme or font changes.
#[derive(Default)]
pub struct Cache {
    key: u64,
    job: Option<LayoutJob>,
}

impl Cache {
    pub fn get(&mut self, text: &str, lang: Lang, dark: bool, fg: Color32, font: &FontId) -> LayoutJob {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        (lang as u8, dark, fg.to_array(), font.size.to_bits()).hash(&mut h);
        let key = h.finish();
        if self.key != key || self.job.is_none() {
            self.job = Some(job(text, lang, &Colors::new(dark, fg), font));
            self.key = key;
        }
        self.job.clone().unwrap()
    }
}
