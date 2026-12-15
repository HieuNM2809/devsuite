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
    Makefile,
    Diff,
    /// .gitignore-style pattern lists (.dockerignore, .gitattributes, CODEOWNERS…).
    Ignore,
    GraphQl,
    Proto,
    /// nginx and Apache config files.
    Nginx,
    /// Terraform / HCL.
    Hcl,
    Swift,
    Dart,
    Scala,
    R,
    Vue,
    Svelte,
    Csv,
    Tsv,
}

impl Lang {
    pub const ALL: [Lang; 43] = [
        Lang::Plain, Lang::Rust, Lang::JavaScript, Lang::TypeScript, Lang::Python, Lang::Go, Lang::Java, Lang::Kotlin, Lang::C, Lang::Cpp, Lang::CSharp, Lang::Php, Lang::Ruby, Lang::Lua,
        Lang::Swift, Lang::Dart, Lang::Scala, Lang::R,
        Lang::Shell, Lang::PowerShell, Lang::Batch, Lang::Sql, Lang::GraphQl, Lang::Proto, Lang::Json, Lang::Yaml, Lang::Toml, Lang::Ini, Lang::Hcl, Lang::Nginx, Lang::Css, Lang::Html, Lang::Vue, Lang::Svelte, Lang::Xml, Lang::Markdown,
        Lang::Dockerfile, Lang::Makefile, Lang::Ignore, Lang::Diff, Lang::Csv, Lang::Tsv, Lang::Mermaid,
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
            Lang::Makefile => "Makefile",
            Lang::Diff => "Diff",
            Lang::Ignore => "Ignore",
            Lang::GraphQl => "GraphQL",
            Lang::Proto => "Protocol Buffers",
            Lang::Nginx => "Nginx / Apache",
            Lang::Hcl => "Terraform / HCL",
            Lang::Swift => "Swift",
            Lang::Dart => "Dart",
            Lang::Scala => "Scala",
            Lang::R => "R",
            Lang::Vue => "Vue",
            Lang::Svelte => "Svelte",
            Lang::Csv => "CSV",
            Lang::Tsv => "TSV",
        }
    }

    pub fn from_path(path: &std::path::Path) -> Lang {
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if name == "dockerfile" || name.starts_with("dockerfile.") || name == "containerfile" || name.starts_with("containerfile.") || name.ends_with(".dockerfile") {
            return Lang::Dockerfile;
        }
        if name == "makefile" || name == "gnumakefile" || name.starts_with("makefile.") {
            return Lang::Makefile;
        }
        if matches!(name.as_str(), ".bashrc" | ".profile" | ".zshrc" | ".bash_profile" | ".bash_aliases" | ".bash_logout" | ".zprofile" | ".zshenv") {
            return Lang::Shell;
        }
        if (name.starts_with('.') && name.ends_with("ignore")) || name == ".gitattributes" || name == "codeowners" {
            return Lang::Ignore;
        }
        if name == ".env" || name.starts_with(".env.") || matches!(name.as_str(), ".editorconfig" | ".gitconfig" | ".gitmodules" | ".npmrc" | ".pylintrc" | ".flake8") {
            return Lang::Ini;
        }
        if name == ".htaccess" || (name.contains("nginx") && (name.ends_with(".conf") || !name.contains('.'))) || name == "httpd.conf" || name == "apache2.conf" {
            return Lang::Nginx;
        }
        if matches!(name.as_str(), "gemfile" | "rakefile" | "vagrantfile" | "podfile" | "fastfile" | "brewfile") {
            return Lang::Ruby;
        }
        match name.as_str() {
            "cargo.lock" | "poetry.lock" | "uv.lock" | "pipfile" => return Lang::Toml,
            "composer.lock" | "flake.lock" | "pipfile.lock" | ".prettierrc" | ".eslintrc" | ".babelrc" => return Lang::Json,
            "yarn.lock" | "pubspec.lock" | ".clang-format" | ".clang-tidy" | ".yamllint" => return Lang::Yaml,
            ".swcrc" | ".jshintrc" | ".jscsrc" | ".stylelintrc" | ".watchmanconfig" => return Lang::Json,
            "jenkinsfile" => return Lang::Java,
            "justfile" | ".justfile" => return Lang::Makefile,
            "cmakelists.txt" | ".envrc" | "pkgbuild" | "apkbuild" => return Lang::Shell,
            "build.bazel" | "workspace.bazel" | "module.bazel" | "tiltfile" | "sconstruct" | "sconscript" => return Lang::Python,
            _ => {}
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        // *.conf under an nginx/Apache folder (sites-enabled/default.conf, conf.d/app.conf).
        if ext == "conf" && path.ancestors().skip(1).take(3).filter_map(|a| a.file_name()).any(|d| matches!(d.to_string_lossy().to_lowercase().as_str(), "nginx" | "apache2" | "httpd" | "sites-available" | "sites-enabled")) {
            return Lang::Nginx;
        }
        match ext.as_str() {
            "mk" | "mak" | "make" => Lang::Makefile,
            "diff" | "patch" | "rej" => Lang::Diff,
            "graphql" | "gql" | "graphqls" => Lang::GraphQl,
            "proto" => Lang::Proto,
            "nginx" => Lang::Nginx,
            "tf" | "tfvars" | "hcl" => Lang::Hcl,
            "swift" => Lang::Swift,
            "dart" => Lang::Dart,
            "scala" | "sc" | "sbt" => Lang::Scala,
            "r" => Lang::R,
            "vue" => Lang::Vue,
            "svelte" => Lang::Svelte,
            "csv" => Lang::Csv,
            "tsv" | "tab" => Lang::Tsv,
            "pyi" | "bzl" | "star" => Lang::Python,
            "fish" | "ksh" => Lang::Shell,
            // Close relatives colored with a sibling's rules (no lexer of their own yet).
            "jl" | "nim" | "gd" | "pyx" | "pxd" => Lang::Python,
            "ex" | "exs" | "cr" | "rake" | "gemspec" | "podspec" | "ru" => Lang::Ruby,
            "pl" | "pm" | "cmake" | "bats" | "zsh-theme" | "ebuild" => Lang::Shell,
            "zig" | "glsl" | "vert" | "frag" | "comp" | "geom" | "hlsl" | "fx" | "cginc" | "metal" | "m" => Lang::C,
            "mm" | "ino" | "cu" | "cuh" | "ipp" | "inl" | "tpp" | "c++" | "h++" => Lang::Cpp,
            "erb" | "ejs" | "hbs" | "handlebars" | "mustache" | "njk" | "jinja" | "jinja2" | "j2" | "twig" | "liquid" | "jsp" | "cshtml" | "razor" | "vbhtml" | "shtml" | "heex" | "leex" => Lang::Html,
            "sass" | "styl" | "pcss" | "postcss" => Lang::Css,
            "webmanifest" | "har" | "geojson" | "topojson" | "ndjson" | "jsonld" | "avsc" | "gltf" => Lang::Json,
            "storyboard" | "xib" | "iml" | "kml" | "gpx" | "rss" | "atom" | "xlf" | "xliff" | "ps1xml" | "manifest" | "pom" | "drawio" | "fxml" | "xul" | "rdf" | "wxs" => Lang::Xml,
            "service" | "socket" | "timer" | "desktop" | "reg" | "inf" | "cnf" | "url" | "prefs" => Lang::Ini,
            "psrc" | "pssc" => Lang::PowerShell,
            "tfstate" | "tfplan" => Lang::Json,
            "nomad" => Lang::Hcl,
            "rmd" | "qmd" => Lang::Markdown,
            "groovy" | "gradle" => Lang::Java,
            "mdx" => Lang::Markdown,
            "jsonl" | "ipynb" => Lang::Json,
            "xsd" | "xsl" | "xslt" | "wsdl" | "resx" | "vcxproj" | "fsproj" | "vbproj" | "nuspec" | "config" => Lang::Xml,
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
            "html" | "htm" | "xhtml" | "astro" => Lang::Html,
            "xml" | "svg" | "xaml" | "csproj" | "props" | "targets" | "plist" => Lang::Xml,
            "md" | "markdown" => Lang::Markdown,
            "mmd" | "mermaid" => Lang::Mermaid,
            _ => Lang::Plain,
        }
    }

    /// The language named by a `#!` first line (`#!/bin/bash`, `#!/usr/bin/env python3`), if any.
    pub fn from_shebang(text: &str) -> Option<Lang> {
        let line = text.strip_prefix("#!")?.lines().next().unwrap_or("");
        let mut words = line.split_whitespace();
        let mut prog = words.next()?.rsplit(['/', '\\']).next().unwrap_or("");
        if prog == "env" {
            // `env -S python3 -u`: skip env's own flags and VAR=x assignments.
            prog = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
        }
        // python3.12 -> python, node18 -> node.
        let base = prog.trim_end_matches(|ch: char| ch.is_ascii_digit() || ch == '.').to_ascii_lowercase();
        Some(match base.as_str() {
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" | "fish" => Lang::Shell,
            "python" | "pypy" => Lang::Python,
            "node" | "nodejs" | "bun" => Lang::JavaScript,
            "deno" | "ts-node" | "tsx" => Lang::TypeScript,
            "ruby" => Lang::Ruby,
            "php" => Lang::Php,
            "lua" | "luajit" => Lang::Lua,
            "pwsh" | "powershell" => Lang::PowerShell,
            "rscript" => Lang::R,
            "make" | "gmake" => Lang::Makefile,
            "swift" => Lang::Swift,
            "dart" => Lang::Dart,
            "scala" => Lang::Scala,
            "perl" => Lang::Shell,
            "elixir" | "crystal" => Lang::Ruby,
            "julia" => Lang::Python,
            "groovy" => Lang::Java,
            "kotlin" => Lang::Kotlin,
            _ => return None,
        })
    }

    /// `from_path`, then the shebang line, then the start of the text for files the name says
    /// nothing about (`LICENSE`, `response`, `notes.txt` holding JSON).
    // For the Code tab's file open (code.rs), which still calls `from_path`.
    #[allow(dead_code)]
    pub fn detect(path: Option<&std::path::Path>, text: &str) -> Lang {
        match path.map(Lang::from_path).unwrap_or(Lang::Plain) {
            Lang::Plain => Lang::from_shebang(text).or_else(|| Lang::from_content(text)).unwrap_or(Lang::Plain),
            l => l,
        }
    }

    /// The language the start of a text plainly shows: `<?xml`, `<?php`, `<!DOCTYPE html>`, a
    /// diff or patch, a JSON object or array, an Emacs `-*- mode: x -*-` first line. Only sure
    /// signs: a wrong guess colors a plain note.
    pub fn from_content(text: &str) -> Option<Lang> {
        let t = text.trim_start_matches('\u{feff}').trim_start();
        let first = t.lines().next().unwrap_or("");
        // `# -*- mode: python -*-`, `-*- coding: utf-8; mode: ruby -*-`.
        if let Some(m) = first.split_once("-*-").and_then(|(_, r)| r.split_once("-*-")).map(|(m, _)| m) {
            let mode = m.split(';').find_map(|kv| kv.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("mode")).map(|(_, v)| v.trim().to_string())).or_else(|| (!m.contains(':')).then(|| m.trim().to_string()));
            if let Some(l) = mode.filter(|v| !v.is_empty()).map(|v| Lang::from_fence(&v.to_ascii_lowercase())).filter(|l| *l != Lang::Plain) {
                return Some(l);
            }
        }
        let head = first.char_indices().nth(16).map_or(first, |(i, _)| &first[..i]).to_ascii_lowercase();
        if head.starts_with("<?xml") {
            return Some(Lang::Xml);
        }
        if head.starts_with("<?php") {
            return Some(Lang::Php);
        }
        if head.starts_with("<!doctype html") || head.starts_with("<html") {
            return Some(Lang::Html);
        }
        // `git diff`, a unified diff, a `git format-patch` mail.
        let second = t.lines().nth(1).unwrap_or("");
        if first.starts_with("diff --git ") || (first.starts_with("--- ") && second.starts_with("+++ ")) || (first.starts_with("From ") && first.ends_with(" Mon Sep 17 00:00:00 2001")) {
            return Some(Lang::Diff);
        }
        // `{"…` / `{}` and `[{`, `["`, `[1`, `[]`, closed by the matching bracket at the end
        // (an INI `[section]` starts with a letter).
        let b = t.as_bytes();
        let next = t.get(1..).map(|r| r.trim_start().bytes().next());
        let last = t.trim_end().bytes().last();
        let json = match (b.first(), next.flatten()) {
            (Some(b'{'), Some(b'"' | b'}')) => last == Some(b'}'),
            (Some(b'['), Some(x)) if matches!(x, b'{' | b'[' | b'"' | b']' | b'-') || x.is_ascii_digit() => last == Some(b']'),
            _ => false,
        };
        json.then_some(Lang::Json)
    }

    /// The language of a Markdown code fence info string (`rust`, `js {1,3}`, `python title="x"`).
    pub fn from_fence(info: &str) -> Lang {
        let w = info.trim().split([' ', '\t', ',', '{']).next().unwrap_or("").to_ascii_lowercase();
        match w.as_str() {
            "" | "text" | "txt" | "plain" | "plaintext" => Lang::Plain,
            "rust" => Lang::Rust,
            "javascript" | "node" => Lang::JavaScript,
            "typescript" => Lang::TypeScript,
            "python" | "python3" | "py3" => Lang::Python,
            "shell" | "console" | "shellsession" | "sh-session" | "terminal" => Lang::Shell,
            "powershell" | "pwsh" | "ps" => Lang::PowerShell,
            "batch" | "bat" | "cmd" | "dosbatch" => Lang::Batch,
            "mysql" | "postgres" | "postgresql" | "psql" | "sqlite" | "plsql" | "tsql" | "pgsql" => Lang::Sql,
            "golang" => Lang::Go,
            "kotlin" => Lang::Kotlin,
            "c++" => Lang::Cpp,
            "csharp" | "c#" => Lang::CSharp,
            "ruby" => Lang::Ruby,
            "sass" => Lang::Css,
            "docker" | "dockerfile" | "containerfile" => Lang::Dockerfile,
            "make" | "makefile" => Lang::Makefile,
            "udiff" => Lang::Diff,
            "gitignore" | "ignore" | "dockerignore" | "gitattributes" => Lang::Ignore,
            "protobuf" | "proto3" => Lang::Proto,
            "apache" | "apacheconf" | "htaccess" | "nginxconf" => Lang::Nginx,
            "terraform" => Lang::Hcl,
            "rscript" => Lang::R,
            "perl" => Lang::Shell,
            "elixir" | "crystal" => Lang::Ruby,
            "julia" | "starlark" | "bazel" | "gdscript" => Lang::Python,
            "objc" | "objective-c" | "objectivec" | "glsl" | "hlsl" | "zig" => Lang::C,
            "objcpp" | "objective-cpp" | "cuda" | "arduino" => Lang::Cpp,
            "jinja" | "jinja2" | "django" | "handlebars" | "erb" | "twig" | "liquid" | "razor" | "blade" => Lang::Html,
            "cmake" => Lang::Shell,
            "groovy" | "gradle" => Lang::Java,
            "markdown" => Lang::Markdown,
            "mermaid" => Lang::Mermaid,
            "yaml" => Lang::Yaml,
            "dotenv" | "env" | "properties" => Lang::Ini,
            // Otherwise the word is usually an extension (rs, ts, yml…) or a file name.
            _ => match Lang::from_path(std::path::Path::new(&format!("x.{w}"))) {
                Lang::Plain => Lang::from_path(std::path::Path::new(&w)),
                l => l,
            },
        }
    }

    /// The token that starts a line comment, for "Toggle line comment".
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::JavaScript | Lang::TypeScript | Lang::Go | Lang::Java | Lang::Kotlin | Lang::C | Lang::Cpp | Lang::CSharp | Lang::Php | Lang::Json | Lang::Proto | Lang::Swift | Lang::Dart | Lang::Scala => Some("//"),
            Lang::Python | Lang::Ruby | Lang::Shell | Lang::PowerShell | Lang::Yaml | Lang::Toml | Lang::Ini | Lang::Dockerfile | Lang::Makefile | Lang::Ignore | Lang::GraphQl | Lang::Nginx | Lang::Hcl | Lang::R => Some("#"),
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
    /// Diff lines.
    add: Color32,
    del: Color32,
    /// `\n`, `\x41`, `\u{1F600}` inside strings.
    esc: Color32,
    /// JS `/re/g` literals.
    regex: Color32,
    /// CSS selectors (`a`, `.class`, `#id`, `:hover`).
    sel: Color32,
    /// CSS property values (`red`, `block`, `#fff`).
    cssval: Color32,
}

impl Colors {
    pub fn new(dark: bool, fg: Color32) -> Self {
        let h = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        if dark {
            Colors { plain: fg, kw: h(0x569cd6), ctl: h(0xc586c0), string: h(0xce9178), comment: h(0x6a9955), number: h(0xb5cea8), typ: h(0x4ec9b0), func: h(0xdcdcaa), key: h(0x9cdcfe), tag: h(0x569cd6), attr: h(0x9cdcfe), punct: h(0xa8acb3), add: h(0x81b88b), del: h(0xf48771), esc: h(0xd7ba7d), regex: h(0xd16969), sel: h(0xd7ba7d), cssval: h(0xce9178) }
        } else {
            Colors { plain: fg, kw: h(0x0000ff), ctl: h(0xaf00db), string: h(0xa31515), comment: h(0x008000), number: h(0x098658), typ: h(0x267f99), func: h(0x795e26), key: h(0x0451a5), tag: h(0x800000), attr: h(0xe50000), punct: h(0x57606a), add: h(0x22863a), del: h(0xcb2431), esc: h(0xee0000), regex: h(0x811f3f), sel: h(0x800000), cssval: h(0x0451a5) }
        }
    }
}

const CONTROL: &[&str] = &[
    "if", "else", "elif", "elsif", "for", "foreach", "while", "do", "loop", "return", "break", "continue", "match", "switch", "case", "default", "try", "catch", "except", "finally", "throw", "throws", "raise",
    "yield", "await", "import", "from", "export", "use", "goto", "when", "then", "fi", "done", "esac", "end", "unless", "until", "in", "with", "pass", "select",
];

#[derive(Clone, Copy, PartialEq)]
enum Hash {
    Off,
    /// `#include`, `#region`, `#if` lines (C, C++, C#, Swift).
    Directive,
    /// `#[derive(…)]` (Rust).
    Attr,
}

struct Spec {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [u8],
    kw: &'static [&'static str],
    /// Keywords match regardless of case (SQL, Batch, PowerShell); such lists are lowercase.
    ci: bool,
    /// `$name` is a variable (shells, PHP, PowerShell).
    dollar_vars: bool,
    /// Strings may span lines.
    multiline_strings: bool,
    /// Capitalized words are types.
    types: bool,
    /// `"""` / `'''` strings (may span lines).
    triple: bool,
    /// Quotes whose strings interpolate `${expr}` (`#{expr}` with `sigil: b'#'`, Ruby).
    interp: &'static [u8],
    sigil: u8,
    /// `$name` inside those strings is a variable too (shells, PHP, Kotlin, Dart).
    interp_names: bool,
    /// Words that start a string when a quote follows them: r"…", f'…', b"…".
    prefixes: &'static [&'static str],
    hash: Hash,
    /// `name =` (or `name:`) marks `name` as a key; 0 = off.
    keys: u8,
    /// `<<EOF` here-documents.
    heredoc: bool,
    /// `-Param` words and `Get-Item` names (PowerShell, Batch).
    dash_words: bool,
    /// `/re/flags` literals (JS, TS).
    regex: bool,
    /// Block comments nest: `/* a /* b */ c */` (Rust, Swift, Kotlin, Scala, Dart).
    nested: bool,
    /// The escape character inside strings (`\`, PowerShell `` ` ``); 0 = none (Batch).
    esc: u8,
    /// Quotes whose strings have no escapes: Go `` `raw` ``, shell `'…'`.
    raw: &'static [u8],
    /// `"""` strings have no escapes (Kotlin, Scala, C# raw literals).
    raw_triple: bool,
    /// String prefixes make raw strings with no escapes or interpolation (Dart `r'…'`).
    raw_prefix: bool,
    /// C# `@"verbatim"`, `$"interpolated {x}"`, `$@"…"`.
    cs_strings: bool,
    /// Swift `"\(expr)"` interpolation and `#"raw"#` strings.
    swift: bool,
    /// Lua `[[long strings]]`, `[==[…]==]` and `--[[long comments]]`.
    lua_long: bool,
    /// PowerShell `@" … "@` here-strings.
    here_strings: bool,
    /// Batch `%VAR%`, `%%i`, `%~dp0`, `!VAR!`, `:label` lines and `@echo`.
    percent_vars: bool,
    /// `'` between digits is a separator: C++14 `1'000'000`.
    digit_quote: bool,
}

#[derive(Clone, Copy, Default)]
struct Str {
    /// Escapes still skip the next character but are not colored (Python `r"\d"`).
    dim_esc: bool,
    /// Python f-string / C# `$"…"`: `{expr}` is code, `{{` is a literal brace.
    fmt: bool,
    /// No escape character.
    raw: bool,
    /// May span lines.
    ml: bool,
    /// No interpolation.
    plain: bool,
}

const C_KW: &[&str] = &["auto", "char", "const", "double", "enum", "extern", "float", "inline", "int", "long", "register", "short", "signed", "sizeof", "static", "struct", "typedef", "union", "unsigned", "void", "volatile", "bool", "true", "false", "NULL", "nullptr", "class", "namespace", "template", "typename", "public", "private", "protected", "virtual", "override", "new", "delete", "this", "operator", "using", "constexpr", "auto", "include", "define", "ifdef", "ifndef", "endif", "pragma"];
const JAVA_KW: &[&str] = &["abstract", "boolean", "byte", "char", "class", "const", "double", "enum", "extends", "final", "float", "implements", "instanceof", "int", "interface", "long", "native", "new", "package", "private", "protected", "public", "short", "static", "super", "synchronized", "this", "transient", "void", "volatile", "true", "false", "null", "var", "val", "fun", "object", "data", "override", "open", "namespace", "using", "string", "bool", "decimal", "async", "readonly", "virtual", "sealed", "internal", "is", "as", "get", "set", "out", "ref", "params", "base", "record", "struct", "lateinit", "companion", "suspend", "def"];
const SHELL_KW: &[&str] = &["function", "local", "export", "readonly", "declare", "echo", "cd", "set", "unset", "source", "alias", "exit", "true", "false", "shift", "trap", "eval", "exec", "printf", "test"];
const DOCKER_KW: &[&str] = &["FROM", "RUN", "CMD", "COPY", "ADD", "ENV", "ARG", "WORKDIR", "EXPOSE", "ENTRYPOINT", "VOLUME", "USER", "LABEL", "AS", "HEALTHCHECK", "SHELL", "ONBUILD", "STOPSIGNAL", "MAINTAINER", "function", "local", "export", "echo", "cd", "set", "true", "false"];
const MAKE_KW: &[&str] = &["include", "-include", "sinclude", "ifeq", "ifneq", "ifdef", "ifndef", "endif", "define", "endef", "export", "unexport", "override", "private", "vpath", "echo", "cd", "true", "false", "shell", "wildcard", "patsubst", "subst", "foreach", "addprefix", "addsuffix", "filter", "filter-out", "notdir", "basename", "dir", "abspath", "realpath", "strip", "sort", "word", "words", "call", "origin", "error", "warning", "info", "eval"];
const SQL_KW: &[&str] = &["select", "from", "insert", "update", "delete", "into", "values", "where", "and", "or", "not", "null", "is", "as", "on", "join", "left", "right", "inner", "outer", "full", "cross", "natural", "lateral", "group", "by", "order", "having", "limit", "offset", "fetch", "top", "create", "table", "alter", "drop", "truncate", "rename", "add", "column", "index", "view", "materialized", "primary", "key", "foreign", "references", "constraint", "check", "unique", "default", "cascade", "set", "distinct", "union", "all", "any", "exists", "between", "like", "ilike", "asc", "desc", "nulls", "count", "sum", "avg", "min", "max", "coalesce", "cast", "over", "partition", "int", "integer", "smallint", "tinyint", "varchar", "nvarchar", "char", "text", "bigint", "decimal", "numeric", "float", "real", "double", "precision", "serial", "uuid", "json", "jsonb", "blob", "bytea", "datetime", "timestamp", "date", "interval", "boolean", "true", "false", "begin", "commit", "rollback", "transaction", "database", "schema", "use", "show", "with", "recursive", "returning", "auto_increment", "identity", "engine", "if", "procedure", "function", "trigger", "declare", "exec", "execute", "merge", "using", "matched", "replace", "grant", "revoke", "explain", "analyze", "conflict", "nothing", "temporary", "returns", "language"];
const SWIFT_KW: &[&str] = &["func", "let", "var", "class", "struct", "enum", "protocol", "extension", "init", "deinit", "self", "Self", "super", "true", "false", "nil", "as", "is", "guard", "throws", "rethrows", "async", "some", "any", "static", "private", "fileprivate", "internal", "public", "open", "final", "override", "mutating", "inout", "typealias", "associatedtype", "subscript", "lazy", "weak", "unowned", "defer", "convenience", "required", "operator", "where", "Int", "Double", "String", "Bool"];
const DART_KW: &[&str] = &["abstract", "as", "assert", "async", "base", "class", "const", "covariant", "deferred", "dynamic", "enum", "extends", "extension", "external", "factory", "false", "final", "Function", "get", "hide", "implements", "interface", "is", "late", "library", "mixin", "new", "null", "on", "operator", "part", "required", "rethrow", "sealed", "set", "show", "static", "super", "sync", "this", "true", "typedef", "var", "void", "int", "double", "num", "bool"];
const SCALA_KW: &[&str] = &["abstract", "case", "class", "def", "extends", "false", "final", "forSome", "implicit", "lazy", "new", "null", "object", "override", "package", "private", "protected", "sealed", "super", "this", "trait", "true", "type", "val", "var", "given", "using", "enum", "export", "extension", "inline", "opaque", "transparent", "derives"];
const R_KW: &[&str] = &["function", "repeat", "next", "TRUE", "FALSE", "NULL", "NA", "NaN", "Inf", "NA_integer_", "NA_real_", "NA_character_", "library", "require", "invisible"];
const GQL_KW: &[&str] = &["query", "mutation", "subscription", "fragment", "on", "type", "interface", "union", "enum", "input", "scalar", "schema", "extend", "directive", "implements", "repeatable", "true", "false", "null"];
const PROTO_KW: &[&str] = &["syntax", "edition", "package", "import", "option", "message", "enum", "service", "rpc", "returns", "stream", "repeated", "optional", "required", "oneof", "map", "reserved", "extensions", "extend", "to", "max", "public", "weak", "true", "false", "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32", "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes"];
const HCL_KW: &[&str] = &["resource", "data", "variable", "output", "locals", "module", "provider", "terraform", "backend", "required_providers", "moved", "import", "check", "true", "false", "null", "var", "local", "each", "count", "self", "path", "string", "number", "bool", "list", "map", "set", "object", "tuple", "any", "dynamic", "content", "lifecycle"];
const NGINX_KW: &[&str] = &["on", "off", "none", "all", "default"];

fn spec(lang: Lang) -> Spec {
    const SLASH: &[&str] = &["//"];
    const HASH: &[&str] = &["#"];
    const CBLOCK: Option<(&str, &str)> = Some(("/*", "*/"));
    let base = Spec { line: SLASH, block: CBLOCK, quotes: b"\"'", kw: &[], ci: false, dollar_vars: false, multiline_strings: false, types: true, triple: false, interp: b"", sigil: b'$', interp_names: false, prefixes: &[], hash: Hash::Off, keys: 0, heredoc: false, dash_words: false, regex: false, nested: false, esc: b'\\', raw: b"", raw_triple: false, raw_prefix: false, cs_strings: false, swift: false, lua_long: false, here_strings: false, percent_vars: false, digit_quote: false };
    match lang {
        Lang::Rust => Spec {
            kw: &["as", "async", "const", "crate", "dyn", "enum", "extern", "false", "fn", "impl", "let", "mod", "move", "mut", "pub", "ref", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "where", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "bool", "char", "str"],
            quotes: b"\"",
            multiline_strings: true,
            prefixes: &["r", "b", "br", "c", "cr"],
            hash: Hash::Attr,
            nested: true,
            ..base
        },
        Lang::JavaScript | Lang::TypeScript => Spec {
            kw: &["var", "let", "const", "function", "class", "extends", "new", "this", "super", "typeof", "instanceof", "delete", "void", "async", "of", "true", "false", "null", "undefined", "static", "get", "set", "interface", "type", "enum", "implements", "public", "private", "protected", "readonly", "declare", "namespace", "abstract", "as", "keyof", "any", "string", "number", "boolean", "never", "unknown"],
            quotes: b"\"'`",
            interp: b"`",
            regex: true,
            ..base
        },
        Lang::Python => Spec {
            line: HASH,
            block: None,
            kw: &["and", "as", "assert", "async", "class", "def", "del", "global", "is", "lambda", "nonlocal", "not", "or", "None", "True", "False", "self", "cls"],
            triple: true,
            prefixes: &["r", "u", "b", "f", "rb", "br", "fr", "rf"],
            ..base
        },
        Lang::Go => Spec { kw: &["chan", "const", "defer", "func", "go", "interface", "map", "package", "range", "struct", "type", "var", "nil", "true", "false", "string", "int", "int64", "int32", "uint", "byte", "rune", "bool", "error", "float64", "any", "fallthrough"], quotes: b"\"'`", raw: b"`", ..base },
        Lang::Java => Spec { kw: JAVA_KW, triple: true, ..base },
        Lang::CSharp => Spec { kw: JAVA_KW, triple: true, raw_triple: true, hash: Hash::Directive, cs_strings: true, ..base },
        Lang::Kotlin => Spec { kw: JAVA_KW, triple: true, raw_triple: true, interp: b"\"", interp_names: true, nested: true, ..base },
        Lang::C | Lang::Cpp => Spec { kw: C_KW, hash: Hash::Directive, digit_quote: true, prefixes: &["L", "u", "U", "u8", "R", "LR", "uR", "UR", "u8R"], ..base },
        Lang::Swift => Spec { kw: SWIFT_KW, quotes: b"\"", triple: true, hash: Hash::Directive, nested: true, swift: true, ..base },
        Lang::Dart => Spec { kw: DART_KW, triple: true, interp: b"\"'", interp_names: true, prefixes: &["r"], raw_prefix: true, nested: true, ..base },
        Lang::Scala => Spec { kw: SCALA_KW, triple: true, raw_triple: true, nested: true, ..base },
        Lang::R => Spec { line: HASH, block: None, kw: R_KW, types: false, ..base },
        Lang::Php => Spec { line: &["//", "#"], kw: &["abstract", "array", "as", "class", "clone", "const", "declare", "echo", "extends", "final", "function", "global", "implements", "include", "include_once", "instanceof", "interface", "isset", "list", "namespace", "new", "null", "print", "private", "protected", "public", "require", "require_once", "static", "trait", "true", "false", "unset", "var", "fn", "self", "parent", "php"], dollar_vars: true, interp: b"\"", interp_names: true, heredoc: true, ..base },
        Lang::Ruby => Spec { line: HASH, block: Some(("=begin", "\n=end")), heredoc: true, kw: &["alias", "and", "begin", "class", "def", "defined?", "module", "next", "nil", "not", "or", "redo", "rescue", "retry", "self", "super", "true", "false", "undef", "ensure", "require", "attr_accessor", "puts"], interp: b"\"`", sigil: b'#', ..base },
        Lang::Lua => Spec { line: &["--"], block: None, lua_long: true, kw: &["and", "function", "local", "nil", "not", "or", "repeat", "true", "false", "self", "require"], types: false, ..base },
        Lang::Shell => Spec { line: HASH, block: None, kw: SHELL_KW, dollar_vars: true, multiline_strings: true, types: false, interp: b"\"", interp_names: true, keys: b'=', heredoc: true, raw: b"'", ..base },
        Lang::Dockerfile => Spec { line: HASH, block: None, kw: DOCKER_KW, dollar_vars: true, multiline_strings: true, types: false, interp: b"\"", interp_names: true, keys: b'=', heredoc: true, raw: b"'", ..base },
        Lang::Makefile => Spec { line: HASH, block: None, kw: MAKE_KW, dollar_vars: true, types: false, ..base },
        Lang::PowerShell => Spec {
            line: HASH,
            block: Some(("<#", "#>")),
            kw: &["function", "param", "begin", "process", "class", "enum", "filter", "trap", "exit", "$true", "$false", "$null", "-eq", "-ne", "-gt", "-lt", "-ge", "-le", "-and", "-or", "-not", "-like", "-match"],
            ci: true,
            dollar_vars: true,
            multiline_strings: true,
            types: false,
            dash_words: true,
            esc: b'`',
            raw: b"'",
            interp: b"\"",
            interp_names: true,
            here_strings: true,
            ..base
        },
        Lang::Batch => Spec { line: &["::", "rem "], block: None, quotes: b"\"", kw: &["echo", "set", "call", "exit", "setlocal", "endlocal", "not", "exist", "defined", "errorlevel", "off", "on", "shift", "pause", "title", "cd", "start"], ci: true, types: false, dash_words: true, esc: 0, percent_vars: true, ..base },
        // `#` is a MySQL comment only before a space: `#temp` is a T-SQL temp table.
        Lang::Sql => Spec { line: &["--", "# ", "#\t"], kw: SQL_KW, ci: true, types: false, ..base },
        Lang::GraphQl => Spec { line: HASH, block: None, quotes: b"\"", kw: GQL_KW, dollar_vars: true, triple: true, keys: b':', ..base },
        Lang::Proto => Spec { kw: PROTO_KW, ..base },
        Lang::Hcl => Spec { line: &["#", "//"], quotes: b"\"", kw: HCL_KW, types: false, interp: b"\"", keys: b'=', heredoc: true, ..base },
        Lang::Nginx => Spec { line: HASH, block: None, kw: NGINX_KW, dollar_vars: true, types: false, ..base },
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
        GROUPS.with(|g| *g.borrow_mut() = Some(Groups { base: text.as_ptr() as usize, len: text.len(), walks: Vec::new() }));
        let _clear = GroupsGuard;
        lex(lang, text, 0, c, &mut out);
    }
    out.push(text.len(), text.len(), c.plain);
    out.flush(text.len());
    // A safety net: a section ending inside a multi-byte character would panic in the layout
    // (the whole app goes down), so ends are moved to the next boundary and emptied ones dropped.
    let mut at = 0;
    out.sections.retain_mut(|s| {
        let mut e = s.byte_range.end.0.max(at);
        while !text.is_char_boundary(e) {
            e += 1;
        }
        s.byte_range = at.into()..e.into();
        let keep = e > at;
        at = e;
        keep
    });
    let mut job = LayoutJob { text: text.to_string(), sections: out.sections, ..Default::default() };
    if job.sections.is_empty() {
        job.sections.push(LayoutSection { leading_space: 0.0, wrap_indent: 0.0, byte_range: 0.into()..0.into(), format: TextFormat { font_id: font.clone(), color: c.plain, ..Default::default() } });
    }
    job
}

/// Colors `t[start..]` as `lang`. Offsets stay absolute, so a region of a bigger text (a fenced
/// block, a `<script>`, a `${}`) is colored in place by passing the text cut at the region's end.
fn lex(lang: Lang, t: &str, start: usize, c: &Colors, o: &mut Out) {
    match lang {
        Lang::Plain => o.push(start, t.len(), c.plain),
        Lang::Json => data(t, start, c, o, Data::Json),
        Lang::Yaml => data(t, start, c, o, Data::Yaml),
        Lang::Toml => data(t, start, c, o, Data::Toml),
        Lang::Ini => data(t, start, c, o, Data::Ini),
        Lang::Html | Lang::Xml | Lang::Vue | Lang::Svelte => markup(t, start, lang, c, o),
        Lang::Markdown => markdown(t, start, c, o),
        Lang::Css => css(t, start, c, o),
        Lang::Diff => diff(t, start, c, o),
        Lang::Ignore => ignore(t, start, c, o),
        Lang::Makefile => makefile(t, start, c, o),
        Lang::Nginx => conf(t, start, c, o),
        Lang::Csv => csv(t, start, None, c, o),
        Lang::Tsv => csv(t, start, Some(b'\t'), c, o),
        _ => code(t, start, &spec(lang), c, o),
    }
}

fn starts_with_ci(h: &[u8], p: &[u8], ci: bool) -> bool {
    h.len() >= p.len() && if ci { h[..p.len()].eq_ignore_ascii_case(p) } else { h.starts_with(p) }
}

/// Only spaces or tabs between the line start and `i`.
fn at_line_start(b: &[u8], i: usize) -> bool {
    b[..i].iter().rev().take_while(|&&x| x != b'\n').all(|&x| x == b' ' || x == b'\t')
}

fn line_end(b: &[u8], i: usize) -> usize {
    b[i..].iter().position(|&x| x == b'\n').map_or(b.len(), |k| i + k)
}

/// End of a number at `i`: `0xFF_u8`, `1_000`, `1.5e-3`, `2.0f64`, `10n`, `.5`; with `dq`, C++ `1'000`.
fn number_end(b: &[u8], i: usize, dq: bool) -> usize {
    let n = b.len();
    let sep = |j: usize| b[j] == b'_' || (dq && b[j] == b'\'' && j > i && b[j - 1].is_ascii_hexdigit() && b.get(j + 1).is_some_and(u8::is_ascii_hexdigit));
    let digits = |mut j: usize, hex: bool| {
        while j < n && (sep(j) || if hex { b[j].is_ascii_hexdigit() } else { b[j].is_ascii_digit() }) {
            j += 1;
        }
        j
    };
    let mut j;
    if b[i] == b'0' && i + 1 < n && matches!(b[i + 1] | 0x20, b'x' | b'b' | b'o') {
        j = digits(i + 2, true);
    } else {
        j = digits(i, false);
        if j + 1 < n && b[j] == b'.' && b[j + 1].is_ascii_digit() {
            j = digits(j + 1, false);
        }
        if j < n && b[j] | 0x20 == b'e' {
            let k = j + 1 + (j + 1 < n && (b[j + 1] == b'+' || b[j + 1] == b'-')) as usize;
            if k < n && b[k].is_ascii_digit() {
                j = digits(k, false);
            }
        }
    }
    // Suffixes: u32, f64, L, n, units (10px in shells, 30s in nginx).
    while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
        j += 1;
    }
    j
}

/// End of a char literal at `i` ('a', 'é', '\n', '\u{1F600}'), or None for a lifetime / label.
fn char_end(b: &[u8], i: usize) -> Option<usize> {
    let n = b.len();
    if i + 1 >= n || b[i + 1] == b'\n' {
        return None;
    }
    if b[i + 1] == b'\\' {
        let mut j = i + 3;
        while j < n && j < i + 14 && b[j] != b'\'' && b[j] != b'\n' {
            j += 1;
        }
        return (j < n && b[j] == b'\'').then_some(j + 1);
    }
    let w = utf8_len(b[i + 1]);
    (b.get(i + 1 + w) == Some(&b'\'')).then_some(i + 2 + w)
}

/// The `}` closing an interpolation whose inside starts at `from` (nested braces and strings skipped).
fn brace_end(b: &[u8], from: usize, multiline: bool) -> Option<usize> {
    group_end(b, from, multiline, b'{', b'}')
}

/// How far an interpolation (`${…}`, `\(…)`, `{{ … }}`) is looked for. Without a bound, a long
/// line or file full of unclosed `${` / `{` took seconds (each one scanned to the end).
const MAX_GROUP: usize = 4096;

/// The `close` byte ending a group whose inside starts at `from` (nested groups, strings and
/// `/* */` comments in `{…}` skipped), within `MAX_GROUP` bytes.
fn group_end(b: &[u8], from: usize, multiline: bool, open: u8, close: u8) -> Option<usize> {
    // Most groups close within a few bytes: the plain scan is quicker than the bookkeeping.
    if let Some(r) = group_scan(b, from, multiline, open, close, 64) {
        return Some(r);
    }
    let memo = GROUPS.with(|g| {
        let mut g = g.borrow_mut();
        let g = g.as_mut().filter(|g| g.base == b.as_ptr() as usize && b.len() <= g.len)?;
        let k = match g.walks.iter().position(|w| (w.open, w.close, w.ml) == (open, close, multiline)) {
            Some(k) => k,
            None => {
                g.walks.push(Walk::new(open, close, multiline));
                g.walks.len() - 1
            }
        };
        Some(g.walks[k].query(b, g.len, from, b.len().min(from.saturating_add(MAX_GROUP))))
    });
    match memo {
        Some(r) => r,
        None => group_scan(b, from, multiline, open, close, MAX_GROUP),
    }
}

thread_local! {
    /// The text `job` is coloring and the group walks done on it. The lexers pass it or a prefix
    /// of it (`&t[..close]`) to `group_end`, which then reuses what earlier scans found.
    static GROUPS: std::cell::RefCell<Option<Groups>> = const { std::cell::RefCell::new(None) };
}

struct Groups {
    /// Address and length of the text (the lexers' slices all start at its first byte).
    base: usize,
    len: usize,
    walks: Vec<Walk>,
}

/// Clears `GROUPS` when `job` returns or unwinds.
struct GroupsGuard;

impl Drop for GroupsGuard {
    fn drop(&mut self) {
        GROUPS.with(|g| g.borrow_mut().take());
    }
}

/// `group_scan` answered from shared walks. The scan from `from` reads the same tokens as the
/// scan from any earlier start that passed `from` (only the depth differs), so the groups still
/// open on a walk are answered by carrying the walk on, and closed or line-cut groups are facts
/// kept for later. Without it, Svelte / Vue / HTML text full of unclosed `{` or `{{"` scanned up
/// to `MAX_GROUP` bytes at every brace (~2 µs per byte). Answers are those of `group_scan`.
struct Walk {
    open: u8,
    close: u8,
    ml: bool,
    /// A few walks at once: in `{"{"{"` every other `{` lies inside a string of the other walk.
    cursors: Vec<Cursor>,
    tick: u64,
    /// Group start -> its `close`.
    closed: std::collections::HashMap<usize, usize>,
    /// Group starts whose scan ends at a line break (single-line groups).
    cut: std::collections::HashSet<usize>,
    /// No `*/` starts in `a..b`, and the first one at or after any of `a..=b` is at `b`: each
    /// walk looked for the end of the same unclosed `/*` again (`{/*{/*…`).
    no_pair: (usize, usize),
    pair: Option<(usize, usize)>,
}

struct Cursor {
    /// The next token to read.
    pos: usize,
    /// Where to resume the string or comment at `pos`, cut at a previous limit.
    skip: Option<usize>,
    /// Starts of the groups open on the walk, outermost first.
    stack: Vec<usize>,
    used: u64,
}

impl Walk {
    fn new(open: u8, close: u8, ml: bool) -> Self {
        Walk { open, close, ml, cursors: Vec::new(), tick: 0, closed: Default::default(), cut: Default::default(), no_pair: (0, 0), pair: None }
    }

    /// The first `*/` at or after `st` that ends before `lim`.
    fn comment_close(&mut self, b: &[u8], st: usize, lim: usize) -> Option<usize> {
        if let Some((a, k)) = self.pair {
            if a <= st && st <= k {
                return (k + 1 < lim).then_some(k);
            }
        }
        let (a, e) = self.no_pair;
        let (lo, from) = if a <= st && st < e { (a, e) } else { (st, st) };
        match b[from.min(lim)..lim].windows(2).position(|w| w == b"*/") {
            Some(p) => {
                self.pair = Some((lo, from + p));
                Some(from + p)
            }
            None => {
                self.no_pair = (lo, from.max(lim.saturating_sub(1)));
                None
            }
        }
    }

    /// `group_scan(b, from, …)` where `limit = min(b.len(), from + max)`; `b` is a prefix of the
    /// walked text, `n` its full length (only bytes before `limit` are read).
    fn query(&mut self, b: &[u8], n: usize, from: usize, limit: usize) -> Option<usize> {
        if let Some(&r) = self.closed.get(&from) {
            return (r < limit).then_some(r);
        }
        if self.cut.contains(&from) {
            return None;
        }
        self.tick += 1;
        let k = match self.cursors.iter().position(|c| c.stack.binary_search(&from).is_ok()) {
            Some(k) => k,
            None => {
                let fresh = Cursor { pos: from, skip: None, stack: vec![from], used: 0 };
                if self.cursors.len() < 4 {
                    self.cursors.push(fresh);
                    self.cursors.len() - 1
                } else {
                    let k = (0..self.cursors.len()).min_by_key(|&k| self.cursors[k].used).unwrap_or(0);
                    self.cursors[k] = fresh;
                    k
                }
            }
        };
        let (open, close, ml) = (self.open, self.close, self.ml);
        let mut cur = std::mem::replace(&mut self.cursors[k], Cursor { pos: 0, skip: None, stack: Vec::new(), used: 0 });
        cur.used = self.tick;
        let lim = limit.min(b.len());
        while cur.pos < lim && !cur.stack.is_empty() {
            let j = cur.pos;
            let x = b[j];
            if x == open {
                cur.stack.push(j + 1);
                cur.pos = j + 1;
            } else if x == close {
                let s = cur.stack.pop().unwrap_or(from);
                self.closed.insert(s, j);
                cur.pos = j + 1;
                if s == from {
                    break;
                }
            } else if x == b'\n' && !ml {
                self.cut.extend(cur.stack.drain(..));
                cur.pos = j + 1;
            } else if x == b'/' && open == b'{' && j + 1 >= lim && lim < n {
                // Whether a `/*` starts here is not known yet; any answer lies past `limit`.
                break;
            } else if x == b'/' && open == b'{' && j + 1 < lim && b[j + 1] == b'*' {
                let st = cur.skip.take().unwrap_or(j + 2);
                match self.comment_close(b, st, lim) {
                    Some(k) => cur.pos = k + 2,
                    None if lim >= n => cur.pos = n,
                    None => {
                        cur.skip = Some(st.max(lim - 1));
                        break;
                    }
                }
            } else if matches!(x, b'"' | b'\'' | b'`') {
                let mut k = cur.skip.take().unwrap_or(j + 1);
                while k < lim && b[k] != x && (b[k] != b'\n' || x == b'`') {
                    k += if b[k] == b'\\' { 2 } else { 1 };
                }
                if k < lim || lim >= n {
                    cur.pos = k + 1;
                } else {
                    cur.skip = Some(k);
                    break;
                }
            } else {
                cur.pos = j + 1;
            }
        }
        self.cursors[k] = cur;
        self.closed.get(&from).copied().filter(|&r| r < limit)
    }
}

/// `group_end` without the shared walk, looking at most `max` bytes ahead.
fn group_scan(b: &[u8], from: usize, multiline: bool, open: u8, close: u8, max: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = from;
    let n = b.len().min(from.saturating_add(max));
    while j < n {
        match b[j] {
            x if x == open => depth += 1,
            x if x == close && depth == 0 => return Some(j),
            x if x == close => depth -= 1,
            b'\n' if !multiline => return None,
            // Only in `{…}` code: in a shell `$(ls /*)` it is a path.
            b'/' if open == b'{' && b.get(j + 1) == Some(&b'*') => {
                j = b[(j + 2).min(n)..n].windows(2).position(|w| w == b"*/").map_or(n, |k| j + 2 + k + 1);
            }
            q @ (b'"' | b'\'' | b'`') => {
                j += 1;
                while j < n && b[j] != q && (b[j] != b'\n' || q == b'`') {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// End of `$name`, `${name}`, `$(NAME)`, `$?`, `$@` (shells, Make, PHP, PowerShell).
fn dollar_end(b: &[u8], i: usize, ci: bool) -> usize {
    let n = b.len();
    let mut j = i + 1;
    match b.get(j) {
        Some(b'{') => b[j..].iter().position(|&y| y == b'}' || y == b'\n').map_or(n, |k| j + k + (b[j + k] == b'}') as usize),
        // `$(VAR)` / `$(SRC:.c=.o)` is one variable; `$(cmd args…)` colors only the `$(`.
        Some(b'(') => {
            let mut k = j + 1;
            while k < n && !b" \t\n()$".contains(&b[k]) {
                k += 1;
            }
            if k < n && b[k] == b')' { k + 1 } else { j + 1 }
        }
        Some(y) if b"?#@*$!-<^%+|0123456789".contains(y) => j + 1,
        _ => {
            while j < n && (ident_byte(b[j]) || (ci && b[j] == b':')) {
                j += 1;
            }
            j
        }
    }
}

/// A string whose color starts at `i` (a prefix like `f` included) and whose quote is at `q`;
/// returns its end.
fn string(t: &str, i: usize, q: usize, s: &Spec, c: &Colors, o: &mut Out, st: Str) -> usize {
    let b = t.as_bytes();
    let n = b.len();
    let ch = b[q];
    let fmt = st.fmt;
    let triple = s.triple && (ch == b'"' || ch == b'\'') && b[q..].starts_with(&[ch, ch, ch]);
    let multiline = triple || s.multiline_strings || ch == b'`' || st.ml;
    let interp = !st.plain && s.interp.contains(&ch);
    let esc = if st.raw || s.raw.contains(&ch) || (triple && s.raw_triple) { 0 } else { s.esc };
    let mut seg = i;
    let mut j = q + if triple { 3 } else { 1 };
    while j < n {
        let x = b[j];
        if esc != 0 && x == esc {
            // Swift `\(expr)`: the expression as code.
            if s.swift && b.get(j + 1) == Some(&b'(') {
                if let Some(close) = group_end(b, j + 2, multiline, b'(', b')') {
                    o.push(seg, j, c.string);
                    o.push(j, j + 2, c.kw);
                    code(&t[..close], j + 2, s, c, o);
                    o.push(close, close + 1, c.kw);
                    seg = close + 1;
                    j = close + 1;
                    continue;
                }
            }
            let e = escape_end(b, j, esc);
            if !st.dim_esc {
                o.push(seg, j, c.string);
                o.push(j, e, c.esc);
                seg = e;
            }
            j = e;
            continue;
        }
        if x == ch && (!triple || b[j..].starts_with(&[ch, ch, ch])) {
            j += if triple { 3 } else { 1 };
            o.push(seg, j, c.string);
            return j;
        }
        if x == b'\n' && !multiline {
            break;
        }
        let open = if fmt && x == b'{' {
            if b.get(j + 1) == Some(&b'{') {
                j += 2;
                continue;
            }
            1
        } else if interp && x == s.sigil && b.get(j + 1) == Some(&b'{') {
            2
        } else {
            0
        };
        if open > 0 {
            if s.dollar_vars {
                // Shells: `${VAR:-x}` is one variable.
                let e = dollar_end(b, j, false);
                o.push(seg, j, c.string);
                o.push(j, e, c.key);
                seg = e;
                j = e;
                continue;
            }
            if let Some(close) = brace_end(b, j + open, multiline) {
                // `${` and `}` in keyword color, the expression inside as code.
                o.push(seg, j, c.string);
                o.push(j, j + open, c.kw);
                code(&t[..close], j + open, s, c, o);
                o.push(close, close + 1, c.kw);
                seg = close + 1;
                j = close + 1;
                continue;
            }
        }
        // Shells and PowerShell (their `'…'` is raw): `"$(dirname "$0")"` runs a command, quotes
        // inside included, so the inner `"` does not end the string.
        if interp && s.dollar_vars && s.raw.contains(&b'\'') && x == b'$' && b.get(j + 1) == Some(&b'(') {
            if let Some(close) = group_end(b, j + 2, true, b'(', b')') {
                o.push(seg, j, c.string);
                o.push(j, j + 2, c.key);
                code(&t[..close], j + 2, s, c, o);
                o.push(close, close + 1, c.key);
                seg = close + 1;
                j = close + 1;
                continue;
            }
        }
        if interp && s.interp_names && x == b'$' && b.get(j + 1).is_some_and(|&y| y.is_ascii_alphabetic() || y == b'_' || (s.dollar_vars && b"?#@*!0123456789(".contains(&y))) {
            let e = if s.dollar_vars { dollar_end(b, j, false) } else { j + 1 + b[j + 1..].iter().take_while(|&&y| y.is_ascii_alphanumeric() || y == b'_').count() };
            o.push(seg, j, c.string);
            o.push(j, e, c.key);
            seg = e;
            j = e;
            continue;
        }
        j += 1;
    }
    let j = j.min(n);
    o.push(seg, j, c.string);
    j
}

/// End of a Batch variable at `i`: `%%i`, `%1`, `%*`, `%~dp0`, `%NAME%`, `%PATH:a=b%`, `!NAME!`.
fn batch_var_end(b: &[u8], i: usize) -> Option<usize> {
    let n = b.len();
    let ch = b[i];
    if ch != b'%' && ch != b'!' {
        return None;
    }
    let x = *b.get(i + 1)?;
    if ch == b'%' {
        if x == b'%' {
            return b.get(i + 2).is_some_and(|y| y.is_ascii_alphabetic()).then_some(i + 3);
        }
        if x.is_ascii_digit() || x == b'*' {
            return Some(i + 2);
        }
        if x == b'~' {
            let mut j = i + 2;
            while j < n && b[j].is_ascii_alphabetic() {
                j += 1;
            }
            return Some(if j < n && b[j].is_ascii_digit() { j + 1 } else { j });
        }
    }
    if !(x.is_ascii_alphabetic() || x == b'_') {
        return None;
    }
    let body = b[i + 1..].iter().take(80).position(|&y| y == ch || y == b'\n' || y == b'"' || (ch == b'!' && y == b' '))?;
    (b[i + 1 + body] == ch).then_some(i + 2 + body)
}

/// End of the escape sequence whose escape character is at `j`: `\n`, `\x41`, `\u00e9`,
/// `\u{1F600}`, `\U0001F600`, `\N{DASH}`, `\012`, `` `n ``. Always past `j + 1`, on a char boundary.
fn escape_end(b: &[u8], j: usize, esc: u8) -> usize {
    let n = b.len();
    let Some(&x) = b.get(j + 1) else { return n };
    let hex = |from: usize, max: usize| from + b[from.min(n)..].iter().take(max).take_while(|y| y.is_ascii_hexdigit()).count();
    // A line continuation `\` + CRLF.
    let e = if x == b'\r' && b.get(j + 2) == Some(&b'\n') {
        j + 3
    } else if esc != b'\\' {
        j + 1 + utf8_len(x)
    } else {
        match x {
            b'x' => hex(j + 2, 2),
            b'u' | b'N' if b.get(j + 2) == Some(&b'{') => b[j + 2..].iter().take(12).position(|&y| y == b'}' || y == b'\n' || y == b'"').filter(|&k| b[j + 2 + k] == b'}').map_or(j + 2, |k| j + 3 + k),
            b'u' => hex(j + 2, 4),
            b'U' => hex(j + 2, 8),
            b'0'..=b'7' => j + 2 + b[j + 2..].iter().take(2).take_while(|y| (b'0'..=b'7').contains(y)).count(),
            _ => j + 1 + utf8_len(x),
        }
    };
    e.min(n)
}

/// Colors a quoted range `from..to` in `base`, its `\` escapes in the escape color.
fn escaped(b: &[u8], from: usize, to: usize, base: Color32, c: &Colors, o: &mut Out) {
    let mut seg = from;
    let mut j = from + 1;
    while j < to {
        if b[j] == b'\\' {
            let e = escape_end(b, j, b'\\').min(to);
            o.push(seg, j, base);
            o.push(j, e, c.esc);
            seg = e;
            j = e;
        } else {
            j += 1;
        }
    }
    o.push(seg, to, base);
}

/// End of the line that closes a here-document started before `from` (the `EOF` line itself).
fn heredoc_end(t: &str, from: usize, word: &str) -> usize {
    let mut p = from;
    for line in t[from..].split_inclusive('\n') {
        let end = p + line.len();
        // PHP closes with `EOT;` or `EOT,`.
        if line.trim().trim_end_matches([';', ',', ')']) == word {
            return if line.ends_with('\n') { end - 1 } else { end };
        }
        p = end;
    }
    t.len()
}

/// A `/` at `i` starts a regex (not a division) when what precedes it can't end an operand.
fn regex_start(b: &[u8], start: usize, i: usize) -> bool {
    let mut k = i;
    while k > start && b" \t\r\n".contains(&b[k - 1]) {
        k -= 1;
    }
    if k == start {
        return true;
    }
    let p = b[k - 1];
    if b"(,=:[!&|?{};+-*%~^".contains(&p) {
        return true;
    }
    if ident_byte(p) {
        let ws = b[start..k].iter().rposition(|&x| !ident_byte(x)).map_or(start, |r| start + r + 1);
        return matches!(&b[ws..k], b"return" | b"typeof" | b"case" | b"in" | b"of" | b"delete" | b"void" | b"throw" | b"new" | b"yield" | b"await" | b"else" | b"do");
    }
    false
}

/// Where regex scans found no closing `/`. A scan is a walk over (position, inside `[…]`) states,
/// so one that reaches a state a failed scan went through fails too: a long line of `/[` (each
/// `/` a regex start whose class never closes) was rescanned to the line end from every `/`.
struct RegexFails {
    /// Offset of `bits[0]`.
    from: usize,
    /// Bit 1: failed from this position outside a class; bit 2: inside one.
    bits: Vec<u8>,
    seen: Vec<(usize, u8)>,
}

fn regex_end(b: &[u8], i: usize, fails: &mut Option<RegexFails>) -> Option<usize> {
    let f = fails.get_or_insert_with(|| RegexFails { from: i, bits: vec![0; b.len() - i], seen: Vec::new() });
    f.seen.clear();
    let mut class = false;
    let mut j = i + 1;
    while j < b.len() {
        let bit = 1 + class as u8;
        if f.bits[j - f.from] & bit != 0 {
            break;
        }
        f.seen.push((j, bit));
        match b[j] {
            b'\n' => break,
            b'\\' => j += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                j += 1;
                while j < b.len() && b[j].is_ascii_alphabetic() {
                    j += 1;
                }
                return Some(j);
            }
            _ => {}
        }
        j += 1;
    }
    for &(k, bit) in &f.seen {
        f.bits[k - f.from] |= bit;
    }
    None
}

fn code(t: &str, start: usize, s: &Spec, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    let mut i = start;
    // A here-document word seen on this line: its body starts on the next one.
    let mut heredoc: Option<(usize, usize)> = None;
    let mut def_next = false;
    let mut regex_fails = None;
    while i < n {
        let ch = b[i];
        if ch == b'\n' {
            if let Some((ws, we)) = heredoc.take() {
                let end = heredoc_end(t, i + 1, &t[ws..we]);
                o.push(i + 1, end, c.string);
                i = end.max(i + 1);
                continue;
            }
        }
        // Whitespace keeps the current color: fewer sections to lay out.
        if ch == b' ' || ch == b'\t' || ch == b'\r' || ch == b'\n' {
            i += 1;
            continue;
        }
        let def = std::mem::replace(&mut def_next, false);
        // Lua `[[long string]]`, `[==[…]==]` and `--[[long comment]]`.
        if s.lua_long && (ch == b'[' || b[i..].starts_with(b"--[")) {
            let k = if ch == b'[' { i } else { i + 2 };
            if let Some(end) = lua_long_end(t, k) {
                o.push(i, end, if ch == b'[' { c.string } else { c.comment });
                i = end;
                continue;
            }
        }
        // Block comment (Ruby `=begin` only at a line start).
        if let Some((open, close)) = s.block {
            if b[i..].starts_with(open.as_bytes()) && (ch != b'=' || at_line_start(b, i)) {
                let from = i + open.len();
                let end = if s.nested { nested_end(b, from, open.as_bytes(), close.as_bytes()) } else { t[from..].find(close).map(|k| from + k + close.len()).unwrap_or(n) };
                o.push(i, end, c.comment);
                i = end;
                continue;
            }
        }
        // Line comment. In shells `a#b` is a word, and Batch `rem` needs a word start; elsewhere
        // `x = 1# c` (Python, Ruby) and `x=1--c` (Lua, SQL) are comments.
        if s.line.iter().any(|l| starts_with_ci(&b[i..], l.as_bytes(), s.ci) && (i == 0 || !ident_byte(b[i - 1]) || !((s.dollar_vars && l.starts_with('#')) || l.as_bytes()[0].is_ascii_alphabetic()))) {
            let end = line_end(b, i);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        // C# `@"verbatim"`, `$"{interpolated}"`, `$@"…"`.
        if s.cs_strings && (ch == b'@' || ch == b'$') {
            let k = i + b[i..].iter().take(4).take_while(|&&x| x == b'@' || x == b'$').count();
            if b.get(k) == Some(&b'"') {
                let pre = &b[i..k];
                let verbatim = pre.contains(&b'@');
                i = string(t, i, k, s, c, o, Str { fmt: pre.contains(&b'$'), raw: verbatim, ml: verbatim, plain: false, dim_esc: false });
                continue;
            }
        }
        // PowerShell `@" … "@` here-strings: the closing `"@` starts a line.
        if s.here_strings && ch == b'@' && matches!(b.get(i + 1), Some(b'"' | b'\'')) {
            let close = [b'\n', b[i + 1], b'@'];
            let end = b[i + 2..].windows(3).position(|w| w == close).map_or(n, |k| i + 2 + k + 3);
            o.push(i, end, c.string);
            i = end;
            continue;
        }
        if s.quotes.contains(&ch) {
            i = string(t, i, i, s, c, o, Str::default());
            continue;
        }
        if s.regex && ch == b'/' && regex_start(b, start, i) {
            if let Some(end) = regex_end(b, i, &mut regex_fails) {
                o.push(i, end, c.regex);
                i = end;
                continue;
            }
        }
        // Batch `%VAR%`, `%%i`, `%~dp0`, `%1`, `!VAR!`; `:label` lines; `@` before a command.
        if s.percent_vars {
            if let Some(end) = batch_var_end(b, i) {
                o.push(i, end, c.key);
                i = end;
                continue;
            }
            if ch == b':' && b.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic()) && at_line_start(b, i) {
                let end = line_end(b, i);
                o.push(i, end, c.func);
                i = end;
                continue;
            }
            if ch == b'@' {
                o.push(i, i + 1, c.punct);
                i += 1;
                continue;
            }
        }
        // Rust char literals ('a', 'é', '\n'); otherwise a lifetime or loop label.
        if ch == b'\'' && !s.quotes.contains(&b'\'') {
            if let Some(end) = char_end(b, i) {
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
        let dot_num = ch == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit) && (i == 0 || !(ident_byte(b[i - 1]) || b[i - 1] == b'.'));
        if (ch.is_ascii_digit() && (i == 0 || !ident_byte(b[i - 1]))) || dot_num {
            let j = number_end(b, i, s.digit_quote);
            o.push(i, j, c.number);
            i = j;
            continue;
        }
        if s.dollar_vars && ch == b'$' {
            let j = dollar_end(b, i, s.ci).max(i + 1);
            let word = &t[i..j];
            let color = if s.ci && s.kw.iter().any(|k| k.eq_ignore_ascii_case(word)) { c.kw } else { c.key };
            o.push(i, j, color);
            i = j;
            continue;
        }
        if s.heredoc && heredoc.is_none() && b[i..].starts_with(b"<<") {
            let mut k = i + 2;
            // PHP `<<<EOT`; shell `<<-EOF`; Ruby `<<~EOS`.
            let triple = b.get(k) == Some(&b'<');
            if matches!(b.get(k), Some(b'-' | b'~' | b'<')) {
                k += 1;
            }
            // Bash `cat <<< "TEXT"` is a here-string (one word), not a here-document: shells are
            // the specs whose `'…'` strings are raw.
            if triple && s.raw.contains(&b'\'') {
                o.push(i, k, c.punct);
                i = k;
                continue;
            }
            // `cat << EOF` in shells; elsewhere `a << B` is a shift / append.
            while s.dollar_vars && k < n && b[k] == b' ' {
                k += 1;
            }
            let quoted = matches!(b.get(k), Some(b'\'' | b'"'));
            let ws = k + quoted as usize;
            let mut we = ws;
            while we < n && ident_byte(b[we]) {
                we += 1;
            }
            // Uppercase or quoted words only, so `x << y` stays an operator.
            if we > ws && (quoted || b[ws].is_ascii_uppercase() || b[ws] == b'_') {
                let end = we + (quoted && we < n && (b[we] == b'\'' || b[we] == b'"')) as usize;
                o.push(i, end, c.ctl);
                heredoc = Some((ws, we));
                i = end;
                continue;
            }
        }
        if s.dash_words && ch == b'-' && i + 1 < n && b[i + 1].is_ascii_alphabetic() && (i == 0 || b[i - 1] == b' ') {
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
            while j < n && (ident_byte(b[j]) || (s.dash_words && b[j] == b'-' && j + 1 < n && b[j + 1].is_ascii_alphabetic())) {
                j += 1;
            }
            let word = &t[i..j];
            // String prefixes: r"…", f'…', b"…", Rust r#"…"# and b'x'.
            if j < n && s.prefixes.iter().any(|p| p.eq_ignore_ascii_case(word)) {
                let raw = word.bytes().any(|x| x | 0x20 == b'r');
                if s.hash == Hash::Attr && raw {
                    let h = b[j..].iter().take_while(|&&x| x == b'#').count();
                    if b.get(j + h) == Some(&b'"') {
                        let end = hashed_end(t, j + h + 1, h);
                        o.push(i, end, c.string);
                        i = end;
                        continue;
                    }
                    if word == "r" && b[j] == b'#' && b.get(j + 1).is_some_and(|&x| ident_byte(x)) {
                        // Raw identifier `r#type`.
                        let mut k = j + 1;
                        while k < n && ident_byte(b[k]) {
                            k += 1;
                        }
                        o.push(i, k, c.plain);
                        i = k;
                        continue;
                    }
                }
                if s.hash == Hash::Attr && word == "b" && b[j] == b'\'' {
                    if let Some(end) = char_end(b, j) {
                        o.push(i, end, c.string);
                        i = end;
                        continue;
                    }
                }
                // C++ `R"delim( … )delim"`.
                if s.hash == Hash::Directive && word.ends_with('R') && b[j] == b'"' {
                    let ds = j + 1;
                    if let Some(p) = b[ds..].iter().take(17).position(|&x| x == b'(') {
                        let close = format!("){}\"", &t[ds..ds + p]);
                        let body = ds + p + 1;
                        let end = t[body..].find(&close).map_or(n, |k| body + k + close.len());
                        o.push(i, end, c.string);
                        i = end;
                        continue;
                    }
                }
                if s.quotes.contains(&b[j]) {
                    let fmt = word.bytes().any(|x| x | 0x20 == b'f');
                    let rawish = word.bytes().any(|x| x | 0x20 == b'r');
                    let raw = s.raw_prefix && rawish;
                    i = string(t, i, j, s, c, o, Str { fmt, raw, ml: false, plain: raw, dim_esc: rawish });
                    continue;
                }
            }
            let is = |list: &[&str]| if s.ci { list.iter().any(|k| k.eq_ignore_ascii_case(word)) } else { list.contains(&word) };
            let mut k = j;
            while k < n && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            let next = b.get(k).copied().unwrap_or(0);
            let after = b.get(k + 1).copied().unwrap_or(0);
            let color = if ch == b'@' {
                c.func
            } else if s.keys != 0 && next == s.keys && !matches!(after, b'=' | b'>' | b'~') && !(next == b':' && after == b':') {
                // Before keywords: HCL `count = 2`.
                c.key
            } else if is(s.kw) {
                c.kw
            } else if is(CONTROL) && !s.kw.is_empty() {
                c.ctl
            } else if def || next == b'(' || (next == b'!' && matches!(after, b'(' | b'[' | b'{')) {
                c.func
            } else if s.types && word.as_bytes()[0].is_ascii_uppercase() {
                c.typ
            } else {
                c.plain
            };
            // The name after `fn` / `def` / `function` is a function even before `<T>` or a newline.
            def_next = color == c.kw && matches!(word, "fn" | "def" | "function" | "func" | "fun");
            o.push(i, j, color);
            i = j;
            continue;
        }
        if ch == b'#' {
            // Swift `#"raw \ string"#`.
            if s.swift {
                // Bounded: a long run of `#` was counted again from each of its bytes (seconds).
                let h = b[i..].iter().take(32).take_while(|&&x| x == b'#').count();
                if b.get(i + h) == Some(&b'"') {
                    let end = hashed_end(t, i + h + 1, h);
                    o.push(i, end, c.string);
                    i = end;
                    continue;
                }
            }
            // Rust attributes `#[…]` / `#![…]`, nested brackets included.
            // A `#!/usr/bin/env -S cargo +nightly -Zscript` first line (cargo script) is a comment:
            // taken for `#![`, it colored the code up to the first `]` as an attribute.
            if s.hash == Hash::Attr && i == 0 && b.get(1) == Some(&b'!') && b.get(2) != Some(&b'[') {
                let end = line_end(b, i);
                o.push(i, end, c.comment);
                i = end;
                continue;
            }
            if s.hash == Hash::Attr && (b.get(i + 1) == Some(&b'[') || b[i + 1..].starts_with(b"![")) {
                let mut depth = 0i32;
                let mut k = i + 1;
                let end = loop {
                    if k >= n {
                        break n;
                    }
                    match b[k] {
                        b'[' => depth += 1,
                        b']' => {
                            depth -= 1;
                            if depth <= 0 {
                                break k + 1;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                };
                o.push(i, end, c.typ);
                i = end;
                continue;
            }
            // Preprocessor directives `#include`, `# define`, `#region` (only at a line start: JS
            // `#private` stays code). As in Dark+: the directive in control color, `<header>` as a
            // string, the macro name in keyword color, the rest of the line as code (so a trailing
            // `// comment` is a comment).
            let ws = i + 1 + b[i + 1..].iter().take_while(|&&x| x == b' ' || x == b'\t').count();
            if s.hash == Hash::Directive && b.get(ws).is_some_and(|x| x.is_ascii_alphabetic()) && at_line_start(b, i) {
                let mut we = ws;
                while we < n && ident_byte(b[we]) {
                    we += 1;
                }
                o.push(i, we, c.ctl);
                let le = line_end(b, we);
                let k = we + b[we..le].iter().take_while(|&&x| x == b' ' || x == b'\t').count();
                i = we;
                match &t[ws..we] {
                    "include" | "import" | "include_next" if b.get(k) == Some(&b'<') => {
                        let e = b[k..le].iter().position(|&x| x == b'>').map_or(le, |p| k + p + 1);
                        o.push(k, e, c.string);
                        i = e;
                    }
                    "define" | "undef" | "ifdef" | "ifndef" => {
                        let mut e = k;
                        while e < le && ident_byte(b[e]) {
                            e += 1;
                        }
                        o.push(k, e, if b.get(e) == Some(&b'(') { c.func } else { c.kw });
                        i = e;
                    }
                    w @ ("error" | "warning" | "region" | "endregion") if b.get(k) != Some(&b'(') => {
                        o.push(k, le, if w.ends_with("region") { c.plain } else { c.string });
                        i = le;
                    }
                    _ => {}
                }
                continue;
            }
        }
        let w = utf8_len(ch);
        o.push(i, (i + w).min(n), if ch.is_ascii_punctuation() { c.punct } else { c.plain });
        i += w;
    }
}

/// End of a `"…"###` raw string whose body starts at `from` (Rust `r#"…"#`, Swift `#"…"#`).
fn hashed_end(t: &str, from: usize, h: usize) -> usize {
    let b = t.as_bytes();
    let mut k = from;
    loop {
        match t[k..].find('"') {
            None => return b.len(),
            Some(p) => {
                let q = k + p + 1;
                if b[q..].len() >= h && b[q..q + h].iter().all(|&x| x == b'#') {
                    return q + h;
                }
                k = q;
            }
        }
    }
}

/// End of a block comment whose inside starts at `from`, counting nested `open`s.
fn nested_end(b: &[u8], from: usize, open: &[u8], close: &[u8]) -> usize {
    let mut depth = 1usize;
    let mut j = from;
    while j < b.len() {
        if b[j..].starts_with(close) {
            j += close.len();
            depth -= 1;
            if depth == 0 {
                return j;
            }
        } else if b[j..].starts_with(open) {
            j += open.len();
            depth += 1;
        } else {
            j += 1;
        }
    }
    b.len()
}

/// End of a Lua long bracket `[==[ … ]==]` opening at `k`, or None when `k` is not one.
fn lua_long_end(t: &str, k: usize) -> Option<usize> {
    let b = t.as_bytes();
    if b.get(k) != Some(&b'[') {
        return None;
    }
    let level = b[k + 1..].iter().take_while(|&&x| x == b'=').count();
    if b.get(k + 1 + level) != Some(&b'[') {
        return None;
    }
    let body = k + level + 2;
    let close = format!("]{}]", "=".repeat(level));
    Some(t[body..].find(&close).map_or(b.len(), |p| body + p + close.len()))
}

fn utf8_len(b: u8) -> usize {
    match b {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Data {
    Json,
    Yaml,
    Toml,
    Ini,
}

/// JSON / YAML / TOML: keys, strings, numbers, true/false/null, comments, [tables], YAML anchors and block scalars.
fn data(t: &str, start: usize, c: &Colors, o: &mut Out, kind: Data) {
    if kind == Data::Ini {
        return ini(t, start, c, o);
    }
    let b = t.as_bytes();
    let n = b.len();
    let yaml = kind == Data::Yaml;
    let mut line_start = true;
    // YAML `key: |` block: lines indented deeper than this are text.
    let mut block: Option<usize> = None;
    let mut i = start;
    while i < n {
        let ch = b[i];
        if ch == b'\n' {
            line_start = true;
            i += 1;
            if let Some(ind) = block {
                let e = line_end(b, i);
                let indent = b[i..e].iter().take_while(|&&x| x == b' ').count();
                if indent > ind || b[i..e].iter().all(|x| x.is_ascii_whitespace()) {
                    o.push(i, e, c.string);
                    i = e;
                } else {
                    block = None;
                }
            }
            continue;
        }
        if ch == b' ' || ch == b'\t' || ch == b'\r' {
            i += 1;
            continue;
        }
        let at_line_start = std::mem::replace(&mut line_start, false);
        if (kind != Data::Json && ch == b'#') || (kind == Data::Json && b[i..].starts_with(b"//")) {
            let end = line_end(b, i);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if kind == Data::Json && b[i..].starts_with(b"/*") {
            let end = t[i + 2..].find("*/").map_or(n, |k| i + 2 + k + 2);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if ch == b'[' && at_line_start && kind == Data::Toml {
            let end = line_end(b, i);
            let close = t[i..end].rfind(']').map(|k| i + k + 1).unwrap_or(end);
            o.push(i, close, c.tag);
            i = close;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            let j = if kind == Data::Toml && b[i..].starts_with(&[ch, ch, ch]) {
                // TOML multi-line strings.
                let close = if ch == b'"' { "\"\"\"" } else { "'''" };
                t[i + 3..].find(close).map_or(n, |k| i + 3 + k + 3)
            } else {
                let mut j = i + 1;
                while j < n && b[j] != ch && b[j] != b'\n' {
                    j += if b[j] == b'\\' && ch == b'"' { 2 } else { 1 };
                }
                (j + 1).min(n)
            };
            let mut k = j;
            while k < n && (b[k] == b' ' || b[k] == b'\t') {
                k += 1;
            }
            let is_key = k < n && (b[k] == b':' || (b[k] == b'=' && kind == Data::Toml));
            let base = if is_key { c.key } else { c.string };
            // `'…'` has no escapes in YAML and TOML.
            if ch == b'"' {
                escaped(b, i, j, base, c, o);
            } else {
                o.push(i, j, base);
            }
            i = j;
            continue;
        }
        if ch == b'-' && at_line_start && (i + 1 >= n || b" \t\r\n-".contains(&b[i + 1])) {
            o.push(i, i + 1, c.punct);
            i += 1;
            line_start = true;
            continue;
        }
        if yaml && (ch == b'|' || ch == b'>') {
            // Block scalar indicator: `|`, `>-`, `|+2`, then only a comment.
            let mut k = i + 1;
            while k < n && (b[k] == b'-' || b[k] == b'+' || b[k].is_ascii_digit()) {
                k += 1;
            }
            // Only blanks, then the line end or a comment: looked at without scanning the rest of
            // the line (a long line of `> > >` rescanned it at every `>`).
            let mut q = k;
            while q < n && (b[q] == b' ' || b[q] == b'\t') {
                q += 1;
            }
            if q >= n || matches!(b[q], b'\n' | b'\r' | b'#') {
                let ls = b[..i].iter().rposition(|&x| x == b'\n').map_or(0, |p| p + 1);
                block = Some(b[ls..].iter().take_while(|&&x| x == b' ').count());
                o.push(i, k, c.ctl);
                i = k;
                continue;
            }
        }
        // Bare word; YAML plain scalars keep quotes and `:` not followed by a space.
        let mut j = i;
        while j < n {
            let x = b[j];
            let stop = match x {
                b' ' | b'\t' | b'\r' | b'\n' | b',' | b'[' | b']' | b'{' | b'}' => true,
                b':' => !yaml || j + 1 >= n || b" \t\r\n".contains(&b[j + 1]),
                b'=' | b'"' | b'\'' => !yaml,
                _ => false,
            };
            if stop {
                break;
            }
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
        let w0 = word.as_bytes()[0];
        let color = if kind != Data::Json && k < n && ((b[k] == b'=' && kind == Data::Toml) || (b[k] == b':' && yaml && (k + 1 >= n || b" \r\n".contains(&b[k + 1])))) {
            c.key
        } else if kind == Data::Json && k < n && b[k] == b':' {
            c.key
        } else if yaml && (w0 == b'&' || w0 == b'*') && word.len() > 1 {
            // Anchors and aliases.
            c.typ
        } else if yaml && w0 == b'!' {
            // Tags: !!str, !Ref.
            c.kw
        } else if matches!(word, "true" | "false" | "null") || (yaml && matches!(word, "True" | "False" | "Null" | "yes" | "no" | "on" | "off" | "~")) {
            c.kw
        } else if w0.is_ascii_digit() || (word.len() > 1 && (w0 == b'-' || w0 == b'+' || w0 == b'.') && word.as_bytes()[1].is_ascii_digit()) {
            c.number
        } else if kind == Data::Json {
            c.plain
        } else {
            c.string
        };
        o.push(i, j, color);
        i = j;
    }
}

/// INI / .env / .editorconfig / .properties: one `key = value` per line.
fn ini(t: &str, start: usize, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let mut p = start;
    for line in t[start..].split_inclusive('\n') {
        let ls = p;
        let le = ls + line.trim_end_matches(['\n', '\r']).len();
        p += line.len();
        let k = ls + b[ls..le].iter().take_while(|&&x| x == b' ' || x == b'\t').count();
        if k >= le {
            continue;
        }
        match b[k] {
            b';' | b'#' => o.push(k, le, c.comment),
            b'[' => o.push(k, le, c.tag),
            _ => {
                let mut ks = k;
                if t[k..le].starts_with("export ") {
                    o.push(k, k + 6, c.kw);
                    ks = k + 7;
                }
                match b[ks..le].iter().position(|&x| x == b'=' || x == b':') {
                    Some(e) => {
                        let e = ks + e;
                        o.push(ks, e, c.key);
                        o.push(e, e + 1, c.punct);
                        let v = e + 1 + b[e + 1..le].iter().take_while(|&&x| x == b' ' || x == b'\t').count();
                        let val = t[v..le].trim_end();
                        let color = if ["true", "false", "yes", "no", "on", "off"].iter().any(|w| w.eq_ignore_ascii_case(val)) {
                            c.kw
                        } else if !val.is_empty() && val.bytes().all(|x| x.is_ascii_digit() || x == b'.' || x == b'-') && val.as_bytes()[0] != b'.' {
                            c.number
                        } else {
                            c.string
                        };
                        o.push(v, le, color);
                    }
                    None => o.push(ks, le, c.plain),
                }
            }
        }
    }
}

/// Start of the `</name` tag closing a `<script>`/`<style>` body at `from` (any case), or the end.
fn close_tag(t: &str, from: usize, name: &str) -> usize {
    let b = t.as_bytes();
    let mut k = from;
    while let Some(p) = t[k..].find("</") {
        let q = k + p;
        if b[q + 2..].len() >= name.len() && b[q + 2..q + 2 + name.len()].eq_ignore_ascii_case(name.as_bytes()) {
            return q;
        }
        k = q + 2;
    }
    b.len()
}

/// End of the character reference at `i` (`&name;`, `&#123;`, `&#x1F;`), if it is one.
fn entity_end(b: &[u8], i: usize) -> Option<usize> {
    let body = b.get(i + 1..)?;
    let len = body.iter().take(32).take_while(|x| x.is_ascii_alphanumeric() || **x == b'#').count();
    let ok = len > 0 && body.get(len) == Some(&b';') && (body[0].is_ascii_alphabetic() || (body[0] == b'#' && len > 1 && !body[1..len].contains(&b'#')));
    ok.then_some(i + 2 + len)
}

/// HTML / XML / Vue / Svelte: tags, attributes, entities; `<script>` and `<style>` bodies, `{{ }}`,
/// Svelte `{…}` and Vue directive values in their own language.
fn markup(t: &str, start: usize, lang: Lang, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    let js = spec(Lang::JavaScript);
    let mut i = start;
    while i < n {
        if b[i..].starts_with(b"<!--") {
            let end = t[i..].find("-->").map(|k| i + k + 3).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if b[i..].starts_with(b"<![CDATA[") {
            let end = t[i..].find("]]>").map_or(n, |k| i + k + 3);
            o.push(i, end, c.string);
            i = end;
            continue;
        }
        if b[i] == b'<' {
            o.push(i, i + 1, c.punct);
            let mut j = i + 1;
            let closing = j < n && b[j] == b'/';
            if j < n && (b[j] == b'/' || b[j] == b'!' || b[j] == b'?') {
                j += 1;
            }
            let ns = j;
            while j < n && (ident_byte(b[j]) || b[j] == b'-' || b[j] == b':' || b[j] == b'.') {
                j += 1;
            }
            let ne = j;
            o.push(i + 1, ns, c.punct);
            o.push(ns, ne, c.tag);
            // Attributes until '>'. `dir`: the last attribute is a Vue directive (`:x`, `@x`, `v-x`).
            let mut dir = false;
            while j < n && b[j] != b'>' {
                let x = b[j];
                if x == b'"' || x == b'\'' {
                    let found = t[j + 1..].find(x as char);
                    let e = found.map(|k| j + 1 + k + 1).unwrap_or(n);
                    // Unclosed, the code runs to the end of the text (cutting off its last byte
                    // split a multi-byte character and panicked).
                    let inner = if found.is_some() { e - 1 } else { e };
                    if dir && inner > j + 1 {
                        o.push(j, j + 1, c.string);
                        code(&t[..inner], j + 1, &js, c, o);
                        o.push(inner, e, c.string);
                    } else {
                        o.push(j, e, c.string);
                    }
                    dir = false;
                    j = e;
                } else if x == b'{' && lang == Lang::Svelte {
                    let Some(close) = brace_end(b, j + 1, true) else { break };
                    o.push(j, j + 1, c.kw);
                    code(&t[..close], j + 1, &js, c, o);
                    o.push(close, close + 1, c.kw);
                    j = close + 1;
                } else if ident_byte(x) || x == b'-' || x == b':' || x == b'@' {
                    let s = j;
                    while j < n && (ident_byte(b[j]) || b[j] == b'-' || b[j] == b':' || b[j] == b'@' || b[j] == b'.') {
                        j += 1;
                    }
                    dir = lang == Lang::Vue && (x == b':' || x == b'@' || t[s..j].starts_with("v-"));
                    o.push(s, j, c.attr);
                } else {
                    let w = utf8_len(x);
                    o.push(j, (j + w).min(n), c.punct);
                    j += w;
                }
            }
            let self_closing = j > 0 && b[j - 1] == b'/';
            let e = (j + 1).min(n);
            o.push(j, e, c.punct);
            i = e;
            // <script> and <style> bodies.
            let name = &t[ns..ne];
            if !closing && !self_closing && (name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style")) {
                let attrs = t[ne..j.min(n)].to_ascii_lowercase();
                let sub = if name.eq_ignore_ascii_case("style") {
                    Lang::Css
                } else if attrs.contains("lang=\"ts") || attrs.contains("lang='ts") || attrs.contains("typescript") {
                    Lang::TypeScript
                } else if attrs.contains("json") || attrs.contains("importmap") {
                    Lang::Json
                } else if attrs.contains("type=") && !["javascript", "module", "babel", "jsx", "ecmascript"].iter().any(|k| attrs.contains(k)) {
                    // text/template, text/x-template…: HTML.
                    Lang::Html
                } else {
                    Lang::JavaScript
                };
                let end = close_tag(t, i, name);
                lex(sub, &t[..end], i, c, o);
                i = end;
            }
            continue;
        }
        // `{{ expr }}` (Vue, Angular, Jinja) and Svelte `{expr}` / `{#if …}`.
        if b[i] == b'{' && lang != Lang::Xml {
            let open = if b.get(i + 1) == Some(&b'{') { 2 } else { (lang == Lang::Svelte) as usize };
            if let Some(close) = (open > 0).then(|| brace_end(b, i + open, true)).flatten() {
                let close_len = if open == 2 && b.get(close + 1) == Some(&b'}') { 2 } else { 1 };
                o.push(i, i + open, c.kw);
                let mut k = i + open;
                if open == 1 && k < close && b"#:/@".contains(&b[k]) {
                    let mut e = k + 1;
                    while e < close && ident_byte(b[e]) {
                        e += 1;
                    }
                    o.push(k, e, c.ctl);
                    k = e;
                }
                code(&t[..close], k, &js, c, o);
                o.push(close, close + close_len, c.kw);
                i = close + close_len;
                continue;
            }
        }
        // `&amp;`, `&#169;`, `&#x1F600;`: looked for in a few bytes only (searching the rest of
        // the file for `;` at every `&` took seconds on pages full of `a&b` links). A bare `&`
        // (`a && b`) stays text.
        if b[i] == b'&' {
            if let Some(end) = entity_end(b, i) {
                o.push(i, end, c.kw);
                i = end;
                continue;
            }
        }
        let w = utf8_len(b[i]);
        o.push(i, (i + w).min(n), c.plain);
        i += w;
    }
}

fn markdown(t: &str, from: usize, c: &Colors, o: &mut Out) {
    let mut pos = from;
    // YAML front matter at the top of the file.
    if from == 0 && (t.starts_with("---\n") || t.starts_with("---\r\n")) {
        if let Some(k) = t[3..].find("\n---") {
            let body = t.find('\n').map_or(0, |p| p + 1);
            let close = 3 + k + 1;
            o.push(0, body, c.punct);
            data(&t[..close], body, c, o, Data::Yaml);
            pos = line_end(t.as_bytes(), close);
            o.push(close, pos, c.punct);
        }
    }
    // Open code fence: marker byte, marker length, language, where its body starts.
    let mut fence: Option<(u8, usize, Lang, usize)> = None;
    for line in t[pos..].split_inclusive('\n') {
        let start = pos;
        pos += line.len();
        let trimmed = line.trim_start();
        let tb = trimmed.as_bytes();
        let marker = if trimmed.starts_with("```") { b'`' } else if trimmed.starts_with("~~~") { b'~' } else { 0 };
        if let Some((m, len, lang, body)) = fence {
            let run = tb.iter().take_while(|&&x| x == m).count();
            if marker == m && run >= len && trimmed[run..].trim().is_empty() {
                // The block in its own language's colors; untagged blocks stay string-colored.
                if lang == Lang::Plain {
                    o.push(body, start, c.string);
                } else {
                    lex(lang, &t[..start], body, c, o);
                }
                o.push(start, pos, c.string);
                fence = None;
            }
            continue;
        }
        if marker != 0 {
            let len = tb.iter().take_while(|&&x| x == marker).count();
            fence = Some((marker, len, Lang::from_fence(&trimmed[len..]), pos));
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
        // The next `]` at or after a position, found once and reused (looking again at every `[`
        // of a long line took seconds). `[a] [b](u)`: only `[b]` is the link text.
        let mut link: Option<Option<usize>> = None;
        while i < b.len() {
            if b[i] == b'`' {
                let end = line[i + 1..].find('`').map(|k| i + 1 + k + 1).unwrap_or(b.len());
                o.push(start + i, start + end, c.string);
                i = end;
                continue;
            }
            if b[i] == b'[' {
                if link.is_some_and(|l| l.is_some_and(|p| p < i)) {
                    link = None;
                }
                let next = *link.get_or_insert_with(|| line[i..].find(']').map(|k| i + k));
                if let Some(close) = next.filter(|&k| b.get(k + 1) == Some(&b'(')) {
                    if let Some(end) = line[close..].find(')') {
                        let end = close + end + 1;
                        o.push(start + i, start + close + 1, c.key);
                        o.push(start + close + 1, start + end, c.func);
                        i = end;
                        continue;
                    }
                    // No `)` after it: no link anywhere further on this line.
                    link = Some(None);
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
    if let Some((_, _, lang, body)) = fence {
        if lang == Lang::Plain {
            o.push(body, t.len(), c.string);
        } else {
            lex(lang, t, body, c, o);
        }
    }
}

/// Whether the CSS statement at `i` is a selector: a `{` comes before any `;` or `}` (strings and
/// SCSS `#{…}` interpolation skipped).
fn css_selector_ahead(b: &[u8], i: usize) -> bool {
    let n = b.len();
    let mut j = i;
    while j < n {
        match b[j] {
            b'{' => return true,
            b';' | b'}' => return false,
            b'#' if b.get(j + 1) == Some(&b'{') => {
                j = b[j..].iter().position(|&x| x == b'}').map_or(n, |k| j + k);
            }
            q @ (b'"' | b'\'') => {
                j += 1;
                while j < n && b[j] != q && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        j += 1;
    }
    false
}

/// CSS / SCSS / Less, colored like Dark+: selectors, property names, values, `@rules`,
/// `!important`, `url(…)`, numbers with units, `#hex` colors and `//` comments (SCSS, Less).
fn css(t: &str, start: usize, c: &Colors, o: &mut Out) {
    #[derive(Clone, Copy, PartialEq)]
    enum M {
        /// `a.b:hover > #id`
        Sel,
        /// A property name, before its `:`.
        Prop,
        /// After the property's `:`.
        Val,
        /// An `@media …` / `@include …` statement.
        At,
    }
    let b = t.as_bytes();
    let n = b.len();
    let mut depth = 0i32;
    let mut m = M::Sel;
    let mut stmt = true;
    let mut i = start;
    while i < n {
        let ch = b[i];
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i..].starts_with(b"/*") {
            let end = t[i + 2..].find("*/").map(|k| i + 2 + k + 2).unwrap_or(n);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        // `//` comments (SCSS, Less), but not inside `a://b`.
        if b[i..].starts_with(b"//") && (i == start || b[i - 1].is_ascii_whitespace() || b"{};,".contains(&b[i - 1])) {
            let end = line_end(b, i);
            o.push(i, end, c.comment);
            i = end;
            continue;
        }
        if stmt && !b"{};".contains(&ch) {
            stmt = false;
            m = if ch == b'@' {
                M::At
            } else if ch == b'$' || (depth > 0 && !css_selector_ahead(b, i)) {
                M::Prop
            } else {
                M::Sel
            };
        }
        let next = b.get(i + 1).copied().unwrap_or(0);
        match ch {
            b'"' | b'\'' => {
                let mut j = i + 1;
                while j < n && b[j] != ch && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(n);
                escaped(b, i, end, c.string, c, o);
                i = end;
                continue;
            }
            b'{' | b'}' | b';' => {
                depth += match ch {
                    b'{' => 1,
                    b'}' => -1,
                    _ => 0,
                };
                o.push(i, i + 1, c.punct);
                stmt = true;
                i += 1;
                continue;
            }
            b':' if m == M::Prop => {
                o.push(i, i + 1, c.punct);
                m = M::Val;
                i += 1;
                continue;
            }
            b'!' | b'@' if next.is_ascii_alphabetic() => {
                let mut j = i + 1;
                while j < n && (ident_byte(b[j]) || b[j] == b'-') {
                    j += 1;
                }
                // `!important` in keyword color; `@media`, `@include` in control color; Less
                // `@var` inside a value is a variable.
                o.push(i, j, if ch == b'!' { c.kw } else if m == M::Val { c.key } else { c.ctl });
                i = j;
                continue;
            }
            // Attribute selectors `[type="text" i]`.
            b'[' if m == M::Sel => {
                o.push(i, i + 1, c.punct);
                let mut j = i + 1;
                let ns = j;
                while j < n && (ident_byte(b[j]) || b[j] == b'-') {
                    j += 1;
                }
                o.push(ns, j, c.attr);
                i = j;
                continue;
            }
            // SCSS `#{$x}` interpolation.
            b'#' if next == b'{' => {
                let close = b[i..].iter().position(|&x| x == b'}' || x == b'\n').map_or(n, |k| i + k);
                o.push(i, i + 2, c.kw);
                o.push(i + 2, close, c.key);
                o.push(close, (close + 1).min(n), c.kw);
                i = (close + 1).min(n);
                continue;
            }
            _ => {}
        }
        let sel = m == M::Sel;
        if ch.is_ascii_digit() || (!sel && (ch == b'.' || ch == b'-') && next.is_ascii_digit()) || (!sel && ch == b'-' && next == b'.') {
            let mut j = i + 1;
            while j < n && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            // Units: `px`, `em`, `%`, `deg`.
            while j < n && (b[j].is_ascii_alphabetic() || b[j] == b'%') {
                j += 1;
            }
            o.push(i, j, c.number);
            i = j;
            continue;
        }
        // A word, with its prefix: `.class`, `#id`, `:hover`, `::before`, `%placeholder`, `$var`, `--x`.
        let prefix = match ch {
            b':' if sel => 1 + (next == b':') as usize,
            b'.' | b'%' if sel => 1,
            b'.' if m == M::Prop => 1,
            b'#' | b'$' => 1,
            _ => 0,
        };
        let mut j = i + prefix;
        while j < n && (ident_byte(b[j]) || b[j] == b'-') {
            j += 1;
        }
        let word = &t[i..j];
        if j == i + prefix {
            let w = utf8_len(ch);
            o.push(i, (i + w).min(n), c.punct);
            i += w;
            continue;
        }
        // A run of dashes in one step: a byte at a time rescanned the run from each (minutes on
        // a long `-----` line).
        if word.bytes().all(|x| x == b'-') {
            o.push(i, j, c.punct);
            i = j;
            continue;
        }
        let mut k = j;
        while k < n && b[k] == b' ' {
            k += 1;
        }
        let call = b.get(j) == Some(&b'(');
        // `url(//cdn/x.png)`: the unquoted address is a string.
        if call && word.eq_ignore_ascii_case("url") {
            let q = j + 1 + b[j + 1..].iter().take_while(|&&x| x == b' ').count();
            if !matches!(b.get(q), Some(b'"' | b'\'')) {
                // Looked for nearby only: `url(url(url(…` on one long line rescanned the line each time.
                if let Some(p) = b[q.min(n)..n.min(q + 2048)].iter().position(|&x| x == b')' || x == b'\n').filter(|&p| b[q + p] == b')') {
                    o.push(i, j, c.func);
                    o.push(j, j + 1, c.punct);
                    o.push(j + 1, q + p, c.string);
                    o.push(q + p, q + p + 1, c.punct);
                    i = q + p + 1;
                    continue;
                }
            }
        }
        let color = match m {
            M::Sel => c.sel,
            M::Prop if call => c.func,
            M::Prop => c.attr,
            _ if call => c.func,
            _ if ch == b'$' || word.starts_with("--") => c.key,
            M::At if b.get(k) == Some(&b':') => c.attr,
            M::At if matches!(word, "and" | "not" | "only" | "or") => c.kw,
            _ => c.cssval,
        };
        o.push(i, j, color);
        i = j;
    }
}

/// Unified diffs: file headers, `@@` hunks, added / removed lines. Hunk line counts are followed,
/// so a removed `-- comment` line inside a hunk is not taken for a `---` header.
fn diff(t: &str, start: usize, c: &Colors, o: &mut Out) {
    let (mut old, mut new) = (0u32, 0u32);
    let mut p = start;
    for line in t[start..].split_inclusive('\n') {
        let ls = p;
        p += line.len();
        let first = line.as_bytes()[0];
        if old > 0 || new > 0 {
            match first {
                b'-' => {
                    old = old.saturating_sub(1);
                    o.push(ls, p, c.del);
                    continue;
                }
                b'+' => {
                    new = new.saturating_sub(1);
                    o.push(ls, p, c.add);
                    continue;
                }
                b' ' | b'\n' | b'\r' => {
                    old = old.saturating_sub(1);
                    new = new.saturating_sub(1);
                    o.push(ls, p, c.plain);
                    continue;
                }
                // "\ No newline at end of file"
                b'\\' => {
                    o.push(ls, p, c.comment);
                    continue;
                }
                _ => (old, new) = (0, 0),
            }
        }
        if line.starts_with("@@") {
            // Unknown counts: treat +/-/space lines as the hunk until something else.
            (old, new) = hunk_counts(line).unwrap_or((u32::MAX, u32::MAX));
            let close = line[2..].find("@@").map_or(line.len(), |k| k + 4);
            o.push(ls, ls + close, c.kw);
            o.push(ls + close, p, c.func);
        } else if line.starts_with("--- ") || line.starts_with("+++ ") || line.starts_with("diff ") {
            o.push(ls, p, c.kw);
        } else if ["index ", "new file", "deleted file", "old mode", "new mode", "similarity", "rename ", "copy ", "Binary files"].iter().any(|h| line.starts_with(h)) {
            o.push(ls, p, c.comment);
        } else if first == b'+' {
            o.push(ls, p, c.add);
        } else if first == b'-' {
            o.push(ls, p, c.del);
        } else {
            o.push(ls, p, c.plain);
        }
    }
}

/// Old and new line counts of `@@ -12,7 +12,8 @@` (a missing count means 1).
fn hunk_counts(line: &str) -> Option<(u32, u32)> {
    let mut parts = line[2..].split_whitespace();
    let count = |s: &str, sign: char| -> Option<u32> {
        let s = s.strip_prefix(sign)?;
        match s.split_once(',') {
            Some((_, k)) => k.parse().ok(),
            None => s.parse::<u32>().ok().map(|_| 1),
        }
    };
    Some((count(parts.next()?, '-')?, count(parts.next()?, '+')?))
}

/// .gitignore-style files: comments, `!` negation, glob characters; `.gitattributes` attributes
/// and CODEOWNERS owners after the pattern.
fn ignore(t: &str, start: usize, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let mut p = start;
    for line in t[start..].split_inclusive('\n') {
        let ls = p;
        p += line.len();
        let le = ls + line.trim_end_matches(['\n', '\r']).len();
        let mut i = ls;
        if i < le && b[i] == b'#' {
            o.push(ls, le, c.comment);
            continue;
        }
        if i < le && b[i] == b'!' {
            o.push(i, i + 1, c.ctl);
            i += 1;
        }
        let mut pattern = true;
        while i < le {
            let x = b[i];
            if x == b'\\' && i + 1 < le {
                // The escaped character may be several bytes (`\é`): a cut inside it panicked.
                let e = (i + 1 + utf8_len(b[i + 1])).min(le);
                o.push(i, e, c.string);
                i = e;
                continue;
            }
            if x == b' ' || x == b'\t' {
                pattern = false;
                i += 1;
                continue;
            }
            if pattern {
                let w = utf8_len(x);
                o.push(i, (i + w).min(le), match x {
                    b'*' | b'?' | b'[' | b']' => c.kw,
                    b'/' => c.punct,
                    _ => c.plain,
                });
                i += w;
                continue;
            }
            // `text`, `-diff`, `eol=lf`, `@owner`.
            let s = i;
            while i < le && b[i] != b' ' && b[i] != b'\t' {
                i += 1;
            }
            match t[s..i].find('=') {
                Some(e) => {
                    o.push(s, s + e, c.key);
                    o.push(s + e, s + e + 1, c.punct);
                    o.push(s + e + 1, i, c.string);
                }
                None => o.push(s, i, if matches!(b[s], b'-' | b'!') { c.ctl } else { c.key }),
            }
        }
    }
}

/// Makefiles: `target:` names, `VAR :=` assignments, directives, `$(VAR)`; tab-indented recipe
/// lines (and `\` continuations) as shell.
fn makefile(t: &str, start: usize, c: &Colors, o: &mut Out) {
    const DIRECTIVES: &[&str] = &["include", "-include", "sinclude", "ifeq", "ifneq", "ifdef", "ifndef", "else", "endif", "define", "endef", "export", "unexport", "override", "private", "vpath"];
    let s = spec(Lang::Makefile);
    let b = t.as_bytes();
    let mut p = start;
    let mut cont = false;
    for line in t[start..].split_inclusive('\n') {
        let ls = p;
        p += line.len();
        let le = ls + line.trim_end_matches(['\n', '\r']).len();
        let was_cont = std::mem::replace(&mut cont, le > ls && b[le - 1] == b'\\');
        if was_cont || b.get(ls) == Some(&b'\t') {
            code(&t[..le], ls, &s, c, o);
            continue;
        }
        let k = ls + b[ls..le].iter().take_while(|&&x| x == b' ').count();
        if k >= le {
            continue;
        }
        if b[k] == b'#' {
            o.push(k, le, c.comment);
            continue;
        }
        let mut from = k;
        let mut we = k;
        while we < le && (ident_byte(b[we]) || b[we] == b'-') {
            we += 1;
        }
        if DIRECTIVES.contains(&&t[k..we]) {
            o.push(k, we, c.kw);
            from = we;
        }
        // The first `=`, `:=`, `?=`, `+=`, `!=` or `:` outside `$(…)`.
        let mut depth = 0u32;
        let mut q = from;
        let mut op = None;
        while q < le {
            let next = b.get(q + 1).copied().unwrap_or(0);
            match b[q] {
                b'(' | b'{' => depth += 1,
                b')' | b'}' => depth = depth.saturating_sub(1),
                b'#' if depth == 0 => break,
                b'=' if depth == 0 => {
                    op = Some((q, q + 1, true));
                    break;
                }
                b':' | b'?' | b'+' | b'!' if depth == 0 && next == b'=' => {
                    op = Some((q, q + 2, true));
                    break;
                }
                b':' if depth == 0 && next == b':' && b.get(q + 2) == Some(&b'=') => {
                    op = Some((q, q + 3, true));
                    break;
                }
                b':' if depth == 0 => {
                    op = Some((q, q + 1 + (next == b':') as usize, false));
                    break;
                }
                _ => {}
            }
            q += 1;
        }
        match op {
            Some((a, e, assign)) => {
                // `.PHONY:` and other special targets in keyword color.
                let color = if assign { c.key } else if t[from..a].trim_start().starts_with('.') { c.kw } else { c.func };
                o.push(from, a, color);
                o.push(a, e, c.punct);
                code(&t[..le], e, &s, c, o);
            }
            None => code(&t[..le], from, &s, c, o),
        }
    }
}

/// nginx / Apache config: the first word of each statement is a directive (block names like
/// `server` and `location` in keyword color), Apache `<Section>` tags, values as code.
fn conf(t: &str, start: usize, c: &Colors, o: &mut Out) {
    const BLOCKS: &[&str] = &["http", "server", "location", "upstream", "events", "stream", "map", "if", "types", "geo", "limit_except", "mail"];
    let s = spec(Lang::Nginx);
    let b = t.as_bytes();
    let n = b.len();
    let mut i = start;
    let mut stmt = true;
    while i < n {
        let ch = b[i];
        match ch {
            b'\n' => {
                stmt = true;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'#' => {
                let e = line_end(b, i);
                o.push(i, e, c.comment);
                i = e;
                continue;
            }
            b'{' | b'}' | b';' => {
                o.push(i, i + 1, c.punct);
                stmt = true;
                i += 1;
                continue;
            }
            _ => {}
        }
        if stmt && ch == b'<' {
            // The `>` or the line end, in one scan (`<a><b><c>…` on one line rescanned it per tag).
            let e = b[i..].iter().position(|&x| x == b'>' || x == b'\n').map_or(n, |k| i + k);
            let mut k = i + 1 + (b.get(i + 1) == Some(&b'/')) as usize;
            o.push(i, k, c.punct);
            let ns = k;
            while k < e && ident_byte(b[k]) {
                k += 1;
            }
            o.push(ns, k, c.tag);
            code(&t[..e], k, &s, c, o);
            o.push(e, (e + 1).min(n), c.punct);
            i = (e + 1).min(n);
            continue;
        }
        // The statement runs to `;`, `{`, `}`, the line end or a ` #` comment.
        let mut j = i;
        let end = loop {
            if j >= n {
                break n;
            }
            match b[j] {
                b';' | b'{' | b'}' | b'\n' => break j,
                b'#' if j > i && (b[j - 1] == b' ' || b[j - 1] == b'\t') => break j,
                q @ (b'"' | b'\'') => {
                    j += 1;
                    while j < n && b[j] != q && b[j] != b'\n' {
                        j += if b[j] == b'\\' { 2 } else { 1 };
                    }
                    if j >= n || b[j] == b'\n' {
                        break j.min(n);
                    }
                }
                _ => {}
            }
            j += 1;
        };
        let mut from = i;
        if stmt && ident_byte(ch) {
            let mut we = i;
            while we < end && (ident_byte(b[we]) || b[we] == b'-' || b[we] == b'.') {
                we += 1;
            }
            let w = &t[i..we];
            o.push(i, we, if BLOCKS.iter().any(|k| k.eq_ignore_ascii_case(w)) { c.kw } else { c.key });
            from = we;
        }
        stmt = false;
        if end <= i {
            let w = utf8_len(ch);
            o.push(i, (i + w).min(n), c.punct);
            i += w;
            continue;
        }
        code(&t[..end], from, &s, c, o);
        i = end;
    }
}

/// CSV / TSV: each column in its own color, cycling. A separator keeps its field's color, so a
/// field is one section.
fn csv(t: &str, start: usize, sep: Option<u8>, c: &Colors, o: &mut Out) {
    let b = t.as_bytes();
    let n = b.len();
    // `;` CSV (Excel in many locales) when the first line has more `;` than `,`.
    let sep = sep.unwrap_or_else(|| {
        let first = &b[start..line_end(b, start)];
        let count = |x: u8| first.iter().filter(|&&y| y == x).count();
        if count(b';') > count(b',') { b';' } else { b',' }
    });
    let cols = [c.kw, c.string, c.number, c.ctl, c.typ, c.func];
    let mut col = 0;
    let mut quoted = false;
    let mut at_field = true;
    let mut i = start;
    while i < n {
        let x = b[i];
        if at_field {
            o.push(i, n, cols[col % cols.len()]);
            at_field = false;
        }
        if quoted {
            if x == b'"' {
                if b.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                quoted = false;
            }
        } else if x == b'"' && sep != b'\t' {
            // Quoted fields may hold separators and newlines.
            quoted = true;
        } else if x == sep {
            col += 1;
            at_field = true;
        } else if x == b'\n' {
            col = 0;
            at_field = true;
        }
        i += 1;
    }
}

/// A cached highlighted layout: rebuilt only when the text, theme or font changes.
#[derive(Default)]
pub struct Cache {
    /// Hash of everything but the text, which is compared with the cached job's own copy.
    key: u64,
    /// The caller's edit counter, from `get_versioned`.
    version: Option<u64>,
    job: Option<LayoutJob>,
}

impl Cache {
    fn key(lang: Lang, dark: bool, fg: Color32, font: &FontId) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // The family too: a switch between monospace and proportional at one size kept the old font.
        (lang as u8, dark, fg.to_array(), font.size.to_bits(), &font.family).hash(&mut h);
        h.finish()
    }

    pub fn get(&mut self, text: &str, lang: Lang, dark: bool, fg: Color32, font: &FontId) -> LayoutJob {
        // Comparing with the cached copy is a memcmp: hashing the whole text every frame was the
        // main cost on a 20 MB text.
        let key = Self::key(lang, dark, fg, font);
        if self.key != key || !self.job.as_ref().is_some_and(|j| j.text == text) {
            self.job = Some(job(text, lang, &Colors::new(dark, fg), font));
            self.key = key;
        }
        self.version = None;
        self.job.clone().unwrap_or_default()
    }

    /// `get` for callers that count their edits: the same `version` (and length) means the same
    /// text, so it is not even compared. A new version is checked against the cached text.
    #[allow(dead_code)]
    pub fn get_versioned(&mut self, version: u64, text: &str, lang: Lang, dark: bool, fg: Color32, font: &FontId) -> LayoutJob {
        let same = self.version == Some(version) && self.key == Self::key(lang, dark, fg, font) && self.job.as_ref().is_some_and(|j| j.text.len() == text.len());
        if !same {
            let job = self.get(text, lang, dark, fg, font);
            self.version = Some(version);
            return job;
        }
        self.job.clone().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const FG: Color32 = Color32::from_rgb(1, 2, 3);

    fn cs() -> Colors {
        Colors::new(true, FG)
    }

    fn run(src: &str, lang: Lang) -> LayoutJob {
        job(src, lang, &cs(), &FontId::monospace(12.0))
    }

    /// Color of the first byte of the `nth` occurrence of `needle` in `src`.
    fn color_n(src: &str, lang: Lang, needle: &str, nth: usize) -> Color32 {
        let j = run(src, lang);
        let at = src.match_indices(needle).nth(nth).unwrap_or_else(|| panic!("{needle:?} not in {src:?}")).0;
        j.sections.iter().find(|s| s.byte_range.start.0 <= at && at < s.byte_range.end.0).map(|s| s.format.color).unwrap_or_else(|| panic!("no section at {at}"))
    }

    fn color(src: &str, lang: Lang, needle: &str) -> Color32 {
        color_n(src, lang, needle, 0)
    }

    fn lang(p: &str) -> Lang {
        Lang::from_path(Path::new(p))
    }

    #[test]
    fn detects_new_names_and_extensions() {
        for (p, l) in [
            ("Dockerfile", Lang::Dockerfile),
            ("Dockerfile.dev", Lang::Dockerfile),
            ("api.dockerfile", Lang::Dockerfile),
            ("Containerfile", Lang::Dockerfile),
            ("Makefile", Lang::Makefile),
            ("GNUmakefile", Lang::Makefile),
            ("rules.mk", Lang::Makefile),
            ("fix.diff", Lang::Diff),
            ("0001-fix.patch", Lang::Diff),
            (".gitignore", Lang::Ignore),
            (".dockerignore", Lang::Ignore),
            (".gitattributes", Lang::Ignore),
            ("CODEOWNERS", Lang::Ignore),
            (".editorconfig", Lang::Ini),
            (".env.local", Lang::Ini),
            ("schema.graphql", Lang::GraphQl),
            ("query.gql", Lang::GraphQl),
            ("api.proto", Lang::Proto),
            ("nginx.conf", Lang::Nginx),
            ("site.nginx", Lang::Nginx),
            ("/etc/nginx/sites-enabled/default.conf", Lang::Nginx),
            (".htaccess", Lang::Nginx),
            ("nginx-deploy.yaml", Lang::Yaml),
            ("app.conf", Lang::Ini),
            ("main.tf", Lang::Hcl),
            ("prod.tfvars", Lang::Hcl),
            ("config.hcl", Lang::Hcl),
            ("App.swift", Lang::Swift),
            ("main.dart", Lang::Dart),
            ("Main.scala", Lang::Scala),
            ("build.sbt", Lang::Scala),
            ("analysis.R", Lang::R),
            ("App.vue", Lang::Vue),
            ("App.svelte", Lang::Svelte),
            ("data.csv", Lang::Csv),
            ("data.tsv", Lang::Tsv),
            ("Cargo.lock", Lang::Toml),
            ("Gemfile", Lang::Ruby),
            ("index.html", Lang::Html),
        ] {
            assert_eq!(lang(p), l, "{p}");
        }
    }

    #[test]
    fn detects_shebang() {
        assert_eq!(Lang::from_shebang("#!/bin/bash\necho hi"), Some(Lang::Shell));
        assert_eq!(Lang::from_shebang("#!/bin/sh"), Some(Lang::Shell));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env python3\nprint(1)"), Some(Lang::Python));
        assert_eq!(Lang::from_shebang("#!/usr/bin/python3.12"), Some(Lang::Python));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env node\n"), Some(Lang::JavaScript));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env -S deno run --allow-net\n"), Some(Lang::TypeScript));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env pwsh\r\n"), Some(Lang::PowerShell));
        assert_eq!(Lang::from_shebang("#!/usr/bin/awk -f"), None);
        assert_eq!(Lang::from_shebang("echo no shebang"), None);
        assert_eq!(Lang::detect(Some(Path::new("deploy")), "#!/bin/bash\nset -e\n"), Lang::Shell);
        assert_eq!(Lang::detect(Some(Path::new("tool.py")), "#!/bin/bash\n"), Lang::Python);
        assert_eq!(Lang::detect(None, "#!/usr/bin/env node\n"), Lang::JavaScript);
        assert_eq!(Lang::detect(None, "hello"), Lang::Plain);
    }

    #[test]
    fn fence_names() {
        for (info, l) in [
            ("rust", Lang::Rust),
            ("rs", Lang::Rust),
            ("js {1,3}", Lang::JavaScript),
            ("python title=\"x.py\"", Lang::Python),
            ("rust,ignore", Lang::Rust),
            ("yml", Lang::Yaml),
            ("Dockerfile", Lang::Dockerfile),
            ("makefile", Lang::Makefile),
            ("diff", Lang::Diff),
            ("tf", Lang::Hcl),
            ("terraform", Lang::Hcl),
            ("graphql", Lang::GraphQl),
            ("bash", Lang::Shell),
            ("console", Lang::Shell),
            ("", Lang::Plain),
            ("text", Lang::Plain),
            ("nosuchlang", Lang::Plain),
        ] {
            assert_eq!(Lang::from_fence(info), l, "{info}");
        }
    }

    #[test]
    fn line_comments_for_new_languages() {
        assert_eq!(Lang::Makefile.line_comment(), Some("#"));
        assert_eq!(Lang::Hcl.line_comment(), Some("#"));
        assert_eq!(Lang::Swift.line_comment(), Some("//"));
        assert_eq!(Lang::Proto.line_comment(), Some("//"));
        assert_eq!(Lang::Csv.line_comment(), None);
        assert!(Lang::ALL.iter().enumerate().all(|(i, l)| !Lang::ALL[..i].contains(l)), "ALL has duplicates");
    }

    /// Every language on awkward input: sections in order, back to back, on char boundaries, no panic.
    #[test]
    fn sections_cover_text_for_every_language() {
        let nasty = "x = \"unterminated ${a\n'é' r#\"raw é\"# `t ${ {}` /re[/]x/ 0x1F_u8 1e-3 $# $(A) ${B}\n<script>if (a < b) {}</script>{{ x }} {#if y}\n@@ -1,2 +1 @@\n-a\n+b\n<<EOF\nbody\nEOF\nk: |\n  v\n\"\"\"\nñ # z\n``` rust\nlet\n```\n,\"q\nq\",é";
        for l in Lang::ALL {
            for src in [nasty, "", "\n", "'", "\"", "${", "#", "<", "---\n", "a{b:url(", "#{", "[x", "@m (", "\\", "\"\\", "\"\\u{", "\"\\x", "\"\\\r", "%~", "%%", "!x", "# define", "#include <", ".5", "1'", "<<<"] {
                let j = run(src, l);
                let mut at = 0;
                for s in &j.sections {
                    assert_eq!(s.byte_range.start.0, at, "{l:?} {src:?}");
                    assert!(src.is_char_boundary(s.byte_range.end.0), "{l:?} {src:?}");
                    at = s.byte_range.end.0;
                }
                assert_eq!(at, src.len(), "{l:?}");
            }
        }
    }

    #[test]
    fn large_file_is_fast_enough() {
        let line = "    let s = format!(\"{} {}\", r#\"a\"#, 'c'); // comment with \"quote\" 1_000\n";
        let src = line.repeat(10_000);
        let t = std::time::Instant::now();
        let j = run(&src, Lang::Rust);
        assert!(j.sections.len() > 10_000);
        // Generous: debug build on a slow machine. Release is a few ms.
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "{:?}", t.elapsed());
    }

    #[test]
    fn dockerfile() {
        let c = cs();
        let src = "FROM node:20 AS build\n# comment\nENV NODE_ENV=production\nRUN npm ci && echo \"$HOME/x\"\nRUN <<EOF\napt-get update # inside\nEOF\nUSER app\n";
        let l = Lang::Dockerfile;
        assert_eq!(color(src, l, "FROM"), c.kw);
        assert_eq!(color(src, l, "AS"), c.kw);
        assert_eq!(color(src, l, "20"), c.number);
        assert_eq!(color(src, l, "# comment"), c.comment);
        assert_eq!(color(src, l, "NODE_ENV"), c.key);
        assert_eq!(color(src, l, "$HOME"), c.key);
        assert_eq!(color(src, l, "/x"), c.string);
        assert_eq!(color(src, l, "apt-get"), c.string);
        assert_eq!(color(src, l, "# inside"), c.string);
        assert_eq!(color(src, l, "USER"), c.kw);
    }

    #[test]
    fn makefile() {
        let c = cs();
        let src = "CC := gcc\n.PHONY: all\nall: main.o\n\t$(CC) -o app $@ # link\n# top comment\nifeq ($(OS),Windows_NT)\nendif\n";
        let l = Lang::Makefile;
        assert_eq!(color(src, l, "CC"), c.key);
        assert_eq!(color(src, l, ":="), c.punct);
        assert_eq!(color(src, l, ".PHONY"), c.kw);
        assert_eq!(color(src, l, "all:"), c.func);
        assert_eq!(color(src, l, "$(CC)"), c.key);
        assert_eq!(color(src, l, "$@"), c.key);
        assert_eq!(color(src, l, "# link"), c.comment);
        assert_eq!(color(src, l, "# top"), c.comment);
        assert_eq!(color(src, l, "ifeq"), c.kw);
        assert_eq!(color(src, l, "$(OS)"), c.key);
    }

    #[test]
    fn diff() {
        let c = cs();
        let src = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@ fn main\n ctx\n--- removed sql comment\n+added\n\\ No newline at end of file\n";
        let l = Lang::Diff;
        assert_eq!(color(src, l, "diff --git"), c.kw);
        assert_eq!(color(src, l, "index"), c.comment);
        assert_eq!(color(src, l, "--- a/x"), c.kw);
        assert_eq!(color(src, l, "+++ b/x"), c.kw);
        assert_eq!(color(src, l, "@@ -1"), c.kw);
        assert_eq!(color(src, l, " fn main"), c.func);
        assert_eq!(color(src, l, " ctx"), FG);
        assert_eq!(color(src, l, "--- removed"), c.del);
        assert_eq!(color(src, l, "+added"), c.add);
        assert_eq!(color(src, l, "\\ No"), c.comment);
        // Without hunk headers (a pasted snippet) +/- lines still color.
        assert_eq!(color("-old\n+new\n", l, "+new"), c.add);
        assert_eq!(hunk_counts("@@ -5 +5,2 @@"), Some((1, 2)));
    }

    #[test]
    fn ignore_files() {
        let c = cs();
        let src = "# deps\nnode_modules/\n!keep.log\n*.log\n";
        let l = Lang::Ignore;
        assert_eq!(color(src, l, "# deps"), c.comment);
        assert_eq!(color(src, l, "node_modules"), FG);
        assert_eq!(color(src, l, "/"), c.punct);
        assert_eq!(color(src, l, "!"), c.ctl);
        assert_eq!(color(src, l, "*"), c.kw);
        let attrs = "*.sh text eol=lf\n*.png -diff\n";
        assert_eq!(color(attrs, l, "text"), c.key);
        assert_eq!(color(attrs, l, "eol"), c.key);
        assert_eq!(color(attrs, l, "lf"), c.string);
        assert_eq!(color(attrs, l, "-diff"), c.ctl);
    }

    #[test]
    fn graphql() {
        let c = cs();
        let src = "query GetUser($id: ID!) {\n  user(id: $id) @include(if: true) { name }\n}\n# c\n\"\"\"doc \"x\" \"\"\"\n";
        let l = Lang::GraphQl;
        assert_eq!(color(src, l, "query"), c.kw);
        assert_eq!(color(src, l, "GetUser"), c.func);
        assert_eq!(color(src, l, "$id"), c.key);
        assert_eq!(color(src, l, "ID!"), c.typ);
        assert_eq!(color(src, l, "user("), c.func);
        assert_eq!(color(src, l, "@include"), c.func);
        assert_eq!(color(src, l, "true"), c.kw);
        assert_eq!(color(src, l, "# c"), c.comment);
        assert_eq!(color(src, l, "x\""), c.string);
    }

    #[test]
    fn proto() {
        let c = cs();
        let src = "syntax = \"proto3\";\nmessage User {\n  string name = 1; // n\n  repeated int32 ids = 2;\n}\n";
        let l = Lang::Proto;
        assert_eq!(color(src, l, "syntax"), c.kw);
        assert_eq!(color(src, l, "\"proto3\""), c.string);
        assert_eq!(color(src, l, "message"), c.kw);
        assert_eq!(color(src, l, "User"), c.typ);
        assert_eq!(color(src, l, "string"), c.kw);
        assert_eq!(color(src, l, "1;"), c.number);
        assert_eq!(color(src, l, "// n"), c.comment);
        assert_eq!(color(src, l, "repeated"), c.kw);
    }

    #[test]
    fn nginx_and_apache() {
        let c = cs();
        let src = "server {\n    listen 80;\n    server_name example.com; # main\n    location /api {\n        proxy_pass http://127.0.0.1:3000;\n        set $x \"a;b\";\n    }\n}\n";
        let l = Lang::Nginx;
        assert_eq!(color(src, l, "server {"), c.kw);
        assert_eq!(color(src, l, "listen"), c.key);
        assert_eq!(color(src, l, "80"), c.number);
        assert_eq!(color(src, l, "server_name"), c.key);
        assert_eq!(color(src, l, "# main"), c.comment);
        assert_eq!(color(src, l, "location"), c.kw);
        assert_eq!(color(src, l, "proxy_pass"), c.key);
        assert_eq!(color(src, l, "$x"), c.key);
        assert_eq!(color(src, l, "b\""), c.string);
        let ap = "<VirtualHost *:80>\n  DocumentRoot \"/var/www\"\n</VirtualHost>\n";
        assert_eq!(color(ap, l, "VirtualHost"), c.tag);
        assert_eq!(color(ap, l, "DocumentRoot"), c.key);
        assert_eq!(color(ap, l, "\"/var"), c.string);
    }

    #[test]
    fn hcl() {
        let c = cs();
        let src = "resource \"aws_instance\" \"web\" {\n  ami   = \"ami-${var.region}\"\n  count = 2 # two\n  tags = { Name = \"x\" } // c\n}\n";
        let l = Lang::Hcl;
        assert_eq!(color(src, l, "resource"), c.kw);
        assert_eq!(color(src, l, "\"aws_instance\""), c.string);
        assert_eq!(color(src, l, "ami "), c.key);
        assert_eq!(color(src, l, "${"), c.kw);
        assert_eq!(color(src, l, "var."), c.kw);
        assert_eq!(color(src, l, "region"), FG);
        assert_eq!(color(src, l, "count"), c.key);
        assert_eq!(color(src, l, "2 #"), c.number);
        assert_eq!(color(src, l, "# two"), c.comment);
        assert_eq!(color(src, l, "Name"), c.key);
        assert_eq!(color(src, l, "// c"), c.comment);
    }

    #[test]
    fn swift_dart_scala_r() {
        let c = cs();
        let sw = "import SwiftUI\n@State var count: Int = 0\nfunc greet(_ name: String) -> String {\n    return \"Hi \\(name)\"\n}\nlet s = \"\"\"\nmulti \"q\"\n\"\"\"\n#if DEBUG\n";
        assert_eq!(color(sw, Lang::Swift, "import"), c.ctl);
        assert_eq!(color(sw, Lang::Swift, "@State"), c.func);
        assert_eq!(color(sw, Lang::Swift, "var"), c.kw);
        assert_eq!(color(sw, Lang::Swift, "func"), c.kw);
        assert_eq!(color(sw, Lang::Swift, "greet"), c.func);
        assert_eq!(color(sw, Lang::Swift, "\"Hi"), c.string);
        assert_eq!(color(sw, Lang::Swift, "multi"), c.string);
        assert_eq!(color(sw, Lang::Swift, "#if"), c.ctl);

        let da = "final name = 'Bob';\nprint('Hi $name, ${name.length}');\n@override\n";
        assert_eq!(color(da, Lang::Dart, "final"), c.kw);
        assert_eq!(color(da, Lang::Dart, "print"), c.func);
        assert_eq!(color(da, Lang::Dart, "'Hi"), c.string);
        assert_eq!(color(da, Lang::Dart, "$name"), c.key);
        assert_eq!(color(da, Lang::Dart, "${"), c.kw);
        assert_eq!(color(da, Lang::Dart, "length"), FG);
        assert_eq!(color(da, Lang::Dart, "@override"), c.func);

        let sc = "object Main extends App {\n  val xs = List(1, 2)\n  def f(x: Int): Int = x * 2 // c\n}\n";
        assert_eq!(color(sc, Lang::Scala, "object"), c.kw);
        assert_eq!(color(sc, Lang::Scala, "Main"), c.typ);
        assert_eq!(color(sc, Lang::Scala, "val"), c.kw);
        assert_eq!(color(sc, Lang::Scala, "List"), c.func);
        assert_eq!(color(sc, Lang::Scala, "def"), c.kw);
        assert_eq!(color(sc, Lang::Scala, "Int"), c.typ);
        assert_eq!(color(sc, Lang::Scala, "// c"), c.comment);

        let r = "# c\nf <- function(x) {\n  if (is.na(x)) return(NULL)\n  TRUE\n}\n";
        assert_eq!(color(r, Lang::R, "# c"), c.comment);
        assert_eq!(color(r, Lang::R, "function"), c.kw);
        assert_eq!(color(r, Lang::R, "if"), c.ctl);
        assert_eq!(color(r, Lang::R, "NULL"), c.kw);
        assert_eq!(color(r, Lang::R, "TRUE"), c.kw);
    }

    #[test]
    fn vue_and_svelte() {
        let c = cs();
        let vue = "<template>\n  <p :title=\"msg + 1\" @click=\"go()\">{{ count * 2 }}</p>\n</template>\n<script setup lang=\"ts\">\nconst count: number = 1 // c\n</script>\n<style scoped>\n.a { color: red; }\n</style>\n";
        let l = Lang::Vue;
        assert_eq!(color(vue, l, "template"), c.tag);
        assert_eq!(color(vue, l, ":title"), c.attr);
        assert_eq!(color(vue, l, "msg"), FG);
        assert_eq!(color(vue, l, "1\""), c.number);
        assert_eq!(color(vue, l, "go()"), c.func);
        assert_eq!(color(vue, l, "{{"), c.kw);
        assert_eq!(color(vue, l, "2 }}"), c.number);
        assert_eq!(color(vue, l, "}}"), c.kw);
        assert_eq!(color(vue, l, "const"), c.kw);
        assert_eq!(color(vue, l, "number"), c.kw);
        assert_eq!(color(vue, l, "// c"), c.comment);
        assert_eq!(color(vue, l, "color"), c.key);
        assert_eq!(color_n(vue, l, "script", 1), c.tag);

        let sv = "<script>\n  let n = 0;\n</script>\n{#if n > 1}\n<button on:click={() => n++}>{n}</button>\n{/if}\n";
        let l = Lang::Svelte;
        assert_eq!(color(sv, l, "let"), c.kw);
        assert_eq!(color(sv, l, "{#if"), c.kw);
        assert_eq!(color(sv, l, "#if"), c.ctl);
        assert_eq!(color(sv, l, "on:click"), c.attr);
        assert_eq!(color(sv, l, "{()"), c.kw);
        assert_eq!(color(sv, l, "/if"), c.ctl);
    }

    #[test]
    fn csv_columns() {
        let c = cs();
        let src = "a,b,\"c,d\",e\n1,2,3,4\n";
        let l = Lang::Csv;
        assert_eq!(color(src, l, "a"), c.kw);
        assert_eq!(color(src, l, "b"), c.string);
        assert_eq!(color(src, l, "\"c"), c.number);
        assert_eq!(color(src, l, "d\""), c.number);
        assert_eq!(color(src, l, "e"), c.ctl);
        assert_eq!(color(src, l, "1"), c.kw);
        assert_eq!(color("x;y\n", l, "y"), c.string);
        assert_eq!(color("a\tb\n", Lang::Tsv, "b"), c.string);
    }

    #[test]
    fn js_template_strings_regex_and_private_fields() {
        let c = cs();
        let l = Lang::JavaScript;
        let src = "const s = `a ${b + 1} c`; // x";
        assert_eq!(color(src, l, "`a"), c.string);
        assert_eq!(color(src, l, "${"), c.kw);
        assert_eq!(color(src, l, "b +"), FG);
        assert_eq!(color(src, l, "1}"), c.number);
        assert_eq!(color(src, l, "} c"), c.kw);
        assert_eq!(color(src, l, "c`"), c.string);
        assert_eq!(color(src, l, "// x"), c.comment);
        let nested = "x = `${a ? `in ${b}` : '}'} end`";
        assert_eq!(color(nested, l, "end"), c.string);
        let re = "const r = /\"[a-z]+/g; const s = \"x\";";
        assert_eq!(color(re, l, "[a-z]"), c.regex);
        assert_eq!(color_n(re, l, "const", 1), c.kw);
        assert_eq!(color("let x = a / b / c;", l, "b /"), FG);
        let cls = "class A { #n = 1; m() { return this.#n; } }";
        assert_eq!(color(cls, l, "1;"), c.number);
        assert_eq!(color(cls, l, "return"), c.ctl);
        let url = "const u = \"http://x\"; f()";
        assert_eq!(color(url, l, "x\""), c.string);
        assert_eq!(color(url, l, "f()"), c.func);
    }

    #[test]
    fn python_strings() {
        let c = cs();
        let l = Lang::Python;
        let src = "s = \"\"\"a\n# not comment\n\"\"\"\nx = 1";
        assert_eq!(color(src, l, "# not"), c.string);
        assert_eq!(color(src, l, "1"), c.number);
        let f = "print(f\"v={x + 1}!\")";
        assert_eq!(color(f, l, "f\""), c.string);
        assert_eq!(color(f, l, "{x"), c.kw);
        assert_eq!(color(f, l, "x +"), FG);
        assert_eq!(color(f, l, "1}"), c.number);
        assert_eq!(color(f, l, "!"), c.string);
        assert_eq!(color("f\"{{x}}\"", l, "x}}"), c.string);
        assert_eq!(color("p = rb'\\d' # c", l, "\\d"), c.string);
        assert_eq!(color("p = rb'\\d' # c", l, "# c"), c.comment);
        assert_eq!(color("@dataclass\nclass A: pass", l, "@dataclass"), c.func);
    }

    #[test]
    fn rust_raw_strings_chars_lifetimes_numbers() {
        let c = cs();
        let l = Lang::Rust;
        let src = "let s = r#\"a \"quoted\" // no\"#; let t = 1;";
        assert_eq!(color(src, l, "quoted"), c.string);
        assert_eq!(color(src, l, "// no"), c.string);
        assert_eq!(color(src, l, "1;"), c.number);
        assert_eq!(color_n(src, l, "let", 1), c.kw);
        assert_eq!(color("let p = r\"C:\\\"; x", l, "x"), FG);
        let ch = "fn f<'a>(x: &'a str) -> char { 'é' } let b = b'x'; let e = '\\u{1F600}'; let q = '\\'';";
        assert_eq!(color(ch, l, "'a>"), c.kw);
        assert_eq!(color(ch, l, "'é'"), c.string);
        assert_eq!(color(ch, l, "} let"), c.punct);
        assert_eq!(color(ch, l, "b'x'"), c.string);
        assert_eq!(color(ch, l, "'\\u"), c.string);
        assert_eq!(color(ch, l, "'\\''"), c.string);
        assert_eq!(color("'outer: loop {}", l, "loop"), c.ctl);
        assert_eq!(color("#[cfg(any(a, b))] fn x() {}", l, "fn x"), c.kw);
        assert_eq!(color("#[cfg(any(a, b))] fn x() {}", l, "b))]"), c.typ);
        assert_eq!(color("let r#type = 1;", l, "type"), FG);
        let nums = "let a = 1_000; let b = 0xFF_u8; let c = 1.5e-3; let x1 = 2;";
        assert_eq!(color(nums, l, "000;"), c.number);
        assert_eq!(color(nums, l, "u8"), c.number);
        assert_eq!(color(nums, l, "-3"), c.number);
        assert_eq!(color(nums, l, "1 ="), FG);
        assert_eq!(color("println!(\"x\")", l, "println"), c.func);
    }

    #[test]
    fn sql_any_case() {
        let c = cs();
        let l = Lang::Sql;
        let src = "Select * FROM users WHERE id = 1 -- c";
        assert_eq!(color(src, l, "Select"), c.kw);
        assert_eq!(color(src, l, "FROM"), c.kw);
        assert_eq!(color(src, l, "WHERE"), c.kw);
        assert_eq!(color(src, l, "-- c"), c.comment);
        let dash = "SELECT price-discount FROM t";
        assert_eq!(color(dash, l, "-discount"), c.punct);
        assert_eq!(color(dash, l, "discount"), FG);
        let tmp = "select * from #temp # mysql comment";
        assert_eq!(color(tmp, l, "#temp"), c.punct);
        assert_eq!(color(tmp, l, "# mysql"), c.comment);
        assert_eq!(color("x = 'it''s' -- c", l, "s'"), c.string);
    }

    #[test]
    fn shell_vars_and_heredocs() {
        let c = cs();
        let l = Lang::Shell;
        let src = "echo $# $? \"${HOME}/x $USER\" # c";
        assert_eq!(color(src, l, "$#"), c.key);
        assert_eq!(color(src, l, "$?"), c.key);
        assert_eq!(color(src, l, "${HOME}"), c.key);
        assert_eq!(color(src, l, "/x"), c.string);
        assert_eq!(color(src, l, "$USER"), c.key);
        assert_eq!(color(src, l, "# c"), c.comment);
        let hd = "cat <<'EOF' > out\nhello $x # not\nEOF\necho done";
        assert_eq!(color(hd, l, "out"), FG);
        assert_eq!(color(hd, l, "hello"), c.string);
        assert_eq!(color(hd, l, "# not"), c.string);
        assert_eq!(color(hd, l, "echo"), c.kw);
        assert_eq!(color("echo $((1 << y))\nls", l, "ls"), FG);
        assert_eq!(color("export PATH=/bin", l, "PATH"), c.key);
    }

    #[test]
    fn yaml() {
        let c = cs();
        let l = Lang::Yaml;
        let src = "base: &base\n  name: my app # comment\n  url: http://x/#frag\nuse: *base\nrun: |\n  echo key: value\n  npm test\nnext: 'it''s'\nlist:\n  - a: 1\n";
        assert_eq!(color(src, l, "base:"), c.key);
        assert_eq!(color(src, l, "&base"), c.typ);
        assert_eq!(color(src, l, "name"), c.key);
        assert_eq!(color(src, l, "my app"), c.string);
        assert_eq!(color(src, l, "# comment"), c.comment);
        assert_eq!(color(src, l, "http"), c.string);
        assert_eq!(color(src, l, "#frag"), c.string);
        assert_eq!(color(src, l, "*base"), c.typ);
        assert_eq!(color(src, l, "|"), c.ctl);
        assert_eq!(color(src, l, "echo key"), c.string);
        assert_eq!(color(src, l, "npm"), c.string);
        assert_eq!(color(src, l, "next"), c.key);
        assert_eq!(color(src, l, "a:"), c.key);
        assert_eq!(color(src, l, "1\n"), c.number);
        assert_eq!(color("k: !!str 5", l, "!!str"), c.kw);
        assert_eq!(color("k: true", l, "true"), c.kw);
    }

    #[test]
    fn json_toml_ini() {
        let c = cs();
        let js = "{\"key\": \"value\", \"n\": -1.5e3, \"b\": true} /* c */";
        assert_eq!(color(js, Lang::Json, "\"key\""), c.key);
        assert_eq!(color(js, Lang::Json, "\"value\""), c.string);
        assert_eq!(color(js, Lang::Json, "-1.5e3"), c.number);
        assert_eq!(color(js, Lang::Json, "true"), c.kw);
        assert_eq!(color(js, Lang::Json, "/* c */"), c.comment);
        assert_eq!(color("{\"u\": \"http://x\"}", Lang::Json, "x\""), c.string);

        let toml = "[server]\nport = 8080\ndesc = \"\"\"\nline [x]\n\"\"\"\npoint = { x = 1 }\n";
        assert_eq!(color(toml, Lang::Toml, "[server]"), c.tag);
        assert_eq!(color(toml, Lang::Toml, "port"), c.key);
        assert_eq!(color(toml, Lang::Toml, "8080"), c.number);
        assert_eq!(color(toml, Lang::Toml, "line"), c.string);
        assert_eq!(color(toml, Lang::Toml, "x = 1"), c.key);

        let ini = "; c\n[sec]\nkey = some value\nexport A=1\ncolor=#fff\n";
        assert_eq!(color(ini, Lang::Ini, "; c"), c.comment);
        assert_eq!(color(ini, Lang::Ini, "[sec]"), c.tag);
        assert_eq!(color(ini, Lang::Ini, "key"), c.key);
        assert_eq!(color(ini, Lang::Ini, "some value"), c.string);
        assert_eq!(color(ini, Lang::Ini, "export"), c.kw);
        assert_eq!(color(ini, Lang::Ini, "A="), c.key);
        assert_eq!(color(ini, Lang::Ini, "1\n"), c.number);
        assert_eq!(color(ini, Lang::Ini, "#fff"), c.string);
    }

    #[test]
    fn markdown_fences_and_front_matter() {
        let c = cs();
        let l = Lang::Markdown;
        let src = "---\ntitle: Hi\n---\n# T\n```rust\nlet x = 1;\n```\ntext\n~~~\nraw\n~~~\n";
        assert_eq!(color(src, l, "title"), c.key);
        assert_eq!(color(src, l, "# T"), c.kw);
        assert_eq!(color(src, l, "let"), c.kw);
        assert_eq!(color(src, l, "1;"), c.number);
        assert_eq!(color(src, l, "text"), FG);
        assert_eq!(color(src, l, "raw"), c.string);
        // A shorter or tagged fence line inside does not close the block.
        let inner = "````md\n```js\nx\n```\n````\nafter\n";
        assert_eq!(color(inner, l, "after"), FG);
    }

    #[test]
    fn html_script_body_is_javascript() {
        let c = cs();
        let src = "<script>if (a < b) { x = \"<p>\"; }</script><p>t</p>";
        assert_eq!(color(src, Lang::Html, "if"), c.ctl);
        assert_eq!(color(src, Lang::Html, "\"<p>\""), c.string);
        assert_eq!(color(src, Lang::Html, "p>t"), c.tag);
        assert_eq!(color("<x>{{ n }}</x>", Lang::Html, "{{"), c.kw);
        assert_eq!(color("<x>{{ n }}</x>", Lang::Xml, "{{"), FG);
    }

    #[test]
    fn other_fixes() {
        let c = cs();
        assert_eq!(color("Rem hello\necho x", Lang::Batch, "hello"), c.comment);
        assert_eq!(color("Get-ChildItem -Path x", Lang::PowerShell, "Get-ChildItem"), FG);
        assert_eq!(color("Get-ChildItem -Path x", Lang::PowerShell, "-Path"), c.attr);
        let kt = "val s = \"Hi $name ${a.b}\"";
        assert_eq!(color(kt, Lang::Kotlin, "$name"), c.key);
        assert_eq!(color(kt, Lang::Kotlin, "${"), c.kw);
        let rb = "puts \"a #{b} c\" # x";
        assert_eq!(color(rb, Lang::Ruby, "#{"), c.kw);
        assert_eq!(color(rb, Lang::Ruby, "b}"), FG);
        assert_eq!(color(rb, Lang::Ruby, " c\""), c.string);
        assert_eq!(color(rb, Lang::Ruby, "# x"), c.comment);
        assert_eq!(color("#include <stdio.h>\nint x;", Lang::C, "#include"), c.ctl);
        assert_eq!(color("#include <stdio.h>\nint x;", Lang::C, "int"), c.kw);
        assert_eq!(color("var s = \"\"\"\n  text \"q\"\n  \"\"\";", Lang::Java, "text"), c.string);
    }
    #[test]
    fn nested_block_comments() {
        let c = cs();
        let src = "/* a /* b */ still */ let x = 1;";
        assert_eq!(color(src, Lang::Rust, "still"), c.comment);
        assert_eq!(color(src, Lang::Rust, "let"), c.kw);
        for l in [Lang::Swift, Lang::Kotlin, Lang::Scala, Lang::Dart] {
            assert_eq!(color(src, l, "still"), c.comment, "{l:?}");
        }
        // C, Java, JS do not nest: the first `*/` closes.
        assert_eq!(color("/* a /* b */ int x;", Lang::C, "int"), c.kw);
        assert_eq!(color("/* a /* b */ var x;", Lang::JavaScript, "var"), c.kw);
        // Unterminated nesting runs to the end without panicking.
        assert_eq!(color("/* /* */ x", Lang::Rust, "x"), c.comment);
    }

    #[test]
    fn go_raw_strings() {
        let c = cs();
        let l = Lang::Go;
        let src = "p := `C:\\dir\\`\nfmt.Println(\"a\\\"b\", p)";
        assert_eq!(color(src, l, "C:"), c.string);
        assert_eq!(color(src, l, "Println"), c.func);
        assert_eq!(color(src, l, "b\""), c.string);
        assert_eq!(color(src, l, ", p"), c.punct);
        assert_eq!(color("x := `a\nb` + 1", l, "b`"), c.string);
        assert_eq!(color("r := '\\''; n := 2", l, "2"), c.number);
    }

    #[test]
    fn csharp_verbatim_and_interpolated_strings() {
        let c = cs();
        let l = Lang::CSharp;
        let src = "var p = @\"C:\\temp\\\"; var n = 1;";
        assert_eq!(color(src, l, "temp"), c.string);
        assert_eq!(color_n(src, l, "var", 1), c.kw);
        assert_eq!(color(src, l, "1;"), c.number);
        assert_eq!(color("var q = @\"say \"\"hi\"\"\"; int k;", l, "int"), c.kw);
        let i = "var s = $\"Hi {user.Name}, {{literal}} {n + 1}\";";
        assert_eq!(color(i, l, "$\"Hi"), c.string);
        assert_eq!(color(i, l, "{user"), c.kw);
        assert_eq!(color(i, l, "user"), FG);
        assert_eq!(color(i, l, "literal"), c.string);
        assert_eq!(color(i, l, "1}"), c.number);
        assert_eq!(color("var v = $@\"C:\\{dir}\\\"; int z;", l, "int"), c.kw);
        assert_eq!(color("@class = 1", l, "@class"), c.func);
        let raw = "var r = \"\"\"\nC:\\ \"x\"\n\"\"\"; int y;";
        assert_eq!(color(raw, l, "int"), c.kw);
        assert_eq!(color("#region Name\nclass A {}", l, "#region"), c.ctl);
    }

    #[test]
    fn java_kotlin_strings() {
        let c = cs();
        assert_eq!(color("String s = \"a\\\"b\"; int x;", Lang::Java, "int"), c.kw);
        assert_eq!(color("char q = '\\''; int y;", Lang::Java, "int"), c.kw);
        let kt = "val p = \"\"\"C:\\\"\"\"\nval n = \"$x\"";
        assert_eq!(color_n(kt, Lang::Kotlin, "val", 1), c.kw);
        assert_eq!(color(kt, Lang::Kotlin, "$x"), c.key);
        assert_eq!(color("val t = \"\"\"a ${b} c\"\"\"", Lang::Kotlin, "${"), c.kw);
    }

    #[test]
    fn cpp_raw_strings() {
        let c = cs();
        let l = Lang::Cpp;
        let src = "auto s = R\"x(a \")\" // no)x\"; int n = 1;";
        assert_eq!(color(src, l, "// no"), c.string);
        assert_eq!(color(src, l, "int"), c.kw);
        assert_eq!(color("auto t = u8R\"(C:\\)\"; int m;", l, "int"), c.kw);
        assert_eq!(color("auto w = L\"wide\"; int k;", l, "wide"), c.string);
        assert_eq!(color("auto w = L\"wide\"; int k;", l, "int"), c.kw);
        assert_eq!(color("int R = 2;", l, "R"), c.typ);
    }

    #[test]
    fn swift_interpolation_and_raw() {
        let c = cs();
        let l = Lang::Swift;
        let src = "let s = \"Hi \\(user.name + 1)!\"";
        assert_eq!(color(src, l, "\"Hi"), c.string);
        assert_eq!(color(src, l, "\\("), c.kw);
        assert_eq!(color(src, l, "user"), FG);
        assert_eq!(color(src, l, "1)"), c.number);
        assert_eq!(color(src, l, ")!"), c.kw);
        assert_eq!(color(src, l, "!\""), c.string);
        let raw = "let r = #\"C:\\ \"q\" \\(no)\"#; let z = 2";
        assert_eq!(color(raw, l, "no"), c.string);
        assert_eq!(color_n(raw, l, "let", 1), c.kw);
        assert_eq!(color(raw, l, "2"), c.number);
        assert_eq!(color("let x = \"a\\nb\"", l, "b\""), c.string);
    }

    #[test]
    fn dart_raw_strings() {
        let c = cs();
        let l = Lang::Dart;
        let src = "var p = r'C:\\'; var n = '$x';";
        assert_eq!(color_n(src, l, "var", 1), c.kw);
        assert_eq!(color(src, l, "$x"), c.key);
        assert_eq!(color("var q = r'$y'; int k;", l, "$y"), c.string);
    }

    #[test]
    fn php_strings_and_heredoc() {
        let c = cs();
        let l = Lang::Php;
        let src = "<?php\n$s = \"Hi $name\";\n$t = <<<EOT\nbody $x # no\nEOT;\necho 'C:\\\\';\n# c\n";
        assert_eq!(color(src, l, "$s"), c.key);
        assert_eq!(color(src, l, "$name"), c.key);
        assert_eq!(color(src, l, "<<<EOT"), c.ctl);
        assert_eq!(color(src, l, "body"), c.string);
        assert_eq!(color(src, l, "# no"), c.string);
        assert_eq!(color(src, l, "echo"), c.kw);
        assert_eq!(color(src, l, "# c"), c.comment);
    }

    #[test]
    fn ruby_block_comments_and_heredoc() {
        let c = cs();
        let l = Lang::Ruby;
        let src = "=begin\ndef not_code\n=end\ndef f\n  sql = <<~SQL\n    SELECT 1 # no\n  SQL\n  items << VALUE\nend\n";
        assert_eq!(color(src, l, "not_code"), c.comment);
        assert_eq!(color_n(src, l, "def", 1), c.kw);
        assert_eq!(color(src, l, "<<~SQL"), c.ctl);
        assert_eq!(color(src, l, "SELECT"), c.string);
        assert_eq!(color(src, l, "# no"), c.string);
        assert_eq!(color(src, l, "VALUE"), c.typ);
        assert_eq!(color("x =begin_y", l, "begin_y"), FG);
    }

    #[test]
    fn lua_long_strings_and_comments() {
        let c = cs();
        let l = Lang::Lua;
        let src = "--[==[ a ]] still ]==]\nlocal s = [[x -- y]]\nlocal t = a[1] -- c\nlocal u = [=[ ]] ]=] .. 'q'";
        assert_eq!(color(src, l, "still"), c.comment);
        assert_eq!(color(src, l, "local"), c.kw);
        assert_eq!(color(src, l, "-- y"), c.string);
        assert_eq!(color(src, l, "1]"), c.number);
        assert_eq!(color(src, l, "-- c"), c.comment);
        assert_eq!(color(src, l, "]] ]=]"), c.string);
        assert_eq!(color(src, l, ".."), c.punct);
        assert_eq!(color("--[ not long\nx = 1", l, "1"), c.number);
        assert_eq!(color("--[[ open", l, "open"), c.comment);
    }

    #[test]
    fn shell_powershell_batch_quotes() {
        let c = cs();
        let sh = "echo 'C:\\' # c\nls";
        assert_eq!(color(sh, Lang::Shell, "# c"), c.comment);
        assert_eq!(color("echo 'no $x'", Lang::Shell, "$x"), c.string);
        assert_eq!(color("RUN echo 'C:\\' && ls # c", Lang::Dockerfile, "# c"), c.comment);
        assert_eq!(color("cat << EOF\nbody\nEOF\n", Lang::Shell, "body"), c.string);

        let l = Lang::PowerShell;
        let ps = "$p = \"C:\\Users\\\"; $n = 1 # c";
        assert_eq!(color(ps, l, "$n"), c.key);
        assert_eq!(color(ps, l, "# c"), c.comment);
        assert_eq!(color("$s = \"a`\"b $name\"; $z", l, "$name"), c.key);
        assert_eq!(color("$s = \"a`\"b $name\"; $z", l, "b "), c.string);
        assert_eq!(color("$q = 'it''s $no'", l, "$no"), c.string);
        let here = "$h = @\"\nline \"quoted\" # x\n\"@\nWrite-Host $h";
        assert_eq!(color(here, l, "# x"), c.string);
        assert_eq!(color(here, l, "quoted"), c.string);
        assert_eq!(color(here, l, "Write-Host"), FG);
        assert_eq!(color("<# block\ncomment #>\n$a", l, "comment"), c.comment);

        assert_eq!(color("echo \"C:\\dir\\\" & set X=1", Lang::Batch, "set"), c.kw);
    }

    #[test]
    fn css_string_escapes() {
        let c = cs();
        let src = ".a::before { content: \"\\\"\"; color: red; }";
        assert_eq!(color(src, Lang::Css, "color"), c.attr);
        assert_eq!(color(src, Lang::Css, "red"), c.cssval);
        assert_eq!(color("a { content: \"x\n} b { color: red }", Lang::Css, "b {"), c.sel);
    }

    #[test]
    fn typescript_template_with_escapes() {
        let c = cs();
        let l = Lang::TypeScript;
        let src = "const s: string = `a \\` \\${no} ${yes}`; let n = 1;";
        assert_eq!(color(src, l, "no"), c.string);
        assert_eq!(color(src, l, "${yes"), c.kw);
        assert_eq!(color(src, l, "let"), c.kw);
        assert_eq!(color("const q = 'it\\'s'; let m = 2;", l, "2"), c.number);
    }

    #[test]
    fn escapes_have_their_own_color() {
        let c = cs();
        let src = "let s = \"a\\nb \\u{1F600} \\x41z\";";
        assert_eq!(color(src, Lang::Rust, "\\n"), c.esc);
        assert_eq!(color(src, Lang::Rust, "b \\u"), c.string);
        assert_eq!(color(src, Lang::Rust, "\\u{"), c.esc);
        assert_eq!(color(src, Lang::Rust, "600}"), c.esc);
        assert_eq!(color(src, Lang::Rust, "41z"), c.esc);
        assert_eq!(color(src, Lang::Rust, "z\""), c.string);
        // Python raw strings: `\d` is not an escape, but `\"` still does not close.
        let py = "p = r\"\\d\\\"x\" ; s = \"\\t\" # c";
        assert_eq!(color(py, Lang::Python, "\\d"), c.string);
        assert_eq!(color(py, Lang::Python, "x\""), c.string);
        assert_eq!(color(py, Lang::Python, "\\t"), c.esc);
        assert_eq!(color(py, Lang::Python, "# c"), c.comment);
        assert_eq!(color("s = \"\\N{DASH} x\"", Lang::Python, "H}"), c.esc);
        assert_eq!(color("s = \"\\N{DASH} x\"", Lang::Python, " x"), c.string);
        // Octal and PowerShell backtick escapes.
        assert_eq!(color("char *s = \"\\0123\";", Lang::C, "3\""), c.string);
        assert_eq!(color("char *s = \"\\0123\";", Lang::C, "12"), c.esc);
        assert_eq!(color("$s = \"a`tb\"", Lang::PowerShell, "`t"), c.esc);
        assert_eq!(color("$s = \"a`tb\"", Lang::PowerShell, "b\""), c.string);
        // Template literals, JSON, YAML, TOML and CSS strings.
        assert_eq!(color("x = `a\\n${b}`", Lang::JavaScript, "\\n"), c.esc);
        assert_eq!(color("{\"k\\\"ey\": \"v\\u00e9\"}", Lang::Json, "\\\"ey"), c.esc);
        assert_eq!(color("{\"k\\\"ey\": \"v\\u00e9\"}", Lang::Json, "ey"), c.key);
        assert_eq!(color("{\"k\\\"ey\": \"v\\u00e9\"}", Lang::Json, "\\u00e9"), c.esc);
        assert_eq!(color("a: \"x\\ty\"\nb: 'c\\d'", Lang::Yaml, "\\t"), c.esc);
        assert_eq!(color("a: \"x\\ty\"\nb: 'c\\d'", Lang::Yaml, "\\d"), c.string);
        assert_eq!(color("p = 'C:\\dir'\nq = \"\\n\"", Lang::Toml, "\\dir"), c.string);
        assert_eq!(color("p = 'C:\\dir'\nq = \"\\n\"", Lang::Toml, "\\n"), c.esc);
        assert_eq!(color("a::after { content: \"\\201C\"; }", Lang::Css, "\\201C"), c.esc);
        // Go raw strings and C# verbatim strings have none.
        assert_eq!(color("p := `a\\n`", Lang::Go, "\\n"), c.string);
        assert_eq!(color("var p = @\"C:\\new\";", Lang::CSharp, "\\new"), c.string);
        // Light theme escape color is Light+'s.
        let light = Colors::new(false, FG);
        assert_eq!(light.esc, Color32::from_rgb(0xee, 0, 0));
    }

    #[test]
    fn comments_right_after_a_number_or_word() {
        let c = cs();
        assert_eq!(color("x = 1# note", Lang::Python, "# note"), c.comment);
        assert_eq!(color("x = a# note", Lang::Ruby, "# note"), c.comment);
        assert_eq!(color("local x=1--note", Lang::Lua, "--note"), c.comment);
        assert_eq!(color("select 1--note", Lang::Sql, "--note"), c.comment);
        // Shell words keep `#`, Batch `rem` needs a word start.
        assert_eq!(color("echo a#b", Lang::Shell, "#b"), c.punct);
        assert_eq!(color("set item rem", Lang::Batch, "rem"), FG);
        assert_eq!(color("$a = 1 //c", Lang::Php, "//c"), c.comment);
        assert_eq!(color("$a = $b//c", Lang::Php, "//c"), c.comment);
    }

    #[test]
    fn numbers_with_separators_and_leading_dots() {
        let c = cs();
        let cpp = "int n = 1'000'000; char q = 'x';";
        assert_eq!(color(cpp, Lang::Cpp, "000;"), c.number);
        assert_eq!(color(cpp, Lang::Cpp, "'x'"), c.string);
        assert_eq!(color("int h = 0xFF'FF;", Lang::C, "FF;"), c.number);
        assert_eq!(color("x = .5 + a.b", Lang::JavaScript, ".5"), c.number);
        assert_eq!(color("x = .5 + a.b", Lang::JavaScript, "b"), FG);
        assert_eq!(color("for i in 0..5 {}", Lang::Rust, "5"), c.number);
        assert_eq!(color("for i in 0..5 {}", Lang::Rust, ".5"), c.punct);
        assert_eq!(color("v = 1_000.5e-3j", Lang::Python, "e-3j"), c.number);
    }

    #[test]
    fn preprocessor_like_dark_plus() {
        let c = cs();
        let l = Lang::C;
        let src = "#include <stdio.h>\n#  define MAX(a, b) ((a) > (b))\n#define N 10 // ten\n#endif /* x */\n#error stop here\nint x;";
        assert_eq!(color(src, l, "#include"), c.ctl);
        assert_eq!(color(src, l, "<stdio.h>"), c.string);
        assert_eq!(color(src, l, "#  define"), c.ctl);
        assert_eq!(color(src, l, "MAX"), c.func);
        assert_eq!(color(src, l, "N 10"), c.kw);
        assert_eq!(color(src, l, "10"), c.number);
        assert_eq!(color(src, l, "// ten"), c.comment);
        assert_eq!(color(src, l, "/* x */"), c.comment);
        assert_eq!(color(src, l, "stop"), c.string);
        assert_eq!(color(src, l, "int"), c.kw);
        assert_eq!(color("#include \"my.h\"\n", l, "\"my.h\""), c.string);
        assert_eq!(color("#region Big part\n#endregion\n", Lang::CSharp, "Big"), FG);
        assert_eq!(color("#region Big part\n#endregion\n", Lang::CSharp, "#endregion"), c.ctl);
    }

    #[test]
    fn function_names_after_def_keywords() {
        let c = cs();
        assert_eq!(color("fn parse<T>(x: T) {}", Lang::Rust, "parse"), c.func);
        assert_eq!(color("fn parse<T>(x: T) {}", Lang::Rust, "T>"), c.typ);
        assert_eq!(color("func (r *R) Name() {}", Lang::Go, "R)"), c.typ);
        assert_eq!(color("function\n  go2() {}", Lang::JavaScript, "go2"), c.func);
        assert_eq!(color("let f = function () {}; x", Lang::JavaScript, "x"), FG);
    }

    #[test]
    fn shell_here_string_is_not_a_heredoc() {
        let c = cs();
        let src = "cat <<< \"HELLO\"\necho done";
        assert_eq!(color(src, Lang::Shell, "echo"), c.kw);
        assert_eq!(color(src, Lang::Shell, "HELLO"), c.string);
        // PHP `<<<EOT` still is one.
        let php = "$s = <<<EOT\nbody $x\nEOT;\necho 1;";
        assert_eq!(color(php, Lang::Php, "body"), c.string);
        assert_eq!(color(php, Lang::Php, "echo"), c.kw);
    }

    #[test]
    fn batch_variables_and_labels() {
        let c = cs();
        let l = Lang::Batch;
        let src = "@echo off\nset P=%~dp0\nfor %%f in (*.txt) do echo %%f %1 !N!\n:loop\necho %PATH:~0,5% 50%% ok!\ngoto :loop";
        assert_eq!(color(src, l, "@"), c.punct);
        assert_eq!(color(src, l, "echo off"), c.kw);
        assert_eq!(color(src, l, "%~dp0"), c.key);
        assert_eq!(color(src, l, "%%f in"), c.key);
        assert_eq!(color(src, l, "%1"), c.key);
        assert_eq!(color(src, l, "!N!"), c.key);
        assert_eq!(color(src, l, ":loop"), c.func);
        assert_eq!(color(src, l, "%PATH"), c.key);
        assert_eq!(color(src, l, "5% "), c.key);
        assert_eq!(color(src, l, "ok!"), FG);
    }

    #[test]
    fn css_selectors_properties_and_values() {
        let c = cs();
        let l = Lang::Css;
        let src = "a.btn:hover > #main, [type=\"text\"] {\n  color: #fff !important;\n  margin: -1px .5em 0;\n  background: url(//cdn.x/i.png) no-repeat;\n  --gap: 4px;\n  width: calc(var(--gap) * 2);\n}\n@media screen and (max-width: 600px) {\n  .card { display: none }\n}";
        assert_eq!(color(src, l, "a.btn"), c.sel);
        assert_eq!(color(src, l, ":hover"), c.sel);
        assert_eq!(color(src, l, "#main"), c.sel);
        assert_eq!(color(src, l, "type"), c.attr);
        assert_eq!(color(src, l, "\"text\""), c.string);
        assert_eq!(color(src, l, "color"), c.attr);
        assert_eq!(color(src, l, "#fff"), c.cssval);
        assert_eq!(color(src, l, "!important"), c.kw);
        assert_eq!(color(src, l, "-1px"), c.number);
        assert_eq!(color(src, l, ".5em"), c.number);
        assert_eq!(color(src, l, "url"), c.func);
        assert_eq!(color(src, l, "//cdn"), c.string);
        assert_eq!(color(src, l, "no-repeat"), c.cssval);
        assert_eq!(color(src, l, "--gap:"), c.attr);
        assert_eq!(color(src, l, "calc"), c.func);
        assert_eq!(color_n(src, l, "--gap", 1), c.key);
        assert_eq!(color(src, l, "@media"), c.ctl);
        assert_eq!(color(src, l, "screen"), c.cssval);
        assert_eq!(color(src, l, "and"), c.kw);
        assert_eq!(color(src, l, "max-width"), c.attr);
        assert_eq!(color(src, l, "600px"), c.number);
        assert_eq!(color(src, l, ".card"), c.sel);
        assert_eq!(color(src, l, "display"), c.attr);
        assert_eq!(color(src, l, "none"), c.cssval);
        // SCSS: nested selectors, variables, `//` comments, interpolation.
        let scss = "$main: #333;\n.nav {\n  // note\n  &:hover { color: $main; }\n  .item-#{$i} { width: 10% }\n}";
        assert_eq!(color(scss, l, "$main:"), c.attr);
        assert_eq!(color(scss, l, "// note"), c.comment);
        assert_eq!(color(scss, l, ":hover"), c.sel);
        assert_eq!(color_n(scss, l, "$main", 1), c.key);
        assert_eq!(color(scss, l, "#{"), c.kw);
        assert_eq!(color(scss, l, "width"), c.attr);
        assert_eq!(color(scss, l, "10%"), c.number);
        // Light+ property names are red, values blue.
        let light = Colors::new(false, FG);
        assert_eq!(light.attr, Color32::from_rgb(0xe5, 0, 0));
        assert_eq!(light.cssval, Color32::from_rgb(0x04, 0x51, 0xa5));
    }

    #[test]
    fn more_file_types() {
        for (p, l) in [
            ("Justfile", Lang::Makefile),
            ("CMakeLists.txt", Lang::Shell),
            ("toolchain.cmake", Lang::Shell),
            ("BUILD.bazel", Lang::Python),
            ("Tiltfile", Lang::Python),
            ("main.jl", Lang::Python),
            ("player.gd", Lang::Python),
            ("mix.exs", Lang::Ruby),
            ("app.gemspec", Lang::Ruby),
            ("script.pl", Lang::Shell),
            ("main.zig", Lang::C),
            ("shader.frag", Lang::C),
            ("View.m", Lang::C),
            ("View.mm", Lang::Cpp),
            ("kernel.cu", Lang::Cpp),
            ("sketch.ino", Lang::Cpp),
            ("page.erb", Lang::Html),
            ("index.hbs", Lang::Html),
            ("base.jinja2", Lang::Html),
            ("Index.cshtml", Lang::Html),
            ("style.sass", Lang::Css),
            ("site.webmanifest", Lang::Json),
            ("points.geojson", Lang::Json),
            ("terraform.tfstate", Lang::Json),
            ("Main.storyboard", Lang::Xml),
            ("app.service", Lang::Ini),
            ("my.cnf", Lang::Ini),
            ("pubspec.lock", Lang::Yaml),
            (".clang-format", Lang::Yaml),
            ("report.Rmd", Lang::Markdown),
            ("build.gradle", Lang::Java),
            ("build.gradle.kts", Lang::Kotlin),
        ] {
            assert_eq!(lang(p), l, "{p}");
        }
        for (info, l) in [("perl", Lang::Shell), ("elixir", Lang::Ruby), ("julia", Lang::Python), ("objc", Lang::C), ("cuda", Lang::Cpp), ("jinja", Lang::Html), ("cmake", Lang::Shell), ("groovy", Lang::Java), ("scss", Lang::Css), ("hbs", Lang::Html)] {
            assert_eq!(Lang::from_fence(info), l, "{info}");
        }
        assert_eq!(Lang::from_shebang("#!/usr/bin/env perl\n"), Some(Lang::Shell));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env elixir\n"), Some(Lang::Ruby));
        assert_eq!(Lang::from_shebang("#!/usr/bin/env julia\n"), Some(Lang::Python));
    }
    #[test]
    fn shell_command_substitution_keeps_its_quotes() {
        let c = cs();
        let l = Lang::Shell;
        let src = "X=\"$(f \"a\")b\" # c";
        assert_eq!(color(src, l, "$("), c.key);
        assert_eq!(color(src, l, "a\")"), c.string);
        assert_eq!(color(src, l, "b\""), c.string);
        assert_eq!(color(src, l, "# c"), c.comment);
        // Single quotes stay raw.
        assert_eq!(color("echo '$(x)' y", l, "x)"), c.string);
    }

    #[test]
    fn groups_skip_comments_and_stop_far_away() {
        assert_eq!(group_end(b"{ /* } */ }", 1, true, b'{', b'}'), Some(10));
        assert_eq!(group_end(b"(ls /*) x", 1, true, b'(', b')'), Some(6));
        let far = format!("{}}}", " ".repeat(MAX_GROUP + 10));
        assert_eq!(group_end(far.as_bytes(), 0, true, b'{', b'}'), None);
        assert_eq!(group_end(b"{ /* never closed", 1, true, b'{', b'}'), None);
    }

    /// The shared walk gives exactly `group_scan`'s answers: random texts over the bytes that
    /// matter, starts in increasing order (as the lexers ask) and random prefixes, a tiny bound.
    #[test]
    fn group_walk_answers_like_a_scan() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |m: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m as u64) as usize
        };
        let alphabet = b"{}()\"'`\\/*\nx";
        for round in 0..3000 {
            let len = 1 + rnd(60);
            let text: Vec<u8> = (0..len).map(|_| alphabet[rnd(alphabet.len())]).collect();
            let max = 1 + rnd(12);
            let (open, close) = if round % 2 == 0 { (b'{', b'}') } else { (b'(', b')') };
            let ml = rnd(2) == 0;
            let mut w = Walk::new(open, close, ml);
            let mut from = 0;
            while from <= len {
                let l = from + rnd(len + 1 - from);
                let b = &text[..l];
                let want = group_scan(b, from, ml, open, close, max);
                let got = w.query(b, len, from, l.min(from + max));
                assert_eq!(got, want, "{:?} from {from} len {l} max {max} ml {ml}", String::from_utf8_lossy(&text));
                from += rnd(3);
                if rnd(4) == 0 {
                    from += 1;
                }
            }
        }
    }

    /// A long line of `/[` (regex starts whose class never closes) and markup full of unclosed
    /// `{` / `{{"` were rescanned from every byte: seconds on 200 KB.
    #[test]
    fn unclosed_regexes_and_braces_stay_linear() {
        for (tok, l) in [("/[", Lang::JavaScript), ("(/[", Lang::TypeScript), ("{{\"", Lang::Vue), ("{\"", Lang::Svelte), ("{", Lang::Html), ("{{", Lang::Svelte), ("`${", Lang::JavaScript), ("f\"{", Lang::Python)] {
            let src = tok.repeat(200_000 / tok.len());
            let t = std::time::Instant::now();
            assert_covers(&src, l);
            assert!(t.elapsed() < std::time::Duration::from_secs(2), "{l:?} {tok:?}: {:?}", t.elapsed());
        }
        let c = cs();
        assert_eq!(color("x = /[/]/g; y = /a\\/b/;", Lang::JavaScript, "/[/]/g"), c.regex);
        assert_eq!(color("x = /a\\/b/; z", Lang::JavaScript, "/a"), c.regex);
        assert_eq!(color("<p>{{ a }} {{ \"b\" }}</p>", Lang::Vue, "a }}"), c.plain);
        assert_eq!(color("<p>{{ a }} {{ \"b\" }}</p>", Lang::Vue, "\"b\""), c.string);
    }

    #[test]
    fn html_entities_need_their_semicolon() {
        let c = cs();
        let src = "<p>a&b &amp; &#169; &#x1F600; &#; a && b</p>";
        assert_eq!(color(src, Lang::Html, "&b"), FG);
        assert_eq!(color(src, Lang::Html, "&amp;"), c.kw);
        assert_eq!(color(src, Lang::Html, "&#169;"), c.kw);
        assert_eq!(color(src, Lang::Html, "&#x1F600;"), c.kw);
        assert_eq!(color(src, Lang::Html, "&#;"), FG);
        assert_eq!(color(src, Lang::Html, "&&"), FG);
        assert_eq!(entity_end(b"&amp;", 0), Some(5));
        assert_eq!(entity_end(b"&", 0), None);
        assert_eq!(entity_end(b"&#1#2;", 0), None);
    }

    #[test]
    fn markdown_link_text_is_the_last_bracket() {
        let c = cs();
        let l = Lang::Markdown;
        let src = "see [a] [b](u) and [c] end\n";
        assert_eq!(color(src, l, "[a]"), FG);
        assert_eq!(color(src, l, "[b]"), c.key);
        assert_eq!(color(src, l, "(u)"), c.func);
        assert_eq!(color(src, l, "[c]"), FG);
        // Many brackets on one line stay quick (each `]` is looked for once).
        let many = "[x ".repeat(20000);
        let _ = run(&many, l);
    }

    fn assert_covers(src: &str, l: Lang) {
        let j = run(src, l);
        let mut at = 0;
        for s in &j.sections {
            assert_eq!(s.byte_range.start.0, at, "{l:?} {src:?}");
            assert!(src.is_char_boundary(s.byte_range.end.0), "{l:?} {src:?}");
            at = s.byte_range.end.0;
        }
        assert_eq!(at, src.len(), "{l:?} {src:?}");
    }

    /// Found by fuzzing: escapes before a multi-byte character, unclosed Vue directive values.
    #[test]
    fn multibyte_characters_are_never_cut() {
        assert_covers("a\\é\n\\😀", Lang::Ignore);
        assert_covers("<a @x=\"~\u{302}", Lang::Vue);
        assert_covers("<a :x='é", Lang::Vue);
        assert_eq!(color("*.log\nfoo\\ bar\n", Lang::Ignore, "\\ "), cs().string);
    }

    /// Long runs of one token were rescanned from each byte (Swift `#`, CSS `-` and `url(`,
    /// YAML `>`, nginx `<tag>`): seconds to minutes on a 200 KB file.
    #[test]
    fn long_runs_stay_linear() {
        for (tok, l) in [("#", Lang::Swift), ("-", Lang::Css), ("url(", Lang::Css), ("> ", Lang::Yaml), ("<a>", Lang::Nginx)] {
            let src = format!("a {{ b: {} }}\n", tok.repeat(100_000 / tok.len()));
            let t = std::time::Instant::now();
            assert_covers(&src, l);
            assert!(t.elapsed() < std::time::Duration::from_secs(3), "{l:?} {tok:?}: {:?}", t.elapsed());
        }
        // Colors unchanged: dashes are punctuation, `url(x)` a string, `|` a block scalar.
        let c = cs();
        assert_eq!(color("a { b: -- ; }", Lang::Css, "--"), c.punct);
        assert_eq!(color("a { b: url(x.png) }", Lang::Css, "x.png"), c.string);
        assert_eq!(color("k: |  # c\n  text\n", Lang::Yaml, "text"), c.string);
        assert_eq!(color("k: > x\n", Lang::Yaml, "x"), c.string);
    }

    #[test]
    fn content_shows_the_language_of_unnamed_files() {
        for (text, l) in [
            ("<?xml version=\"1.0\"?>\n<a/>", Some(Lang::Xml)),
            ("\u{feff}  <!DOCTYPE html>\n<html></html>", Some(Lang::Html)),
            ("<html lang=\"vi\">", Some(Lang::Html)),
            ("<?php echo 1;", Some(Lang::Php)),
            ("diff --git a/x b/x\nindex 1..2\n", Some(Lang::Diff)),
            ("--- a/x\n+++ b/x\n@@ -1 +1 @@\n", Some(Lang::Diff)),
            ("From 0123abcd Mon Sep 17 00:00:00 2001\nFrom: A\n", Some(Lang::Diff)),
            ("{\n  \"a\": 1\n}\n", Some(Lang::Json)),
            ("{}", Some(Lang::Json)),
            ("[{\"a\": 1}]", Some(Lang::Json)),
            ("[ 1, 2 ]", Some(Lang::Json)),
            ("# -*- mode: python -*-\nx = 1", Some(Lang::Python)),
            ("// -*- C++ -*-\n", Some(Lang::Cpp)),
            ("; -*- coding: utf-8; mode: sh -*-\n", Some(Lang::Shell)),
            // Not sure signs: INI sections, Markdown, prose, a JSON start that is not closed.
            ("[section]\nkey = 1\n", None),
            ("[ ] todo\n- [x] done", None),
            ("{ not json }", None),
            ("{\"a\": 1,\n", None),
            ("--- a\nb", None),
            ("-*- coding: utf-8 -*-", None),
            ("Xin chào thế giới — ghi chú", None),
            ("é", None),
            ("", None),
        ] {
            assert_eq!(Lang::from_content(text), l, "{text:?}");
        }
        assert_eq!(Lang::detect(Some(Path::new("LICENSE")), "{\"a\": 1}"), Lang::Json);
        assert_eq!(Lang::detect(Some(Path::new("x.rs")), "{\"a\": 1}"), Lang::Rust);
        assert_eq!(Lang::detect(None, "#!/bin/sh\n<?xml"), Lang::Shell);
    }

    #[test]
    fn cache_follows_the_font_family() {
        let mut cache = Cache::default();
        let a = cache.get("x", Lang::Plain, true, FG, &FontId::monospace(12.0));
        let b = cache.get("x", Lang::Plain, true, FG, &FontId::proportional(12.0));
        assert_ne!(a.sections[0].format.font_id, b.sections[0].format.font_id);
    }

    #[test]
    fn rust_script_shebang_is_a_comment() {
        let c = cs();
        let src = "#!/usr/bin/env -S cargo +nightly -Zscript\nfn main() { let v = [1]; }\n#![allow(x)]\n";
        assert_eq!(color(src, Lang::Rust, "cargo"), c.comment);
        assert_eq!(color(src, Lang::Rust, "fn"), c.kw);
        assert_eq!(color(src, Lang::Rust, "#![allow"), c.typ);
        assert_eq!(color("#![no_std]\nfn x() {}", Lang::Rust, "no_std"), c.typ);
    }

    #[test]
    fn cache_rebuilds_on_text_and_version_changes() {
        let f = FontId::monospace(12.0);
        let mut cache = Cache::default();
        assert_eq!(cache.get("let", Lang::Rust, true, FG, &f).sections[0].format.color, cs().kw);
        // Same length, other text: compared, so rebuilt.
        assert_eq!(cache.get("abc", Lang::Rust, true, FG, &f).sections[0].format.color, FG);
        assert_eq!(cache.get("abc", Lang::Rust, true, FG, &f).text, "abc");
        assert_eq!(cache.get_versioned(1, "fn", Lang::Rust, true, FG, &f).text, "fn");
        assert_eq!(cache.get_versioned(2, "x y", Lang::Rust, true, FG, &f).text, "x y");
        // Same version and length: trusted.
        assert_eq!(cache.get_versioned(2, "x y", Lang::Rust, true, FG, &f).text, "x y");
        // A theme change rebuilds even at the same version.
        assert_eq!(cache.get_versioned(2, "x y", Lang::Rust, false, FG, &f).sections[0].format.color, FG);
        assert_eq!(cache.get_versioned(3, "let", Lang::Rust, false, FG, &f).sections[0].format.color, Colors::new(false, FG).kw);
    }
}
