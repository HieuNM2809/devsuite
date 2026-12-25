//! Extras for the native API tool (Relay): import of Postman collections and environments,
//! OpenAPI / Swagger files (JSON or YAML), Insomnia and Hoppscotch exports, browser HAR files,
//! `.http` files and `.env` files;
//! Postman export; a request history kept on disk and grouped by day, a line diff of two
//! responses, request timing phases, and live WebSocket / Server-Sent Events sessions.

use crate::i18n::{t as tr, tf};
use eframe::egui;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

fn uid() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("i{:x}{n:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos())
}

fn kv(key: &str, value: &str, description: &str, enabled: bool) -> Value {
    json!({ "key": key, "value": value, "description": description, "enabled": enabled })
}

/// A JSON value as plain text: strings as they are, null as empty.
fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        o => o.to_string(),
    }
}

/// A description that may be a string or `{ content }`.
fn desc_of(v: &Value) -> String {
    v.as_str().map(str::to_string).or_else(|| v["content"].as_str().map(str::to_string)).unwrap_or_default()
}

fn request(name: &str, method: &str, url: &str) -> Value {
    json!({ "id": uid(), "type": "request", "name": name, "method": method, "url": url, "description": "",
            "headers": [], "params": [], "pathVars": [],
            "body": { "mode": "none", "raw": "", "rawLang": "json", "formdata": [], "urlencoded": [], "graphql": { "query": "", "variables": "" } },
            "auth": { "type": "inherit" } })
}

fn folder(name: &str) -> Value {
    json!({ "id": uid(), "type": "folder", "name": name, "items": [], "auth": { "type": "inherit" }, "open": false })
}

fn collection(name: &str) -> Value {
    json!({ "id": uid(), "type": "collection", "name": name, "items": [], "open": true, "variables": [], "auth": { "type": "none" } })
}

/// `:name` path variables of a URL (ignoring the query and `{{vars}}`).
fn path_vars(url: &str, known: &[Value]) -> Vec<Value> {
    let base = url.split(['?', '#']).next().unwrap_or("");
    let mut seen = HashSet::new();
    let mut out = vec![];
    for seg in base.split('/') {
        if let Some(n) = seg.strip_prefix(':').filter(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')) {
            if seen.insert(n.to_string()) {
                out.push(known.iter().find(|k| k["key"] == n).cloned().unwrap_or_else(|| kv(n, "", "", true)));
            }
        }
    }
    out
}

fn query_rows(url: &str) -> Vec<Value> {
    let Some(q) = url.split_once('?').map(|x| x.1) else { return vec![] };
    q.split('#').next().unwrap_or("").split('&').filter(|s| !s.is_empty()).map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        kv(k, v, "", true)
    }).collect()
}

/// `s` with `f` applied to what is outside its `{{variables}}`.
fn outside_vars(s: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (a, b, _) in var_spans(s) {
        out.push_str(&f(&s[at..a]));
        out.push_str(&s[a..b]);
        at = b;
    }
    out.push_str(&f(&s[at..]));
    out
}

/// A key or value from the params table as the URL holds it: `#` would start the fragment, `&`
/// the next param and, in a key, `=` its value. The rest stays as typed.
fn query_text(s: &str, key: bool) -> String {
    outside_vars(s, |t| {
        let t = t.replace('#', "%23").replace('&', "%26");
        if key { t.replace('=', "%3D") } else { t }
    })
}

/// A parameter's name or value another app keeps as plain text (and encodes when it sends it),
/// as Relay's URL needs it: `+` and a `%` that starts no `%XX` are encoded too. An escape already
/// there stays, as Insomnia and Hoppscotch leave it.
fn plain_query(s: &str, key: bool) -> String {
    outside_vars(&query_text(s, key), |t| {
        let b = t.as_bytes();
        let hex = |i: usize| b.get(i).is_some_and(u8::is_ascii_hexdigit);
        let mut out = String::with_capacity(t.len());
        for (i, c) in t.char_indices() {
            match c {
                '+' => out.push_str("%2B"),
                '%' if !(hex(i + 1) && hex(i + 2)) => out.push_str("%25"),
                c => out.push(c),
            }
        }
        out
    })
}

/// Imported parameter rows with their text as the URL holds it (see [`plain_query`]).
fn plain_params(mut rows: Vec<Value>) -> Vec<Value> {
    for r in &mut rows {
        r["key"] = json!(plain_query(r["key"].as_str().unwrap_or(""), true));
        r["value"] = json!(plain_query(r["value"].as_str().unwrap_or(""), false));
    }
    rows
}

/// What an import produced.
pub enum Imported {
    Collection(Value),
    Environment(Value),
    Globals(Vec<Value>),
}

/// Reads a Postman collection (v2.0 / v2.1), a Postman environment or globals file, or an
/// OpenAPI 3 / Swagger 2 document, as JSON or YAML; also Insomnia, Hoppscotch, HAR, `.http`
/// and `.env` files.
pub fn import_text(text: &str, file_name: &str) -> Result<Imported, String> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Err(tr("Không có gì để nhập").into());
    }
    let stem = import_stem(file_name);
    let ext = file_name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
    // A VS Code REST Client / JetBrains HTTP Client file.
    if ext == "http" || ext == "rest" {
        return http_file(text, stem).map(Imported::Collection);
    }
    let j: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(je) => {
            // A `.env` file (KEY=value lines) becomes an environment.
            if let Some(rows) = dotenv_rows(text) {
                let name = file_name.trim().trim_start_matches('.');
                return Ok(Imported::Environment(json!({ "id": uid(), "name": if name.is_empty() { ".env" } else { name }, "values": rows })));
            }
            match yaml(text) {
                Ok(v) if v.is_object() => v,
                // `.http` text saved under another name (or pasted).
                _ if looks_like_http(text) => return http_file(text, stem).map(Imported::Collection),
                // YAML's own message (with its line), not what the JSON reader made of it.
                Err(ye) if ext == "yaml" || ext == "yml" => return Err(tf(format!("Không đọc được YAML: {ye}"))),
                _ => return Err(tf(format!("Không phải JSON hay YAML mà Relay đọc được ({je})"))),
            }
        }
    };
    if j["log"]["entries"].is_array() {
        return har(&j, stem).map(Imported::Collection);
    }
    if j["_type"] == "export" && j["resources"].is_array() {
        return insomnia(&j, stem).map(Imported::Collection);
    }
    if j["info"].is_object() && j["item"].is_array() {
        let schema = j["info"]["schema"].as_str().unwrap_or("v2");
        if !schema.contains("v2") {
            return Err(tr("Chỉ nhập được Postman Collection v2.0 / v2.1").into());
        }
        let name = j["info"]["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(if stem.is_empty() { "Imported" } else { stem });
        let mut c = collection(name);
        c["description"] = json!(desc_of(&j["info"]["description"]));
        c["items"] = Value::Array(j["item"].as_array().unwrap().iter().map(postman_item).collect());
        c["auth"] = if j["auth"].is_object() { postman_auth(&j["auth"]) } else { json!({ "type": "none" }) };
        c["variables"] = Value::Array(j["variable"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|v| kv(v["key"].as_str().unwrap_or(""), &text_of(&v["value"]), "", v["disabled"].as_bool() != Some(true))).collect());
        return Ok(Imported::Collection(c));
    }
    if j["values"].is_array() && !j["name"].is_null() {
        let rows: Vec<Value> = j["values"].as_array().unwrap().iter().map(|v| {
            let mut r = kv(v["key"].as_str().unwrap_or(""), &text_of(&v["value"]), "", v["enabled"].as_bool() != Some(false));
            // Relay marks a secret row with `type: secret` (masked on screen, kept out of logs).
            if v["type"] == "secret" {
                r["type"] = json!("secret");
            }
            r
        }).collect();
        if j["_postman_variable_scope"] == "globals" {
            return Ok(Imported::Globals(rows));
        }
        return Ok(Imported::Environment(json!({ "id": uid(), "name": text_of(&j["name"]), "values": rows })));
    }
    if j["openapi"].is_string() || j["swagger"].is_string() || j["openapi"].is_number() || j["swagger"].is_number() {
        let c = openapi(&j);
        // An empty collection would look like an import that worked.
        if count_requests(&c["items"]) == 0 {
            return Err(tr("Tài liệu OpenAPI không có request nào để nhập").into());
        }
        return Ok(Imported::Collection(c));
    }
    if is_hopp_collection(&j) || j.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(is_hopp_collection)) {
        return hoppscotch(&j, stem).map(Imported::Collection);
    }
    // Insomnia 10+ exports (`type: collection.insomnia.rest/5.0`, YAML).
    if j["type"].as_str().is_some_and(|t| t.starts_with("collection.insomnia.rest/") || t.starts_with("spec.insomnia.rest/")) {
        return insomnia_v5(&j, stem).map(Imported::Collection);
    }
    Err(tr("Không nhận ra tệp: cần một collection hoặc môi trường Postman, hay một tài liệu OpenAPI / Swagger").into())
}

/// A file name without the import extensions it may carry (in any case: `Shop.JSON` → `Shop`).
fn import_stem(file_name: &str) -> &str {
    const EXTS: [&str; 9] = [".json", ".yaml", ".yml", ".har", ".http", ".rest", ".postman_collection", ".postman_environment", ".insomnia"];
    let mut stem = file_name;
    // `x.postman_collection.json` loses both.
    while let Some(e) = EXTS.iter().find(|e| stem.len() >= e.len() && stem.get(stem.len() - e.len()..).is_some_and(|t| t.eq_ignore_ascii_case(e))) {
        stem = &stem[..stem.len() - e.len()];
    }
    stem
}

/// The variables of a `.env` file (`KEY=value`, `export KEY=value`, `# comments`, single- or
/// double-quoted values, `\n` escapes in double quotes); None when any line is something else
/// or there is no variable. Secret-looking names are marked secret.
pub fn dotenv_rows(text: &str) -> Option<Vec<Value>> {
    let mut rows = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.strip_prefix("export ").map(str::trim_start).unwrap_or(l);
        let (k, v) = l.split_once('=')?;
        let k = k.trim();
        if k.is_empty() || k.starts_with(|c: char| c.is_ascii_digit()) || !k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
            return None;
        }
        let v = v.trim();
        let value = if let Some(body) = v.strip_prefix('"') {
            // A double-quoted value may run over several lines.
            let mut body = body.to_string();
            // Only the new line is looked at: a `\` before the line break escapes just the break.
            let mut open = !closes_dq(&body);
            while open {
                let next = lines.next()?;
                body.push('\n');
                body.push_str(next);
                open = !closes_dq(next);
            }
            let mut out = String::new();
            let mut it = body.chars();
            while let Some(c) = it.next() {
                match c {
                    '"' => break,
                    '\\' => match it.next() {
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('t') => out.push('\t'),
                        Some(o) => out.push(o),
                        None => out.push('\\'),
                    },
                    c => out.push(c),
                }
            }
            out
        } else if let Some(body) = v.strip_prefix('\'') {
            body.split_once('\'')?.0.to_string()
        } else {
            // An unquoted value ends at ` #comment`.
            v.find(" #").map_or(v, |i| &v[..i]).trim_end().to_string()
        };
        let mut r = kv(k, &value, "", true);
        if is_secret_key(k) {
            r["type"] = json!("secret");
        }
        rows.push(r);
    }
    (!rows.is_empty()).then_some(rows)
}

/// The rows of an `a=1&b=x%20y` body, decoded: Relay encodes form values when it sends them, so
/// text kept as written would be encoded twice.
fn form_rows(text: &str) -> Vec<Value> {
    text.split('&')
        .filter(|s| !s.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            kv(&form_text(k), &form_text(v), "", true)
        })
        .collect()
}

/// `+` and `%XX` decoded; a bad escape stays as written, and so does text that is not UTF-8.
fn form_text(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Whether a double-quoted value (after its opening quote) has its closing quote.
fn closes_dq(s: &str) -> bool {
    let mut esc = false;
    for c in s.chars() {
        match c {
            _ if esc => esc = false,
            '\\' => esc = true,
            '"' => return true,
            _ => {}
        }
    }
    false
}

const HTTP_METHODS: [&str; 9] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT"];

/// The method and URL of a `.http` request line (`METHOD URL [HTTP/1.1]`, or with `bare` a URL
/// alone, which is a GET); None for any other line.
fn http_request_line(line: &str, bare: bool) -> Option<(String, String)> {
    let l = line.trim();
    let (first, rest) = l.split_once(char::is_whitespace).map_or((l, ""), |(a, b)| (a, b.trim()));
    let upper = first.to_ascii_uppercase();
    // REST Client reads `get https://…` too; a lower-case word counts only before a full URL
    // or a {{variable}}, so prose ("delete this", "get /a") is not taken for a request.
    let url_next = || {
        let r = rest.to_ascii_lowercase();
        r.starts_with("http://") || r.starts_with("https://") || r.starts_with("{{")
    };
    let (method, url) = if HTTP_METHODS.contains(&first) || (HTTP_METHODS.contains(&upper.as_str()) && url_next()) {
        (upper.as_str(), rest)
    } else {
        let lower = l.to_ascii_lowercase();
        if !(bare && (lower.starts_with("http://") || lower.starts_with("https://") || l.starts_with("{{"))) {
            return None;
        }
        ("GET", l)
    };
    let url = match url.rsplit_once(char::is_whitespace) {
        Some((u, v)) if v.starts_with("HTTP/") => u.trim_end(),
        _ => url,
    };
    (!url.is_empty()).then(|| (method.to_string(), url.to_string()))
}

/// Whether text that is neither JSON, `.env` nor a YAML document reads as a `.http` file: its
/// first line that is not blank or a comment is `###`, an `@name = value` variable or
/// `METHOD URL`.
fn looks_like_http(text: &str) -> bool {
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if l.starts_with("###") {
            return true;
        }
        if l.starts_with('#') || l.starts_with("//") {
            continue;
        }
        return l.strip_prefix('@').is_some_and(|v| v.split_once('=').is_some_and(|(k, _)| !k.trim().is_empty())) || http_request_line(l, false).is_some();
    }
    false
}

/// A VS Code REST Client / JetBrains HTTP Client file: requests between `###` lines (the text
/// after `###`, or a `# @name x` comment, names them), `@name = value` file variables as the
/// collection's variables, query lines continued with `?` / `&`, headers, then the body after a
/// blank line. JetBrains response handlers (`> {% … %}`, `>> file`) are left out.
fn http_file(text: &str, stem: &str) -> Result<Value, String> {
    let mut c = collection(if stem.trim().is_empty() { "HTTP file" } else { stem });
    let mut vars: Vec<Value> = vec![];
    let mut items: Vec<Value> = vec![];
    // Blocks of (line number, line), each with the title its `###` line gave.
    let mut blocks: Vec<(String, Vec<(usize, &str)>)> = vec![(String::new(), vec![])];
    for (n, line) in text.lines().enumerate() {
        if let Some(rest) = line.trim_start().strip_prefix("###") {
            blocks.push((rest.trim().to_string(), vec![]));
        } else if let Some(b) = blocks.last_mut() {
            b.1.push((n + 1, line));
        }
    }
    for (title, lines) in blocks {
        if items.len() >= HAR_MAX {
            break;
        }
        let mut name = title;
        let mut i = 0;
        let mut found = None;
        let mut pre_script = false;
        // Before the request line: blank lines, comments, file variables and JetBrains
        // pre-request scripts (`< {% … %}`, `< setup.js`).
        while i < lines.len() {
            let (n, raw) = lines[i];
            let l = raw.trim();
            i += 1;
            if pre_script {
                pre_script = !l.contains("%}");
                continue;
            }
            if let Some(s) = l.strip_prefix('<') {
                pre_script = s.trim_start().starts_with("{%") && !s.contains("%}");
                continue;
            }
            // JetBrains' other request kinds have no HTTP request to import.
            if l.split_whitespace().next().is_some_and(|w| matches!(w, "WEBSOCKET" | "GRPC" | "RSOCKET")) {
                break;
            }
            if l.is_empty() {
                continue;
            }
            if let Some(cm) = l.strip_prefix('#').or_else(|| l.strip_prefix("//")) {
                if let Some(v) = cm.trim().strip_prefix("@name") {
                    let v = v.trim().trim_start_matches('=').trim();
                    if !v.is_empty() {
                        name = v.to_string();
                    }
                }
                continue;
            }
            if let Some(v) = l.strip_prefix('@') {
                if let Some((k, val)) = v.split_once('=').filter(|(k, _)| !k.trim().is_empty()) {
                    let k = k.trim();
                    vars.retain(|x| x["key"] != k);
                    vars.push(kv(k, val.trim(), "", true));
                    continue;
                }
            }
            match http_request_line(l, true) {
                Some(rl) => found = Some(rl),
                None => return Err(tf(format!("Dòng {n}: cần một request (METHOD URL), một biến @tên = giá trị hoặc ###"))),
            }
            break;
        }
        let Some((method, mut url)) = found else { continue };
        // The query may go on over the next lines.
        while let Some(t) = lines.get(i).map(|x| x.1.trim()).filter(|t| t.starts_with('?') || t.starts_with('&')) {
            url.push_str(t);
            i += 1;
        }
        // The HTTP version may close the last query line instead.
        if let Some((u, _)) = url.rsplit_once(char::is_whitespace).filter(|(_, v)| v.starts_with("HTTP/")) {
            url = u.trim_end().to_string();
        }
        let mut headers = vec![];
        let mut ct = String::new();
        while let Some(&(_, raw)) = lines.get(i) {
            let t = raw.trim();
            if t.is_empty() {
                i += 1;
                break;
            }
            if t.starts_with('#') || t.starts_with("//") {
                i += 1;
                continue;
            }
            // A line that is not `Name: value` starts the body.
            let Some((k, v)) = t.split_once(':').filter(|(k, _)| !k.trim().is_empty() && k.trim().chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))) else { break };
            let (k, v) = (k.trim(), v.trim());
            if k.eq_ignore_ascii_case("content-type") {
                ct = v.to_ascii_lowercase();
            }
            headers.push(kv(k, v, "", true));
            i += 1;
        }
        let mut body: Vec<&str> = vec![];
        let mut script = false;
        for &(_, l) in &lines[i.min(lines.len())..] {
            let t = l.trim_start();
            if script {
                script = !t.contains("%}");
                continue;
            }
            if let Some(s) = t.strip_prefix("> {%") {
                script = !s.contains("%}");
                continue;
            }
            // `>> out.json`, `<> previous.json` and a `> handler.js` file.
            if t.starts_with(">>") || t.starts_with("<>") || t.strip_prefix("> ").is_some_and(|f| f.trim_end().to_ascii_lowercase().ends_with(".js")) {
                continue;
            }
            body.push(l);
        }
        while body.last().is_some_and(|l| l.trim().is_empty()) {
            body.pop();
        }
        while body.first().is_some_and(|l| l.trim().is_empty()) {
            body.remove(0);
        }
        let name = if name.is_empty() { har_name(&method, &url) } else { name };
        let mut r = request(&name, &method, &url);
        r["params"] = Value::Array(query_rows(&url));
        r["pathVars"] = Value::Array(path_vars(&url, &[]));
        r["headers"] = Value::Array(headers);
        if !body.is_empty() {
            let text = body.join("\n");
            if ct.contains("x-www-form-urlencoded") {
                // REST Client lets a form run over lines that start with `&`.
                let flat: String = body.iter().map(|l| l.trim()).collect();
                r["body"]["mode"] = json!("urlencoded");
                r["body"]["urlencoded"] = Value::Array(form_rows(&flat));
            } else if let Some(f) = body_file(&text) {
                r["body"]["mode"] = json!("binary");
                r["body"]["file"] = json!(f);
            } else {
                r["body"]["mode"] = json!("raw");
                r["body"]["rawLang"] = json!(if ct.contains("json") || (ct.is_empty() && text.trim_start().starts_with(['{', '['])) { "json" } else if ct.contains("xml") { "xml" } else if ct.contains("html") { "html" } else { "text" });
                r["body"]["raw"] = json!(text);
            }
        }
        items.push(r);
    }
    if items.is_empty() {
        return Err(tr("Tệp .http không có request nào để nhập").into());
    }
    c["variables"] = Value::Array(vars);
    c["items"] = Value::Array(items);
    Ok(c)
}

/// The file a `.http` body names (`< ./data.json`, `<@ ./data.json`) when that is all there is:
/// sent as text, the request would carry the path instead of the file.
fn body_file(text: &str) -> Option<&str> {
    let t = text.trim();
    let f = t.strip_prefix("<@").or_else(|| t.strip_prefix('<'))?;
    // An encoding may follow `<@` (`<@latin1 ./a.txt`); markup such as `<a/>` has no space here.
    let f = if t.starts_with("<@") && !f.starts_with(' ') { f.split_once(' ')?.1 } else { f.strip_prefix(' ')? };
    let f = f.trim();
    (!f.is_empty() && !f.contains(['\n', '<', '>'])).then_some(f)
}

/// Browser-only HAR entries that are not API calls (Chrome and Edge mark each entry's type).
const HAR_SKIP: [&str; 9] = ["image", "stylesheet", "script", "font", "media", "manifest", "texttrack", "ping", "preflight"];
/// Headers a HAR lists that the HTTP client sets itself.
const HAR_DROP_HEADERS: [&str; 5] = ["content-length", "host", "connection", "accept-encoding", "transfer-encoding"];
/// Most entries read from one HAR file.
const HAR_MAX: usize = 2000;

/// A request name from a URL: the method and the path (without the query), kept short.
fn har_name(method: &str, url: &str) -> String {
    // The query goes first: a `/` inside it (`?next=/a`) is not part of the path.
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let path = rest.find('/').map_or("/", |i| &rest[i..]);
    let path = if path.chars().count() > 80 { format!("…{}", path.chars().rev().take(79).collect::<Vec<_>>().into_iter().rev().collect::<String>()) } else { path.to_string() };
    format!("{method} {path}")
}

/// A browser's HAR file (DevTools › Network › Save all as HAR): one request per API call, in a
/// folder per host. Images, scripts, styles and fonts are left out.
fn har(j: &Value, stem: &str) -> Result<Value, String> {
    let mut c = collection(if stem.trim().is_empty() { "HAR import" } else { stem });
    let mut folders: Vec<(String, Value)> = vec![];
    let mut n = 0;
    for e in j["log"]["entries"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if n >= HAR_MAX {
            break;
        }
        if e["_resourceType"].as_str().is_some_and(|t| HAR_SKIP.contains(&t.to_ascii_lowercase().as_str())) {
            continue;
        }
        let q = &e["request"];
        let url = text_of(&q["url"]);
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            continue;
        }
        let method = q["method"].as_str().filter(|m| !m.is_empty()).unwrap_or("GET").to_uppercase();
        let mut r = request(&har_name(&method, &url), &method, &url);
        r["params"] = Value::Array(query_rows(&url));
        let mut ct = String::new();
        r["headers"] = Value::Array(
            q["headers"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(|h| {
                    let k = text_of(&h["name"]);
                    let lk = k.to_ascii_lowercase();
                    // HTTP/2 pseudo-headers (:authority, :path…) and what the client adds itself.
                    if k.is_empty() || k.starts_with(':') || HAR_DROP_HEADERS.contains(&lk.as_str()) {
                        return None;
                    }
                    let v = text_of(&h["value"]);
                    if lk == "content-type" {
                        ct = v.to_ascii_lowercase();
                    }
                    Some(kv(&k, &v, "", true))
                })
                .collect(),
        );
        let pd = &q["postData"];
        let mime = pd["mimeType"].as_str().map(str::to_ascii_lowercase).unwrap_or(ct);
        let params = pd["params"].as_array().filter(|a| !a.is_empty());
        // Multipart with no params listed falls through to the raw text below.
        if let (true, Some(ps)) = (mime.contains("multipart/form-data"), params) {
            r["body"]["mode"] = json!("formdata");
            r["body"]["formdata"] = Value::Array(
                ps.iter()
                    .map(|p| {
                        let mut row = kv(&text_of(&p["name"]), &text_of(&p["value"]), "", true);
                        let file = text_of(&p["fileName"]);
                        row["type"] = json!(if file.is_empty() { "text" } else { "file" });
                        if !file.is_empty() {
                            row["fileName"] = json!(file);
                            row["value"] = json!("");
                        }
                        row
                    })
                    .collect(),
            );
        } else if let (true, Some(text)) = (mime.contains("x-www-form-urlencoded"), pd["text"].as_str().filter(|t| t.contains('='))) {
            // The text as sent is sure to be encoded; browsers list `params` encoded or not.
            r["body"]["mode"] = json!("urlencoded");
            r["body"]["urlencoded"] = Value::Array(form_rows(text.trim()));
        } else if mime.contains("x-www-form-urlencoded") && params.is_some() {
            r["body"]["mode"] = json!("urlencoded");
            r["body"]["urlencoded"] = Value::Array(params.into_iter().flatten().map(|p| kv(&text_of(&p["name"]), &text_of(&p["value"]), "", true)).collect());
        } else if let Some(text) = pd["text"].as_str().filter(|t| !t.is_empty()) {
            r["body"]["mode"] = json!("raw");
            r["body"]["raw"] = json!(text);
            r["body"]["rawLang"] = json!(if mime.contains("json") || text.trim_start().starts_with(['{', '[']) { "json" } else if mime.contains("xml") { "xml" } else { "text" });
        }
        let host = url_host(&url);
        match folders.iter_mut().find(|(h, _)| *h == host) {
            Some((_, f)) => f["items"].as_array_mut().unwrap().push(r),
            None => {
                let mut f = folder(&host);
                f["items"].as_array_mut().unwrap().push(r);
                folders.push((host, f));
            }
        }
        n += 1;
    }
    if n == 0 {
        return Err(tr("Tệp HAR không có request API nào để nhập (hình, script, style và font được bỏ qua)").into());
    }
    // A single host needs no folder.
    c["items"] = if folders.len() == 1 { folders.pop().map(|(_, f)| f["items"].clone()).unwrap_or_default() } else { Value::Array(folders.into_iter().map(|(_, f)| f).collect()) };
    Ok(c)
}

/// Insomnia's `{{ _.name }}` (and `{{_.name}}`) as Relay's `{{name}}`.
fn insomnia_vars(s: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\{\{\s*_\.([A-Za-z0-9_.\-]+)\s*\}\}").unwrap()).replace_all(s, "{{$1}}").into_owned()
}

/// Environment data as rows; nested objects become dotted names (`api.url`).
fn insomnia_env_rows(data: &Value, prefix: &str, out: &mut Vec<Value>, depth: usize) {
    for (k, v) in data.as_object().into_iter().flatten() {
        let name = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        if v.is_object() && depth < 8 {
            insomnia_env_rows(v, &name, out, depth + 1);
        } else {
            let mut r = kv(&name, &insomnia_vars(&text_of(v)), "", true);
            if is_secret_key(&name) {
                r["type"] = json!("secret");
            }
            out.push(r);
        }
    }
}

fn insomnia_auth(a: &Value) -> Value {
    if !a.is_object() || a.as_object().is_some_and(|o| o.is_empty()) {
        return json!({ "type": "inherit" });
    }
    if a["disabled"].as_bool() == Some(true) {
        return json!({ "type": "none" });
    }
    let s = |k: &str| insomnia_vars(&text_of(&a[k]));
    match a["type"].as_str().unwrap_or("") {
        "bearer" => json!({ "type": "bearer", "bearer": { "token": s("token") } }),
        "basic" => json!({ "type": "basic", "basic": { "username": s("username"), "password": s("password") } }),
        "apikey" => json!({ "type": "apikey", "apikey": { "key": s("key"), "value": s("value"), "in": if a["addTo"] == "queryParams" { "query" } else { "header" } } }),
        "oauth2" => json!({ "type": "oauth2", "oauth2": {
            "grant": if a["grantType"] == "password" { "password" } else { "client_credentials" },
            "clientAuth": if a["credentialsInBody"].as_bool() == Some(true) { "body" } else { "header" },
            "accessTokenUrl": s("accessTokenUrl"), "clientId": s("clientId"), "clientSecret": s("clientSecret"), "scope": s("scope"),
            "username": s("username"), "password": s("password"), "accessToken": "" } }),
        // "none", and kinds Relay has no form for (digest, NTLM, AWS, Hawk…).
        _ => json!({ "type": "none" }),
    }
}

fn insomnia_request(q: &Value) -> Value {
    let base_url = insomnia_vars(&text_of(&q["url"]));
    let url = base_url.clone();
    let method = q["method"].as_str().filter(|m| !m.is_empty()).unwrap_or("GET").to_uppercase();
    let name = q["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| har_name(&method, &url));
    let rows = |list: &Value| -> Vec<Value> {
        list.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|p| !text_of(&p["name"]).is_empty()).map(|p| kv(&insomnia_vars(&text_of(&p["name"])), &insomnia_vars(&text_of(&p["value"])), &text_of(&p["description"]), p["disabled"].as_bool() != Some(true))).collect()
    };
    let params = plain_params(rows(&q["parameters"]));
    // Insomnia keeps parameters apart from the URL; Relay's URL carries the enabled ones.
    let url = if params.iter().any(|p| p["enabled"] == true) { url_with_params(&url, &[query_rows(&url), params.clone()].concat()) } else { url };
    let mut r = request(&name, &method, &url);
    r["description"] = json!(text_of(&q["description"]));
    r["params"] = Value::Array(if params.is_empty() { query_rows(&url) } else { [query_rows(&base_url), params].concat() });
    r["pathVars"] = Value::Array(path_vars(&url, &[]));
    r["headers"] = Value::Array(rows(&q["headers"]));
    let b = &q["body"];
    let mime = b["mimeType"].as_str().unwrap_or("").to_ascii_lowercase();
    if mime.contains("multipart/form-data") {
        r["body"]["mode"] = json!("formdata");
        r["body"]["formdata"] = Value::Array(b["params"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|p| {
            let mut row = kv(&text_of(&p["name"]), &insomnia_vars(&text_of(&p["value"])), "", p["disabled"].as_bool() != Some(true));
            if p["type"] == "file" {
                row["type"] = json!("file");
                row["fileName"] = json!(text_of(&p["fileName"]));
                // Insomnia keeps the file's full path; Relay sends the file at `src`.
                row["src"] = json!(text_of(&p["fileName"]));
            } else {
                row["type"] = json!("text");
            }
            row
        }).collect());
    } else if mime.contains("x-www-form-urlencoded") {
        r["body"]["mode"] = json!("urlencoded");
        r["body"]["urlencoded"] = Value::Array(rows(&b["params"]));
    } else if mime.contains("graphql") {
        let g: Value = b["text"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        r["body"]["mode"] = json!("graphql");
        let vars = if g["variables"].is_null() { String::new() } else { serde_json::to_string_pretty(&g["variables"]).unwrap_or_default() };
        r["body"]["graphql"] = json!({ "query": insomnia_vars(&text_of(&g["query"])), "variables": vars });
    } else if let Some(text) = b["text"].as_str().filter(|t| !t.is_empty()) {
        r["body"]["mode"] = json!("raw");
        r["body"]["raw"] = json!(insomnia_vars(text));
        r["body"]["rawLang"] = json!(if mime.contains("json") { "json" } else if mime.contains("xml") { "xml" } else if mime.contains("html") { "html" } else { "text" });
    } else if let Some(f) = b["fileName"].as_str().filter(|f| !f.is_empty()) {
        // A "Binary File" body.
        r["body"]["mode"] = json!("binary");
        r["body"]["file"] = json!(f);
    }
    // Values Insomnia keeps for the URL's `:name` path parameters.
    let known = rows(&q["pathParameters"]);
    if !known.is_empty() {
        r["pathVars"] = Value::Array(path_vars(&url, &known));
    }
    r["auth"] = insomnia_auth(&q["authentication"]);
    r
}

/// An Insomnia export (v4 JSON or YAML, "Export Data"): folders and requests under the first
/// workspace (in Insomnia's order), the base environment as the collection's variables.
fn insomnia(j: &Value, stem: &str) -> Result<Value, String> {
    let res: Vec<&Value> = j["resources"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let ws = res.iter().find(|r| r["_type"] == "workspace");
    let name = ws.and_then(|w| w["name"].as_str()).filter(|n| !n.is_empty()).unwrap_or(if stem.trim().is_empty() { "Insomnia import" } else { stem });
    let mut c = collection(name);
    if let Some(w) = ws {
        c["description"] = json!(text_of(&w["description"]));
    }
    let roots: HashSet<String> = res.iter().filter(|r| r["_type"] == "workspace").map(|r| text_of(&r["_id"])).collect();
    // The base environment hangs off a workspace; its sub-environments hang off it.
    let mut vars = vec![];
    if let Some(base) = res.iter().find(|r| r["_type"] == "environment" && roots.contains(&text_of(&r["parentId"]))) {
        insomnia_env_rows(&base["data"], "", &mut vars, 0);
    }
    c["variables"] = Value::Array(vars);
    let ids: HashSet<String> = res.iter().map(|r| text_of(&r["_id"])).collect();
    // Children by parent id, grouped once (a big export must not be scanned per folder); the
    // top level (key None) is what hangs off a workspace or off nothing this file holds.
    let mut by_parent: std::collections::HashMap<Option<String>, Vec<&Value>> = std::collections::HashMap::new();
    for r in res.iter().copied().filter(|r| r["_type"] == "request" || r["_type"] == "request_group") {
        let p = text_of(&r["parentId"]);
        let key = if roots.contains(&p) || !ids.contains(&p) { None } else { Some(p) };
        by_parent.entry(key).or_default().push(r);
    }
    for v in by_parent.values_mut() {
        v.sort_by(|a, b| a["metaSortKey"].as_f64().unwrap_or(0.0).total_cmp(&b["metaSortKey"].as_f64().unwrap_or(0.0)));
    }
    let kids = |parent: Option<&str>| -> Vec<&Value> { by_parent.get(&parent.map(str::to_string)).cloned().unwrap_or_default() };
    // Depth-first with a visited set, so a parentId loop cannot run forever.
    fn build<'a>(node: &'a Value, kids: &dyn Fn(Option<&str>) -> Vec<&'a Value>, seen: &mut HashSet<String>, depth: usize) -> Option<Value> {
        let id = text_of(&node["_id"]);
        if depth > 64 || !seen.insert(id.clone()) {
            return None;
        }
        if node["_type"] == "request" {
            return Some(insomnia_request(node));
        }
        let mut f = folder(node["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Folder"));
        f["description"] = json!(text_of(&node["description"]));
        f["auth"] = insomnia_auth(&node["authentication"]);
        f["items"] = Value::Array(kids(Some(&id)).into_iter().filter_map(|k| build(k, kids, seen, depth + 1)).collect());
        Some(f)
    }
    let mut seen = HashSet::new();
    let items: Vec<Value> = kids(None).into_iter().filter_map(|k| build(k, &kids, &mut seen, 0)).collect();
    if count_requests(&Value::Array(items.clone())) == 0 {
        return Err(tr("Tệp Insomnia không có request HTTP nào để nhập").into());
    }
    c["items"] = Value::Array(items);
    Ok(c)
}

/// An Insomnia 10+ export (`type: collection.insomnia.rest/5.0`): a tree under `collection`
/// (folders hold `children`), the base environment under `environments`. Requests read as in
/// the older format; WebSocket and gRPC requests are left out.
fn insomnia_v5(j: &Value, stem: &str) -> Result<Value, String> {
    let name = j["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(if stem.trim().is_empty() { "Insomnia import" } else { stem });
    let mut c = collection(name);
    c["description"] = json!(text_of(&j["meta"]["description"]));
    // One base environment (an object); a list is read as its first entry.
    let env = if j["environments"].is_array() { &j["environments"][0] } else { &j["environments"] };
    let mut vars = vec![];
    insomnia_env_rows(&env["data"], "", &mut vars, 0);
    c["variables"] = Value::Array(vars);
    fn node(n: &Value, depth: usize) -> Option<Value> {
        let id = text_of(&n["meta"]["id"]);
        if n["children"].is_array() || id.starts_with("fld_") {
            let mut f = folder(n["name"].as_str().filter(|x| !x.trim().is_empty()).unwrap_or("Folder"));
            f["description"] = json!(text_of(&n["meta"]["description"]));
            f["auth"] = insomnia_auth(&n["authentication"]);
            let kids = if depth < 64 { n["children"].as_array().map(Vec::as_slice).unwrap_or(&[]) } else { &[][..] };
            f["items"] = Value::Array(kids.iter().filter_map(|k| node(k, depth + 1)).collect());
            return Some(f);
        }
        if !n["url"].is_string() || id.starts_with("ws-req") || id.starts_with("greq") || !n["protoMethodName"].is_null() {
            return None;
        }
        let mut q = n.clone();
        if q["description"].is_null() {
            q["description"] = n["meta"]["description"].clone();
        }
        Some(insomnia_request(&q))
    }
    let items: Vec<Value> = j["collection"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|n| node(n, 0)).collect();
    if count_requests(&Value::Array(items.clone())) == 0 {
        return Err(tr("Tệp Insomnia không có request HTTP nào để nhập").into());
    }
    c["items"] = Value::Array(items);
    Ok(c)
}

/// Hoppscotch's older `<<name>>` variables as Relay's `{{name}}` (newer exports already use it).
fn hopp_vars(s: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"<<\s*([A-Za-z0-9_.\-]+)\s*>>").unwrap()).replace_all(s, "{{$1}}").into_owned()
}

/// A Hoppscotch collection: `{ name, folders: [...], requests: [...] }`.
fn is_hopp_collection(v: &Value) -> bool {
    v.is_object() && v["folders"].is_array() && v["requests"].is_array()
}

/// Hoppscotch's `[{ key, value, active }]` rows.
fn hopp_rows(list: &Value) -> Vec<Value> {
    list.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|p| !text_of(&p["key"]).is_empty()).map(|p| kv(&hopp_vars(&text_of(&p["key"])), &hopp_vars(&text_of(&p["value"])), &text_of(&p["description"]), p["active"].as_bool() != Some(false))).collect()
}

fn hopp_auth(a: &Value) -> Value {
    if !a.is_object() {
        return json!({ "type": "inherit" });
    }
    let s = |k: &str| hopp_vars(&text_of(&a[k]));
    let kind = a["authType"].as_str().unwrap_or("inherit");
    if kind != "inherit" && a["authActive"].as_bool() == Some(false) {
        return json!({ "type": "none" });
    }
    match kind {
        "inherit" => json!({ "type": "inherit" }),
        "bearer" => json!({ "type": "bearer", "bearer": { "token": s("token") } }),
        "basic" => json!({ "type": "basic", "basic": { "username": s("username"), "password": s("password") } }),
        "api-key" => json!({ "type": "apikey", "apikey": { "key": s("key"), "value": s("value"), "in": if a["addTo"] == "QUERY_PARAMS" { "query" } else { "header" } } }),
        // OAuth 2 is sent as the token it already holds.
        "oauth-2" => json!({ "type": "bearer", "bearer": { "token": hopp_vars(&text_of(if a["grantTypeInfo"]["token"].is_string() { &a["grantTypeInfo"]["token"] } else { &a["token"] })) } }),
        // "none", and kinds Relay has no form for (digest, AWS, Hawk…).
        _ => json!({ "type": "none" }),
    }
}

fn hopp_request(q: &Value) -> Value {
    let base = hopp_vars(&text_of(&q["endpoint"]));
    let method = q["method"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or("GET").trim().to_uppercase();
    let params = plain_params(hopp_rows(&q["params"]));
    // Hoppscotch keeps params apart from the endpoint (as Insomnia does); Relay's URL carries them.
    let url = if params.iter().any(|p| p["enabled"] == true) { url_with_params(&base, &[query_rows(&base), params.clone()].concat()) } else { base.clone() };
    let name = q["name"].as_str().filter(|n| !n.trim().is_empty()).map(str::to_string).unwrap_or_else(|| har_name(&method, &url));
    let mut r = request(&name, &method, &url);
    r["params"] = Value::Array([query_rows(&base), params].concat());
    r["pathVars"] = Value::Array(path_vars(&url, &[]));
    r["headers"] = Value::Array(hopp_rows(&q["headers"]));
    let b = &q["body"];
    let ct = b["contentType"].as_str().unwrap_or("").to_ascii_lowercase();
    if ct.contains("multipart/form-data") {
        r["body"]["mode"] = json!("formdata");
        r["body"]["formdata"] = Value::Array(b["body"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|p| !text_of(&p["key"]).is_empty()).map(|p| {
            let file = p["isFile"].as_bool() == Some(true);
            // A file's bytes are not in the export: the row asks for the file again.
            let mut row = kv(&hopp_vars(&text_of(&p["key"])), if file { "" } else { p["value"].as_str().unwrap_or("") }, "", p["active"].as_bool() != Some(false));
            row["value"] = json!(hopp_vars(row["value"].as_str().unwrap_or("")));
            row["type"] = json!(if file { "file" } else { "text" });
            if file {
                row["fileName"] = json!("");
            }
            row
        }).collect());
    } else if ct.contains("x-www-form-urlencoded") {
        // `key: value` lines; a line starting with # is a disabled row.
        r["body"]["mode"] = json!("urlencoded");
        r["body"]["urlencoded"] = Value::Array(text_of(&b["body"]).lines().map(str::trim).filter(|l| !l.is_empty()).filter_map(|l| {
            let (off, l) = l.strip_prefix('#').map_or((false, l), |x| (true, x.trim_start()));
            let (k, v) = l.split_once(':').map_or((l, ""), |(k, v)| (k.trim(), v.trim()));
            (!k.is_empty()).then(|| kv(&hopp_vars(k), &hopp_vars(v), "", !off))
        }).collect());
    } else if let Some(text) = b["body"].as_str().filter(|t| !t.is_empty()) {
        r["body"]["mode"] = json!("raw");
        r["body"]["raw"] = json!(hopp_vars(text));
        r["body"]["rawLang"] = json!(if ct.contains("json") { "json" } else if ct.contains("xml") { "xml" } else if ct.contains("html") { "html" } else { "text" });
    }
    r["auth"] = hopp_auth(&q["auth"]);
    r
}

/// A Hoppscotch collection or folder as a Relay folder: its folders first, then its requests
/// (as Hoppscotch lists them).
fn hopp_folder(c: &Value, depth: usize) -> Value {
    let mut f = folder(c["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Folder"));
    f["description"] = json!(text_of(&c["description"]));
    f["auth"] = hopp_auth(&c["auth"]);
    let mut items: Vec<Value> = if depth < 64 { c["folders"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|x| is_hopp_collection(x)).map(|x| hopp_folder(x, depth + 1)).collect() } else { vec![] };
    items.extend(c["requests"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter(|q| q.is_object()).map(hopp_request));
    f["items"] = Value::Array(items);
    f
}

/// A Hoppscotch export ("Export as JSON"): one collection, or a list of them (each a folder).
/// Collection variables (`{ key, value }` or `{ key, initialValue, currentValue }`) come along.
fn hoppscotch(j: &Value, stem: &str) -> Result<Value, String> {
    let list: Vec<&Value> = match j {
        Value::Array(a) => a.iter().collect(),
        o => vec![o],
    };
    let mut c = if let [one] = list.as_slice() {
        let f = hopp_folder(one, 0);
        let mut c = collection(one["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(if stem.trim().is_empty() { "Hoppscotch import" } else { stem }));
        c["description"] = f["description"].clone();
        // A collection that inherits has nothing above it.
        c["auth"] = if f["auth"]["type"] == "inherit" { json!({ "type": "none" }) } else { f["auth"].clone() };
        c["items"] = f["items"].clone();
        c
    } else {
        let mut c = collection(if stem.trim().is_empty() { "Hoppscotch import" } else { stem });
        c["items"] = Value::Array(list.iter().map(|x| hopp_folder(x, 0)).collect());
        c
    };
    let vars: Vec<Value> = list
        .iter()
        .copied()
        .flat_map(|x| x["variables"].as_array().map(Vec::as_slice).unwrap_or(&[]))
        .filter(|v| !text_of(&v["key"]).is_empty())
        .map(|v| {
            let val = ["currentValue", "value", "initialValue"].iter().map(|k| text_of(&v[*k])).find(|s| !s.is_empty()).unwrap_or_default();
            let mut r = kv(&text_of(&v["key"]), &hopp_vars(&val), "", true);
            if v["secret"].as_bool() == Some(true) || is_secret_key(&text_of(&v["key"])) {
                r["type"] = json!("secret");
            }
            r
        })
        .collect();
    c["variables"] = Value::Array(vars);
    if count_requests(&c["items"]) == 0 {
        return Err(tr("Tệp Hoppscotch không có request nào để nhập").into());
    }
    Ok(c)
}

/// Requests in a tree of items (folders counted through).
fn count_requests(v: &Value) -> usize {
    match v {
        Value::Array(a) => a.iter().map(count_requests).sum(),
        Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("request") => 1,
        Value::Object(o) => o.get("items").map_or(0, count_requests),
        _ => 0,
    }
}

fn postman_auth(a: &Value) -> Value {
    let get = |arr: &Value, k: &str| -> String {
        match arr {
            Value::Array(a) => a.iter().find(|x| x["key"] == k).map(|x| text_of(&x["value"])).unwrap_or_default(),
            o => text_of(&o[k]),
        }
    };
    match a["type"].as_str().unwrap_or("") {
        "noauth" => json!({ "type": "none" }),
        "bearer" => json!({ "type": "bearer", "bearer": { "token": get(&a["bearer"], "token") } }),
        "basic" => json!({ "type": "basic", "basic": { "username": get(&a["basic"], "username"), "password": get(&a["basic"], "password") } }),
        "apikey" => {
            let at = get(&a["apikey"], "in");
            json!({ "type": "apikey", "apikey": { "key": get(&a["apikey"], "key"), "value": get(&a["apikey"], "value"), "in": if at.is_empty() { "header".to_string() } else { at } } })
        }
        "oauth2" => {
            let o = &a["oauth2"];
            let grant = if get(o, "grant_type") == "password_credentials" { "password" } else { "client_credentials" };
            let client_auth = if get(o, "client_authentication") == "body" { "body" } else { "header" };
            json!({ "type": "oauth2", "oauth2": {
                "grant": grant, "clientAuth": client_auth, "accessTokenUrl": get(o, "accessTokenUrl"), "clientId": get(o, "clientId"),
                "clientSecret": get(o, "clientSecret"), "scope": get(o, "scope"), "username": get(o, "username"), "password": get(o, "password"),
                "accessToken": get(o, "accessToken") } })
        }
        "" | "inherit" => json!({ "type": "inherit" }),
        _ => json!({ "type": "none" }),
    }
}

/// The URL of a Postman request: its `raw` text, or (older exports leave `raw` out) the URL
/// rebuilt from protocol, host, port, path and the enabled query rows.
fn postman_url(u: &Value) -> String {
    if let Some(s) = u.as_str() {
        return s.to_string();
    }
    if let Some(raw) = u["raw"].as_str().filter(|r| !r.is_empty()) {
        return raw.to_string();
    }
    // A part may be a string or `{ value }`.
    let part = |x: &Value| if x.is_object() { text_of(&x["value"]) } else { text_of(x) };
    let join = |v: &Value, sep: &str| match v {
        Value::Array(a) => a.iter().map(part).collect::<Vec<_>>().join(sep),
        o => text_of(o),
    };
    let host = join(&u["host"], ".");
    if host.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if let Some(p) = u["protocol"].as_str().filter(|p| !p.is_empty()) {
        out.push_str(p.trim_end_matches("://"));
        out.push_str("://");
    }
    out.push_str(&host);
    let port = text_of(&u["port"]);
    if !port.is_empty() {
        out.push(':');
        out.push_str(&port);
    }
    let path = join(&u["path"], "/");
    if !path.is_empty() {
        if !path.starts_with('/') {
            out.push('/');
        }
        out.push_str(&path);
    }
    let q: Vec<String> = u["query"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|p| p["disabled"].as_bool() != Some(true) && !text_of(&p["key"]).is_empty())
        .map(|p| if p["value"].is_null() { text_of(&p["key"]) } else { format!("{}={}", text_of(&p["key"]), text_of(&p["value"])) })
        .collect();
    if !q.is_empty() {
        out.push('?');
        out.push_str(&q.join("&"));
    }
    out
}

fn postman_item(it: &Value) -> Value {
    if let Some(items) = it["item"].as_array() {
        let mut f = folder(it["name"].as_str().unwrap_or("Folder"));
        f["description"] = json!(desc_of(&it["description"]));
        f["items"] = Value::Array(items.iter().map(postman_item).collect());
        if it["auth"].is_object() {
            f["auth"] = postman_auth(&it["auth"]);
        }
        return f;
    }
    let q = if let Some(s) = it["request"].as_str() { json!({ "url": s, "method": "GET" }) } else { it["request"].clone() };
    let url = postman_url(&q["url"]);
    let name = it["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&url).to_string();
    let mut r = request(&name, &q["method"].as_str().unwrap_or("GET").to_uppercase(), &url);
    r["description"] = json!(desc_of(&q["description"]));
    r["params"] = match q["url"]["query"].as_array() {
        Some(qs) => Value::Array(qs.iter().map(|p| kv(p["key"].as_str().unwrap_or(""), &text_of(&p["value"]), &desc_of(&p["description"]), p["disabled"].as_bool() != Some(true))).collect()),
        None => Value::Array(query_rows(&url)),
    };
    let known: Vec<Value> = q["url"]["variable"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|v| kv(v["key"].as_str().unwrap_or(""), &text_of(&v["value"]), &desc_of(&v["description"]), true)).collect();
    r["pathVars"] = Value::Array(path_vars(&url, &known));
    r["headers"] = Value::Array(q["header"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|h| kv(h["key"].as_str().unwrap_or(""), &text_of(&h["value"]), &desc_of(&h["description"]), h["disabled"].as_bool() != Some(true))).collect());
    let b = &q["body"];
    match b["mode"].as_str().unwrap_or("") {
        "raw" => {
            let raw = b["raw"].as_str().unwrap_or("");
            r["body"]["mode"] = json!("raw");
            r["body"]["raw"] = json!(raw);
            r["body"]["rawLang"] = json!(b["options"]["raw"]["language"].as_str().unwrap_or(if raw.trim_start().starts_with(['{', '[']) { "json" } else { "text" }));
        }
        "urlencoded" => {
            r["body"]["mode"] = json!("urlencoded");
            r["body"]["urlencoded"] = Value::Array(b["urlencoded"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|x| kv(x["key"].as_str().unwrap_or(""), &text_of(&x["value"]), &desc_of(&x["description"]), x["disabled"].as_bool() != Some(true))).collect());
        }
        "formdata" => {
            r["body"]["mode"] = json!("formdata");
            r["body"]["formdata"] = Value::Array(b["formdata"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().flat_map(|x| {
                let mut row = kv(x["key"].as_str().unwrap_or(""), &text_of(&x["value"]), &desc_of(&x["description"]), x["disabled"].as_bool() != Some(true));
                if x["type"] != "file" {
                    row["type"] = json!("text");
                    return vec![row];
                }
                row["type"] = json!("file");
                // One Postman part may hold several files: a row each.
                let files = match &x["src"] {
                    Value::Array(a) if !a.is_empty() => a.iter().map(text_of).collect(),
                    Value::Array(_) => vec![String::new()],
                    o => vec![text_of(o)],
                };
                files.into_iter().map(|src| {
                    let mut row = row.clone();
                    // Relay sends the file at `src`; `fileName` is kept for older readers.
                    row["src"] = json!(src);
                    row["fileName"] = json!(src);
                    row
                }).collect()
            }).collect());
        }
        "graphql" => {
            r["body"]["mode"] = json!("graphql");
            r["body"]["graphql"] = json!({ "query": text_of(&b["graphql"]["query"]), "variables": text_of(&b["graphql"]["variables"]) });
        }
        "file" => {
            r["body"]["mode"] = json!("binary");
            r["body"]["file"] = json!(text_of(&b["file"]["src"]));
        }
        _ => {}
    }
    r["auth"] = if q["auth"].is_object() { postman_auth(&q["auth"]) } else { json!({ "type": "inherit" }) };
    r
}

/// Postman's `[{ key, value, type }]` list of auth settings.
fn pm_auth_list(pairs: &[(&str, &str)]) -> Value {
    Value::Array(pairs.iter().map(|(k, v)| json!({ "key": k, "value": v, "type": "string" })).collect())
}

/// An auth setting in Postman's shape; None for "inherit" (Postman leaves it out).
fn auth_to_postman(a: &Value) -> Option<Value> {
    let s = |kind: &str, field: &str| a[kind][field].as_str().unwrap_or("").to_string();
    Some(match a["type"].as_str().unwrap_or("inherit") {
        "none" => json!({ "type": "noauth" }),
        "bearer" => json!({ "type": "bearer", "bearer": pm_auth_list(&[("token", &s("bearer", "token"))]) }),
        "basic" => json!({ "type": "basic", "basic": pm_auth_list(&[("username", &s("basic", "username")), ("password", &s("basic", "password"))]) }),
        "apikey" => {
            let at = s("apikey", "in");
            json!({ "type": "apikey", "apikey": pm_auth_list(&[("key", &s("apikey", "key")), ("value", &s("apikey", "value")), ("in", if at.is_empty() { "header" } else { &at })]) })
        }
        "oauth2" => {
            let grant = if s("oauth2", "grant") == "password" { "password_credentials" } else { "client_credentials" };
            let client_auth = if s("oauth2", "clientAuth") == "body" { "body" } else { "header" };
            let mut rows: Vec<(&str, String)> = vec![("grant_type", grant.into()), ("client_authentication", client_auth.into())];
            for k in ["accessTokenUrl", "clientId", "clientSecret", "scope", "username", "password", "accessToken"] {
                rows.push((k, s("oauth2", k)));
            }
            let pairs: Vec<(&str, &str)> = rows.iter().map(|(k, v)| (*k, v.as_str())).collect();
            json!({ "type": "oauth2", "oauth2": pm_auth_list(&pairs) })
        }
        _ => return None,
    })
}

/// Key/value rows in Postman's shape (`disabled` instead of `enabled`).
fn pm_rows(rows: &Value, with_desc: bool) -> Value {
    Value::Array(
        rows.as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter(|r| r["key"].as_str().is_some_and(|k| !k.is_empty()) || r["value"].as_str().is_some_and(|v| !v.is_empty()))
            .map(|r| {
                let mut o = json!({ "key": text_of(&r["key"]), "value": text_of(&r["value"]) });
                if r["enabled"].as_bool() == Some(false) {
                    o["disabled"] = json!(true);
                }
                if with_desc && r["description"].as_str().is_some_and(|d| !d.is_empty()) {
                    o["description"] = r["description"].clone();
                }
                o
            })
            .collect(),
    )
}

/// A URL in Postman's object shape: raw, protocol, host and path parts, query and path variables.
fn pm_url(req: &Value) -> Value {
    let raw = req["url"].as_str().unwrap_or("");
    let mut u = json!({ "raw": raw });
    let base = raw.split(['?', '#']).next().unwrap_or("");
    let rest = match base.split_once("://") {
        Some((proto, r)) if !proto.is_empty() && proto.chars().all(|c| c.is_ascii_alphanumeric()) => {
            u["protocol"] = json!(proto);
            r
        }
        _ => base,
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            u["port"] = json!(port);
            h
        }
        _ => host,
    };
    if !host.is_empty() {
        // A {{variable}} host stays whole; a name splits at its dots.
        u["host"] = if host.contains("{{") { json!([host]) } else { Value::Array(host.split('.').map(|h| json!(h)).collect()) };
    }
    if !path.is_empty() {
        u["path"] = Value::Array(path.split('/').map(|s| json!(s)).collect());
    }
    let q = pm_rows(&req["params"], true);
    if q.as_array().is_some_and(|a| !a.is_empty()) {
        u["query"] = q;
    }
    let pv = pm_rows(&req["pathVars"], true);
    if pv.as_array().is_some_and(|a| !a.is_empty()) {
        u["variable"] = pv;
    }
    u
}

fn pm_item(node: &Value, skipped: &mut usize) -> Option<Value> {
    let name = node["name"].as_str().unwrap_or("").to_string();
    match node["type"].as_str().unwrap_or("request") {
        "folder" | "collection" => {
            let mut f = json!({ "name": name, "item": pm_items(node, skipped) });
            if let Some(d) = node["description"].as_str().filter(|d| !d.is_empty()) {
                f["description"] = json!(d);
            }
            if let Some(a) = auth_to_postman(&node["auth"]) {
                f["auth"] = a;
            }
            Some(f)
        }
        "request" => {
            let mut r = json!({ "method": node["method"].as_str().unwrap_or("GET"), "header": pm_rows(&node["headers"], true), "url": pm_url(node) });
            if let Some(d) = node["description"].as_str().filter(|d| !d.is_empty()) {
                r["description"] = json!(d);
            }
            if let Some(a) = auth_to_postman(&node["auth"]) {
                r["auth"] = a;
            }
            let b = &node["body"];
            match b["mode"].as_str().unwrap_or("none") {
                "raw" => r["body"] = json!({ "mode": "raw", "raw": text_of(&b["raw"]), "options": { "raw": { "language": b["rawLang"].as_str().unwrap_or("text") } } }),
                "urlencoded" => r["body"] = json!({ "mode": "urlencoded", "urlencoded": pm_rows(&b["urlencoded"], true) }),
                "formdata" => {
                    let rows: Vec<Value> = b["formdata"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .filter(|x| x["key"].as_str().is_some_and(|k| !k.is_empty()))
                        .map(|x| {
                            // Relay keeps a file part's path at `src` (`fileName` in older imports).
                            let src = Some(text_of(&x["src"])).filter(|s| !s.is_empty()).unwrap_or_else(|| text_of(&x["fileName"]));
                            let mut o = if x["type"] == "file" { json!({ "key": text_of(&x["key"]), "type": "file", "src": src }) } else { json!({ "key": text_of(&x["key"]), "value": text_of(&x["value"]), "type": "text" }) };
                            if x["enabled"].as_bool() == Some(false) {
                                o["disabled"] = json!(true);
                            }
                            if x["description"].as_str().is_some_and(|d| !d.is_empty()) {
                                o["description"] = x["description"].clone();
                            }
                            o
                        })
                        .collect();
                    r["body"] = json!({ "mode": "formdata", "formdata": rows });
                }
                "graphql" => r["body"] = json!({ "mode": "graphql", "graphql": { "query": text_of(&b["graphql"]["query"]), "variables": text_of(&b["graphql"]["variables"]) } }),
                // A binary body was dropped from exports before.
                "binary" => r["body"] = json!({ "mode": "file", "file": { "src": text_of(&b["file"]) } }),
                _ => {}
            }
            Some(json!({ "name": name, "request": r }))
        }
        // WebSocket / SSE sessions have no place in a Postman v2.1 collection.
        _ => {
            *skipped += 1;
            None
        }
    }
}

fn pm_items(node: &Value, skipped: &mut usize) -> Vec<Value> {
    node["items"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(|it| pm_item(it, skipped)).collect()
}

/// A collection or folder as a Postman Collection v2.1 file, which Postman, Insomnia, Bruno
/// and Hoppscotch all import. Also returns how many live WebSocket / SSE requests were left out
/// (that format has no place for them).
pub fn export_postman(node: &Value) -> (Value, usize) {
    let mut skipped = 0;
    let name = node["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Relay");
    let mut info = json!({ "name": name, "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" });
    if let Some(d) = node["description"].as_str().filter(|d| !d.is_empty()) {
        info["description"] = json!(d);
    }
    let mut out = json!({ "info": info, "item": pm_items(node, &mut skipped) });
    if let Some(a) = auth_to_postman(&node["auth"]) {
        out["auth"] = a;
    }
    let vars = pm_rows(&node["variables"], false);
    if vars.as_array().is_some_and(|a| !a.is_empty()) {
        out["variable"] = vars;
    }
    (out, skipped)
}

/// A file name for an export: the name without characters Windows refuses, never empty.
pub fn export_file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c }).collect();
    // Kept short: the whole path must stay under Windows' length limit.
    let clean: String = clean.trim().chars().take(120).collect();
    let clean = clean.trim_end_matches(['.', ' ']).trim();
    // CON, NUL, COM1… are devices on Windows, with any extension.
    let device = clean.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.as_bytes()[3].is_ascii_digit());
    match (clean.is_empty(), reserved) {
        (true, _) => "collection.postman_collection.json".into(),
        (false, true) => format!("_{clean}.postman_collection.json"),
        _ => format!("{clean}.postman_collection.json"),
    }
}

const METHODS: [&str; 8] = ["get", "post", "put", "patch", "delete", "head", "options", "trace"];

/// Follows a local `$ref` (`#/components/schemas/X`).
fn deref<'a>(spec: &'a Value, v: &'a Value) -> &'a Value {
    let mut v = v;
    for _ in 0..8 {
        match v["$ref"].as_str().and_then(|r| r.strip_prefix('#')) {
            Some(ptr) => match spec.pointer(ptr) {
                Some(t) => v = t,
                None => return v,
            },
            None => return v,
        }
    }
    v
}

/// Most schema nodes one example is built from: in a big spec whose objects refer to other wide
/// objects, the depth limit alone still lets an example grow to millions of values (the import
/// would hang).
const EXAMPLE_NODES: usize = 4000;

/// An example value built from a JSON schema.
fn example(spec: &Value, schema: &Value, depth: usize) -> Value {
    let mut left = EXAMPLE_NODES;
    example_in(spec, schema, depth, &mut left)
}

fn example_in(spec: &Value, schema: &Value, depth: usize, left: &mut usize) -> Value {
    let s = deref(spec, schema);
    if depth > 6 || *left == 0 {
        return Value::Null;
    }
    *left -= 1;
    if !s["example"].is_null() {
        return s["example"].clone();
    }
    if let Some(e) = s["examples"].as_array().and_then(|a| a.first()) {
        return e.clone();
    }
    if !s["default"].is_null() {
        return s["default"].clone();
    }
    if let Some(e) = s["enum"].as_array().and_then(|a| a.first()) {
        return e.clone();
    }
    for k in ["allOf", "oneOf", "anyOf"] {
        if let Some(parts) = s[k].as_array() {
            if k == "allOf" {
                let mut out = Map::new();
                let mut plain = None;
                for p in parts {
                    match example_in(spec, p, depth + 1, left) {
                        Value::Object(o) => out.extend(o),
                        Value::Null => {}
                        v => plain = plain.or(Some(v)),
                    }
                }
                // Properties written next to `allOf` belong to the object too.
                example_props(spec, s, depth, left, &mut out);
                // `allOf: [{ $ref: an enum }]` is a value, not an object.
                return match plain {
                    Some(v) if out.is_empty() => v,
                    _ => Value::Object(out),
                };
            }
            if let Some(first) = parts.first() {
                return example_in(spec, first, depth + 1, left);
            }
        }
    }
    let ty = match &s["type"] {
        Value::Array(a) => a.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or("string").to_string(),
        Value::String(t) => t.clone(),
        _ if s["properties"].is_object() => "object".into(),
        _ if s["items"].is_object() => "array".into(),
        _ => String::new(),
    };
    match ty.as_str() {
        "object" => {
            let mut out = Map::new();
            example_props(spec, s, depth, left, &mut out);
            Value::Object(out)
        }
        "array" => json!([example_in(spec, &s["items"], depth + 1, left)]),
        "integer" => json!(0),
        "number" => json!(0.0),
        "boolean" => json!(true),
        "string" => json!(match s["format"].as_str().unwrap_or("") {
            "date-time" => "2024-01-01T00:00:00Z",
            "date" => "2024-01-01",
            "email" => "user@example.com",
            "uuid" => "00000000-0000-0000-0000-000000000000",
            "uri" | "url" => "https://example.com",
            "binary" => "",
            _ => "string",
        }),
        _ => Value::Null,
    }
}

/// Adds an example of each property of `s`, without the read-only ones: a request must not send
/// them (examples are only built for requests).
fn example_props(spec: &Value, s: &Value, depth: usize, left: &mut usize, out: &mut Map<String, Value>) {
    for (k, v) in s["properties"].as_object().into_iter().flatten() {
        if v["readOnly"].as_bool() != Some(true) && deref(spec, v)["readOnly"].as_bool() != Some(true) {
            out.insert(k.clone(), example_in(spec, v, depth + 1, left));
        }
    }
}

/// The value a schema (or a Swagger 2 parameter) states itself: its example, `x-example`,
/// default or first enum value; None when it only has a type.
fn given_example(spec: &Value, schema: &Value) -> Option<Value> {
    let s = deref(spec, schema);
    ["example", "x-example", "default"].iter().map(|k| &s[*k]).find(|v| !v.is_null()).or_else(|| s["examples"].as_array().and_then(|a| a.first())).or_else(|| s["enum"].as_array().and_then(|a| a.first())).cloned()
}

/// An example value as the text of a query parameter or form field: a list as comma-separated
/// values (`a,b`), not JSON (`["a","b"]`).
fn example_text(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(text_of).collect::<Vec<_>>().join(","),
        o => text_of(o),
    }
}

/// The first server's URL with its variables filled in.
fn server_url(spec: &Value) -> String {
    if let Some(s) = spec["servers"].as_array().and_then(|a| a.first()) {
        let mut url = s["url"].as_str().unwrap_or("").to_string();
        if let Some(vars) = s["variables"].as_object() {
            for (k, v) in vars {
                url = url.replace(&format!("{{{k}}}"), &text_of(&v["default"]));
            }
        }
        return url.trim_end_matches('/').to_string();
    }
    if let Some(host) = spec["host"].as_str() {
        let scheme = spec["schemes"].as_array().and_then(|a| a.first()).and_then(Value::as_str).unwrap_or("https");
        return format!("{scheme}://{host}{}", spec["basePath"].as_str().unwrap_or("")).trim_end_matches('/').to_string();
    }
    String::new()
}

/// One request per operation, in a folder per tag; `{{baseUrl}}` holds the first server.
fn openapi(spec: &Value) -> Value {
    let title = spec["info"]["title"].as_str().filter(|s| !s.is_empty()).unwrap_or("OpenAPI import");
    let mut c = collection(title);
    c["description"] = json!(desc_of(&spec["info"]["description"]));
    let mut vars = vec![kv("baseUrl", &server_url(spec), "", true)];
    // Security schemes Relay can send, in the file's order: (name, auth, variables to fill in).
    let schemes: Vec<(String, Value, &[&str])> = spec["components"]["securitySchemes"]
        .as_object()
        .or_else(|| spec["securityDefinitions"].as_object())
        .into_iter()
        .flatten()
        .filter_map(|(name, s)| scheme_auth(deref(spec, s)).map(|(a, v)| (name.clone(), a, v)))
        .collect();
    let mut used: Vec<usize> = vec![];
    // The spec's own `security`, else (as before) the first scheme Relay can send.
    let top = match security_choice(&spec["security"], &schemes) {
        Some(choice) => choice,
        None => (!schemes.is_empty()).then_some(0),
    };
    if let Some(i) = top {
        c["auth"] = schemes[i].1.clone();
        used.push(i);
    }
    let mut folders: Vec<(String, Value)> = vec![];
    let mut loose = vec![];
    for (path, ops) in spec["paths"].as_object().into_iter().flatten() {
        let ops = deref(spec, ops);
        let shared: Vec<Value> = ops["parameters"].as_array().cloned().unwrap_or_default();
        for m in METHODS {
            let Some(op) = ops.get(m).filter(|o| o.is_object()) else { continue };
            let (tail, inline) = path_colon(path);
            let mut url = format!("{{{{baseUrl}}}}{tail}");
            let name = op["summary"].as_str().or(op["operationId"].as_str()).map(str::to_string).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{} {path}", m.to_uppercase()));
            let mut r = request(&name, &m.to_uppercase(), &url);
            r["description"] = json!(op["description"].as_str().unwrap_or(""));
            // An operation's own `security`: `[]` (or `[{}]`) is a public endpoint, another
            // scheme than the collection's is set on the request.
            match security_choice(&op["security"], &schemes) {
                Some(None) if top.is_some() => r["auth"] = json!({ "type": "none" }),
                Some(Some(i)) if Some(i) != top => {
                    r["auth"] = schemes[i].1.clone();
                    if !used.contains(&i) {
                        used.push(i);
                    }
                }
                _ => {}
            }
            // Swagger 2: the operation's own `consumes` replaces the file's.
            let consumes = if op["consumes"].is_array() { &op["consumes"] } else { &spec["consumes"] };
            let consumes_form = consumes.as_array().is_some_and(|a| a.iter().any(|x| x.as_str().is_some_and(|s| s.contains("urlencoded"))));
            let mut params: Vec<Value> = shared.clone();
            for p in op["parameters"].as_array().into_iter().flatten() {
                let pd = deref(spec, p);
                params.retain(|x| deref(spec, x)["name"] != pd["name"] || deref(spec, x)["in"] != pd["in"]);
                params.push(p.clone());
            }
            let (mut qs, mut hs, mut pv, mut form) = (vec![], vec![], vec![], vec![]);
            let mut body = None;
            for p in &params {
                let p = deref(spec, p);
                let pname = p["name"].as_str().unwrap_or("");
                // Swagger 2 puts a non-body parameter's type, default and enum on the parameter itself.
                let ex = if !p["example"].is_null() { example_text(&p["example"]) } else if let Some((_, e)) = p["examples"].as_object().and_then(|o| o.iter().next()) { example_text(&deref(spec, e)["value"]) } else if p["schema"].is_object() { example_text(&example(spec, &p["schema"], 0)).trim_matches('"').to_string() } else { given_example(spec, p).map(|v| example_text(&v)).unwrap_or_default() };
                let ex = if ex == "string" || (ex == "0" || ex == "0.0") && !p["required"].as_bool().unwrap_or(false) { String::new() } else { ex };
                let d = p["description"].as_str().unwrap_or("");
                match p["in"].as_str().unwrap_or("") {
                    "query" => qs.push(kv(&plain_query(pname, true), &plain_query(&ex, false), d, p["required"].as_bool() == Some(true))),
                    "header" => {
                        // OpenAPI 3 ignores these three as parameters (the body and the auth set
                        // them); an empty Authorization also switched the collection's auth off.
                        let own = ["accept", "content-type", "authorization"].iter().any(|n| pname.eq_ignore_ascii_case(n));
                        if own && (ex.is_empty() || spec["swagger"].is_null()) {
                            continue;
                        }
                        // The API key's own header comes from the auth.
                        let by_auth = schemes.iter().any(|(_, a, _)| a["apikey"]["in"] == "header" && a["apikey"]["key"].as_str().is_some_and(|k| k.eq_ignore_ascii_case(pname)));
                        hs.push(kv(pname, &ex, d, !by_auth && (!ex.is_empty() || p["required"].as_bool() == Some(true))));
                    }
                    "path" => pv.push(kv(pname, &ex, d, true)),
                    "formData" => {
                        let mut row = kv(pname, if p["type"] == "file" { "" } else { ex.as_str() }, d, true);
                        row["type"] = json!(if p["type"] == "file" { "file" } else { "text" });
                        form.push(row);
                    }
                    "body" => body = Some(example(spec, &p["schema"], 0)),
                    _ => {}
                }
            }
            // Path parameters written as `{{variables}}` get their example there.
            for (name, var) in inline {
                let ex = pv.iter().find(|p| p["key"] == *name).map(|p| p["value"].clone()).unwrap_or_else(|| json!(""));
                match vars.iter_mut().find(|v| v["key"] == *var) {
                    Some(v) if v["value"] == "" => v["value"] = ex,
                    Some(_) => {}
                    None => vars.push(kv(&var, ex.as_str().unwrap_or(""), "", true)),
                }
            }
            if !qs.is_empty() {
                let enabled: Vec<String> = qs.iter().filter(|q| q["enabled"] == true).map(|q| format!("{}={}", q["key"].as_str().unwrap_or(""), q["value"].as_str().unwrap_or(""))).collect();
                if !enabled.is_empty() {
                    url = format!("{url}?{}", enabled.join("&"));
                    r["url"] = json!(url);
                }
            }
            r["params"] = Value::Array(qs);
            r["headers"] = Value::Array(hs);
            r["pathVars"] = Value::Array(path_vars(&url, &pv));
            let content = &deref(spec, &op["requestBody"])["content"];
            if let Some(media) = content.as_object() {
                let pick = media.iter().find(|(k, _)| *k == "application/json").or_else(|| media.iter().find(|(k, _)| k.contains("json"))).or_else(|| media.iter().next());
                if let Some((ct, mt)) = pick {
                    let ex = if !mt["example"].is_null() {
                        mt["example"].clone()
                    } else if let Some((_, e)) = mt["examples"].as_object().and_then(|o| o.iter().next()) {
                        deref(spec, e)["value"].clone()
                    } else {
                        example(spec, &mt["schema"], 0)
                    };
                    if ct.contains("x-www-form-urlencoded") || ct.contains("multipart/form-data") {
                        let rows: Vec<Value> = deref(spec, &mt["schema"])["properties"].as_object().into_iter().flatten().map(|(k, s)| {
                            let s = deref(spec, s);
                            let file = s["format"] == "binary";
                            // A field gets the value the spec gives (example, default, enum), not a placeholder.
                            let val = if file { String::new() } else { given_example(spec, s).map(|v| example_text(&v)).unwrap_or_default() };
                            let mut row = kv(k, &val, s["description"].as_str().unwrap_or(""), true);
                            row["type"] = json!(if file { "file" } else { "text" });
                            row
                        }).collect();
                        if ct.contains("multipart") {
                            form = rows;
                        } else {
                            r["body"]["mode"] = json!("urlencoded");
                            r["body"]["urlencoded"] = Value::Array(rows);
                        }
                    } else {
                        // What Relay sends for this kind of body when no header says otherwise.
                        let usual = if ct.contains("json") {
                            body = Some(ex);
                            "application/json"
                        } else if deref(spec, &mt["schema"])["format"] == "binary" || ct.starts_with("application/octet-stream") || ct.starts_with("image/") {
                            // The body is a file: the request asks for it.
                            r["body"]["mode"] = json!("binary");
                            r["body"]["file"] = json!("");
                            "application/octet-stream"
                        } else {
                            let lang = if ct.contains("xml") { "xml" } else if ct.contains("html") { "html" } else { "text" };
                            r["body"]["mode"] = json!("raw");
                            r["body"]["rawLang"] = json!(lang);
                            r["body"]["raw"] = json!(text_of(&ex));
                            match lang {
                                "xml" => "application/xml",
                                "html" => "text/html",
                                _ => "text/plain",
                            }
                        };
                        // `application/merge-patch+json`, `text/xml`…: servers refuse the usual type.
                        let bare = ct.split(';').next().unwrap_or("").trim();
                        let set = r["headers"].as_array().is_some_and(|a| a.iter().any(|h| h["key"].as_str().is_some_and(|k| k.eq_ignore_ascii_case("content-type"))));
                        if bare != usual && !bare.contains('*') && !bare.is_empty() && !set {
                            if let Some(a) = r["headers"].as_array_mut() {
                                a.push(kv("Content-Type", bare, "", true));
                            }
                        }
                    }
                }
            }
            if !form.is_empty() {
                r["body"]["mode"] = json!(if consumes_form && !form.iter().any(|f| f["type"] == "file") { "urlencoded" } else { "formdata" });
                let key = if r["body"]["mode"] == "urlencoded" { "urlencoded" } else { "formdata" };
                r["body"][key] = Value::Array(form);
            }
            if let Some(b) = body {
                r["body"]["mode"] = json!("raw");
                r["body"]["rawLang"] = json!("json");
                r["body"]["raw"] = json!(if b.is_null() { "{\n  \n}".to_string() } else { serde_json::to_string_pretty(&b).unwrap_or_default() });
            }
            match op["tags"].as_array().and_then(|t| t.first()).and_then(Value::as_str) {
                Some(tag) => {
                    if let Some((_, f)) = folders.iter_mut().find(|(n, _)| n == tag) {
                        f["items"].as_array_mut().unwrap().push(r);
                    } else {
                        let mut f = folder(tag);
                        if let Some(d) = spec["tags"].as_array().and_then(|a| a.iter().find(|t| t["name"] == tag)) {
                            f["description"] = json!(d["description"].as_str().unwrap_or(""));
                        }
                        f["items"].as_array_mut().unwrap().push(r);
                        folders.push((tag.to_string(), f));
                    }
                }
                None => loose.push(r),
            }
        }
    }
    let mut items: Vec<Value> = folders.into_iter().map(|(_, f)| f).collect();
    items.extend(loose);
    c["items"] = Value::Array(items);
    for i in used {
        for v in schemes[i].2 {
            if !vars.iter().any(|x| x["key"] == *v) {
                vars.push(kv(v, "", "", true));
            }
        }
    }
    c["variables"] = Value::Array(vars);
    c
}

/// A security scheme as Relay's auth, with the variables it refers to; None for kinds Relay has
/// no form for (mutual TLS, digest…).
fn scheme_auth(s: &Value) -> Option<(Value, &'static [&'static str])> {
    let ty = s["type"].as_str().unwrap_or("");
    let scheme = |w: &str| ty == "http" && s["scheme"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(w));
    if scheme("bearer") || ty == "oauth2" || ty == "openIdConnect" {
        return Some((json!({ "type": "bearer", "bearer": { "token": "{{token}}" } }), &["token"]));
    }
    if scheme("basic") || ty == "basic" {
        return Some((json!({ "type": "basic", "basic": { "username": "{{username}}", "password": "{{password}}" } }), &["username", "password"]));
    }
    if ty == "apiKey" {
        let auth = json!({ "type": "apikey", "apikey": { "key": s["name"].as_str().unwrap_or("X-API-Key"), "value": "{{apiKey}}", "in": if s["in"] == "query" { "query" } else { "header" } } });
        return Some((auth, &["apiKey"]));
    }
    None
}

/// What a `security` list asks for: None when there is no list (or it names only schemes Relay
/// cannot send), Some(None) for no auth (`[]` or `[{}]`), else the first scheme Relay can send.
fn security_choice(sec: &Value, schemes: &[(String, Value, &[&str])]) -> Option<Option<usize>> {
    let list = sec.as_array()?;
    if list.iter().all(|e| e.as_object().is_none_or(|o| o.is_empty())) {
        return Some(None);
    }
    list.iter().flat_map(|e| e.as_object().into_iter().flat_map(|o| o.keys())).find_map(|k| schemes.iter().position(|s| s.0 == *k)).map(Some)
}

/// `/users/{id}` → `/users/:id`. Relay's `:name` is always a whole path segment of letters,
/// digits, `_` and `-`; any other parameter (`/{Sid}.json`, `/{name}:cancel`) is written
/// `{{name}}` and listed as (parameter, variable).
fn path_colon(path: &str) -> (String, Vec<(String, String)>) {
    // Built once: a spec with thousands of operations calls this for every one.
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\{([^{}/]+)\}").unwrap());
    let mut inline: Vec<(String, String)> = vec![];
    let out = re.replace_all(path, |c: &regex::Captures| {
        let (all, name) = (c.get(0).unwrap(), &c[1]);
        let whole = path[..all.start()].ends_with('/') && (all.end() == path.len() || path[all.end()..].starts_with('/'));
        if whole && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return format!(":{name}");
        }
        // The names the import itself uses for the server and the auth stay theirs.
        let var = if ["baseUrl", "token", "username", "password", "apiKey"].contains(&name) { format!("{name}_path") } else { name.trim().to_string() };
        let text = format!("{{{{{var}}}}}");
        if !inline.iter().any(|(n, _)| n == name) {
            inline.push((name.to_string(), var));
        }
        text
    });
    let out = out.into_owned();
    (out, inline)
}

// ---------------------------------------------------------------------------------------------
// YAML (the subset OpenAPI files use): block maps and lists, plain / quoted scalars, block
// scalars (| and >), flow [..] and {..}, comments, anchors with their aliases and `<<` merges.
// Tags are skipped. A line that cannot be read is an error, never a document cut short.

struct Line<'a> {
    indent: usize,
    text: &'a str,
    raw: &'a str,
}

/// Whether a quote at byte `i` starts a quoted scalar. In YAML a quote only opens at the start
/// of a token: the `'` of a plain `don't` is a letter (taking it for a quote hid the rest of the
/// line's comment, or ran a flow list on to the end of the file).
fn opens_quote(b: &[u8], i: usize) -> bool {
    i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'[' | b'{' | b',' | b':')
}

/// Walks YAML text by quoting state: `f(i, byte)` sees every byte outside quoted scalars and
/// returns true to stop there (its index is returned). `''` inside single quotes and `\x`
/// inside double quotes stay inside.
fn yaml_scan(s: &str, f: impl FnMut(usize, u8) -> bool) -> Option<usize> {
    yaml_scan_from(s, &mut Quoted::default(), f)
}

/// How far [`yaml_scan_from`] has read a text, and whether it is inside quotes there.
#[derive(Default)]
struct Quoted {
    at: usize,
    sq: bool,
    dq: bool,
}

/// [`yaml_scan`] going on from where `st` stopped, for text that grows line by line.
fn yaml_scan_from(s: &str, st: &mut Quoted, mut f: impl FnMut(usize, u8) -> bool) -> Option<usize> {
    let b = s.as_bytes();
    let Quoted { at: mut i, mut sq, mut dq } = *st;
    while i < b.len() {
        match b[i] {
            b'\\' if dq => i += 1,
            b'"' if dq => dq = false,
            b'\'' if sq => {
                if b.get(i + 1) == Some(&b'\'') {
                    i += 1;
                } else {
                    sq = false;
                }
            }
            _ if sq || dq => {}
            b'"' if opens_quote(b, i) => dq = true,
            b'\'' if opens_quote(b, i) => sq = true,
            c => {
                if f(i, c) {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    *st = Quoted { at: i, sq, dq };
    None
}

/// Cuts a ` #` comment outside quotes.
fn strip_comment(s: &str) -> &str {
    let b = s.as_bytes();
    match yaml_scan(s, |i, c| c == b'#' && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t')) {
        Some(i) => s[..i].trim_end(),
        None => s.trim_end(),
    }
}

pub fn yaml(text: &str) -> Result<Value, String> {
    let lines: Vec<Line> = text
        .lines()
        .map(|raw| {
            let indent = raw.len() - raw.trim_start_matches(' ').len();
            Line { indent, text: strip_comment(&raw[indent..]), raw }
        })
        .collect();
    let mut p = Yaml { lines, i: 0, depth: 0, anchors: Default::default(), copied: 0 };
    p.skip_blank();
    if p.i < p.lines.len() && (p.lines[p.i].text == "---" || p.lines[p.i].text.starts_with("%")) {
        p.i += 1;
        p.skip_blank();
    }
    if p.i >= p.lines.len() {
        return Ok(Value::Null);
    }
    let ind = p.lines[p.i].indent;
    let v = p.node(ind)?;
    p.skip_blank();
    // Only a new document may follow; anything else is text the reader could not place.
    if p.lines.get(p.i).is_some_and(|l| l.text != "..." && !l.text.starts_with("---")) {
        return Err(bad_line(p.i + 1));
    }
    Ok(v)
}

fn bad_line(n: usize) -> String {
    tf(format!("Dòng {n}: cần `khoá: giá trị` (kiểm tra thụt lề và dấu nháy)"))
}

/// Most values copied through aliases: a few lines of nested aliases could ask for billions.
const YAML_COPIES: usize = 200_000;

/// The value an alias `*name` stands for (null when the name is unknown).
fn alias(anchors: &std::collections::HashMap<String, Value>, copied: &mut usize, name: &str) -> Result<Value, String> {
    let Some(v) = anchors.get(name) else { return Ok(Value::Null) };
    *copied += weight(v, YAML_COPIES);
    if *copied > YAML_COPIES {
        return Err(tr("YAML dùng quá nhiều bí danh (*tên)").into());
    }
    Ok(v.clone())
}

/// The name in `*name`, when that is all `s` is.
fn alias_name(s: &str) -> Option<&str> {
    s.trim().strip_prefix('*').filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))
}

/// Splits `&name` and tags (`!!str`) off the front of a value.
fn take_anchor(s: &str) -> (Option<String>, &str) {
    let mut s = s.trim();
    let mut name = None;
    while (s.starts_with('&') || s.starts_with('!')) && !s.starts_with("!=") {
        let (word, rest) = s.split_once(' ').map_or((s, ""), |(a, b)| (a, b.trim_start()));
        if let Some(n) = word.strip_prefix('&') {
            name = Some(n.to_string());
        }
        s = rest;
    }
    (name, s)
}

/// Where the quote `q` closes in text that starts inside it.
fn quote_close(s: &str, q: u8) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && q == b'"' {
            i += 1;
        } else if b[i] == q {
            if q == b'"' || b.get(i + 1) != Some(&q) {
                return Some(i);
            }
            i += 1;
        }
        i += 1;
    }
    None
}

struct Yaml<'a> {
    lines: Vec<Line<'a>>,
    i: usize,
    /// Nesting of `node` calls: a hostile or broken file cannot overflow the stack.
    depth: usize,
    anchors: std::collections::HashMap<String, Value>,
    copied: usize,
}

/// Deepest nesting the YAML reader follows (block and flow levels each); real specs stay far below.
const YAML_DEPTH: usize = 128;

fn too_deep() -> String {
    tf(format!("YAML lồng quá {YAML_DEPTH} cấp"))
}

/// Finds the `key:` separator of a mapping line, outside quotes and brackets.
fn key_split(s: &str) -> Option<(String, &str)> {
    let b = s.as_bytes();
    if b.first().is_some_and(|c| *c == b'"' || *c == b'\'') {
        let q = b[0];
        let mut i = 1;
        while i < b.len() && (b[i] != q || (q == b'\'' && b.get(i + 1) == Some(&b'\''))) {
            // `''` inside single quotes is a quote, `\x` inside double quotes an escape.
            i += if (b[i] == b'\\' && q == b'"') || (b[i] == b'\'' && q == b'\'') { 2 } else { 1 };
        }
        let rest = s.get(i + 1..)?.trim_start();
        let rest = rest.strip_prefix(':')?;
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            return None;
        }
        let key = scalar(&s[..=i.min(s.len() - 1)]);
        return Some((text_of(&key), rest.trim()));
    }
    if b.first().is_some_and(|c| matches!(c, b'[' | b'{' | b'-' | b'|' | b'>')) && !s.starts_with("-:") {
        if b[0] == b'-' && b.get(1).is_some_and(|c| *c == b' ') || b[0] != b'-' {
            return None;
        }
    }
    let mut i = 0;
    while i < b.len() {
        if b[i] == b':' && (i + 1 == b.len() || b[i + 1] == b' ' || b[i + 1] == b'\t') {
            return Some((s[..i].trim().to_string(), s[i + 1..].trim()));
        }
        i += 1;
    }
    None
}

fn is_item(s: &str) -> bool {
    s == "-" || s.starts_with("- ")
}

impl<'a> Yaml<'a> {
    fn skip_blank(&mut self) {
        while self.i < self.lines.len() && self.lines[self.i].text.is_empty() {
            self.i += 1;
        }
    }

    fn node(&mut self, indent: usize) -> Result<Value, String> {
        if self.depth >= YAML_DEPTH {
            return Err(too_deep());
        }
        self.depth += 1;
        let v = self.node_at(indent);
        self.depth -= 1;
        v
    }

    fn node_at(&mut self, indent: usize) -> Result<Value, String> {
        self.skip_blank();
        if self.i >= self.lines.len() {
            return Ok(Value::Null);
        }
        if is_item(self.lines[self.i].text) {
            self.seq(indent)
        } else if key_split(self.lines[self.i].text).is_some() {
            self.map(indent)
        } else {
            // A lone scalar (or a flow collection) on its own line(s).
            // Its next lines may stand at the same indent (the key above is further left).
            let v = self.inline(self.lines[self.i].text.to_string(), indent.saturating_sub(1))?;
            Ok(v)
        }
    }

    /// Keeps a value under its anchor's name.
    fn named(&mut self, name: Option<String>, v: Value) -> Value {
        if let Some(n) = name {
            self.anchors.insert(n, v.clone());
        }
        v
    }

    fn seq(&mut self, indent: usize) -> Result<Value, String> {
        let mut out = vec![];
        loop {
            self.skip_blank();
            if self.i >= self.lines.len() || self.lines[self.i].indent != indent || !is_item(self.lines[self.i].text) {
                break;
            }
            let text = self.lines[self.i].text;
            let (name, rest) = take_anchor(&text[1..]);
            if rest.is_empty() {
                self.i += 1;
                self.skip_blank();
                let v = if self.i < self.lines.len() && self.lines[self.i].indent > indent {
                    let ni = self.lines[self.i].indent;
                    self.node(ni)?
                } else {
                    Value::Null
                };
                out.push(self.named(name, v));
                continue;
            }
            let offset = indent + (text.len() - rest.len());
            let v = if is_item(rest) || key_split(rest).is_some() {
                // The item is a map or list starting on this line: re-read the line at its own indent.
                self.lines[self.i].indent = offset;
                self.lines[self.i].text = rest;
                self.node(offset)?
            } else {
                self.inline(rest.to_string(), indent)?
            };
            out.push(self.named(name, v));
        }
        Ok(Value::Array(out))
    }

    fn map(&mut self, indent: usize) -> Result<Value, String> {
        let mut out = Map::new();
        let mut merged: Vec<Value> = vec![];
        loop {
            self.skip_blank();
            if self.i >= self.lines.len() || self.lines[self.i].indent != indent || is_item(self.lines[self.i].text) || self.lines[self.i].text == "---" || self.lines[self.i].text == "..." {
                break;
            }
            let Some((key, rest)) = key_split(self.lines[self.i].text) else {
                return Err(bad_line(self.i + 1));
            };
            let key = key.trim_matches(|c| c == '"' || c == '\'').to_string();
            let (name, rest) = take_anchor(rest);
            let v = if rest.is_empty() {
                self.i += 1;
                self.skip_blank();
                if self.i < self.lines.len() && self.lines[self.i].indent > indent {
                    let ni = self.lines[self.i].indent;
                    self.node(ni)?
                } else if self.i < self.lines.len() && self.lines[self.i].indent == indent && is_item(self.lines[self.i].text) {
                    self.seq(indent)?
                } else {
                    Value::Null
                }
            } else {
                self.inline(rest.to_string(), indent)?
            };
            let v = self.named(name, v);
            if key == "<<" {
                merged.push(v);
            } else {
                out.insert(key, v);
            }
        }
        // `<<: *base` (or a list of them) fills in the keys the map does not set itself.
        for m in merged {
            let maps = if let Value::Array(a) = m { a } else { vec![m] };
            for (k, v) in maps.into_iter().filter_map(|x| if let Value::Object(o) = x { Some(o) } else { None }).flatten() {
                out.entry(k).or_insert(v);
            }
        }
        Ok(Value::Object(out))
    }

    /// A value written after `key:` or `- ` (the current line); moves past what it reads.
    fn inline(&mut self, rest: String, indent: usize) -> Result<Value, String> {
        let (name, body) = take_anchor(&rest);
        let v = self.inline_value(body.to_string(), indent)?;
        Ok(self.named(name, v))
    }

    fn inline_value(&mut self, rest: String, indent: usize) -> Result<Value, String> {
        if rest.starts_with('|') || rest.starts_with('>') {
            let fold = rest.starts_with('>');
            let keep = rest.contains('+');
            let strip = rest.contains('-');
            self.i += 1;
            let mut body: Vec<&str> = vec![];
            let mut block_indent = None;
            while self.i < self.lines.len() {
                let l = &self.lines[self.i];
                if l.raw.trim().is_empty() {
                    body.push("");
                    self.i += 1;
                    continue;
                }
                if l.indent <= indent {
                    break;
                }
                let bi = *block_indent.get_or_insert(l.indent);
                if l.indent < bi {
                    break;
                }
                body.push(&l.raw[bi.min(l.raw.len())..]);
                self.i += 1;
            }
            while !keep && body.last() == Some(&"") {
                body.pop();
            }
            let mut s = if fold {
                let mut s = String::new();
                for (k, l) in body.iter().enumerate() {
                    // A blank line is one line break, not two; indented lines keep theirs.
                    if k > 0 && (l.is_empty() || !body[k - 1].is_empty() || l.starts_with(' ')) {
                        s.push(if l.is_empty() || l.starts_with(' ') || body[k - 1].starts_with(' ') { '\n' } else { ' ' });
                    }
                    s.push_str(l);
                }
                s
            } else {
                body.join("\n")
            };
            if !strip && !body.is_empty() {
                s.push('\n');
            }
            return Ok(Value::String(s));
        }
        if rest.starts_with('[') || rest.starts_with('{') {
            let mut text = rest;
            self.i += 1;
            // Each line is scanned once: reading all the text again for every line added froze
            // the window on a big JSON file with one mistake in it.
            let (mut seen, mut depth) = (Quoted::default(), 0i32);
            loop {
                yaml_scan_from(&text, &mut seen, |_, c| {
                    match c {
                        b'[' | b'{' => depth += 1,
                        b']' | b'}' => depth -= 1,
                        _ => {}
                    }
                    false
                });
                if depth <= 0 || self.i >= self.lines.len() {
                    break;
                }
                text.push(' ');
                text.push_str(self.lines[self.i].text);
                self.i += 1;
            }
            let mut f = Flow { b: text.as_bytes(), i: 0, depth: 0, anchors: &self.anchors, copied: self.copied };
            let v = f.value()?;
            self.copied = f.copied;
            return Ok(v);
        }
        let first = self.i;
        self.i += 1;
        if let Some(n) = alias_name(&rest) {
            return alias(&self.anchors, &mut self.copied, n);
        }
        let mut s = rest;
        // A quoted scalar runs to its closing quote, whatever the lines between look like (long
        // descriptions often hold `word: ` or start a line with `- `).
        if let Some(q) = s.bytes().next().filter(|c| matches!(c, b'"' | b'\'')) {
            if quote_close(&s[1..], q).is_some() {
                return Ok(scalar(&s));
            }
            let mut blanks = 0;
            while let Some(l) = self.lines.get(self.i).map(|l| l.raw.trim()) {
                self.i += 1;
                if l.is_empty() {
                    blanks += 1;
                    continue;
                }
                let slashes = s.len() - s.trim_end_matches('\\').len();
                if q == b'"' && slashes % 2 == 1 {
                    // `\` at the end of a line joins it to the next without a space.
                    s.pop();
                } else if blanks == 0 {
                    s.push(' ');
                }
                s.push_str(&if q == b'"' { "\\n" } else { "\n" }.repeat(blanks));
                blanks = 0;
                if let Some(e) = quote_close(l, q) {
                    s.push_str(&l[..=e]);
                    return Ok(scalar(&s));
                }
                s.push_str(l);
            }
            let n = first + 1;
            return Err(tf(format!("Dòng {n}: dấu nháy chưa đóng")));
        }
        // A plain scalar may go on over more indented lines, blank ones between them included.
        loop {
            let mut k = self.i;
            while self.lines.get(k).is_some_and(|l| l.raw.trim().is_empty()) {
                k += 1;
            }
            let Some(l) = self.lines.get(k).filter(|l| l.indent > indent && !l.text.is_empty() && key_split(l.text).is_none()) else { break };
            s.push_str(&if k == self.i { " ".to_string() } else { "\n".repeat(k - self.i) });
            s.push_str(l.text);
            self.i = k + 1;
        }
        Ok(scalar(&s))
    }
}

/// Double-quoted text with escapes JSON does not have (`\x41`, `\e`, `\ `, `\'`) or a raw tab.
fn yaml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = it.next() else { break };
        let digits = match e {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => 0,
        };
        if digits > 0 {
            let hex = it.as_str().get(..digits).unwrap_or("");
            match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                Some(ch) => {
                    out.push(ch);
                    it = it.as_str()[digits..].chars();
                }
                None => out.extend(['\\', e]),
            }
            continue;
        }
        out.push(match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'a' => '\u{7}',
            'b' => '\u{8}',
            'e' => '\u{1b}',
            '_' => '\u{a0}',
            o => o,
        });
    }
    out
}

fn scalar(s: &str) -> Value {
    let s = s.trim();
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        return serde_json::from_str::<Value>(s).unwrap_or_else(|_| Value::String(yaml_unescape(&s[1..s.len() - 1])));
    }
    if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2 {
        return Value::String(s[1..s.len() - 1].replace("''", "'"));
    }
    if s.starts_with('*') {
        return Value::Null;
    }
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    if s.bytes().all(|c| c.is_ascii_digit() || c == b'-' || c == b'+') && s.trim_start_matches(['-', '+']).bytes().all(|c| c.is_ascii_digit()) && !s.trim_start_matches(['-', '+']).is_empty() {
        let digits = s.trim_start_matches(['-', '+']);
        if !(digits.len() > 1 && digits.starts_with('0')) {
            if let Ok(n) = s.parse::<i64>() {
                return json!(n);
            }
        }
    }
    if s.contains('.') && s.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+' | b'e' | b'E')) && s.bytes().any(|c| c.is_ascii_digit()) {
        if let Ok(f) = s.parse::<f64>() {
            return json!(f);
        }
    }
    Value::String(s.to_string())
}

/// Flow collections: `[a, b]`, `{k: v}` (JSON is a subset).
struct Flow<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
    anchors: &'a std::collections::HashMap<String, Value>,
    copied: usize,
}

impl Flow<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && (self.b[self.i] as char).is_whitespace() {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        if self.depth >= YAML_DEPTH {
            return Err(too_deep());
        }
        self.depth += 1;
        let v = self.value_at();
        self.depth -= 1;
        v
    }

    fn value_at(&mut self) -> Result<Value, String> {
        self.ws();
        match self.b.get(self.i) {
            Some(b'[') => {
                self.i += 1;
                let mut out = vec![];
                loop {
                    self.ws();
                    if self.b.get(self.i) == Some(&b']') {
                        self.i += 1;
                        break;
                    }
                    out.push(self.value()?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err(tr("Thiếu dấu ] trong YAML").into()),
                    }
                }
                Ok(Value::Array(out))
            }
            Some(b'{') => {
                self.i += 1;
                let mut out = Map::new();
                loop {
                    self.ws();
                    if self.b.get(self.i) == Some(&b'}') {
                        self.i += 1;
                        break;
                    }
                    let k = text_of(&self.atom(true));
                    self.ws();
                    let v = if self.b.get(self.i) == Some(&b':') {
                        self.i += 1;
                        self.value()?
                    } else {
                        Value::Null
                    };
                    out.insert(k, v);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            break;
                        }
                        _ => return Err(tr("Thiếu dấu } trong YAML").into()),
                    }
                }
                Ok(Value::Object(out))
            }
            Some(b'*') => {
                let start = self.i;
                self.atom(false);
                let name = std::str::from_utf8(&self.b[start..self.i]).ok().and_then(alias_name).unwrap_or("");
                alias(self.anchors, &mut self.copied, name)
            }
            _ => Ok(self.atom(false)),
        }
    }

    fn atom(&mut self, key: bool) -> Value {
        self.ws();
        let start = self.i;
        if let Some(&q) = self.b.get(self.i).filter(|c| **c == b'"' || **c == b'\'') {
            self.i += 1;
            loop {
                if self.i >= self.b.len() {
                    break;
                }
                if self.b[self.i] == q {
                    // `''` is a quote inside a single-quoted scalar, not its end.
                    if q == b'\'' && self.b.get(self.i + 1) == Some(&b'\'') {
                        self.i += 2;
                        continue;
                    }
                    break;
                }
                self.i += if self.b[self.i] == b'\\' && q == b'"' { 2 } else { 1 };
            }
            self.i = (self.i + 1).min(self.b.len());
            return scalar(std::str::from_utf8(&self.b[start..self.i]).unwrap_or(""));
        }
        while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b']' | b'}') && !(key && self.b[self.i] == b':') {
            self.i += 1;
        }
        scalar(std::str::from_utf8(&self.b[start..self.i]).unwrap_or(""))
    }
}

// ---------------------------------------------------------------------------------------------
// History on disk.

#[derive(Clone)]
pub struct Hist {
    /// Unix time in ms.
    pub at: i64,
    pub req: Value,
    pub status: String,
    pub ms: u64,
    /// The response (body cut at 64 KB), for reopening and diffs.
    pub resp: Option<Value>,
}

const HIST_MAX: usize = 300;
const BODY_KEEP: usize = 64 * 1024;
/// Ends a body cut at `BODY_KEEP`.
const CUT_NOTE: &str = "\n… (cut at 64 KB in history)";

fn hist_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-api-history.json")
}

pub fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

/// The history file could not be read or parsed at start: it is kept as it is and
/// [`save_history`] never writes it in this run.
static HIST_BLOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Why (translated), until the API tool takes it with [`history_problem`] to show it.
static HIST_PROBLEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Reads the history file at `path` through [`crate::theme::load_or_keep`]: (entries, blocked,
/// problem). A file that cannot be read or does not parse gives no entries and `blocked`; a broken
/// one is copied to `<name>.bad-<ms>` when `backup`.
fn read_history(path: &std::path::Path, backup: bool) -> (Vec<Hist>, bool, Option<String>) {
    let k: crate::theme::Kept<Value> = crate::theme::load_or_keep(path, backup);
    let list = k
        .value
        .as_array()
        .map(|a| {
            a.iter()
                .map(|h| Hist { at: h["at"].as_i64().unwrap_or(0), req: h["req"].clone(), status: text_of(&h["status"]), ms: h["ms"].as_u64().unwrap_or(0), resp: Some(h["resp"].clone()).filter(|r| r.is_object()) })
                .collect()
        })
        .unwrap_or_default();
    (list, k.blocked, k.problem)
}

pub fn load_history() -> Vec<Hist> {
    let backup = !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none();
    let (list, blocked, problem) = read_history(&hist_path(), backup);
    HIST_BLOCKED.store(blocked, std::sync::atomic::Ordering::SeqCst);
    *HIST_PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = problem.map(|p| tf(format!("{p}. File này sẽ không bị ghi đè trong lần chạy này.")));
    list
}

/// Why the history file was not loaded (once; None after that or when it was fine), for a toast.
// Shown by the API tool after `load_history` (api.rs).
pub fn history_problem() -> Option<String> {
    HIST_PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Trims the response for storage.
pub fn keep_response(r: &Value) -> Value {
    let Some(o) = r.as_object() else { return r.clone() };
    let long = |v: &Value| v.as_str().is_some_and(|b| b.len() > BODY_KEEP);
    // Built field by field: cloning first copied a body of many MB only to cut it.
    let mut out = Map::new();
    for (k, v) in o {
        match (k.as_str(), v.as_str()) {
            ("body", Some(b)) if long(v) => {
                out.insert(k.clone(), json!(format!("{}{CUT_NOTE}", &b[..b.floor_char_boundary(BODY_KEEP)])));
            }
            // An image's bytes stay only when small.
            ("bodyB64", _) if long(v) => {}
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// The request tabs left open, for the next start (native-api-tabs.json). Never read or written in
/// tests or screenshot mode.
fn tabs_path() -> Option<std::path::PathBuf> {
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return None;
    }
    Some(devsuite_server::default_data_dir().join("native-api-tabs.json"))
}

pub fn load_tabs() -> Value {
    tabs_path().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

pub fn save_tabs(text: &str) {
    if let Some(f) = tabs_path() {
        let _ = crate::theme::write_atomic(&f, text);
    }
}

pub fn push_history(h: &mut Vec<Hist>, e: Hist) {
    h.push(e);
    if h.len() > HIST_MAX {
        let extra = h.len() - HIST_MAX;
        h.drain(..extra);
    }
}

/// What replaces a secret in the history file.
pub const MASK: &str = "••••";

/// A secret value with its literal text masked; `{{variables}}` stay as written (they hold no
/// secret themselves). An Authorization value keeps its scheme word ("Bearer ••••").
pub fn mask_secret(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let (scheme, rest) = match s.split_once(' ') {
        Some((w, r)) if !w.contains("{{") && matches!(w.to_ascii_lowercase().as_str(), "bearer" | "basic" | "digest" | "token" | "bot" | "apikey" | "hmac") => (format!("{w} "), r),
        _ => (String::new(), s),
    };
    let mut out = scheme;
    let mut at = 0;
    for (a, b, _) in var_spans(rest) {
        if !rest[at..a].trim().is_empty() && !out.ends_with(MASK) {
            out.push_str(MASK);
        }
        out.push_str(&rest[a..b]);
        at = b;
    }
    if !rest[at..].trim().is_empty() && !out.ends_with(MASK) {
        out.push_str(MASK);
    }
    out
}

/// Headers whose values are credentials.
pub fn is_secret_header(name: &str) -> bool {
    matches!(name.trim().to_ascii_lowercase().as_str(), "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key" | "api-key" | "x-auth-token" | "x-access-token" | "x-csrf-token" | "x-xsrf-token")
}

/// Whether a header's value is kept out of the history file: the usual credential headers, the
/// request's own API key header (`key_name`), and names that say so (`PRIVATE-TOKEN`,
/// `X-Shop-Key`), but not the ones that only describe how to sign in.
fn is_masked_header(name: &str, key_name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    if is_secret_header(&n) || (!key_name.is_empty() && n == key_name.trim().to_ascii_lowercase()) {
        return true;
    }
    if ["access-control-allow-", "access-control-expose-", "access-control-request-"].iter().any(|p| n.starts_with(p)) || matches!(n.as_str(), "www-authenticate" | "proxy-authenticate" | "idempotency-key" | "surrogate-key" | "sec-websocket-key") {
        return false;
    }
    is_secret_key(&n) || n.ends_with("-key")
}

/// A `Cookie` (`a=1; b=2`) or `Set-Cookie` (`a=1; Path=/; HttpOnly`) value with only the cookie
/// values masked: names and attributes stay, so the cookie jar can still list them.
pub fn mask_cookie(v: &str, set: bool) -> String {
    let mask_pair = |p: &str| match p.split_once('=') {
        Some((k, val)) if !val.trim().is_empty() => format!("{k}={}", mask_secret(val.trim())),
        Some((k, _)) => format!("{k}="),
        None => mask_secret(p),
    };
    if set {
        let (first, attrs) = v.split_once(';').map_or((v, None), |(a, b)| (a, Some(b)));
        let mut out = mask_pair(first.trim());
        if let Some(a) = attrs {
            out.push(';');
            out.push_str(a);
        }
        out
    } else {
        v.split(';').map(|p| mask_pair(p.trim())).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("; ")
    }
}

/// A credential header's value masked (cookies keep their names, see [`mask_cookie`]).
fn mask_header(name: &str, v: &str) -> String {
    match name.trim().to_ascii_lowercase().as_str() {
        "cookie" => mask_cookie(v, false),
        "set-cookie" => mask_cookie(v, true),
        _ => mask_secret(v),
    }
}

/// Auth fields that hold secrets, by auth type.
const AUTH_SECRETS: [(&str, &str); 8] = [("bearer", "token"), ("basic", "password"), ("apikey", "value"), ("oauth2", "clientSecret"), ("oauth2", "password"), ("oauth2", "accessToken"), ("oauth2", "refreshToken"), ("digest", "password")];

fn mask_auth(a: &mut Value) {
    for (kind, field) in AUTH_SECRETS {
        if let Some(v) = a[kind][field].as_str().map(mask_secret) {
            a[kind][field] = json!(v);
        }
    }
}

/// A query, form or variable name whose value is a credential (or the API key's own name).
fn is_secret_param(k: &str, also: &str) -> bool {
    let k = k.trim();
    is_secret_key(k) || (!also.is_empty() && k == also) || matches!(k.to_ascii_lowercase().as_str(), "key" | "sig" | "code" | "pw" | "pass" | "client_secret" | "refresh_token" | "access_token" | "id_token")
}

/// A URL with any `user:password@` before the host masked ("https://••••@host/").
pub fn mask_userinfo(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((sc, r)) => (format!("{sc}://"), r),
        None => (String::new(), url),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}{}@{}", mask_secret(&rest[..at]), &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Key/value rows (params, path variables, form fields) with secret-named values masked.
fn mask_rows(rows: &mut Value, also: &str) {
    for r in rows.as_array_mut().map(Vec::as_mut_slice).unwrap_or(&mut []) {
        if r["key"].as_str().is_some_and(|k| is_secret_param(k, also)) {
            if let Some(v) = r["value"].as_str().map(mask_secret) {
                r["value"] = json!(v);
            }
        }
    }
}

/// A JSON key whose value is a credential. Narrower than a query name: "code" or "key" in a
/// JSON body is usually an error code or a plain field, kept readable in the history.
fn is_secret_json_key(k: &str) -> bool {
    is_secret_key(k) || matches!(k.trim().to_ascii_lowercase().as_str(), "pw" | "pass")
}

/// JSON with the values of secret-named keys masked, at any depth. True when something changed.
fn mask_json(v: &mut Value) -> bool {
    let mut changed = false;
    match v {
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                changed |= match x {
                    x if is_secret_json_key(k) => mask_json_value(x),
                    // A GraphQL request typed as raw JSON.
                    Value::String(s) if k == "query" => {
                        let masked = mask_graphql(s);
                        let differs = masked != *s;
                        *s = masked;
                        differs
                    }
                    x => mask_json(x),
                };
            }
        }
        Value::Array(a) => {
            for x in a {
                changed |= mask_json(x);
            }
        }
        _ => {}
    }
    changed
}

/// The value of a secret-named key masked: a text or number, or those in a list
/// (`"tokens": ["a", "b"]`); objects are walked by their own keys.
fn mask_json_value(v: &mut Value) -> bool {
    match v {
        Value::Array(a) => a.iter_mut().fold(false, |c, x| mask_json_value(x) || c),
        Value::String(_) | Value::Number(_) => {
            let masked = json!(mask_secret(&text_of(v)));
            let differs = *v != masked;
            *v = masked;
            differs
        }
        _ => mask_json(v),
    }
}

/// A GraphQL query with the literal values of secret-named arguments, input fields and variable
/// defaults masked: `login(password: "x")`, `$token: String = "x"`, `tokens: ["a", "b"]`.
fn mask_graphql(q: &str) -> String {
    let b = q.as_bytes();
    let mut out = String::with_capacity(q.len());
    // Whether the last `name:` was a secret one; holds until the next name or bracket.
    let (mut secret, mut comment) = (false, false);
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b'"' => {
                let quote = if !comment && q[i..].starts_with("\"\"\"") { "\"\"\"" } else { "\"" };
                let body = &q[i + quote.len()..];
                // A plain string ends on its line; `\"""` does not close a block string.
                let max = if quote.len() == 3 { body.len() } else { body.find('\n').unwrap_or(body.len()) };
                let close = if quote.len() == 3 { body.match_indices(quote).map(|m| m.0).find(|&e| !body[..e].ends_with('\\')) } else { quote_close(&body[..max], b'"') };
                out.push_str(quote);
                i += quote.len();
                if close.is_none() && !secret {
                    continue;
                }
                let end = close.unwrap_or(max);
                out.push_str(&if secret { mask_secret(&body[..end]) } else { body[..end].to_string() });
                i += end;
                if close.is_some() {
                    out.push_str(quote);
                    i += quote.len();
                }
                continue;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                if q[i..].trim_start().starts_with(':') {
                    secret = is_secret_json_key(&q[start..i]);
                }
            }
            c if secret && (c.is_ascii_digit() || c == b'-') => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'.' | b'+' | b'-')) {
                    i += 1;
                }
                out.push_str(&format!("\"{MASK}\""));
                continue;
            }
            c => {
                match c {
                    b'(' | b')' | b'{' | b'}' => secret = false,
                    b'#' => comment = true,
                    b'\n' => comment = false,
                    _ => {}
                }
                i += 1;
                while !q.is_char_boundary(i) {
                    i += 1;
                }
            }
        }
        out.push_str(&q[start..i]);
    }
    out
}

/// `a=1&b=2` text with secret-named values masked; None when the text is not such a form.
fn mask_form_text(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || !t.contains('=') || t.chars().any(char::is_whitespace) {
        return None;
    }
    let ok = t.split('&').all(|kv| kv.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '[' | ']' | '%'))));
    if !ok {
        return None;
    }
    Some(t.split('&').map(|kv| match kv.split_once('=') {
        Some((k, v)) if !v.is_empty() && is_secret_param(&form_text(k), "") => format!("{k}={}", mask_secret(v)),
        _ => kv.to_string(),
    }).collect::<Vec<_>>().join("&"))
}

/// A body text (JSON or a form) with its secret values masked; other text as it is.
fn mask_body_text(s: &str) -> String {
    // The note of a cut body stays, even when the cut fell inside a secret value.
    if let Some(cut) = s.strip_suffix(CUT_NOTE) {
        return format!("{}{CUT_NOTE}", mask_body_text(cut));
    }
    let t = s.trim_start();
    if t.starts_with(['{', '[']) {
        if let Ok(mut v) = serde_json::from_str::<Value>(s) {
            return if mask_json(&mut v) { serde_json::to_string_pretty(&v).unwrap_or_default() } else { s.to_string() };
        }
        // Cut or broken JSON: mask "secret": "value" pairs found in the text.
        return mask_json_like(s);
    }
    if t.starts_with('<') {
        let mut out = String::with_capacity(s.len());
        let mut at = 0;
        for (_, span) in xml_secrets(s) {
            out.push_str(&s[at..span.start]);
            out.push_str(&mask_secret(&s[span.clone()]));
            at = span.end;
        }
        out.push_str(&s[at..]);
        return out;
    }
    mask_form_text(s).unwrap_or_else(|| s.to_string())
}

/// The secret values in an XML text as (name, where), in order: the text of elements and the
/// attributes with a secret name (`<wsse:Password>x</…>`, `token="x"`), a plain `<value>` or
/// `<string>` inside such an element, and `name="password" value="x"`. Comments and CDATA are
/// read too. Works on cut or broken XML; it never reads a tag that is not closed as a value.
pub fn xml_secrets(s: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let mut out = vec![];
    xml_walk(s, 0, 0, &mut out);
    out
}

/// `s` starts at `base` in the whole text; `depth`: comments and CDATA around it (a text of
/// "<!--<!--<!--…" must not overflow the stack).
fn xml_walk(s: &str, base: usize, depth: usize, out: &mut Vec<(String, std::ops::Range<usize>)>) {
    // Without the spaces around it: they are layout.
    fn put(out: &mut Vec<(String, std::ops::Range<usize>)>, name: &str, s: &str, base: usize, a: usize, b: usize) {
        let t = s[a..b].trim();
        if !t.is_empty() {
            let from = base + a + (s[a..b].len() - s[a..b].trim_start().len());
            out.push((name.to_string(), from..from + t.len()));
        }
    }
    fn local(name: &str) -> &str {
        name.rsplit(':').next().unwrap_or(name)
    }
    let b = s.as_bytes();
    // Open elements: the tag's name, and the name its text is secret under.
    let mut stack: Vec<(&str, Option<String>)> = vec![];
    let mut i = 0;
    while i < b.len() {
        let lt = s[i..].find('<').map_or(b.len(), |x| i + x);
        let secret = stack.last().and_then(|x| x.1.clone());
        if let Some(n) = &secret {
            put(out, n, s, base, i, lt);
        }
        let t = &s[lt..];
        if let Some((open, close)) = [("<!--", "-->"), ("<![CDATA[", "]]>")].into_iter().find(|x| t.starts_with(x.0)) {
            let from = lt + open.len();
            let to = s[from..].find(close).map_or(b.len(), |x| from + x);
            match &secret {
                Some(n) => put(out, n, s, base, from, to),
                None if depth < 4 => xml_walk(&s[from..to], base + from, depth + 1, out),
                None => {}
            }
            i = (to + close.len()).min(b.len());
            continue;
        }
        if t.starts_with("</") {
            let end = t.find('>').map_or(b.len(), |x| lt + x);
            let name = s[lt + 2..end].trim();
            // HTML leaves some tags open: they end with the one around them.
            if let Some(k) = stack.iter().rposition(|x| x.0 == name) {
                stack.truncate(k);
            }
            i = (end + 1).min(b.len());
            continue;
        }
        let word = |at: usize, stop: &[u8]| (at..b.len()).find(|&j| b[j].is_ascii_whitespace() || stop.contains(&b[j])).unwrap_or(b.len());
        let mut j = word((lt + 1).min(b.len()), b"/><");
        let tag = &s[(lt + 1).min(b.len())..j];
        if !tag.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            // "<?xml …>", "<!DOCTYPE …>", or a "<" of the text itself.
            i = (lt + 1).min(b.len());
            continue;
        }
        let mut closed = false;
        let mut called: Option<&str> = None;
        let mut value: Option<(usize, usize)> = None;
        while j < b.len() && b[j] != b'>' && b[j] != b'<' {
            if b[j].is_ascii_whitespace() || b[j] == b'/' || b[j] == b'=' {
                closed = b[j] == b'/';
                j += 1;
                continue;
            }
            closed = false;
            let from = j;
            j = word(j, b"=/><");
            let name = &s[from..j];
            let mut k = j;
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            if b.get(k) != Some(&b'=') {
                continue;
            }
            k += 1;
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            let (from, to, next) = match b.get(k) {
                Some(&q @ (b'"' | b'\'')) => {
                    let to = (k + 1..b.len()).find(|&x| b[x] == q).unwrap_or(b.len());
                    (k + 1, to, (to + 1).min(b.len()))
                }
                _ => {
                    let to = word(k, b"><");
                    (k, to, to)
                }
            };
            j = next;
            let key = local(name);
            if !name.starts_with("xmlns") && is_secret_json_key(key) {
                put(out, key, s, base, from, to);
            } else if key.eq_ignore_ascii_case("name") || key.eq_ignore_ascii_case("key") {
                called = Some(&s[from..to]);
            } else if key.eq_ignore_ascii_case("value") {
                value = Some((from, to));
            }
        }
        let called = called.filter(|n| is_secret_json_key(n));
        if let (Some(n), Some((from, to))) = (called, value) {
            put(out, n, s, base, from, to);
        }
        if j < b.len() && b[j] == b'>' {
            j += 1;
            if !closed {
                let l = local(tag);
                let plain = ["value", "string", "item", "text", "data"].iter().any(|x| l.eq_ignore_ascii_case(x));
                let name = if is_secret_json_key(l) { Some(l.to_string()) } else if let Some(n) = called { Some(n.to_string()) } else { secret.filter(|_| plain) };
                stack.push((tag, name));
            }
        }
        i = j;
    }
}

/// `"secretName": "value"` pairs in text that is not valid JSON (a body cut in the middle).
fn mask_json_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(q) = rest.find('"') {
        out.push_str(&rest[..q]);
        let after = &rest[q + 1..];
        // Up to the closing quote: an escaped one (`5\"`) taken for it would shift every pair
        // after it and leave their secrets readable.
        let Some(e) = quote_close(after, b'"') else {
            out.push_str(&rest[q..]);
            return out;
        };
        let key = &after[..e];
        let tail = &after[e + 1..];
        let colon = tail.trim_start();
        if is_secret_json_key(key) && colon.starts_with(':') {
            let val = colon[1..].trim_start();
            if val.starts_with(|c: char| c == '"' || c == '[' || c == '-' || c.is_ascii_digit()) {
                out.push_str(&format!("\"{key}\": "));
                rest = mask_like_value(val, &mut out);
                continue;
            }
        }
        out.push('"');
        out.push_str(key);
        out.push('"');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Writes a secret key's value in broken JSON masked (a text, a number, or those in a list) and
/// returns what follows it.
fn mask_like_value<'a>(val: &'a str, out: &mut String) -> &'a str {
    let mut rest = val;
    let mut depth = 0usize;
    loop {
        let Some(c) = rest.chars().next() else { return rest };
        match c {
            '"' => {
                // The whole text, escapes included; an unclosed one runs to the end.
                let v = &rest[1..];
                let end = quote_close(v, b'"').unwrap_or(v.len());
                out.push_str(&format!("\"{}\"", mask_secret(&v[..end])));
                rest = v.get(end + 1..).unwrap_or("");
            }
            '-' | '0'..='9' => {
                out.push_str(&format!("\"{MASK}\""));
                rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'));
            }
            '[' | ']' | ',' => {
                depth = if c == '[' { depth + 1 } else if c == ']' { depth.saturating_sub(1) } else { depth };
                out.push(c);
                rest = &rest[1..];
            }
            c if c.is_whitespace() => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
            // An object, true, null: read on as before.
            _ => return rest,
        }
        if depth == 0 {
            return rest;
        }
    }
}

/// Headers whose value is an address: its secrets are masked, the rest stays readable.
fn is_url_header(name: &str) -> bool {
    ["location", "content-location", "referer"].iter().any(|n| name.trim().eq_ignore_ascii_case(n))
}

/// The address a request went to, with the path segments masked that the request writes as a
/// secret-named variable (`/bot{{token}}/send`, `/reset/:token`). Matched from the end: a
/// `{{baseUrl}}` in front may hold several segments.
fn mask_url_path(sent: &str, written: &str) -> String {
    let cut = |u: &str| u.find(['?', '#']).unwrap_or(u.len());
    let host = |u: &str| u.find("://").map_or(0, |i| i + 3);
    let (path, tail) = sent.split_at(cut(sent));
    let (scheme, path) = path.split_at(host(path));
    let written = &written[..cut(written)];
    let mut parts: Vec<&str> = path.split('/').collect();
    let n = parts.len();
    for (j, w) in written[host(written)..].split('/').skip(1).collect::<Vec<_>>().into_iter().rev().enumerate() {
        let secret = w.strip_prefix(':').is_some_and(|k| is_secret_param(k, "")) || var_spans(w).iter().any(|v| is_secret_param(&v.2, ""));
        if secret && j + 1 < n && !parts[n - 1 - j].is_empty() {
            parts[n - 1 - j] = MASK;
        }
    }
    format!("{scheme}{}{tail}", parts.join("/"))
}

/// A history entry as written to disk: auth secrets, credential headers (request and response,
/// Set-Cookie included), passwords in URLs, secret-named query parameters, path variables, form
/// fields and JSON keys in both bodies masked (a token reply keeps its shape, not its token).
/// Kept in memory as sent.
pub fn redact_entry(req: &Value, resp: Option<&Value>) -> (Value, Value) {
    let written = req["url"].as_str().unwrap_or("").to_string();
    let mut req = req.clone();
    // The API key's own parameter name, when it goes in the query.
    let key_name = req["auth"]["apikey"]["key"].as_str().unwrap_or("").to_string();
    if req["auth"].is_object() {
        mask_auth(&mut req["auth"]);
    }
    if let Some(u) = req["url"].as_str().map(|u| mask_query(&mask_userinfo(u), &key_name)) {
        req["url"] = json!(u);
    }
    mask_rows(&mut req["params"], &key_name);
    mask_rows(&mut req["pathVars"], "");
    if req["body"].is_object() {
        mask_rows(&mut req["body"]["urlencoded"], "");
        mask_rows(&mut req["body"]["formdata"], "");
        for path in [["raw", ""], ["graphql", "variables"]] {
            let slot = if path[1].is_empty() { &mut req["body"][path[0]] } else { &mut req["body"][path[0]][path[1]] };
            if let Some(t) = slot.as_str().map(mask_body_text) {
                *slot = json!(t);
            }
        }
    }
    if let Some(q) = req.pointer_mut("/body/graphql/query") {
        if let Some(t) = q.as_str().map(mask_graphql) {
            *q = json!(t);
        }
    }
    // The message typed for a WebSocket (often a sign-in with a token).
    if let Some(m) = req["message"].as_str().map(mask_body_text) {
        req["message"] = json!(m);
    }
    if let Some(hs) = req["headers"].as_array_mut() {
        for h in hs {
            let name = h["key"].as_str().unwrap_or("").to_string();
            if is_masked_header(&name, &key_name) {
                if let Some(v) = h["value"].as_str().map(|v| mask_header(&name, v)) {
                    h["value"] = json!(v);
                }
            } else if is_url_header(&name) {
                if let Some(v) = h["value"].as_str().map(|v| mask_query(&mask_userinfo(v), &key_name)) {
                    h["value"] = json!(v);
                }
            }
        }
    }
    let mut resp = resp.cloned().unwrap_or(Value::Null);
    if !resp.is_object() {
        return (req, resp);
    }
    // The final URL holds what the request only refers to: an API key added by the collection's
    // auth, a variable's value. Whatever the request's own URL does not show is masked.
    let shown: HashSet<(String, String)> = query_pairs(&written).iter().map(|(k, v)| (form_text(k), form_text(v))).collect();
    let mut hidden: HashSet<String> = HashSet::new();
    if let Some(u) = resp["url"].as_str().map(str::to_string) {
        hidden = query_pairs(&u).iter().map(|(k, v)| (form_text(k), form_text(v))).filter(|p| !shown.contains(p)).map(|p| p.0).collect();
        let u = mask_url_path(&mask_userinfo(&u), &written);
        resp["url"] = json!(mask_url(&u, &|k, v| is_secret_param(k, &key_name) || !shown.contains(&(k.to_string(), form_text(v)))));
    }
    // A token reply ({"access_token": …} or access_token=…&…) keeps its shape, not its secrets.
    if let Some(b) = resp["body"].as_str().map(mask_body_text) {
        resp["body"] = json!(b);
    }
    for side in ["headers", "reqHeaders", "requestHeaders"] {
        if let Some(hs) = resp[side].as_array_mut() {
            for h in hs {
                let name = h[0].as_str().unwrap_or("").to_string();
                if is_masked_header(&name, &key_name) {
                    if let Some(v) = h[1].as_str().map(|v| mask_header(&name, v)) {
                        h[1] = json!(v);
                    }
                } else if is_url_header(&name) {
                    // A redirect often repeats the query, the added key included.
                    if let Some(v) = h[1].as_str().map(|v| mask_url(&mask_userinfo(v), &|k, _| is_secret_param(k, &key_name) || hidden.contains(k))) {
                        h[1] = json!(v);
                    }
                }
            }
        }
    }
    (req, resp)
}

/// A URL with the values of secret-looking query parameters (or the one named `also`) masked, in
/// the `#fragment` too (`#access_token=…`, `#/callback?code=…`).
pub fn mask_query(url: &str, also: &str) -> String {
    mask_url(url, &|k, _| is_secret_param(k, also))
}

/// A URL with the values masked for which `secret(decoded name, value)` holds.
fn mask_url(url: &str, secret: &dyn Fn(&str, &str) -> bool) -> String {
    let pairs = |t: &str| {
        t.split('&')
            .map(|kv| match kv.split_once('=') {
                Some((k, v)) if !v.is_empty() && secret(&form_text(k), v) => format!("{k}={}", mask_secret(v)),
                _ => kv.to_string(),
            })
            .collect::<Vec<_>>()
            .join("&")
    };
    let (main, frag) = url.split_once('#').map_or((url, None), |(a, f)| (a, Some(f)));
    let mut out = match main.split_once('?') {
        Some((base, q)) => format!("{base}?{}", pairs(q)),
        None => main.to_string(),
    };
    if let Some(f) = frag {
        out.push('#');
        out.push_str(&f.split('?').map(pairs).collect::<Vec<_>>().join("?"));
    }
    out
}

/// The history as written to disk (secrets masked).
pub fn history_json(h: &[Hist]) -> Value {
    Value::Array(
        h.iter()
            .map(|e| {
                let (req, resp) = redact_entry(&e.req, e.resp.as_ref());
                json!({ "at": e.at, "req": req, "status": e.status, "ms": e.ms, "resp": resp })
            })
            .collect(),
    )
}

static HIST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static HIST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Writes the history file on a worker thread, secrets masked. Saves run one at a time and
/// only the newest one writes (an older save that has not started yet is dropped). Never in
/// tests or screenshot mode.
pub fn save_history(h: &[Hist]) {
    if cfg!(test) || std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() || HIST_BLOCKED.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    // Masking parses every kept body (up to 300 x 64 KB): done on the worker, not in the frame
    // that sent the request, and skipped for a save a newer one replaced.
    let h = h.to_vec();
    let n = HIST_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let _guard = HIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if HIST_SEQ.load(std::sync::atomic::Ordering::SeqCst) != n {
            return;
        }
        let v = history_json(&h);
        let _ =crate::theme::write_atomic(&hist_path(), &v.to_string());
    });
}

/// "Hôm nay" (Today), "Hôm qua" (Yesterday), the weekday this week, else the date.
pub fn day_label(at: i64, now: i64) -> String {
    use chrono::{Datelike, TimeZone};
    let (Some(d), Some(n)) = (chrono::Local.timestamp_millis_opt(at).single(), chrono::Local.timestamp_millis_opt(now).single()) else { return String::new() };
    let days = (n.date_naive() - d.date_naive()).num_days();
    match days {
        0 => crate::i18n::t("Hôm nay").into(),
        1 => crate::i18n::t("Hôm qua").into(),
        2..=6 => {
            const DAYS: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];
            format!("{} · {}", crate::i18n::t(DAYS[d.weekday().num_days_from_monday() as usize]), d.format("%d/%m"))
        }
        _ if d.year() == n.year() => d.format("%d/%m").to_string(),
        _ => d.format("%d/%m/%Y").to_string(),
    }
}

pub fn time_label(at: i64) -> String {
    use chrono::TimeZone;
    chrono::Local.timestamp_millis_opt(at).single().map(|d| d.format("%H:%M:%S").to_string()).unwrap_or_default()
}

/// Same request (method and URL without the query string's order mattering little).
pub fn same_request(a: &Value, b: &Value) -> bool {
    a["method"] == b["method"] && a["url"] == b["url"]
}

// ---------------------------------------------------------------------------------------------
// Line diff.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Same,
    Add,
    Del,
}

/// A line diff (longest common subsequence, after trimming the common head and tail).
pub fn diff_lines<'a>(a: &'a str, b: &'a str) -> Vec<(Op, &'a str)> {
    let a: Vec<&str> = a.lines().collect();
    let b: Vec<&str> = b.lines().collect();
    let mut head = 0;
    while head < a.len() && head < b.len() && a[head] == b[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < a.len() - head && tail < b.len() - head && a[a.len() - 1 - tail] == b[b.len() - 1 - tail] {
        tail += 1;
    }
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<(Op, &str)> = a[..head].iter().map(|l| (Op::Same, *l)).collect();
    if am.len().saturating_mul(bm.len()) > 4_000_000 {
        out.extend(am.iter().map(|l| (Op::Del, *l)));
        out.extend(bm.iter().map(|l| (Op::Add, *l)));
    } else {
        let (n, m) = (am.len(), bm.len());
        let mut t = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * (m + 1) + j] = if am[i] == bm[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if am[i] == bm[j] {
                out.push((Op::Same, am[i]));
                i += 1;
                j += 1;
            } else if t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1] {
                out.push((Op::Del, am[i]));
                i += 1;
            } else {
                out.push((Op::Add, bm[j]));
                j += 1;
            }
        }
        out.extend(am[i..].iter().map(|l| (Op::Del, *l)));
        out.extend(bm[j..].iter().map(|l| (Op::Add, *l)));
    }
    out.extend(a[a.len() - tail..].iter().map(|l| (Op::Same, *l)));
    out
}

/// A response's body for comparing: pretty JSON with sorted keys, else the text.
pub fn diff_text(r: &Value) -> String {
    let raw = r["body"].as_str().unwrap_or("");
    let body = match serde_json::from_str::<Value>(raw) {
        Ok(v) => serde_json::to_string_pretty(&sorted(&v)).unwrap_or_else(|_| raw.to_string()),
        Err(_) => raw.to_string(),
    };
    format!("{}\n\n{body}", diff_head(r))
}

fn diff_head(r: &Value) -> String {
    format!("HTTP {} {}", text_of(&r["status"]), r["reason"].as_str().unwrap_or(""))
}

/// Whether one of two responses comes from the history with its body cut at 64 KB: then only that
/// much of both is compared ([`diff_pair`]).
pub fn diff_cut(a: &Value, b: &Value) -> bool {
    [a, b].iter().any(|r| r["body"].as_str().is_some_and(|t| t.ends_with(CUT_NOTE)))
}

/// Two responses as text to compare. When one body was cut, a cut JSON body does not parse while
/// the whole one does, and every line would differ: both are cut and laid out the same way.
// Called by the API tool's response diff (api.rs).
pub fn diff_pair(a: &Value, b: &Value) -> (String, String) {
    if !diff_cut(a, b) {
        return (diff_text(a), diff_text(b));
    }
    // The laid out body, and whether more followed it.
    let side = |r: &Value| {
        let whole = r["body"].as_str().unwrap_or("");
        let t = whole.strip_suffix(CUT_NOTE).unwrap_or(whole);
        let t = &t[..t.floor_char_boundary(BODY_KEEP)];
        (loose_lines(t), t.len() < whole.len())
    };
    let ((ta, more_a), (tb, more_b)) = (side(a), side(b));
    let (mut la, mut lb): (Vec<&str>, Vec<&str>) = (ta.lines().collect(), tb.lines().collect());
    if more_a && more_b {
        same_end(&mut la, &mut lb);
    }
    let text = |r: &Value, l: &[&str]| format!("{}\n{}\n\n{}", diff_head(r), tr("Chỉ so sánh 64 KB đầu của nội dung"), l.join("\n"));
    (text(a, &la), text(b, &lb))
}

/// Ends two texts cut at the same length on the same lines: a change of length further up moves
/// the cut, and that must not count as a change (nor keep [`diff_lines`] from skipping the
/// common end).
fn same_end(a: &mut Vec<&str>, b: &mut Vec<&str>) {
    const RUN: usize = 8;
    if a.len() <= RUN || b.len() <= RUN {
        return;
    }
    // The last line may be cut in the middle.
    a.pop();
    b.pop();
    let tail = |l: &[&str], k: usize, other: &[&str]| l.len() >= RUN + k && l[l.len() - RUN - k..l.len() - k] == other[other.len() - RUN..];
    for k in 0..=2000 {
        if tail(a, k, b) {
            a.truncate(a.len() - k);
            return;
        }
        if tail(b, k, a) {
            b.truncate(b.len() - k);
            return;
        }
    }
}

/// JSON text that may be cut anywhere, a line per item (spaces outside texts dropped); other text
/// as it is.
fn loose_lines(s: &str) -> String {
    if !s.trim_start().starts_with(['{', '[']) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    let (mut quoted, mut esc) = (false, false);
    for c in s.chars() {
        if quoted {
            out.push(c);
            quoted = esc || c != '"';
            esc = !esc && c == '\\';
        } else if !c.is_whitespace() {
            out.push(c);
            quoted = c == '"';
            if matches!(c, ',' | '{' | '[') {
                out.push('\n');
            }
        }
    }
    out
}

fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&o[k]))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        o => o.clone(),
    }
}

// ---------------------------------------------------------------------------------------------
// Timing: the DNS lookup is measured on its own just before the request (the system's resolver
// cache then serves the request's own lookup); waiting (until the response headers, so connect,
// TLS and the server's work) and download come from the request itself.

pub async fn dns_ms(url: &str) -> Option<f64> {
    let u = reqwest::Url::parse(url).ok()?;
    let host = u.host_str()?.to_string();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return Some(0.0);
    }
    let port = u.port_or_known_default().unwrap_or(80);
    let t0 = std::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(5), tokio::net::lookup_host((host.as_str(), port))).await.ok()?.ok()?.next()?;
    Some(t0.elapsed().as_secs_f64() * 1000.0)
}

// ---------------------------------------------------------------------------------------------
// Live sessions: WebSocket (ws:// wss://) and Server-Sent Events (http:// https://).

#[derive(Clone, Copy, PartialEq)]
pub enum LiveState {
    Connecting,
    Open,
    Closed,
}

pub struct Msg {
    pub at: i64,
    /// 0 info, 1 received, 2 sent, 3 error.
    pub kind: u8,
    pub text: String,
    /// SSE event name, or "binary".
    pub tag: String,
    pub open: bool,
}

enum Ev {
    Open(String),
    In(String, String),
    Err(String),
    Closed(String),
}

enum Cmd {
    Text(String),
    Close,
}

/// The main window's frame in which the API page, or a request tab popped out into its own
/// window, was last drawn (+1, 0 = never). Live sessions read it from their network tasks:
/// messages only ask for a repaint while the page is on screen. Always the root viewport's
/// count: a network task has no current viewport, and popup windows are immediate viewports,
/// drawn within the main window's frame (so waking the main window wakes them too).
static PAGE_DRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Called by the API page (and by its popped-out tabs) each time it draws, with
/// `ctx.cumulative_frame_nr_for(ViewportId::ROOT)`.
pub fn mark_page_drawn(frame: u64) {
    PAGE_DRAWN.store(frame + 1, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a page last drawn in frame `drawn` (+1) is still on screen at frame `now`: drawn in
/// this frame or the one before (as the terminal's readers check).
fn shown_lately(drawn: u64, now: u64) -> bool {
    drawn != 0 && drawn + 2 >= now
}

/// Incoming messages kept waiting while the API page is hidden; beyond this they are counted
/// and dropped (the log keeps 5000 lines anyway), so a chatty stream cannot grow memory.
const HIDDEN_QUEUE: usize = 5000;

/// Whether an event goes into the queue: everything while the page is shown; while hidden, the
/// state changes always and incoming messages only up to `HIDDEN_QUEUE` waiting.
fn keep_event(incoming: bool, shown: bool, waiting: usize) -> bool {
    !incoming || shown || waiting < HIDDEN_QUEUE
}

pub struct Live {
    pub state: LiveState,
    pub sse: bool,
    pub log: Vec<Msg>,
    /// Events sent but not yet taken by `poll`, and incoming messages dropped while hidden.
    waiting: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    rx: std::sync::mpsc::Receiver<Ev>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<Cmd>>,
    /// Set by `close`: the WebSocket's reader then gives the server 5 s to end the session.
    closing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Live {
    pub fn connect(ctx: &egui::Context, url: &str, headers: Vec<(String, String)>, protocols: &str) -> Live {
        let (etx, rx) = std::sync::mpsc::channel();
        let (ctx2, url2, protos) = (ctx.clone(), url.to_string(), protocols.to_string());
        let lower = url.trim_start().to_ascii_lowercase();
        let sse = !(lower.starts_with("ws://") || lower.starts_with("wss://"));
        let (ctx_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let waiting = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (w2, d2) = (waiting.clone(), dropped.clone());
        let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closing2 = closing.clone();
        let emit = move |e: Ev| {
            use std::sync::atomic::Ordering;
            let shown = shown_lately(PAGE_DRAWN.load(Ordering::Relaxed), ctx2.cumulative_frame_nr_for(egui::ViewportId::ROOT));
            if !keep_event(matches!(e, Ev::In(..)), shown, w2.load(Ordering::Relaxed)) {
                d2.fetch_add(1, Ordering::Relaxed);
                return;
            }
            // Counted before it is sent: `poll` may take it at once.
            w2.fetch_add(1, Ordering::Relaxed);
            // The session is gone (its tab closed): no frame for it.
            if etx.send(e).is_err() {
                w2.fetch_sub(1, Ordering::Relaxed);
                return;
            }
            // Only while the API page is on screen, and at most ~30 times a second: a busy
            // stream in the background costs no frames (the page polls when it is shown again).
            if shown {
                ctx2.request_repaint_after_for(std::time::Duration::from_millis(33), egui::ViewportId::ROOT);
            }
        };
        let task = crate::backend::spawn_task(async move {
            let emit2 = emit.clone();
            let inner = if sse { tokio::spawn(run_sse(url2, headers, emit)) } else { tokio::spawn(run_ws(url2, headers, protos, cmd_rx, closing2, emit)) };
            // Dropping a JoinHandle does not stop its task: when this task is aborted
            // (Disconnect, the tab closed), the stream it runs must stop too, not go on
            // downloading in the background.
            struct AbortOnDrop(tokio::task::AbortHandle);
            impl Drop for AbortOnDrop {
                fn drop(&mut self) {
                    self.0.abort();
                }
            }
            let _stop = AbortOnDrop(inner.abort_handle());
            if let Err(e) = inner.await {
                if e.is_panic() {
                    emit2(Ev::Err(tr("Tác vụ kết nối dừng bất ngờ (lỗi thiết lập TLS?)").into()));
                    emit2(Ev::Closed(String::new()));
                }
            }
        });
        let mut l = Live { state: LiveState::Connecting, sse, log: vec![], waiting, dropped, rx, tx: Some(ctx_tx), closing, task: Some(task) };
        l.note(0, tf(format!("Đang kết nối tới {url}")), "");
        l
    }

    fn note(&mut self, kind: u8, text: String, tag: &str) {
        self.log.push(Msg { at: now_ms(), kind, text, tag: tag.to_string(), open: false });
        if self.log.len() > 5000 {
            self.log.drain(..1000);
        }
    }

    /// Takes the events that arrived; true if something changed.
    pub fn poll(&mut self) -> bool {
        use std::sync::atomic::Ordering;
        let mut any = false;
        let skipped = self.dropped.swap(0, Ordering::Relaxed);
        if skipped > 0 {
            any = true;
            self.note(0, tf(format!("Đã bỏ qua {skipped} tin nhắn khi trang API bị ẩn")), "");
        }
        while let Ok(e) = self.rx.try_recv() {
            any = true;
            self.waiting.fetch_sub(1, Ordering::Relaxed);
            // Closed here (`close` stopped the task): what it sent while stopping is dropped,
            // so a late "connected" cannot reopen the session.
            if self.task.is_none() {
                continue;
            }
            match e {
                Ev::Open(info) => {
                    self.state = LiveState::Open;
                    self.note(0, info, "");
                }
                Ev::In(tag, text) => self.note(1, text, &tag),
                Ev::Err(e) => self.note(3, e, ""),
                Ev::Closed(why) => {
                    self.state = LiveState::Closed;
                    self.tx = None;
                    self.note(0, if why.is_empty() { tr("Đã ngắt kết nối").into() } else { tf(format!("Đã ngắt kết nối · {why}")) }, "");
                }
            }
        }
        any
    }

    pub fn send(&mut self, text: &str) -> bool {
        if self.state != LiveState::Open || self.sse {
            return false;
        }
        let ok = self.tx.as_ref().is_some_and(|t| t.send(Cmd::Text(text.to_string())).is_ok());
        if ok {
            self.note(2, text.to_string(), "");
        }
        ok
    }

    pub fn close(&mut self) {
        // What already arrived goes into the log first.
        self.poll();
        if self.state == LiveState::Closed {
            self.tx = None;
            return;
        }
        // An event stream, or a WebSocket still connecting (up to 20 s), has no close
        // handshake to wait for: stop it now.
        if self.sse || self.state == LiveState::Connecting {
            self.tx = None;
            if let Some(t) = self.task.take() {
                t.abort();
            }
            self.state = LiveState::Closed;
            self.note(0, tr("Đã ngắt kết nối").into(), "");
            return;
        }
        // Set here, not by the writer: a message the server does not read keeps the writer
        // waiting, and it would never come to the close command.
        self.closing.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Close);
        }
    }

}

async fn run_ws(url: String, headers: Vec<(String, String)>, protocols: String, mut cmds: tokio::sync::mpsc::UnboundedReceiver<Cmd>, closing: std::sync::Arc<std::sync::atomic::AtomicBool>, emit: impl Fn(Ev) + Send + Clone + 'static) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    let mut rq = match url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => {
            emit(Ev::Err(e.to_string()));
            emit(Ev::Closed(String::new()));
            return;
        }
    };
    for (k, v) in &headers {
        if let (Ok(k), Ok(v)) = (reqwest::header::HeaderName::from_bytes(k.as_bytes()), reqwest::header::HeaderValue::from_str(v)) {
            rq.headers_mut().insert(k, v);
        }
    }
    if !protocols.trim().is_empty() {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(protocols.trim()) {
            rq.headers_mut().insert("Sec-WebSocket-Protocol", v);
        }
    }
    let t0 = std::time::Instant::now();
    let (stream, resp) = match tokio::time::timeout(std::time::Duration::from_secs(20), tokio_tungstenite::connect_async(rq)).await {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => {
            emit(Ev::Err(e.to_string()));
            emit(Ev::Closed(String::new()));
            return;
        }
        Err(_) => {
            emit(Ev::Err(tr("Hết thời gian chờ sau 20 s").into()));
            emit(Ev::Closed(String::new()));
            return;
        }
    };
    let proto = resp.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).map(|p| format!(" · protocol {p}")).unwrap_or_default();
    emit(Ev::Open(tf(format!("Đã kết nối sau {} ms{proto}", t0.elapsed().as_millis()))));
    let (mut sink, mut read) = stream.split();
    let emit_w = emit.clone();
    let writer = tokio::spawn(async move {
        while let Some(c) = cmds.recv().await {
            match c {
                Cmd::Text(t) => {
                    if let Err(e) = sink.send(Message::Text(t)).await {
                        emit_w(Ev::Err(e.to_string()));
                        break;
                    }
                }
                Cmd::Close => {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), sink.send(Message::Close(None))).await;
                    break;
                }
            }
        }
    });
    let mut why = String::new();
    let mut close_sent: Option<std::time::Instant> = None;
    loop {
        // Set when the user closes. Checked on every turn: a server that never answers our close
        // frame (or never reads it, or keeps sending) must not keep the session open.
        if closing.load(std::sync::atomic::Ordering::SeqCst) {
            let since = *close_sent.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() >= std::time::Duration::from_secs(5) {
                why = tr("máy chủ không trả lời lệnh đóng sau 5 s").into();
                break;
            }
        }
        // Wake now and then to notice a close the server does not answer.
        let m = match tokio::time::timeout(std::time::Duration::from_millis(500), read.next()).await {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(_) => continue,
        };
        match m {
            Ok(Message::Text(t)) => emit(Ev::In(String::new(), t.to_string())),
            Ok(Message::Binary(b)) => emit(Ev::In("binary".into(), format!("[{} bytes] {}", b.len(), b.iter().take(48).map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")))),
            Ok(Message::Close(f)) => {
                why = f.map(|f| format!("code {}{}", u16::from(f.code), if f.reason.is_empty() { String::new() } else { format!(" · {}", f.reason) })).unwrap_or_default();
                break;
            }
            Ok(_) => {}
            Err(e) => {
                emit(Ev::Err(e.to_string()));
                break;
            }
        }
    }
    writer.abort();
    emit(Ev::Closed(why));
}

/// Longest SSE line kept waiting for its end of line; a stream that sends more without one is
/// cut (memory stays bounded).
const SSE_LINE_MAX: usize = 8 * 1024 * 1024;

/// Reads a Server-Sent Events stream chunk by chunk. Bytes are kept until a whole line is in, so
/// a character split between two chunks is not broken; lines end with LF, CRLF or a lone CR.
#[derive(Default)]
struct SseParser {
    buf: Vec<u8>,
    /// The last byte read was a CR, so a LF that starts the next chunk is part of that line end.
    cr: bool,
    event: String,
    data: Vec<String>,
}

impl SseParser {
    /// The events completed by this chunk (name, data), and whether a line grew past the limit.
    fn feed(&mut self, chunk: &[u8]) -> (Vec<(String, String)>, bool) {
        let mut out = vec![];
        for &b in chunk {
            if self.cr && b == b'\n' {
                self.cr = false;
                continue;
            }
            self.cr = b == b'\r';
            if b == b'\n' || b == b'\r' {
                let line = String::from_utf8_lossy(&self.buf).into_owned();
                self.buf.clear();
                self.line(&line, &mut out);
            } else {
                self.buf.push(b);
            }
        }
        (out, self.buf.len() > SSE_LINE_MAX)
    }

    fn line(&mut self, line: &str, out: &mut Vec<(String, String)>) {
        // A stream may start with a byte order mark; it is not part of the first field's name.
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        if line.is_empty() {
            if !self.data.is_empty() {
                out.push((if self.event.is_empty() { "message".into() } else { self.event.clone() }, self.data.join("\n")));
            }
            self.event.clear();
            self.data.clear();
            return;
        }
        // `field: value` (one optional space); a line with no colon is a field with an empty
        // value; a line starting with ':' is a comment (a keep-alive).
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => self.data.push(value.to_string()),
            "event" => self.event = value.to_string(),
            _ => {}
        }
    }
}

async fn run_sse(url: String, headers: Vec<(String, String)>, emit: impl Fn(Ev) + Send + Clone + 'static) {
    // A server that never answers would leave the session "connecting" forever.
    let client = match reqwest::Client::builder().user_agent("DevSuite").connect_timeout(std::time::Duration::from_secs(20)).build() {
        Ok(c) => c,
        Err(e) => {
            emit(Ev::Err(e.to_string()));
            emit(Ev::Closed(String::new()));
            return;
        }
    };
    let mut rq = client.get(&url).header("Accept", "text/event-stream").header("Cache-Control", "no-cache");
    for (k, v) in &headers {
        rq = rq.header(k.as_str(), v.as_str());
    }
    let t0 = std::time::Instant::now();
    // The headers must come within 30 s (events may then take as long as they like).
    let mut r = match tokio::time::timeout(std::time::Duration::from_secs(30), rq.send()).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            emit(Ev::Err(e.to_string()));
            emit(Ev::Closed(String::new()));
            return;
        }
        Err(_) => {
            emit(Ev::Err(tr("Máy chủ không trả lời trong 30 s").into()));
            emit(Ev::Closed(String::new()));
            return;
        }
    };
    let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !r.status().is_success() {
        emit(Ev::Err(format!("HTTP {}", r.status())));
        emit(Ev::Closed(String::new()));
        return;
    }
    let warn = if ct.contains("event-stream") { String::new() } else { tf(format!(" · content-type là {ct}, không phải text/event-stream")) };
    emit(Ev::Open(tf(format!("Đã kết nối sau {} ms · {}{warn}", t0.elapsed().as_millis(), r.status()))));
    let mut sse = SseParser::default();
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                let (events, overflow) = sse.feed(&c);
                for (tag, text) in events {
                    emit(Ev::In(tag, text));
                }
                if overflow {
                    emit(Ev::Err(tf(format!("Một dòng sự kiện dài quá {} MB: đã ngắt", SSE_LINE_MAX / (1024 * 1024)))));
                    emit(Ev::Closed(String::new()));
                    return;
                }
            }
            Ok(None) => {
                emit(Ev::Closed(tr("máy chủ đã kết thúc luồng").into()));
                return;
            }
            Err(e) => {
                emit(Ev::Err(e.to_string()));
                emit(Ev::Closed(String::new()));
                return;
            }
        }
    }
}

/// Test switch only (DEVSUITE_NATIVE_API_VIEW=ws|sse): a local echo WebSocket and a ticking
/// event stream on 127.0.0.1, so the screens can be shown without any outside server.
pub fn demo_servers() -> (u16, u16) {
    let (tx, rx) = std::sync::mpsc::channel();
    crate::backend::spawn_task(async move {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::AsyncWriteExt;
        let ws = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sse = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _ = tx.send((ws.local_addr().unwrap().port(), sse.local_addr().unwrap().port()));
        tokio::spawn(async move {
            while let Ok((s, _)) = sse.accept().await {
                tokio::spawn(async move {
                    let mut s = s;
                    let mut b = [0u8; 2048];
                    let _ = tokio::io::AsyncReadExt::read(&mut s, &mut b).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n").await;
                    for n in 1..=1000 {
                        let ev = if n % 3 == 0 { format!("event: price\ndata: {{\"symbol\":\"ABC\",\"price\":{}.{:02}}}\n\n", 100 + n % 7, n * 13 % 100) } else { format!("data: tick {n}\n\n") };
                        if s.write_all(ev.as_bytes()).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                    }
                });
            }
        });
        while let Ok((s, _)) = ws.accept().await {
            tokio::spawn(async move {
                let Ok(mut w) = tokio_tungstenite::accept_async(s).await else { return };
                let _ = w.send(tokio_tungstenite::tungstenite::Message::Text("{\"hello\":\"welcome to the echo server\"}".into())).await;
                while let Some(Ok(m)) = w.next().await {
                    if m.is_text() || m.is_binary() {
                        let _ = w.send(m).await;
                    } else if m.is_close() {
                        break;
                    }
                }
            });
        }
    });
    rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or((0, 0))
}

// ---------------------------------------------------------------------------------------------
// Query params ↔ URL.

/// The query pairs of a URL (`?a=1&b` → a=1, b=""), without the `#fragment`.
pub fn query_pairs(url: &str) -> Vec<(String, String)> {
    let no_frag = url.split_once('#').map_or(url, |(a, _)| a);
    let Some((_, q)) = no_frag.split_once('?') else { return vec![] };
    q.split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (k.to_string(), v.to_string())
        })
        .collect()
}

/// The params table after the URL's query was edited. Rows stay matched to their keys (a key
/// being typed or renamed keeps its row), so descriptions survive; disabled rows and rows
/// without a key are not in the URL and keep their place.
pub fn merge_query_params(old: &[Value], url: &str) -> Vec<Value> {
    let pairs = query_pairs(url);
    let live: Vec<usize> = (0..old.len()).filter(|&i| old[i]["enabled"].as_bool() != Some(false) && old[i]["key"].as_str().is_some_and(|k| !k.is_empty())).collect();
    // As the URL holds them (`a&b` is `a%26b` there).
    let keys: Vec<String> = live.iter().map(|&i| query_text(old[i]["key"].as_str().unwrap_or(""), true)).collect();
    let (n, m) = (keys.len(), pairs.len());
    // Longest common subsequence of the keys; between two matches, unmatched rows and pairs
    // pair up in order (a renamed key). A URL with thousands of params on both sides would
    // need a table of hundreds of MB on every key typed: those pair up by position only.
    let small = n.saturating_mul(m) <= 1_000_000;
    let mut t = vec![0u32; if small { (n + 1) * (m + 1) } else { 0 }];
    for i in (0..if small { n } else { 0 }).rev() {
        for j in (0..m).rev() {
            t[i * (m + 1) + j] = if keys[i] == pairs[j].0 { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
        }
    }
    let mut assign: Vec<Option<usize>> = vec![None; n];
    let (mut dels, mut adds): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let pair_up = |dels: &mut Vec<usize>, adds: &mut Vec<usize>, assign: &mut Vec<Option<usize>>| {
        for (d, a) in dels.iter().zip(adds.iter()) {
            assign[*d] = Some(*a);
        }
        dels.clear();
        adds.clear();
    };
    let (mut i, mut j) = (0, 0);
    while small && i < n && j < m {
        if keys[i] == pairs[j].0 {
            pair_up(&mut dels, &mut adds, &mut assign);
            assign[i] = Some(j);
            i += 1;
            j += 1;
        } else if t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1] {
            dels.push(i);
            i += 1;
        } else {
            adds.push(j);
            j += 1;
        }
    }
    dels.extend(i..n);
    adds.extend(j..m);
    pair_up(&mut dels, &mut adds, &mut assign);
    let fresh = |j: usize| kv(&pairs[j].0, &pairs[j].1, "", true);
    let mut out = vec![];
    let (mut next, mut li) = (0, 0);
    for (idx, row) in old.iter().enumerate() {
        if li < n && live[li] == idx {
            if let Some(j) = assign[li] {
                // Pairs new in the URL go before the row that follows them there.
                while next < j {
                    out.push(fresh(next));
                    next += 1;
                }
                let mut r = row.clone();
                // Text the URL holds encoded stays in the table as it was typed.
                for (field, text) in [("key", &pairs[j].0), ("value", &pairs[j].1)] {
                    if r[field].as_str().is_none_or(|t| query_text(t, field == "key") != *text) {
                        r[field] = json!(text);
                    }
                }
                out.push(r);
                next = j + 1;
            }
            li += 1;
        } else {
            out.push(row.clone());
        }
    }
    while next < m {
        out.push(fresh(next));
        next += 1;
    }
    out
}

/// The URL with its query rebuilt from the enabled params; the `#fragment` is kept.
pub fn url_with_params(url: &str, params: &[Value]) -> String {
    let (no_frag, frag) = match url.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (url, None),
    };
    let base = no_frag.split_once('?').map_or(no_frag, |(b, _)| b);
    let q: Vec<String> = params.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|k| !k.is_empty())).map(|x| format!("{}={}", query_text(x["key"].as_str().unwrap_or(""), true), query_text(x["value"].as_str().unwrap_or(""), false))).collect();
    let mut out = if q.is_empty() { base.to_string() } else { format!("{base}?{}", q.join("&")) };
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// {{variables}}

/// Where each `{{name}}` sits in a text: start and end byte offsets, and the trimmed name.
pub fn var_spans(s: &str) -> Vec<(usize, usize, String)> {
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = s[at..].find("{{") {
        let start = at + i;
        let Some(j) = s[start + 2..].find("}}") else { break };
        let end = start + 2 + j + 2;
        out.push((start, end, s[start + 2..start + 2 + j].trim().to_string()));
        at = end;
    }
    out
}

/// Names still written `{{name}}` in a built request (URL, headers, body, form parts): the
/// variables no environment, collection or globals define.
pub fn unresolved_vars(spec: &Value) -> Vec<String> {
    let mut texts: Vec<&str> = vec![spec["url"].as_str().unwrap_or(""), spec["body"].as_str().unwrap_or("")];
    for h in spec["headers"].as_array().into_iter().flatten() {
        texts.push(h[0].as_str().unwrap_or(""));
        texts.push(h[1].as_str().unwrap_or(""));
    }
    for m in spec["multipart"].as_array().into_iter().flatten() {
        texts.push(m["key"].as_str().unwrap_or(""));
        texts.push(m["value"].as_str().unwrap_or(""));
    }
    let mut out: Vec<String> = vec![];
    for t in texts {
        for (_, _, n) in var_spans(t) {
            if !n.is_empty() && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Send errors in plain words.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ErrKind {
    Dns,
    Refused,
    Timeout,
    Tls,
    Url,
    Header,
    Reset,
    Redirects,
    Network,
    File,
    Other,
}

/// Sorts a send error (reqwest's message followed by its causes) into what the error view explains.
pub fn classify_error(raw: &str) -> ErrKind {
    // The URL quoted in the message must not count ("https://tls.example.com/timeout").
    let mut s = raw.to_lowercase();
    while let Some(i) = s.find("for url (") {
        let end = s[i..].find(')').map_or(s.len(), |e| i + e + 1);
        s.replace_range(i..end, "");
    }
    let has = |keys: &[&str]| keys.iter().any(|k| s.contains(k));
    // Reading a body file fails before anything is sent (no "for url").
    if !raw.contains("for url (") && has(&["os error 2)", "os error 3)", "os error 5)", "no such file", "cannot find the file", "cannot find the path", "access is denied", "permission denied"]) {
        return ErrKind::File;
    }
    if has(&["timed out", "timeout", "os error 10060", "os error 110)"]) {
        return ErrKind::Timeout;
    }
    if has(&["dns error", "failed to lookup address", "no such host", "name or service not known", "nodename nor servname", "name resolution", "os error 11001", "os error 11004"]) {
        return ErrKind::Dns;
    }
    if has(&["connection refused", "actively refused", "os error 10061", "os error 111)"]) {
        return ErrKind::Refused;
    }
    if has(&["certificate", "tls", "ssl", "handshake", "invalidcontenttype", "unknownissuer", "peer misbehaved", "fatal alert", "invalid peer"]) {
        return ErrKind::Tls;
    }
    if has(&["too many redirects", "redirect loop", "error following redirect"]) {
        return ErrKind::Redirects;
    }
    if has(&["header name", "header value", "invalid http header", "invalid header"]) {
        return ErrKind::Header;
    }
    if has(&["builder error", "relative url", "empty host", "invalid port", "url scheme", "invalid domain", "invalid ipv4", "invalid ipv6", "invalid uri", "invalid url"]) {
        return ErrKind::Url;
    }
    if has(&["connection reset", "forcibly closed", "os error 10054", "os error 104)", "connection closed", "broken pipe", "unexpected eof", "connection aborted", "os error 10053", "incomplete message"]) {
        return ErrKind::Reset;
    }
    if has(&["unreachable", "no route to host", "os error 10051", "os error 10065", "os error 101)", "os error 113)"]) {
        return ErrKind::Network;
    }
    ErrKind::Other
}

/// The URL a reqwest error names ("… for url (https://x/y): …").
pub fn error_url(raw: &str) -> Option<String> {
    let i = raw.find("for url (")? + "for url (".len();
    let rest = &raw[i..];
    let end = rest.find("): ").or_else(|| rest.rfind(')'))?;
    Some(rest[..end].to_string())
}

/// A title and a plain hint for an error kind; `host` is the server name, `addr` its host:port.
pub fn error_help(kind: ErrKind, host: &str, addr: &str, timeout_ms: u64) -> (&'static str, String) {
    let h = if host.is_empty() { tr("Máy chủ") } else { host };
    let a = if addr.is_empty() { tr("máy chủ") } else { addr };
    match kind {
        ErrKind::Dns => (tr("Không tìm thấy máy chủ"), tf(format!("{h} không phân giải ra địa chỉ nào (DNS). Kiểm tra tên máy chủ và các {{{{biến}}}} trong URL, và bạn đang ở đúng mạng hoặc VPN."))),
        ErrKind::Refused => (tr("Kết nối bị từ chối"), tf(format!("Không có gì nhận kết nối ở {a}. Máy chủ có đang chạy và nghe ở cổng này không? Kiểm tra cổng, và http hay https."))),
        ErrKind::Timeout => (tr("Request hết thời gian chờ"), tf(format!("Không có trả lời trong {} s. Máy chủ có thể chậm hoặc không tới được (tường lửa, VPN). Có thể tăng thời gian chờ ở tab Cài đặt.", timeout_ms.div_ceil(1000)))),
        ErrKind::Tls => (tr("Lỗi SSL / TLS"), tf(format!("Kết nối bảo mật tới {a} thất bại: không xác minh được chứng chỉ (tự ký, hết hạn hoặc cấp cho tên khác), hoặc máy chủ không dùng TLS ở cổng này. Với máy chủ cục bộ hay máy chủ thử, bạn có thể tắt kiểm tra chứng chỉ."))),
        ErrKind::Url => (tr("URL không hợp lệ"), tr("Không đọc được URL. URL cần có scheme và host, vd. https://api.example.com/items. Kiểm tra các {{biến}} chưa được định nghĩa.").to_string()),
        ErrKind::Header => (tr("Header không hợp lệ"), tr("Tên hoặc giá trị header có ký tự HTTP không cho phép (dấu cách hay ':' trong tên, xuống dòng trong giá trị). Kiểm tra tab Headers và Authorization.").to_string()),
        ErrKind::Reset => (tr("Kết nối đã bị đóng"), tf(format!("{h} đóng kết nối trước khi trả lời. Máy chủ có thể đã sập hoặc khởi động lại, hoặc nó cần https mà bạn dùng http (hay ngược lại)."))),
        ErrKind::Redirects => (tr("Quá nhiều lần chuyển hướng"), tr("Máy chủ cứ chuyển hướng (quá 10 lần). Tắt \"Tự động theo chuyển hướng\" ở tab Cài đặt để xem câu trả lời đầu tiên.").to_string()),
        ErrKind::Network => (tr("Không tới được mạng"), tf(format!("Không có đường tới {h}. Kiểm tra kết nối mạng hoặc VPN."))),
        ErrKind::File => (tr("Không đọc được tệp body"), tr("Tệp chọn cho body (binary hoặc form-data) không còn hoặc không đọc được. Hãy chọn lại ở tab Body.").to_string()),
        ErrKind::Other => (tr("Không gửi được request"), tr("Kiểm tra URL, máy chủ có đang chạy, và cài đặt TLS (tab Cài đặt).").to_string()),
    }
}

// ---------------------------------------------------------------------------------------------
// Formatting: JSON and XML text.

/// A `\uXXXX` escape (or a surrogate pair) at the start of `s` as a non-ASCII character, with
/// the escape's length; ASCII and control escapes stay as written.
fn unicode_escape(s: &str) -> Option<(char, usize)> {
    let hex = |t: &str| -> Option<u32> {
        let x = t.get(2..6)?;
        (t.starts_with("\\u") && x.bytes().all(|c| c.is_ascii_hexdigit())).then(|| u32::from_str_radix(x, 16).ok()).flatten()
    };
    let a = hex(s)?;
    if (0xD800..0xDC00).contains(&a) {
        let lo = hex(s.get(6..)?)?;
        if !(0xDC00..0xE000).contains(&lo) {
            return None;
        }
        return Some((char::from_u32(0x10000 + ((a - 0xD800) << 10) + (lo - 0xDC00))?, 12));
    }
    if a < 0x80 || (0xDC00..0xE000).contains(&a) {
        return None;
    }
    Some((char::from_u32(a)?, 6))
}

/// Re-indents JSON text (2 spaces) without parsing it into values, so key order, numbers as
/// written and `{{variables}}` outside strings stay. With `decode`, `\u00e9`-style escapes of
/// non-ASCII characters show as the characters. None when brackets or quotes do not balance.
pub fn pretty_json(s: &str, decode: bool) -> Option<String> {
    pretty_json_max(s, decode, usize::MAX)
}

/// `pretty_json` that stops once the text passes `max` bytes (for display: a huge body is not
/// re-indented past what is shown). Cut text is returned as is, unchecked.
pub fn pretty_json_max(s: &str, decode: bool, max: usize) -> Option<String> {
    let b = s.as_bytes();
    let mut out = String::with_capacity((s.len() + s.len() / 3).min(max.saturating_add(64)));
    let mut stack: Vec<u8> = vec![];
    let nl = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    };
    let mut i = 0;
    // The last thing written ends a value, and white space followed it.
    let (mut ended, mut gap) = (false, false);
    while i < b.len() {
        if out.len() > max {
            return Some(out);
        }
        let c = b[i];
        if c.is_ascii_whitespace() {
            gap = true;
            i += 1;
            continue;
        }
        let starts = !matches!(c, b'}' | b']' | b',' | b':');
        if starts && ended {
            if stack.is_empty() && matches!(c, b'{' | b'[') && out.ends_with(['}', ']']) {
                // One document per line (NDJSON) stays so.
                out.push('\n');
            } else if gap {
                // Two values with only space between (a missing comma, a // comment): joining
                // them would change the text.
                return None;
            }
        }
        gap = false;
        ended = !matches!(c, b',' | b':');
        match c {
            b'"' => {
                out.push('"');
                i += 1;
                let mut seg = i;
                loop {
                    if i >= b.len() {
                        return None;
                    }
                    match b[i] {
                        b'"' => break,
                        b'\\' => {
                            if decode {
                                if let Some((ch, len)) = s.get(i..).and_then(unicode_escape) {
                                    out.push_str(&s[seg..i]);
                                    out.push(ch);
                                    i += len;
                                    seg = i;
                                    continue;
                                }
                            }
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                out.push_str(&s[seg..i]);
                out.push('"');
                i += 1;
            }
            b'{' if b.get(i + 1) == Some(&b'{') && s[i + 2..].contains("}}") => {
                // A {{variable}} where a value goes (never valid JSON, so never an object).
                let e = s[i + 2..].find("}}").unwrap_or(0) + i + 4;
                out.push_str(&s[i..e]);
                i = e;
            }
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if b.get(j) == Some(&close) {
                    out.push(c as char);
                    out.push(close as char);
                    i = j + 1;
                    continue;
                }
                ended = false;
                stack.push(close);
                out.push(c as char);
                nl(&mut out, stack.len());
                i += 1;
            }
            b'}' | b']' => {
                if stack.pop() != Some(c) {
                    return None;
                }
                nl(&mut out, stack.len());
                out.push(c as char);
                i += 1;
            }
            b',' => {
                out.push(',');
                nl(&mut out, stack.len());
                i += 1;
            }
            b':' => {
                out.push_str(": ");
                i += 1;
            }
            _ => {
                // A number, true / false / null (or anything else) up to the next structural byte.
                let start = i;
                while i < b.len() && !matches!(b[i], b'"' | b'{' | b'[' | b'}' | b']' | b',' | b':') && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                out.push_str(&s[start..i]);
            }
        }
    }
    stack.is_empty().then_some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum XTok {
    Open,
    Close,
    Single,
    /// Text; true when it is only white space.
    Text(bool),
}

/// What an XML element holds directly.
#[derive(Clone, Copy, Default)]
struct XHolds {
    /// Its closing tag's token.
    end: usize,
    text: bool,
    other: bool,
}

/// Indents XML (2 spaces). An element that holds text (alone or between other elements), nothing
/// at all, or asks for `xml:space="preserve"` is copied as written: the result may be sent, and
/// spaces there are data. None when a tag is not closed or the nesting does not add up.
pub fn pretty_xml(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut toks: Vec<(XTok, usize, usize)> = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            let rest = &s[i..];
            let end = if rest.starts_with("<!--") {
                rest.find("-->")? + 3
            } else if rest.starts_with("<![CDATA[") {
                rest.find("]]>")? + 3
            } else if rest.starts_with("<?") {
                rest.find("?>")? + 2
            } else {
                // Up to the '>' outside quoted attribute values.
                let rb = rest.as_bytes();
                let (mut k, mut q) = (1, 0u8);
                loop {
                    let c = *rb.get(k)?;
                    if q != 0 {
                        if c == q {
                            q = 0;
                        }
                    } else if c == b'"' || c == b'\'' {
                        q = c;
                    } else if c == b'>' {
                        break;
                    }
                    k += 1;
                }
                k + 1
            };
            let tag = &rest[..end];
            let kind = if tag.starts_with("<![CDATA[") {
                XTok::Text(false)
            } else if tag.starts_with("</") {
                XTok::Close
            } else if tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>") {
                XTok::Single
            } else {
                XTok::Open
            };
            toks.push((kind, i, i + end));
            i += end;
        } else {
            let end = s[i..].find('<').map_or(s.len(), |k| i + k);
            toks.push((XTok::Text(s[i..end].trim().is_empty()), i, end));
            i = end;
        }
    }
    // What each element holds, by its opening tag's token.
    let mut holds = vec![XHolds::default(); toks.len()];
    let mut open: Vec<usize> = vec![];
    for (k, t) in toks.iter().enumerate() {
        if t.0 == XTok::Close {
            holds[open.pop()?].end = k;
            continue;
        }
        if let Some(&p) = open.last() {
            match t.0 {
                XTok::Text(blank) => holds[p].text |= !blank,
                _ => holds[p].other = true,
            }
        }
        if t.0 == XTok::Open {
            open.push(k);
        }
    }
    if !open.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let line = |out: &mut String, depth: usize, t: &str| {
        if !out.is_empty() {
            out.push('\n');
        }
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(t);
    };
    let mut depth = 0usize;
    let mut k = 0;
    while k < toks.len() {
        let (kind, from, to) = toks[k];
        let t = &s[from..to];
        match kind {
            XTok::Open => {
                let h = holds[k];
                if h.text || !h.other || t.contains("xml:space=\"preserve\"") || t.contains("xml:space='preserve'") {
                    line(&mut out, depth, &s[from..toks[h.end].2]);
                    k = h.end;
                } else {
                    line(&mut out, depth, t);
                    depth += 1;
                }
            }
            XTok::Close => {
                depth = depth.checked_sub(1)?;
                line(&mut out, depth, t);
            }
            XTok::Text(true) => {}
            XTok::Single | XTok::Text(false) => line(&mut out, depth, t.trim()),
        }
        k += 1;
    }
    (!out.is_empty()).then_some(out)
}

/// Indents an HTML page for reading (display only: runs of spaces shrink to one). Blocks go on
/// their own lines, inline tags stay in their text, script / style / pre / textarea stay as
/// written. Never fails: tags left open or closed twice only change the indent. Stops past `max`.
pub fn pretty_html(s: &str, max: usize) -> String {
    const INLINE: [&str; 28] = ["a", "abbr", "b", "bdi", "bdo", "br", "button", "cite", "code", "em", "font", "i", "img", "input", "kbd", "label", "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "u", "wbr"];
    const VOID: [&str; 8] = ["area", "base", "col", "embed", "hr", "link", "meta", "source"];
    const RAW: [&str; 4] = ["script", "style", "pre", "textarea"];
    // An open tag of the same kind closes these (their end tags may be left out).
    const SELF_CLOSING: [&str; 8] = ["li", "p", "tr", "td", "th", "dt", "dd", "option"];
    fn put(out: &mut String, depth: usize, line: &mut String) {
        if !line.trim().is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&"  ".repeat(depth.min(40)));
            out.push_str(line.trim());
        }
        line.clear();
    }
    let mut out = String::new();
    let mut open: Vec<String> = vec![];
    // The line being built, its depth, and whether it starts with the innermost open tag.
    let (mut line, mut depth, mut own) = (String::new(), 0usize, false);
    let mut i = 0;
    while i < s.len() && out.len() + line.len() <= max {
        let rest = &s[i..];
        let tag = rest.starts_with('<') && rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'));
        if !tag {
            let end = rest.char_indices().skip(1).find(|(_, c)| *c == '<').map_or(rest.len(), |(k, _)| k);
            if line.is_empty() {
                depth = open.len();
            }
            for (k, w) in rest[..end].split_whitespace().enumerate() {
                if k > 0 || (rest.starts_with(char::is_whitespace) && !line.is_empty()) {
                    line.push(' ');
                }
                line.push_str(w);
            }
            if rest[..end].ends_with(char::is_whitespace) && !line.is_empty() && !line.ends_with(' ') {
                line.push(' ');
            }
            i += end;
            continue;
        }
        let end = if rest.starts_with("<!--") { rest.find("-->").map(|k| k + 3) } else { rest.find('>').map(|k| k + 1) }.unwrap_or(rest.len());
        let text = &rest[..end];
        let closing = text.starts_with("</");
        let name: String = text.trim_start_matches(['<', '/']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let n = name.as_str();
        i += end;
        if INLINE.contains(&n) {
            if line.is_empty() {
                depth = open.len();
            }
            line.push_str(text);
        } else if !closing && RAW.contains(&n) {
            put(&mut out, depth, &mut line);
            let stop = end_tag(s, i, n).map_or(s.len(), |k| s[k..].find('>').map_or(s.len(), |g| k + g + 1));
            line.push_str(text);
            line.push_str(&s[i..stop]);
            put(&mut out, open.len(), &mut line);
            own = false;
            i = stop;
        } else if closing {
            let at = open.iter().rposition(|x| x == n);
            if own && at.is_some_and(|k| k + 1 == open.len()) {
                line.push_str(text);
                put(&mut out, depth, &mut line);
                open.pop();
            } else {
                put(&mut out, depth, &mut line);
                if let Some(k) = at {
                    open.truncate(k);
                }
                line.push_str(text);
                put(&mut out, open.len(), &mut line);
            }
            own = false;
        } else {
            put(&mut out, depth, &mut line);
            if SELF_CLOSING.contains(&n) && open.last().is_some_and(|x| x == n) {
                open.pop();
            }
            depth = open.len();
            line.push_str(text);
            if n.is_empty() || VOID.contains(&n) || text.ends_with("/>") {
                put(&mut out, depth, &mut line);
                own = false;
            } else {
                open.push(name);
                own = true;
            }
        }
    }
    put(&mut out, depth, &mut line);
    out
}

// ---------------------------------------------------------------------------------------------
// JSON response view: paths, a small JSONPath filter, the tree's rows.

/// `$.a` + `b` → `$.a.b`; names that are not plain identifiers go in brackets: `$['a b']`.
pub fn path_key(parent: &str, key: &str) -> String {
    let plain = !key.is_empty() && key.chars().enumerate().all(|(i, c)| c == '_' || c == '$' || (c.is_alphanumeric() && (i > 0 || !c.is_ascii_digit())));
    if plain {
        format!("{parent}.{key}")
    } else {
        format!("{parent}['{}']", key.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

enum Step {
    Key(String),
    Index(i64),
    All,
    /// `..name` (None = `..*`): at any depth.
    Deep(Option<String>),
    /// `[start:end:step]`, each part optional, negatives counting from the end (as in Python).
    Slice(Option<i64>, Option<i64>, i64),
    /// `['a','b']` or `[0,2]`: names and indices, in the order written.
    Union(Vec<Step>),
}

/// The indices a slice picks from a list of `len`, at most `limit` of them.
fn slice_indices(len: usize, start: Option<i64>, end: Option<i64>, step: i64, limit: usize) -> Vec<usize> {
    let n = i64::try_from(len).unwrap_or(i64::MAX);
    let norm = |x: i64| if x < 0 { x + n } else { x };
    let mut out = vec![];
    if step > 0 {
        let (lo, hi) = (start.map_or(0, norm).clamp(0, n), end.map_or(n, norm).clamp(0, n));
        let mut i = lo;
        while i < hi && out.len() < limit {
            out.push(i as usize);
            let Some(next) = i.checked_add(step) else { break };
            i = next;
        }
    } else if step < 0 {
        // Down from start to just above end; the default end is past the first item.
        let (hi, lo) = (start.map_or(n - 1, norm).clamp(-1, n - 1), end.map_or(-1, norm).clamp(-1, n - 1));
        let mut i = hi;
        while i > lo && out.len() < limit {
            out.push(i as usize);
            let Some(next) = i.checked_add(step) else { break };
            i = next;
        }
    }
    out
}

/// The item at `n` of a list (negative counts from the end).
fn at_index(a: &[Value], n: i64) -> Option<&Value> {
    let i = if n < 0 { a.len() as i64 + n } else { n };
    usize::try_from(i).ok().and_then(|i| a.get(i))
}

fn path_name(b: &[char], mut i: usize) -> (String, usize) {
    let start = i;
    while i < b.len() && b[i] != '.' && b[i] != '[' {
        i += 1;
    }
    (b[start..i].iter().collect::<String>().trim().to_string(), i)
}

/// `[…]` at `i`: `['name']`, `["name"]`, `[2]`, `[-1]`, `[*]`, a slice (`[1:3]`, `[-2:]`,
/// `[::2]`) or a union of names and indices (`['a','b']`, `[0,2]`).
fn path_bracket(b: &[char], i: usize) -> Result<(Step, usize), String> {
    // The parts between commas, each quoted (a name) or not, up to the closing ].
    let mut parts: Vec<(String, bool)> = vec![];
    let (mut cur, mut quoted) = (String::new(), false);
    let mut k = i + 1;
    let close = loop {
        let Some(&c) = b.get(k) else { return Err(tr("Thiếu dấu ]").into()) };
        match c {
            '\'' | '"' if cur.trim().is_empty() && !quoted => {
                let mut key = String::new();
                k += 1;
                while k < b.len() && b[k] != c {
                    if b[k] == '\\' && k + 1 < b.len() {
                        k += 1;
                    }
                    key.push(b[k]);
                    k += 1;
                }
                if k >= b.len() {
                    return Err(tr("Có dấu nháy chưa đóng").into());
                }
                (cur, quoted) = (key, true);
            }
            ',' => parts.push((std::mem::take(&mut cur), std::mem::take(&mut quoted))),
            ']' => break k,
            c if quoted && !c.is_whitespace() => return Err(tr("Cần ] sau tên").into()),
            _ if quoted => {}
            c => cur.push(c),
        }
        k += 1;
    };
    parts.push((cur, quoted));
    let unsupported = || -> String {
        let inner = b[i + 1..close].iter().collect::<String>().trim().to_string();
        tf(format!("[{inner}] chưa được hỗ trợ: dùng [0], [-1], [*], [0:5], [0,2] hoặc ['name']"))
    };
    let one = |(t, q): &(String, bool)| -> Option<Step> {
        if *q {
            return Some(Step::Key(t.clone()));
        }
        t.trim().parse::<i64>().ok().map(Step::Index)
    };
    if let [(t, false)] = parts.as_slice() {
        let t = t.trim();
        if t == "*" {
            return Ok((Step::All, close + 1));
        }
        if t.contains(':') {
            let n: Vec<&str> = t.split(':').map(str::trim).collect();
            let num = |s: &str| if s.is_empty() { Ok(None) } else { s.parse::<i64>().map(Some).map_err(|_| unsupported()) };
            if n.len() > 3 {
                return Err(unsupported());
            }
            let step = num(n.get(2).copied().unwrap_or(""))?.unwrap_or(1);
            return Ok((Step::Slice(num(n[0])?, num(n[1])?, step), close + 1));
        }
    }
    let steps = parts.iter().map(one).collect::<Option<Vec<Step>>>().ok_or_else(unsupported)?;
    let step = if steps.len() == 1 { steps.into_iter().next().ok_or_else(unsupported)? } else { Step::Union(steps) };
    Ok((step, close + 1))
}

fn parse_path(path: &str) -> Result<Vec<Step>, String> {
    let s = path.trim();
    let s = s.strip_prefix('$').unwrap_or(s);
    // "data.items" reads as "$.data.items".
    let s = if s.is_empty() || s.starts_with(['.', '[']) { s.to_string() } else { format!(".{s}") };
    let b: Vec<char> = s.chars().collect();
    let mut steps = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            '.' if b.get(i + 1) == Some(&'.') => {
                i += 2;
                let step = if b.get(i) == Some(&'[') {
                    let (st, ni) = path_bracket(&b, i)?;
                    i = ni;
                    match st {
                        Step::Key(k) => Step::Deep(Some(k)),
                        Step::All => Step::Deep(None),
                        _ => return Err(tr("Sau .. chỉ được là tên hoặc *").into()),
                    }
                } else {
                    let (name, ni) = path_name(&b, i);
                    i = ni;
                    match name.as_str() {
                        "" => return Err(tr("Sau .. phải có tên").into()),
                        "*" => Step::Deep(None),
                        _ => Step::Deep(Some(name)),
                    }
                };
                steps.push(step);
            }
            '.' => {
                let (name, ni) = path_name(&b, i + 1);
                i = ni;
                steps.push(match name.as_str() {
                    "" => return Err(tr("Sau . phải có tên").into()),
                    "*" => Step::All,
                    _ => Step::Key(name),
                });
            }
            '[' => {
                let (st, ni) = path_bracket(&b, i)?;
                steps.push(st);
                i = ni;
            }
            c => return Err(tf(format!("Không mong đợi '{c}'"))),
        }
    }
    Ok(steps)
}

fn deep<'a>(v: &'a Value, name: Option<&str>, out: &mut Vec<&'a Value>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if let (Some(n), Some(o)) = (name, v.as_object()) {
        if let Some(x) = o.get(n) {
            out.push(x);
        }
    }
    let kids: Vec<&Value> = match v {
        Value::Object(o) => o.values().collect(),
        Value::Array(a) => a.iter().collect(),
        _ => return,
    };
    for k in kids {
        if out.len() >= limit {
            return;
        }
        if name.is_none() {
            out.push(k);
        }
        deep(k, name, out, limit);
    }
}

/// At most this many values from a JSONPath query.
pub const QUERY_MAX: usize = 2_000;
/// At most this many JSON values (counted through every level) copied out of a query.
pub const QUERY_NODES: usize = 400_000;

/// At most this many values carried from one step of a JSONPath to the next.
const QUERY_STEP: usize = 200_000;

/// The number of values in `v` (itself and everything inside), counting no further than `budget`.
fn weight(v: &Value, budget: usize) -> usize {
    let mut n = 1;
    let kids: Box<dyn Iterator<Item = &Value>> = match v {
        Value::Object(o) => Box::new(o.values()),
        Value::Array(a) => Box::new(a.iter()),
        _ => return 1,
    };
    for k in kids {
        if n >= budget {
            break;
        }
        n += weight(k, budget - n);
    }
    n
}

/// A small JSONPath: `$`, `.name`, `['name']`, `[n]` (negative counts from the end), `[*]` /
/// `.*`, slices `[1:3]` / `[-2:]` / `[::2]`, unions `['a','b']` / `[0,2]`, and `..name` /
/// `..*` at any depth. The `$.` may be left out.
#[cfg(test)]
pub fn json_query(root: &Value, path: &str) -> Result<Vec<Value>, String> {
    json_query_capped(root, path, usize::MAX, usize::MAX).map(|(v, _)| v)
}

/// `json_query` keeping at most `max` values and copying at most `nodes` JSON values in all
/// (`$..*` on a big body would otherwise copy every subtree at every depth). The flag says
/// something was left out.
pub fn json_query_capped(root: &Value, path: &str, max: usize, nodes: usize) -> Result<(Vec<Value>, bool), String> {
    let steps = parse_path(path)?;
    // Matches past `max` are not needed, but one more says that some were left out.
    let last = max.saturating_add(1);
    let mut cur: Vec<&Value> = vec![root];
    let mut cut = false;
    for (n, st) in steps.iter().enumerate() {
        // Only the last step stops there: `$.items[*].error` must look past the first 2000
        // items for the few that have one.
        let limit = if n + 1 == steps.len() { last } else { last.max(QUERY_STEP) };
        let mut next = vec![];
        for v in cur {
            match st {
                Step::Key(k) => next.extend(v.as_object().and_then(|o| o.get(k))),
                Step::Index(n) => next.extend(v.as_array().and_then(|a| at_index(a, *n))),
                Step::Slice(a, e, s) => {
                    if let Some(list) = v.as_array() {
                        next.extend(slice_indices(list.len(), *a, *e, *s, limit).into_iter().map(|i| &list[i]));
                    }
                }
                Step::Union(parts) => {
                    for p in parts {
                        match p {
                            Step::Key(k) => next.extend(v.as_object().and_then(|o| o.get(k))),
                            Step::Index(n) => next.extend(v.as_array().and_then(|a| at_index(a, *n))),
                            _ => {}
                        }
                    }
                }
                Step::All => match v {
                    Value::Object(o) => next.extend(o.values()),
                    Value::Array(a) => next.extend(a.iter()),
                    _ => {}
                },
                Step::Deep(name) => deep(v, name.as_deref(), &mut next, limit),
            }
            if next.len() >= limit {
                next.truncate(limit);
                cut |= limit != last;
                break;
            }
        }
        cur = next;
    }
    cut |= cur.len() > max;
    let mut out = vec![];
    let mut used = 0usize;
    for v in cur.into_iter().take(max) {
        let w = weight(v, nodes.saturating_sub(used).saturating_add(1));
        if used.saturating_add(w) > nodes {
            cut = true;
            break;
        }
        used += w;
        out.push(v.clone());
    }
    Ok((out, cut))
}

/// Writes into memory and refuses more once `max` bytes are in (pretty printing stops there).
struct CappedWriter {
    buf: Vec<u8>,
    max: usize,
}

impl std::io::Write for CappedWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() >= self.max {
            return Err(std::io::Error::other("full"));
        }
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Pretty JSON text, stopping once it passes `max` bytes (the flag says it was cut).
pub fn to_pretty_max(v: &Value, max: usize) -> (String, bool) {
    let mut w = CappedWriter { buf: vec![], max };
    let cut = serde_json::to_writer_pretty(&mut w, v).is_err();
    let mut s = String::from_utf8_lossy(&w.buf).into_owned();
    if s.len() > max {
        s.truncate(s.floor_char_boundary(max));
    }
    (s, cut)
}

/// One visible row of the response tree.
pub struct TreeRow<'a> {
    pub depth: usize,
    /// The member name, the array index, or the "… more" text when `v` is None.
    pub key: String,
    pub index: bool,
    pub path: String,
    pub v: Option<&'a Value>,
}

/// Members shown per object / array before a "… more" row.
const TREE_CAP: usize = 1000;

fn is_container(v: &Value) -> bool {
    v.is_object() || v.is_array()
}

/// The rows of the tree under `v`: every member, and the members of open containers.
pub fn tree_rows<'a>(v: &'a Value, path: &str, depth: usize, open: &HashSet<String>, out: &mut Vec<TreeRow<'a>>) {
    let kids: Vec<(String, bool, String, &'a Value)> = match v {
        Value::Object(o) => o.iter().take(TREE_CAP).map(|(k, x)| (k.clone(), false, path_key(path, k), x)).collect(),
        Value::Array(a) => a.iter().take(TREE_CAP).enumerate().map(|(i, x)| (i.to_string(), true, format!("{path}[{i}]"), x)).collect(),
        _ => return,
    };
    let total = match v {
        Value::Object(o) => o.len(),
        Value::Array(a) => a.len(),
        _ => 0,
    };
    for (key, index, p, x) in kids {
        let go = is_container(x) && open.contains(&p);
        out.push(TreeRow { depth, key, index, path: p.clone(), v: Some(x) });
        if go {
            tree_rows(x, &p, depth + 1, open, out);
        }
    }
    if total > TREE_CAP {
        let n = total - TREE_CAP;
        // An array's rest is one slice filter away.
        let key = if v.is_array() { tf(format!("… còn {n} mục nữa: lọc {path}[{TREE_CAP}:] để xem")) } else { tf(format!("… còn {n} mục nữa (dùng bộ lọc để xem)")) };
        out.push(TreeRow { depth, key, index: false, path: String::new(), v: None });
    }
}

/// The containers open at first: the top level's, unless there are many of them.
pub fn default_open(v: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    match v {
        Value::Object(o) if o.len() <= 20 => out.extend(o.iter().filter(|(_, x)| is_container(x)).map(|(k, _)| path_key("$", k))),
        Value::Array(a) if a.len() <= 20 => out.extend(a.iter().enumerate().filter(|(_, x)| is_container(x)).map(|(i, _)| format!("$[{i}]"))),
        _ => {}
    }
    out
}

/// Every container's path (for "Expand all"), at most `cap`.
pub fn container_paths(v: &Value, path: &str, cap: usize, out: &mut HashSet<String>) {
    let kids: Vec<(String, &Value)> = match v {
        Value::Object(o) => o.iter().take(TREE_CAP).map(|(k, x)| (path_key(path, k), x)).collect(),
        Value::Array(a) => a.iter().take(TREE_CAP).enumerate().map(|(i, x)| (format!("{path}[{i}]"), x)).collect(),
        _ => return,
    };
    for (p, x) in kids {
        if out.len() >= cap {
            return;
        }
        if is_container(x) {
            container_paths(x, &p, cap, out);
            out.insert(p);
        }
    }
}

/// Rows whose name or value holds `find` (lower case), and the containers on the way to them.
pub fn json_hits(v: &Value, path: &str, find: &str, open: &mut HashSet<String>) -> usize {
    let kids: Vec<(String, &Value, bool)> = match v {
        Value::Object(o) => o.iter().map(|(k, x)| (path_key(path, k), x, k.to_lowercase().contains(find))).collect(),
        Value::Array(a) => a.iter().enumerate().map(|(i, x)| (format!("{path}[{i}]"), x, false)).collect(),
        _ => return 0,
    };
    let mut n = 0;
    for (p, x, key_hit) in kids {
        let val_hit = match x {
            Value::String(s) => s.to_lowercase().contains(find),
            Value::Object(_) | Value::Array(_) => false,
            o => o.to_string().contains(find),
        };
        n += usize::from(key_hit || val_hit);
        let below = json_hits(x, &p, find, open);
        if below > 0 {
            open.insert(p);
        }
        n += below;
    }
    n
}

/// The response body prepared once for display (not every frame).
pub struct BodyView {
    pub key: String,
    /// The body parses as JSON.
    pub is_json: bool,
    /// What the tree shows: the body (shared with the tab's parsed copy), or what the filter picked.
    pub json: Option<std::sync::Arc<Value>>,
    /// What Pretty shows.
    pub pretty: String,
    /// Why the filter shows nothing or was not applied.
    pub note: Option<String>,
    /// The full path of the tree's root ("$", or the filter when it picks one value), so a
    /// row's path can be copied or filtered by; None when the filter picked several values.
    pub base: Option<String>,
    /// An HTML page as readable text (the Preview view).
    pub html: Option<String>,
    /// For Find: the text searched, the number of matches in the Pretty, Raw, Tree and Preview
    /// views, and where they are in the Pretty, Raw and Preview texts.
    pub find: String,
    pub found: [usize; 4],
    pub hits: [Vec<(usize, usize)>; 4],
}

const PRETTY_MAX: usize = 2_000_000;

/// The body parsed as JSON once per response (not again for every filter typed).
pub fn parse_json_body(raw: &str) -> Option<std::sync::Arc<Value>> {
    raw.trim_start().starts_with(['{', '[']).then(|| serde_json::from_str::<Value>(raw).ok()).flatten().map(std::sync::Arc::new)
}

#[cfg(test)]
pub fn body_view(key: String, raw: &str, content_type: &str, filter: &str) -> BodyView {
    body_view_with(key, raw, content_type, filter, parse_json_body(raw))
}

/// `body_view` with the body already parsed (`parse_json_body`). Pretty text stops at 2 MB
/// and a filter keeps at most `QUERY_MAX` values, so a huge body stays quick to filter.
pub fn body_view_with(key: String, raw: &str, content_type: &str, filter: &str, parsed: Option<std::sync::Arc<Value>>) -> BodyView {
    let t = raw.trim_start();
    let mut v = BodyView { key, is_json: parsed.is_some(), json: None, pretty: String::new(), note: None, base: Some("$".into()), html: None, find: String::new(), found: [0; 4], hits: Default::default() };
    let filter = filter.trim();
    let mut cut = false;
    let whole = |cut: &mut bool| match pretty_json_max(raw, true, PRETTY_MAX) {
        Some(p) => {
            *cut = p.len() > PRETTY_MAX;
            p
        }
        None => {
            *cut = raw.len() > PRETTY_MAX;
            raw[..raw.floor_char_boundary(PRETTY_MAX)].to_string()
        }
    };
    match parsed {
        Some(j) if !filter.is_empty() && filter != "$" => match json_query_capped(&j, filter, QUERY_MAX, QUERY_NODES) {
            Ok((mut got, partial)) => {
                let one = got.len() == 1 && !partial;
                if got.is_empty() {
                    v.note = Some(if partial { tr("Quá lớn để hiện: hãy lọc sâu hơn").into() } else { tr("Không khớp").into() });
                } else if partial {
                    v.note = Some(tf(format!("Chỉ hiện {} kết quả đầu", got.len())));
                }
                let shown = if one { got.pop().unwrap_or(Value::Null) } else { Value::Array(got) };
                // A single value from a plain path: its own path is the tree's root.
                // Not after a slice or a union: one match of `[0:1]` is not at that path.
                v.base = (one && !filter.contains(['*', ':', ',']) && !filter.contains("..")).then(|| {
                    let f = filter.strip_prefix('$').unwrap_or(filter);
                    if f.starts_with(['.', '[']) { format!("${f}") } else { format!("$.{f}") }
                });
                let (pretty, c) = to_pretty_max(&shown, PRETTY_MAX);
                v.pretty = pretty;
                cut = c;
                v.json = Some(std::sync::Arc::new(shown));
            }
            Err(e) => {
                v.note = Some(e);
                v.pretty = whole(&mut cut);
                v.json = Some(j);
            }
        },
        Some(j) => {
            v.pretty = whole(&mut cut);
            v.json = Some(j);
        }
        None => {
            let xml = content_type.to_lowercase().contains("xml") || t.starts_with("<?xml");
            let shown = &raw[..raw.floor_char_boundary(PRETTY_MAX)];
            v.pretty = if xml { pretty_xml(shown).unwrap_or_else(|| shown.to_string()) } else if is_html(content_type, raw) { pretty_html(shown, PRETTY_MAX) } else { shown.to_string() };
            cut = shown.len() < raw.len();
        }
    }
    if v.pretty.len() > PRETTY_MAX {
        v.pretty.truncate(v.pretty.floor_char_boundary(PRETTY_MAX));
        cut = true;
    }
    if cut {
        v.pretty.push_str("\n… (cut at 2 MB)");
    }
    if !v.is_json && is_html(content_type, raw) {
        v.html = Some(html_to_text(&raw[..raw.floor_char_boundary(PRETTY_MAX)]));
    }
    v
}

// ---------------------------------------------------------------------------------------------
// Find in the response.

/// Most matches marked and stepped through.
pub const FIND_CAP: usize = 100_000;

/// The byte ranges of `s` that match `find` (already lower case), ignoring case. Works on the
/// text as shown, so the ranges can be highlighted and scrolled to.
pub fn find_ranges(s: &str, find: &str) -> Vec<(usize, usize)> {
    if find.is_empty() {
        return vec![];
    }
    if s.is_ascii() {
        return s.to_ascii_lowercase().match_indices(find).take(FIND_CAP).map(|(i, m)| (i, i + m.len())).collect();
    }
    // Lower-casing can change a character's length: keep, for every byte of the lower-case
    // text, where its character starts in `s`.
    let mut lower = String::with_capacity(s.len());
    let mut at: Vec<usize> = Vec::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        for l in c.to_lowercase() {
            lower.push(l);
            at.extend(std::iter::repeat_n(i, l.len_utf8()));
        }
    }
    lower
        .match_indices(find)
        .take(FIND_CAP)
        .map(|(i, m)| {
            let last = at[i + m.len() - 1];
            (at[i], last + s[last..].chars().next().map_or(0, char::len_utf8))
        })
        .collect()
}

/// The next (or, with `back`, previous) of `n` matches after `cur`, wrapping around.
pub fn find_step(cur: usize, n: usize, back: bool) -> usize {
    match n {
        0 => 0,
        _ if back => (cur.min(n - 1) + n - 1) % n,
        _ => (cur.min(n - 1) + 1) % n,
    }
}

// ---------------------------------------------------------------------------------------------
// Previews: images and HTML.

/// A body to show as an image: an image/* type (SVG is text), or bytes that look like one
/// when the server did not say what they are.
pub fn is_image(content_type: &str, bytes: &[u8]) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if ct.starts_with("image/") {
        return !ct.contains("svg");
    }
    (ct.is_empty() || ct == "application/octet-stream" || ct == "binary/octet-stream") && image::guess_format(bytes).is_ok()
}

/// An image body decoded for display: the picture (at most 8000 px a side), its format name
/// and its natural size.
pub fn decode_image(bytes: &[u8]) -> Result<(egui::ColorImage, String, [u32; 2]), String> {
    let fmt = image::guess_format(bytes).map_err(|_| tr("Không phải định dạng hình DevSuite hiển thị được (PNG, JPEG, GIF, WebP, BMP, ICO)").to_string())?;
    let img = image::load_from_memory_with_format(bytes, fmt).map_err(|e| e.to_string())?;
    let size = [img.width(), img.height()];
    let img = if size[0].max(size[1]) > 8000 { img.thumbnail(8000, 8000) } else { img };
    let rgba = img.to_rgba8();
    let name = fmt.extensions_str().first().map_or_else(|| format!("{fmt:?}"), |e| e.to_ascii_uppercase());
    let name = if name == "JPG" { "JPEG".to_string() } else { name };
    Ok((egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()), name, size))
}

/// An HTML page (by its type, or by how it starts when the type says nothing useful).
pub fn is_html(content_type: &str, body: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("html") {
        return true;
    }
    if !(ct.is_empty() || ct.starts_with("text/plain")) {
        return false;
    }
    let head: String = body.trim_start().chars().take(15).collect::<String>().to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let code = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(code);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "bull" => '•',
        "middot" => '·',
        "euro" => '€',
        "times" => '×',
        "deg" => '°',
        _ => return None,
    })
}

/// Ends the text with `n` line breaks (a paragraph is 2), dropping spaces before them.
fn html_break(out: &mut String, n: usize) {
    while out.ends_with([' ', '\t']) {
        out.pop();
    }
    if out.is_empty() {
        return;
    }
    let have = out.len() - out.trim_end_matches('\n').len();
    for _ in have..n {
        out.push('\n');
    }
}

/// Where `</name` starts at or after byte `from`, in any letter case.
fn end_tag(html: &str, from: usize, name: &str) -> Option<usize> {
    html[from..].match_indices("</").map(|(k, _)| from + k).find(|&k| html.get(k + 2..k + 2 + name.len()).is_some_and(|t| t.eq_ignore_ascii_case(name)))
}

/// An HTML page as readable text: the words on the page with paragraphs, line breaks, list
/// bullets and table cells; scripts, styles and comments left out; entities decoded.
pub fn html_to_text(html: &str) -> String {
    const SKIP: [&str; 6] = ["script", "style", "noscript", "template", "svg", "head"];
    const PARA: [&str; 12] = ["p", "h1", "h2", "h3", "h4", "h5", "h6", "table", "ul", "ol", "blockquote", "pre"];
    const LINE: [&str; 22] = ["div", "br", "tr", "li", "dt", "dd", "section", "article", "header", "footer", "nav", "main", "aside", "form", "hr", "figure", "figcaption", "address", "details", "summary", "title", "dl"];
    let mut out = String::new();
    let mut pre = 0usize;
    let mut first_cell = true;
    let last_gt = html.rfind('>').unwrap_or(0);
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |j| j + 3);
            continue;
        }
        // No '>' ahead: no more tags (looked for once, not again for every '<').
        if rest.starts_with('<') && i < last_gt {
            let tagish = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?');
            if let (true, Some(j)) = (tagish, rest.find('>')) {
                let inner = &rest[1..j];
                i += j + 1;
                let closing = inner.starts_with('/');
                let name: String = inner.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
                // <title> lives in <head>: keep it as the first line.
                if name == "head" && !closing && !inner.ends_with('/') {
                    // HTML5 lets a page leave out </head> (minified pages do): the head then ends
                    // where <body> starts. With neither, the head is read like the rest (its
                    // title is a line, scripts and styles are skipped), not dropped with the page.
                    let lower_rest = html[i..].to_ascii_lowercase();
                    let Some(end) = [lower_rest.find("</head"), lower_rest.find("<body")].into_iter().flatten().min().map(|e| i + e) else { continue };
                    let head = &html[i..end];
                    let lower = head.to_ascii_lowercase();
                    if let (Some(a), Some(b)) = (lower.find("<title"), lower.find("</title")) {
                        if let Some(gt) = head[a..].find('>') {
                            if a + gt + 1 <= b {
                                let title = html_to_text(&head[a + gt + 1..b]);
                                if !title.is_empty() {
                                    out.push_str(&title);
                                    html_break(&mut out, 2);
                                }
                            }
                        }
                    }
                    i = end;
                    continue;
                }
                if !closing && SKIP.contains(&name.as_str()) && !inner.ends_with('/') {
                    // Straight to its end tag: a `<` in a script (`i<n`) is not a tag, and reading
                    // it as one could swallow `</script>` and drop the rest of the page.
                    i = end_tag(html, i, &name).unwrap_or(html.len());
                    continue;
                }
                match name.as_str() {
                    "pre" => {
                        pre = if closing { pre.saturating_sub(1) } else { pre + 1 };
                        html_break(&mut out, 2);
                    }
                    "li" if !closing => {
                        html_break(&mut out, 1);
                        out.push_str("• ");
                    }
                    "tr" => {
                        first_cell = true;
                        html_break(&mut out, 1);
                    }
                    "td" | "th" if !closing => {
                        if !first_cell {
                            while out.ends_with(' ') {
                                out.pop();
                            }
                            out.push('\t');
                        }
                        first_cell = false;
                    }
                    "img" => {
                        let lower = inner.to_ascii_lowercase();
                        if let Some(a) = lower.find("alt=") {
                            let v = &inner[a + 4..];
                            let q = v.chars().next().filter(|c| *c == '"' || *c == '\'');
                            let alt = match q {
                                Some(q) => v[1..].split(q).next().unwrap_or(""),
                                None => v.split([' ', '/']).next().unwrap_or(""),
                            };
                            if !alt.trim().is_empty() {
                                out.push_str(&format!("[{}]", alt.trim()));
                            }
                        }
                    }
                    n if PARA.contains(&n) => html_break(&mut out, 2),
                    n if LINE.contains(&n) => html_break(&mut out, 1),
                    _ => {}
                }
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        if c == '&' {
            if let Some(semi) = rest[1..rest.floor_char_boundary(12)].find(';') {
                if let Some(e) = entity(&rest[1..1 + semi]) {
                    out.push(e);
                    i += semi + 2;
                    continue;
                }
            }
        }
        if c.is_whitespace() && pre == 0 {
            if !out.is_empty() && !out.ends_with([' ', '\n', '\t']) {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
        i += c.len_utf8();
    }
    // Trailing spaces off every line, at most one blank line in a row.
    let mut text = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(line);
        text.push('\n');
    }
    text.trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// Environment variables: secrets and duplicates.

/// A variable name that looks like it holds a secret (token, password, key…), masked on screen.
pub fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    // "author" and "authority" are not "auth"; the other words count next to them too.
    if k.contains("authorization") || k.replace("author", "").contains("auth") {
        return true;
    }
    ["token", "secret", "password", "passwd", "pwd", "apikey", "api_key", "api-key", "accesskey", "access_key", "access-key", "private", "credential", "session", "signature", "cookie", "bearer", "jwt"].iter().any(|w| k.contains(w))
}

/// Names used by more than one enabled row (each once, in first-seen order).
pub fn duplicate_keys(rows: &Value) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut dup: Vec<String> = vec![];
    for r in rows.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let k = r["key"].as_str().unwrap_or("").trim();
        if k.is_empty() || r["enabled"].as_bool() == Some(false) {
            continue;
        }
        if !seen.insert(k) && !dup.iter().any(|d| d == k) {
            dup.push(k.to_string());
        }
    }
    dup
}

/// The enabled variables as `.env` lines (values with spaces, quotes or # are double-quoted).
pub fn dotenv_text(rows: &Value) -> String {
    let mut out = String::new();
    for r in rows.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let k = r["key"].as_str().unwrap_or("").trim();
        if k.is_empty() || r["enabled"].as_bool() == Some(false) {
            continue;
        }
        let v = text_of(&r["value"]);
        let v = if v.is_empty() || !v.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '#' | '\\')) {
            v
        } else {
            format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
        };
        out.push_str(&format!("{k}={v}\n"));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Response times of a run: min, average, 95th percentile, max.

#[derive(Debug, PartialEq)]
pub struct Stats {
    pub min: u64,
    pub avg: u64,
    pub p95: u64,
    pub max: u64,
}

pub fn time_stats(ms: &[u64]) -> Option<Stats> {
    if ms.is_empty() {
        return None;
    }
    let mut v = ms.to_vec();
    v.sort_unstable();
    let n = v.len();
    let p95 = v[((n as f64 * 0.95).ceil() as usize).saturating_sub(1).min(n - 1)];
    // Summed wide: huge times must not overflow.
    Some(Stats { min: v[0], avg: (v.iter().map(|&x| u128::from(x)).sum::<u128>() as f64 / n as f64).round() as u64, p95, max: v[n - 1] })
}

// ---------------------------------------------------------------------------------------------
// Cookie jar: the cookies set by every response kept in the history.

#[derive(Clone, Debug, PartialEq)]
pub struct JarCookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub expires: String,
    pub http_only: bool,
    pub secure: bool,
    /// Set without a Domain attribute: sent to that exact host only, not its subdomains.
    pub host_only: bool,
    /// When it was last set (Unix ms).
    pub at: i64,
    /// When it expires (Unix ms, from Max-Age or Expires); None for a session cookie.
    pub expires_at: Option<i64>,
}

/// The path of a URL (`/a/b` of `https://h/a/b?q`), `/` when it has none.
fn url_path(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    match rest.find('/') {
        Some(i) => rest[i..].to_string(),
        None => "/".into(),
    }
}

/// The path a cookie set without a Path attribute gets: the request path up to its last `/`.
fn default_cookie_path(url: &str) -> String {
    let p = url_path(url);
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

/// Whether a request path falls under a cookie's Path (RFC 6265 §5.1.4).
pub fn path_match(req_path: &str, cookie_path: &str) -> bool {
    req_path == cookie_path || (req_path.starts_with(cookie_path) && (cookie_path.ends_with('/') || req_path[cookie_path.len()..].starts_with('/')))
}

/// An `Expires` date (`Wed, 21 Oct 2015 07:28:00 GMT`, or the old `21-Oct-2015` form) in Unix ms.
fn cookie_date(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(d) = chrono::DateTime::parse_from_rfc2822(s) {
        return Some(d.timestamp_millis());
    }
    let core = s.trim_end_matches("GMT").trim_end_matches("UTC").trim();
    let core = core.split_once(',').map_or(core, |x| x.1).trim();
    // The two-digit year first (it refuses four digits): `%Y` reads "27" as the year 27.
    for f in ["%d-%b-%y %H:%M:%S", "%d-%b-%Y %H:%M:%S", "%d %b %y %H:%M:%S", "%d %b %Y %H:%M:%S"] {
        if let Ok(d) = chrono::NaiveDateTime::parse_from_str(core, f) {
            return Some(d.and_utc().timestamp_millis());
        }
    }
    None
}

fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once('@').map_or(auth, |x| x.1);
    let host = if host.starts_with('[') { host.split_once(']').map_or(host, |x| x.0).trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    host.to_ascii_lowercase()
}

/// One `Set-Cookie` value read against the URL that sent it: the cookie (None when it deletes
/// the cookie: Max-Age 0 or less, or an Expires date already past) and its (domain, path, name)
/// key. The whole value is None when the cookie is refused: no `name=`, or a Domain the host
/// does not belong to (a server cannot set cookies for another site).
fn set_cookie(s: &str, url: &str, at: i64) -> Option<(Option<JarCookie>, (String, String, String))> {
    let host = url_host(url);
    let mut parts = s.split(';').map(str::trim);
    let (name, value) = parts.next()?.split_once('=')?;
    let value = value.trim();
    let mut c = JarCookie { domain: host.clone(), path: default_cookie_path(url), name: name.trim().to_string(), value: value.to_string(), expires: String::new(), http_only: false, secure: false, host_only: true, at, expires_at: None };
    if c.name.is_empty() {
        return None;
    }
    let (mut max_age, mut expires_at) = (None::<i64>, None::<i64>);
    for a in parts {
        let (k, v) = a.split_once('=').unwrap_or((a, ""));
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "domain" if !v.is_empty() => {
                c.domain = v.trim_start_matches('.').to_ascii_lowercase();
                c.host_only = false;
            }
            "path" if v.starts_with('/') => c.path = v.to_string(),
            "expires" => {
                if c.expires.is_empty() {
                    c.expires = v.to_string();
                }
                expires_at = expires_at.or_else(|| cookie_date(v));
            }
            "max-age" => {
                // A Max-Age that is not a number is ignored.
                if let Ok(n) = v.parse::<i64>() {
                    max_age = Some(n);
                    // A long life reads better as the date it ends.
                    c.expires = chrono::DateTime::from_timestamp_millis(at.saturating_add(n.saturating_mul(1000)))
                        .filter(|_| n >= 3600)
                        .map_or_else(|| format!("{n} s"), |d| d.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string());
                }
            }
            "httponly" => c.http_only = true,
            "secure" => c.secure = true,
            _ => {}
        }
    }
    if !c.host_only && !domain_match(&host, &c.domain) {
        return None;
    }
    // Max-Age wins over Expires.
    c.expires_at = match max_age {
        Some(n) => Some(at.saturating_add(n.saturating_mul(1000))),
        None => expires_at,
    };
    let gone = max_age.is_some_and(|n| n <= 0) || (max_age.is_none() && expires_at.is_some_and(|e| e <= at));
    let key = (c.domain.clone(), c.path.clone(), c.name.clone());
    Some((Some(c).filter(|_| !gone), key))
}

/// The cookies the history's responses set, oldest first: a later Set-Cookie for the same
/// domain, path and name replaces the earlier one, and Max-Age=0 (or a past Expires) removes
/// it; cookies expired by now are left out. Sorted by domain and name.
pub fn cookie_jar(hist: &[Hist]) -> Vec<JarCookie> {
    cookie_jar_at(hist, now_ms())
}

fn cookie_jar_at(hist: &[Hist], now: i64) -> Vec<JarCookie> {
    let mut jar: Vec<JarCookie> = vec![];
    for h in hist {
        let Some(r) = &h.resp else { continue };
        let url = r["url"].as_str().filter(|u| !u.is_empty()).or(h.req["url"].as_str()).unwrap_or("");
        for hd in r["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            if !hd[0].as_str().unwrap_or("").eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let Some((c, key)) = set_cookie(hd[1].as_str().unwrap_or(""), url, h.at) else { continue };
            jar.retain(|x| (&x.domain, &x.path, &x.name) != (&key.0, &key.1, &key.2));
            if let Some(c) = c {
                jar.push(c);
            }
        }
    }
    jar.retain(|c| c.expires_at.is_none_or(|e| e > now));
    jar.sort_by(|a, b| (&a.domain, &a.name, &a.path).cmp(&(&b.domain, &b.name, &b.path)));
    jar
}

/// Whether a cookie for `domain` goes to `host` (the same name or a subdomain of it).
pub fn domain_match(host: &str, domain: &str) -> bool {
    let (h, d) = (host.to_ascii_lowercase(), domain.to_ascii_lowercase());
    !d.is_empty() && (h == d || h.ends_with(&format!(".{d}")))
}

/// Whether the cookie goes with a request to `host`.
pub fn sent_to(c: &JarCookie, host: &str) -> bool {
    if c.host_only {
        c.domain.eq_ignore_ascii_case(host)
    } else {
        domain_match(host, &c.domain)
    }
}

/// A `Cookie:` header value with the jar's cookies for the URL, as a browser would send them:
/// the host and path must match, Secure cookies go over https / wss only, and the longest path
/// comes first. Values read back masked from the history file (`••••`) are left out: they are
/// not the real cookie.
pub fn jar_header(jar: &[JarCookie], url: &str) -> String {
    let host = url_host(url);
    let path = url_path(url);
    let lower = url.trim_start().to_ascii_lowercase();
    let secure = lower.starts_with("https://") || lower.starts_with("wss://");
    let mut sent: Vec<&JarCookie> = jar.iter().filter(|c| sent_to(c, &host) && path_match(&path, &c.path) && (secure || !c.secure) && !c.value.contains(MASK)).collect();
    sent.sort_by(|a, b| b.path.len().cmp(&a.path.len()).then(a.at.cmp(&b.at)));
    sent.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
}

pub fn host_of(url: &str) -> String {
    url_host(url)
}

#[cfg(test)]
mod jar_tests {
    use super::*;

    fn hist(at: i64, url: &str, cookies: &[&str]) -> Hist {
        let headers: Vec<Value> = cookies.iter().map(|c| json!(["Set-Cookie", c])).chain([json!(["Content-Type", "text/plain"])]).collect();
        Hist { at, req: json!({ "url": url }), status: "200".into(), ms: 5, resp: Some(json!({ "url": url, "headers": headers })) }
    }

    #[test]
    fn jar_keeps_the_latest_and_drops_deleted() {
        let h = vec![
            hist(1, "https://api.test/login", &["sid=one; Path=/; HttpOnly", "theme=dark"]),
            hist(2, "https://user:pw@API.test:8443/x", &["sid=two; Path=/; Secure; HttpOnly"]),
            hist(3, "https://shop.test/", &["cart=3; Domain=.shop.test; Max-Age=60", "theme=light"]),
            hist(4, "https://api.test/logout", &["theme=; Max-Age=0"]),
            Hist { at: 5, req: json!({ "url": "https://none.test" }), status: "Error".into(), ms: 0, resp: None },
        ];
        let jar = cookie_jar_at(&h, 10);
        let names: Vec<(&str, &str, &str)> = jar.iter().map(|c| (c.domain.as_str(), c.name.as_str(), c.value.as_str())).collect();
        assert_eq!(names, vec![("api.test", "sid", "two"), ("shop.test", "cart", "3"), ("shop.test", "theme", "light")]);
        assert!(jar[0].secure && jar[0].http_only && jar[0].at == 2);
        assert_eq!(jar[1].expires, "60 s");
        assert_eq!(jar_header(&jar, "https://www.shop.test/a"), "cart=3");
        assert_eq!(jar_header(&jar, "https://shop.test/a"), "cart=3; theme=light");
        assert!(jar[2].host_only && !jar[1].host_only);
        assert_eq!(jar_header(&jar, "https://api.test"), "sid=two");
        assert_eq!(jar_header(&jar, "http://api.test"), "", "a Secure cookie never goes over plain http");
        assert_eq!(jar_header(&jar, "http://other.test"), "");
        assert!(domain_match("a.b.test", "b.test") && !domain_match("xb.test", "b.test"));
        assert_eq!(host_of("http://[::1]:80/a"), "::1");
        assert_eq!(host_of("localhost:3000/x"), "localhost");
    }

    #[test]
    fn env_secrets_duplicates_and_dotenv() {
        assert!(is_secret_key("API_TOKEN") && is_secret_key("dbPassword") && is_secret_key("Authorization") && is_secret_key("client_secret"));
        assert!(!is_secret_key("baseUrl") && !is_secret_key("author") && !is_secret_key("userId"));
        let rows = json!([
            { "key": "base", "value": "https://a.test", "enabled": true },
            { "key": "token", "value": "x y", "enabled": true },
            { "key": "base", "value": "b", "enabled": true },
            { "key": "token", "value": "z", "enabled": false },
            { "key": " base ", "value": "c" },
            { "key": "", "value": "empty" },
            { "key": "q", "value": "say \"hi\"" },
        ]);
        assert_eq!(duplicate_keys(&rows), vec!["base".to_string()]);
        assert_eq!(dotenv_text(&rows), "base=https://a.test\ntoken=\"x y\"\nbase=b\nbase=c\nq=\"say \\\"hi\\\"\"\n");
        assert!(duplicate_keys(&json!(null)).is_empty());
    }

    #[test]
    fn history_file_masks_secrets() {
        assert_eq!(mask_secret("abc123"), MASK);
        assert_eq!(mask_secret("{{token}}"), "{{token}}");
        assert_eq!(mask_secret("Bearer abc.def"), "Bearer ••••");
        assert_eq!(mask_secret("Bearer {{tok}}"), "Bearer {{tok}}");
        assert_eq!(mask_secret("pre-{{a}}-mid-{{b}}"), "••••{{a}}••••{{b}}");
        assert_eq!(mask_secret(""), "");
        let req = json!({ "url": "https://x.test", "auth": { "type": "oauth2", "oauth2": { "clientId": "app", "clientSecret": "s3", "accessToken": "at", "password": "{{pw}}" }, "basic": { "username": "bob", "password": "pw" } },
            "headers": [{ "key": "Authorization", "value": "Basic Ym9iOnB3" }, { "key": "cookie", "value": "sid=1" }, { "key": "Accept", "value": "*/*" }] });
        let resp = json!({ "status": 200, "headers": [["Set-Cookie", "sid=2; HttpOnly"], ["Content-Type", "text/plain"]], "body": "ok" });
        let (r, s) = redact_entry(&req, Some(&resp));
        assert_eq!(r["auth"]["oauth2"]["clientSecret"], MASK);
        assert_eq!(r["auth"]["oauth2"]["accessToken"], MASK);
        assert_eq!(r["auth"]["oauth2"]["password"], "{{pw}}");
        assert_eq!(r["auth"]["oauth2"]["clientId"], "app");
        assert_eq!(r["auth"]["basic"], json!({ "username": "bob", "password": MASK }));
        assert_eq!(r["headers"][0]["value"], "Basic ••••");
        // Cookies keep their names and attributes (the cookie jar still lists them).
        assert_eq!(r["headers"][1]["value"], "sid=••••");
        assert_eq!(r["headers"][2]["value"], "*/*");
        assert_eq!(s["headers"][0][1], "sid=••••; HttpOnly");
        assert_eq!(s["headers"][1][1], "text/plain");
        assert_eq!(s["body"], "ok");
        assert_eq!(mask_query("https://a.test/p?q=1&api_key=XYZ&key=k&c={{v}}#f", ""), "https://a.test/p?q=1&api_key=••••&key=••••&c={{v}}#f");
        assert_eq!(mask_query("https://a.test/p?my=1", "my"), "https://a.test/p?my=••••");
        assert_eq!(mask_query("https://a.test/p", "x"), "https://a.test/p");
        // The in-memory entry is untouched; a missing response stays null.
        assert_eq!(req["auth"]["oauth2"]["clientSecret"], "s3");
        assert!(redact_entry(&json!({ "auth": { "type": "none" } }), None).1.is_null());
        let h = vec![Hist { at: 1, req, status: "200".into(), ms: 2, resp: Some(resp) }];
        let text = history_json(&h).to_string();
        assert!(!text.contains("s3") && !text.contains("sid=1") && !text.contains("sid=2") && !text.contains("Ym9i"), "{text}");
    }

    #[test]
    fn history_file_masks_urls_bodies_and_token_replies() {
        assert_eq!(mask_userinfo("https://bob:pw@h.test/p?q=1"), "https://••••@h.test/p?q=1");
        assert_eq!(mask_userinfo("https://h.test/a@b"), "https://h.test/a@b", "an @ in the path is not userinfo");
        assert_eq!(mask_userinfo("h.test/x"), "h.test/x");
        assert_eq!(mask_userinfo("https://{{u}}:{{p}}@h"), "https://{{u}}••••{{p}}@h");
        let req = json!({ "url": "https://bob:hunter2@h.test/v1?api_key=K1&q=ok&mykey=K2", "auth": { "type": "apikey", "apikey": { "key": "mykey", "value": "K2", "in": "query" } },
            "params": [{ "key": "api_key", "value": "K1" }, { "key": "q", "value": "ok" }, { "key": "mykey", "value": "K2" }],
            "pathVars": [{ "key": "token", "value": "PV" }],
            "body": { "mode": "raw", "raw": "{\"user\":\"bob\",\"password\":\"P1\",\"nested\":{\"client_secret\":\"P2\",\"n\":3}}",
                "urlencoded": [{ "key": "password", "value": "P3" }, { "key": "user", "value": "bob" }],
                "formdata": [{ "key": "refresh_token", "value": "P4", "type": "text" }],
                "graphql": { "query": "{ me }", "variables": "{\"apiKey\":\"P5\"}" } } });
        let resp = json!({ "status": 200, "url": "https://bob:hunter2@h.test/v1?api_key=K1", "headers": [],
            "body": "{\"access_token\":\"T1\",\"refresh_token\":\"T2\",\"expires_in\":3600,\"scope\":\"read\"}" });
        let (r, s) = redact_entry(&req, Some(&resp));
        let text = format!("{r} {s}");
        for secret in ["hunter2", "K1", "K2", "PV", "P1", "P2", "P3", "P4", "P5", "T1", "T2"] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert_eq!(r["params"][1]["value"], "ok");
        assert_eq!(r["body"]["urlencoded"][1]["value"], "bob");
        assert!(r["url"].as_str().unwrap().contains("q=ok"));
        let body: Value = serde_json::from_str(s["body"].as_str().unwrap()).unwrap();
        assert_eq!(body["expires_in"], 3600);
        assert_eq!(body["scope"], "read");
        assert_eq!(body["access_token"], MASK);
        // A form token reply, a cut JSON body, and text that is neither stay readable.
        assert_eq!(mask_body_text("access_token=T9&scope=repo&token_type=bearer"), "access_token=••••&scope=repo&token_type=••••");
        assert_eq!(mask_body_text("{\"a\":1,\"id_token\":\"X\\\"Y\",\"pw\":\"cut"), "{\"a\":1,\"id_token\": \"••••\",\"pw\": \"••••\"");
        assert_eq!(mask_body_text("<html>password=1 here</html>"), "<html>password=1 here</html>");
        assert_eq!(mask_body_text("{\"ok\":true}"), "{\"ok\":true}", "untouched JSON keeps its text");
        assert_eq!(mask_body_text("{\"code\":404,\"key\":\"name\"}"), "{\"code\":404,\"key\":\"name\"}");
        assert_eq!(mask_body_text("[{\"name\":\"ä\"}"), "[{\"name\":\"ä\"}");
    }

    #[test]
    fn time_stats_of_a_run() {
        assert_eq!(time_stats(&[]), None);
        assert_eq!(time_stats(&[30, 10, 20]), Some(Stats { min: 10, avg: 20, p95: 30, max: 30 }));
        let many: Vec<u64> = (1..=100).collect();
        assert_eq!(time_stats(&many).unwrap().p95, 95);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_history_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("devsuite-apix-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Missing: empty, free to write.
        let (list, blocked, problem) = read_history(&dir.join("none.json"), true);
        assert!(list.is_empty() && !blocked && problem.is_none());
        // Good.
        std::fs::write(dir.join("ok.json"), r#"[{"at":5,"req":{"url":"x"},"status":"200","ms":3}]"#).unwrap();
        let (list, blocked, problem) = read_history(&dir.join("ok.json"), true);
        assert_eq!((list.len(), list[0].at, list[0].ms, blocked, problem), (1, 5, 3, false, None));
        // Unreadable (a folder in its place): blocked, with a reason.
        std::fs::create_dir_all(dir.join("locked.json")).unwrap();
        let (list, blocked, problem) = read_history(&dir.join("locked.json"), true);
        assert!(list.is_empty() && blocked && problem.is_some());
        // Broken: blocked, copied aside, the file itself left alone.
        std::fs::write(dir.join("bad.json"), r#"[{"at":5,"req""#).unwrap();
        let (list, blocked, problem) = read_history(&dir.join("bad.json"), true);
        assert!(list.is_empty() && blocked && problem.is_some());
        assert_eq!(std::fs::read_to_string(dir.join("bad.json")).unwrap(), r#"[{"at":5,"req""#);
        let copies = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("bad.json.bad-")).count();
        assert_eq!(copies, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_params_follow_the_url() {
        let row = |k: &str, v: &str, d: &str, on: bool| kv(k, v, d, on);
        let old = vec![row("a", "1", "first", true), row("b", "2", "second", true)];
        // A value edited: descriptions stay.
        let got = merge_query_params(&old, "http://h/p?a=1&b=3");
        assert_eq!(got.len(), 2);
        assert_eq!((got[1]["value"].as_str(), got[1]["description"].as_str()), (Some("3"), Some("second")));
        // A param removed from the middle: the others keep their own descriptions.
        let three = vec![row("a", "1", "A", true), row("b", "2", "B", true), row("c", "3", "C", true)];
        let got = merge_query_params(&three, "http://h/p?a=1&c=3");
        assert_eq!(got.iter().map(|r| r["description"].as_str().unwrap()).collect::<Vec<_>>(), ["A", "C"]);
        // A key being typed keeps its row.
        let got = merge_query_params(&[row("page", "1", "P", true)], "http://h/p?pag=1");
        assert_eq!((got[0]["key"].as_str(), got[0]["description"].as_str()), (Some("pag"), Some("P")));
        // Disabled rows keep their place; new pairs go where the URL has them.
        let mixed = vec![row("a", "1", "", true), row("x", "9", "", false), row("b", "2", "", true)];
        let got = merge_query_params(&mixed, "http://h/p?z=0&a=1&b=2&n=5");
        assert_eq!(got.iter().map(|r| r["key"].as_str().unwrap()).collect::<Vec<_>>(), ["z", "a", "x", "b", "n"]);
        assert_eq!(got[2]["enabled"], false);
        // The fragment is not a param, and survives a rebuild.
        let got = merge_query_params(&[], "http://h/p?a=1#top");
        assert_eq!((got.len(), got[0]["value"].as_str()), (1, Some("1")));
        let mut edited = got.clone();
        edited[0]["value"] = json!("2");
        assert_eq!(url_with_params("http://h/p?a=1#top", &edited), "http://h/p?a=2#top");
        assert_eq!(url_with_params("{{base}}/p?a=1", &[row("a", "1", "", false)]), "{{base}}/p");
        assert_eq!(query_pairs("http://h/p?flag&k=v=w"), [("flag".to_string(), String::new()), ("k".to_string(), "v=w".to_string())]);
    }

    #[test]
    fn finds_variables() {
        assert_eq!(var_spans("a{{x}}b{{ y }}"), [(1, 6, "x".to_string()), (7, 14, "y".to_string())]);
        assert!(var_spans("{{open").is_empty());
        let spec = json!({ "url": "http://{{host}}/x", "headers": [["Authorization", "Bearer {{tok}}"]], "body": "{\"a\":\"{{host}}\"}", "multipart": [{ "key": "f", "value": "{{v}}" }] });
        assert_eq!(unresolved_vars(&spec), ["host", "tok", "v"]);
        assert!(unresolved_vars(&json!({ "url": "http://x/y", "headers": [] })).is_empty());
    }

    #[test]
    fn classifies_send_errors() {
        let e = |s: &str| classify_error(s);
        assert_eq!(e("error sending request for url (http://nohost.invalid/): client error (Connect): dns error: failed to lookup address information: No such host is known. (os error 11001)"), ErrKind::Dns);
        assert_eq!(e("error sending request for url (http://localhost:1/): client error (Connect): tcp connect error: No connection could be made because the target machine actively refused it. (os error 10061)"), ErrKind::Refused);
        assert_eq!(e("error sending request for url (http://10.0.0.1/): operation timed out"), ErrKind::Timeout);
        assert_eq!(e("error sending request for url (https://self.signed/): client error (Connect): invalid peer certificate: UnknownIssuer"), ErrKind::Tls);
        assert_eq!(e("builder error: relative URL without a base"), ErrKind::Url);
        assert_eq!(e("builder error: failed to parse header value"), ErrKind::Header);
        assert_eq!(e("error sending request for url (http://h/): connection closed before message completed"), ErrKind::Reset);
        assert_eq!(e("error following redirect for url (http://h/a): too many redirects"), ErrKind::Redirects);
        assert_eq!(e("C:\\data\\up.bin: The system cannot find the file specified. (os error 2)"), ErrKind::File);
        // Words inside the URL do not count.
        assert_eq!(e("error sending request for url (https://tls-timeout.example.com/ssl): something odd"), ErrKind::Other);
        assert_eq!(error_url("error sending request for url (http://h:8080/a?b=1): client error (Connect)").as_deref(), Some("http://h:8080/a?b=1"));
        assert_eq!(error_url("operation timed out"), None);
        assert!(error_help(ErrKind::Refused, "h", "h:8080", 60_000).1.contains("h:8080"));
        assert!(error_help(ErrKind::Timeout, "", "", 1500).1.contains("2 s"));
    }

    #[test]
    fn pretty_json_keeps_order_numbers_and_vars() {
        let got = pretty_json(r#"{"z":[1,2.50,{"b":null}],"a":{},"s":"x\u00e9y \"q\"","v":{{id}}, "e":[ ]}"#, true).unwrap();
        assert_eq!(got, "{\n  \"z\": [\n    1,\n    2.50,\n    {\n      \"b\": null\n    }\n  ],\n  \"a\": {},\n  \"s\": \"xéy \\\"q\\\"\",\n  \"v\": {{id}},\n  \"e\": []\n}");
        // Without decode the escape stays; ASCII escapes always stay.
        assert_eq!(pretty_json(r#"["\u00e9","\u0041","\ud83d\ude00"]"#, false).unwrap(), "[\n  \"\\u00e9\",\n  \"\\u0041\",\n  \"\\ud83d\\ude00\"\n]");
        assert_eq!(pretty_json(r#"["\ud83d\ude00"]"#, true).unwrap(), "[\n  \"😀\"\n]");
        assert_eq!(pretty_json("{\"a\":1", false), None);
        assert_eq!(pretty_json("[1,2}", false), None);
        assert_eq!(pretty_json("{\"a\":\"open}", false), None);
    }

    #[test]
    fn pretty_xml_indents() {
        let got = pretty_xml(r#"<?xml version="1.0"?><a x="1>2"><b>hi</b><c/><!-- note --><d><e> 1 </e></d><f></f></a>"#).unwrap();
        assert_eq!(got, "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>hi</b>\n  <c/>\n  <!-- note -->\n  <d>\n    <e> 1 </e>\n  </d>\n  <f></f>\n</a>");
        assert_eq!(pretty_xml("<a><b></a>"), None);
        assert_eq!(pretty_xml("<a"), None);
        assert_eq!(pretty_xml("plain text"), Some("plain text".to_string()));
    }

    #[test]
    fn jsonpath_queries() {
        let v = json!({ "store": { "book": [ { "title": "A", "price": 8 }, { "title": "B", "price": 12, "isbn": "x" } ], "bicycle": { "color": "red", "price": 19 } }, "a b": { "it's": 1 } });
        let q = |p: &str| json_query(&v, p).unwrap();
        assert_eq!(q("$.store.book[0].title"), [json!("A")]);
        assert_eq!(q("store.book[-1].title"), [json!("B")]);
        assert_eq!(q("$.store.book[*].title"), [json!("A"), json!("B")]);
        assert_eq!(q("$..price").len(), 3);
        assert_eq!(q("$['store']['bicycle'].color"), [json!("red")]);
        assert_eq!(q("$.store.*").len(), 2);
        assert_eq!(q("$"), [v.clone()]);
        assert!(q("$.store.nothing").is_empty());
        assert!(json_query(&v, "$.store.book[?(@.price)]").is_err());
        assert!(json_query(&v, "$.store.").is_err());
        // Paths the tree builds read back.
        let p = path_key(&path_key("$", "a b"), "it's");
        assert_eq!(p, "$['a b']['it\\'s']");
        assert_eq!(q(&p), [json!(1)]);
        assert_eq!(path_key("$", "tên"), "$.tên");
        assert_eq!(path_key("$", "2x"), "$['2x']");
    }

    #[test]
    fn tree_rows_follow_open_paths() {
        let v = json!({ "data": { "items": [1, { "id": 7 }] }, "ok": true });
        let mut open = default_open(&v);
        assert!(open.contains("$.data"));
        let mut rows = vec![];
        tree_rows(&v, "$", 0, &open, &mut rows);
        assert_eq!(rows.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["$.data", "$.data.items", "$.ok"]);
        open.insert("$.data.items".into());
        let mut rows = vec![];
        tree_rows(&v, "$", 0, &open, &mut rows);
        assert_eq!(rows.len(), 5);
        assert_eq!((rows[3].key.as_str(), rows[3].index, rows[3].depth), ("1", true, 2));
        let mut all = HashSet::new();
        container_paths(&v, "$", 100, &mut all);
        assert_eq!(all.len(), 3);
        let mut hit = HashSet::new();
        assert_eq!(json_hits(&v, "$", "id", &mut hit), 1);
        assert!(hit.contains("$.data") && hit.contains("$.data.items") && hit.contains("$.data.items[1]"));
        let big = Value::Array((0..1005).map(|i| json!(i)).collect());
        let mut rows = vec![];
        tree_rows(&big, "$", 0, &HashSet::new(), &mut rows);
        assert_eq!(rows.len(), 1001);
        assert!(rows[1000].v.is_none());
    }

    #[test]
    fn body_view_pretty_and_filter() {
        let raw = r#"{"b":1,"a":[{"id":1},{"id":2}]}"#;
        let v = body_view("k".into(), raw, "application/json", "");
        assert!(v.is_json);
        assert!(v.pretty.starts_with("{\n  \"b\": 1"));
        let f = body_view("k".into(), raw, "", "$.a[*].id");
        assert_eq!(f.json.as_deref(), Some(&json!([1, 2])));
        assert_eq!(f.base, None);
        let one = body_view("k".into(), raw, "", "a[1]");
        assert_eq!(one.base.as_deref(), Some("$.a[1]"));
        assert_eq!(body_view("k".into(), raw, "", "$.zz").note.as_deref(), Some("Không khớp"));
        assert!(body_view("k".into(), raw, "", "$[?(x)]").note.is_some());
        let x = body_view("k".into(), "<r><v>1</v></r>", "text/xml", "");
        assert!(!x.is_json);
        assert_eq!(x.pretty, "<r>\n  <v>1</v>\n</r>");
        let h = body_view("k".into(), "<html><body><p>Hi &amp; bye</p></body></html>", "text/html; charset=utf-8", "");
        assert_eq!(h.html.as_deref(), Some("Hi & bye"));
        assert!(body_view("k".into(), raw, "application/json", "").html.is_none());
    }

    /// A big body: filters keep at most QUERY_MAX values / QUERY_NODES copied values, and the
    /// Pretty text stops at 2 MB instead of formatting everything.
    #[test]
    fn big_bodies_are_capped() {
        let items: Vec<Value> = (0..5000).map(|i| json!({ "id": i, "tags": ["a", "b"], "sub": { "x": i } })).collect();
        let root = json!({ "items": items });
        let (got, cut) = json_query_capped(&root, "$..*", QUERY_MAX, QUERY_NODES).unwrap();
        assert!(cut);
        assert!(got.len() <= QUERY_MAX);
        // The first value of $..* is the whole items array: copying it alone is over a small node budget.
        let (got, cut) = json_query_capped(&root, "$..*", 10, 50).unwrap();
        assert!(cut && got.is_empty());
        let (got, cut) = json_query_capped(&root, "$.items[*].id", 3, usize::MAX).unwrap();
        assert_eq!((got, cut), (vec![json!(0), json!(1), json!(2)], true));
        let (got, cut) = json_query_capped(&root, "$.items[2].sub", 3, usize::MAX).unwrap();
        assert_eq!((got, cut), (vec![json!({ "x": 2 })], false));
        assert_eq!(weight(&json!({ "a": [1, 2], "b": 3 }), 100), 5);
        assert_eq!(weight(&json!([1, 2, 3, 4, 5, 6]), 3), 3);
        // Uncapped queries are unchanged.
        assert_eq!(json_query(&root, "$..x").unwrap().len(), 5000);
        // The body view of a filter that matches too much says so and stays small.
        let raw = root.to_string();
        let v = body_view("k".into(), &raw, "application/json", "$..*");
        assert!(v.note.as_deref().unwrap_or("").contains("kết quả đầu"), "{:?}", v.note);
        assert!(v.pretty.len() <= PRETTY_MAX + 40);
        // Pretty printing stops at the cap.
        let big = json!({ "s": "x".repeat(3_000_000) }).to_string();
        let v = body_view("k".into(), &big, "application/json", "");
        assert!(v.pretty.len() <= PRETTY_MAX + 40 && v.pretty.ends_with("(cut at 2 MB)"));
        assert_eq!(pretty_json_max("[1,2,3]", false, 3).as_deref(), Some("[\n  "));
        let (s, cut) = to_pretty_max(&json!(["abc", "déf"]), 12);
        assert!(cut && s.len() <= 12, "{s}");
        assert_eq!(to_pretty_max(&json!([1]), 100), ("[\n  1\n]".to_string(), false));
        // A parsed body is shared, not copied, by the unfiltered view.
        let parsed = parse_json_body(&raw).unwrap();
        let v = body_view_with("k".into(), &raw, "", "", Some(parsed.clone()));
        assert!(std::sync::Arc::ptr_eq(v.json.as_ref().unwrap(), &parsed));
        assert!(parse_json_body("<x/>").is_none());
    }

    /// The tree and Pretty keep the server's key order: serde_json's preserve_order feature is
    /// on in this crate's build (through bson). This fails if that ever changes.
    #[test]
    fn json_keeps_key_order() {
        let v: Value = serde_json::from_str(r#"{"zeta":1,"alpha":{"y":1,"b":2},"mid":3}"#).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["zeta", "alpha", "mid"]);
        let mut rows = vec![];
        tree_rows(&v, "$", 0, &default_open(&v), &mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(names, ["zeta", "alpha", "y", "b", "mid"]);
    }

    #[test]
    fn finds_ignoring_case() {
        assert_eq!(find_ranges("Abc abc ABC", "abc"), vec![(0, 3), (4, 7), (8, 11)]);
        assert!(find_ranges("abc", "").is_empty());
        // Vietnamese and other non-ASCII text: ranges are in the original's bytes.
        let s = "Xin CHÀO, chào bạn";
        let r = find_ranges(s, "chào");
        assert_eq!(r.len(), 2);
        assert_eq!(&s[r[0].0..r[0].1], "CHÀO");
        assert_eq!(&s[r[1].0..r[1].1], "chào");
        // A character whose lower case is longer ("İ" → "i̇") still maps back whole.
        let t = "aİb";
        let r = find_ranges(t, "b");
        assert_eq!(&t[r[0].0..r[0].1], "b");
        let r = find_ranges(t, "i\u{307}");
        assert_eq!(&t[r[0].0..r[0].1], "İ");
        assert_eq!(find_step(0, 3, false), 1);
        assert_eq!(find_step(2, 3, false), 0);
        assert_eq!(find_step(0, 3, true), 2);
        assert_eq!(find_step(7, 3, false), 0);
        assert_eq!(find_step(0, 0, true), 0);
    }

    #[test]
    fn html_as_text() {
        let page = r#"<!DOCTYPE html><html><head><title>My &amp; page</title><style>p{color:red}</style>
            <script>var x = "<p>no</p>";</script></head>
            <body><h1>Welcome</h1><!-- hidden --><p>First   line<br>second
            line</p><ul><li>One</li><li>Two &#8211; &#x41;</li></ul>
            <table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>
            <pre>  keep
   spaces</pre><img src="x.png" alt="logo"> a &lt; b &unknown; done</body></html>"#;
        let t = html_to_text(page);
        assert_eq!(t, "My & page\n\nWelcome\n\nFirst line\nsecond line\n\n• One\n• Two – A\n\nA\tB\n1\t2\n\n  keep\n   spaces\n\n[logo] a < b &unknown; done");
        assert!(is_html("text/html", ""));
        assert!(is_html("", "  <!doctype html><p>x"));
        assert!(!is_html("application/json", "<html>"));
        assert_eq!(html_to_text("a < b"), "a < b");
    }

    #[test]
    fn decodes_images() {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let (ci, fmt, size) = decode_image(&png).unwrap();
        assert_eq!((fmt.as_str(), size, ci.resolution()), ("PNG", [3, 2], [3, 2]));
        assert!(decode_image(b"not an image").is_err());
        assert!(is_image("image/png", &[]));
        assert!(!is_image("image/svg+xml", &png));
        assert!(is_image("application/octet-stream", &png));
        assert!(is_image("", &png));
        assert!(!is_image("text/plain", &png));
        // History keeps an image's bytes only when small.
        let big = json!({ "body": "", "bodyB64": "A".repeat(BODY_KEEP + 1) });
        assert!(keep_response(&big).get("bodyB64").is_none());
        assert!(keep_response(&json!({ "bodyB64": "QUJD" }))["bodyB64"].is_string());
    }

    #[test]
    fn imports_postman() {
        let j = r#"{"info":{"name":"Shop","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
          "auth":{"type":"bearer","bearer":[{"key":"token","value":"{{tok}}"}]},
          "variable":[{"key":"base","value":"http://x"}],
          "item":[{"name":"Users","item":[{"name":"Get user","request":{"method":"GET","url":{"raw":"{{base}}/users/:id?full=1","query":[{"key":"full","value":"1"}],"variable":[{"key":"id","value":"7"}]},"header":[{"key":"Accept","value":"application/json"}]}}]},
                  {"name":"Create","request":{"method":"POST","url":"{{base}}/users","body":{"mode":"raw","raw":"{\"a\":1}","options":{"raw":{"language":"json"}}}}}]}"#;
        let Ok(Imported::Collection(c)) = import_text(j, "x.json") else { panic!() };
        assert_eq!(c["name"], "Shop");
        assert_eq!(c["auth"]["bearer"]["token"], "{{tok}}");
        let get = &c["items"][0]["items"][0];
        assert_eq!(get["pathVars"][0]["value"], "7");
        assert_eq!(get["params"][0]["key"], "full");
        assert_eq!(c["items"][1]["body"]["mode"], "raw");
    }

    #[test]
    fn exports_postman_and_reads_it_back() {
        let mut col = collection("Shop / v2");
        col["description"] = json!("Orders");
        col["auth"] = json!({ "type": "bearer", "bearer": { "token": "{{tok}}" } });
        col["variables"] = json!([{ "key": "base", "value": "https://api.example.com", "enabled": true }, { "key": "", "value": "" }]);
        let mut f = folder("Users");
        f["auth"] = json!({ "type": "oauth2", "oauth2": { "grant": "password", "clientAuth": "body", "accessTokenUrl": "https://id/t", "clientId": "c", "username": "u" } });
        let mut get = request("Get user", "GET", "{{base}}/users/:id?full=1");
        get["params"] = json!([{ "key": "full", "value": "1", "enabled": true }, { "key": "x", "value": "2", "enabled": false }]);
        get["pathVars"] = json!([{ "key": "id", "value": "7", "enabled": true }]);
        get["headers"] = json!([{ "key": "Accept", "value": "application/json", "description": "fmt", "enabled": true }, { "key": "X-Off", "value": "1", "enabled": false }]);
        let mut post = request("Create", "POST", "https://api.example.com:8443/v1/users");
        post["body"]["mode"] = json!("raw");
        post["body"]["raw"] = json!("{\"a\":1}");
        post["auth"] = json!({ "type": "none" });
        let mut form = request("Upload", "PUT", "http://h/u");
        form["body"]["mode"] = json!("formdata");
        form["body"]["formdata"] = json!([{ "key": "name", "value": "n", "type": "text", "enabled": true }, { "key": "file", "type": "file", "fileName": "C:/a.png", "enabled": true }]);
        let ws = json!({ "type": "ws", "name": "Feed", "url": "wss://h/feed" });
        f["items"] = json!([get, ws]);
        col["items"] = json!([f, post, form]);

        let (pm, skipped) = export_postman(&col);
        assert_eq!(skipped, 1);
        assert!(pm["info"]["schema"].as_str().unwrap().contains("v2.1"));
        assert_eq!(pm["item"][0]["auth"]["oauth2"].as_array().unwrap().iter().find(|r| r["key"] == "grant_type").unwrap()["value"], "password_credentials");
        let url = &pm["item"][1]["request"]["url"];
        assert_eq!(url["protocol"], "https");
        assert_eq!(url["host"], json!(["api", "example", "com"]));
        assert_eq!(url["port"], "8443");
        assert_eq!(url["path"], json!(["v1", "users"]));
        assert_eq!(pm["item"][0]["item"][0]["request"]["url"]["host"], json!(["{{base}}"]));
        assert_eq!(pm["variable"].as_array().unwrap().len(), 1, "empty rows are left out");

        let Ok(Imported::Collection(back)) = import_text(&pm.to_string(), "") else { panic!("does not read back") };
        assert_eq!(back["name"], "Shop / v2");
        assert_eq!(back["description"], "Orders");
        assert_eq!(back["auth"]["bearer"]["token"], "{{tok}}");
        assert_eq!(back["variables"][0]["value"], "https://api.example.com");
        let users = &back["items"][0];
        assert_eq!(users["type"], "folder");
        assert_eq!(users["auth"]["oauth2"]["grant"], "password");
        assert_eq!(users["auth"]["oauth2"]["clientAuth"], "body");
        assert_eq!(users["auth"]["oauth2"]["accessTokenUrl"], "https://id/t");
        let g = &users["items"][0];
        assert_eq!(users["items"].as_array().unwrap().len(), 1);
        assert_eq!(g["url"], "{{base}}/users/:id?full=1");
        assert_eq!(g["auth"]["type"], "inherit");
        assert_eq!(g["params"][1]["enabled"], false);
        assert_eq!(g["pathVars"][0]["value"], "7");
        assert_eq!(g["headers"][0]["description"], "fmt");
        assert_eq!(g["headers"][1]["enabled"], false);
        let p = &back["items"][1];
        assert_eq!(p["method"], "POST");
        assert_eq!(p["auth"]["type"], "none");
        assert_eq!(p["body"]["raw"], "{\"a\":1}");
        assert_eq!(p["body"]["rawLang"], "json");
        let u = &back["items"][2];
        assert_eq!(u["body"]["formdata"][1]["type"], "file");
        assert_eq!(u["body"]["formdata"][1]["fileName"], "C:/a.png");
        assert_eq!(u["body"]["formdata"][0]["value"], "n");

        assert_eq!(export_file_name("Shop / v2"), "Shop _ v2.postman_collection.json");
        assert_eq!(export_file_name(" ?* "), "__.postman_collection.json");
        assert_eq!(export_file_name("..."), "collection.postman_collection.json");
    }

    #[test]
    fn imports_openapi_yaml() {
        let y = r#"
openapi: 3.0.3
info:
  title: Pets   # the API
  description: |
    Two lines
    of text.
servers:
  - url: https://{env}.example.com/v1
    variables:
      env:
        default: api
components:
  securitySchemes:
    bearer: { type: http, scheme: bearer }
  schemas:
    Pet:
      type: object
      required: [name]
      properties:
        id: { type: integer, format: int64 }
        name:
          type: string
          example: "Rex"
        tags:
          type: array
          items:
            type: string
paths:
  /pets/{petId}:
    parameters:
      - name: petId
        in: path
        required: true
        schema: { type: integer }
    get:
      tags: [pets]
      summary: Get a pet
      parameters:
        - name: verbose
          in: query
          schema:
            type: boolean
    put:
      tags:
        - pets
      operationId: updatePet
      requestBody:
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/Pet'
  /health:
    get:
      summary: 'It''s up'
"#;
        let Ok(Imported::Collection(c)) = import_text(y, "pets.yaml") else { panic!("{:?}", yaml(y)) };
        assert_eq!(c["name"], "Pets");
        assert_eq!(c["variables"][0]["value"], "https://api.example.com/v1");
        assert_eq!(c["auth"]["type"], "bearer");
        let pets = &c["items"][0];
        assert_eq!(pets["name"], "pets");
        assert_eq!(pets["items"][0]["url"], "{{baseUrl}}/pets/:petId");
        assert_eq!(pets["items"][0]["pathVars"][0]["key"], "petId");
        assert_eq!(pets["items"][0]["params"][0]["key"], "verbose");
        let body: Value = serde_json::from_str(pets["items"][1]["body"]["raw"].as_str().unwrap()).unwrap();
        assert_eq!(body["name"], "Rex");
        assert_eq!(c["items"][1]["name"], "It's up");
        let d = yaml(y).unwrap();
        assert_eq!(d["info"]["description"], "Two lines\nof text.\n");
    }

    #[test]
    fn diffs_lines() {
        let d = diff_lines("a\nb\nc\nd", "a\nc\nx\nd");
        let s: Vec<String> = d.iter().map(|(o, l)| format!("{}{l}", match o { Op::Same => ' ', Op::Add => '+', Op::Del => '-' })).collect();
        assert_eq!(s, [" a", "-b", " c", "+x", " d"]);
    }

    #[test]
    fn live_repaints_only_while_shown_and_caps_hidden_queue() {
        // Drawn this frame or the one before: shown. Never drawn, or two frames ago: hidden.
        assert!(!shown_lately(0, 0));
        assert!(shown_lately(11, 10) && shown_lately(11, 12));
        assert!(!shown_lately(11, 14));
        // Shown: everything is kept, however many wait.
        assert!(keep_event(true, true, HIDDEN_QUEUE * 3));
        // Hidden: messages up to the cap, state changes always.
        assert!(keep_event(true, false, HIDDEN_QUEUE - 1));
        assert!(!keep_event(true, false, HIDDEN_QUEUE));
        assert!(keep_event(false, false, HIDDEN_QUEUE * 3));
    }

    #[test]
    fn live_ws_and_sse() {
        let (ws, sse) = demo_servers();
        assert!(ws > 0);
        let ctx = egui::Context::default();
        let mut l = Live::connect(&ctx, &format!("ws://127.0.0.1:{ws}"), vec![], "");
        let wait = |l: &mut Live, f: &dyn Fn(&Live) -> bool| {
            for _ in 0..100 {
                l.poll();
                if f(l) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            false
        };
        assert!(wait(&mut l, &|l| l.state == LiveState::Open));
        assert!(l.send("ping"));
        assert!(wait(&mut l, &|l| l.log.iter().any(|m| m.kind == 1 && m.text == "ping")));
        l.close();
        assert!(wait(&mut l, &|l| l.state == LiveState::Closed));
        let mut s = Live::connect(&ctx, &format!("http://127.0.0.1:{sse}/events"), vec![], "");
        assert!(wait(&mut s, &|l| l.log.iter().filter(|m| m.kind == 1).count() >= 3));
        assert!(s.log.iter().any(|m| m.tag == "price"));
    }

    /// DEVSUITE_TEST_IMPORT=<file;file…>: parses real files and prints only counts.
    #[test]
    fn real_files() {
        let Ok(list) = std::env::var("DEVSUITE_TEST_IMPORT") else { return };
        fn count(v: &Value) -> usize {
            if v["type"] == "request" { 1 } else { v["items"].as_array().map_or(0, |a| a.iter().map(count).sum()) }
        }
        for (k, path) in list.split(';').enumerate() {
            let t = std::fs::read_to_string(path).unwrap();
            match import_text(&t, "") {
                Ok(Imported::Collection(c)) => eprintln!("file {k}: collection, {} requests", count(&c)),
                Ok(_) => eprintln!("file {k}: environment"),
                Err(e) => panic!("file {k}: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod import_more_tests {
    use super::*;

    fn requests(v: &Value, out: &mut Vec<Value>) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| requests(x, out)),
            Value::Object(o) if o.get("type").and_then(Value::as_str) == Some("request") => out.push(v.clone()),
            Value::Object(o) => {
                if let Some(i) = o.get("items") {
                    requests(i, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn deep_yaml_is_refused_not_a_crash() {
        // Not JSON (serde stops at 128 levels), so the YAML reader gets it.
        let flow = format!("{}{}", "[".repeat(50_000), "]".repeat(50_000));
        assert!(import_text(&flow, "x.yaml").is_err());
        assert!(yaml(&flow).is_err());
        let mut block = String::new();
        for i in 0..5_000 {
            block.push_str(&" ".repeat(i));
            block.push_str("k:\n");
        }
        assert!(yaml(&block).is_err());
        // Ordinary nesting still reads.
        assert_eq!(yaml("a:\n  b: [1, [2, {c: 3}]]\n").unwrap(), json!({ "a": { "b": [1, [2, { "c": 3 }]] } }));
    }

    #[test]
    fn postman_url_parts_secret_rows_and_inherit() {
        let j = r#"{"info":{"name":"Old","schema":"https://schema.getpostman.com/json/collection/v2.0.0/collection.json"},
          "item":[{"name":"List","request":{"method":"get","auth":{"type":"inherit"},
            "url":{"protocol":"https","host":["api","shop","test"],"port":"8443","path":["v1","items",{"type":"string","value":"x"}],
                   "query":[{"key":"page","value":"2"},{"key":"off","value":"1","disabled":true},{"key":"flag","value":null}]}}}]}"#;
        let Ok(Imported::Collection(c)) = import_text(j, "") else { panic!() };
        let r = &c["items"][0];
        assert_eq!(r["url"], "https://api.shop.test:8443/v1/items/x?page=2&flag");
        assert_eq!(r["method"], "GET");
        assert_eq!(r["auth"]["type"], "inherit");
        assert_eq!(postman_url(&json!({ "raw": "", "host": "{{base}}", "path": "/a" })), "{{base}}/a");
        assert_eq!(postman_url(&json!({})), "");
        let env = r#"{"name":"Dev","values":[{"key":"tok","value":"s","type":"secret","enabled":true},{"key":"base","value":"u"}]}"#;
        let Ok(Imported::Environment(e)) = import_text(env, "") else { panic!() };
        assert_eq!(e["values"][0]["type"], "secret", "Relay reads type: secret");
        assert!(e["values"][1]["type"].is_null());
    }

    #[test]
    fn dotenv_files_become_environments() {
        let text = "# comment\nexport BASE_URL=https://api.test # trailing\nAPI_TOKEN=\"a b\\n\\\"c\\\"\"\nEMPTY=\nSINGLE='x # y'\nMULTI=\"line1\nline2\"\n";
        let rows = dotenv_rows(text).unwrap();
        let pairs: Vec<(String, String)> = rows.iter().map(|r| (text_of(&r["key"]), text_of(&r["value"]))).collect();
        assert_eq!(
            pairs,
            vec![
                ("BASE_URL".into(), "https://api.test".into()),
                ("API_TOKEN".into(), "a b\n\"c\"".into()),
                ("EMPTY".into(), String::new()),
                ("SINGLE".into(), "x # y".into()),
                ("MULTI".into(), "line1\nline2".into()),
            ]
        );
        assert_eq!(rows[1]["type"], "secret");
        assert!(rows[0]["type"].is_null());
        // Round trip with the .env export.
        let back = dotenv_rows(&dotenv_text(&Value::Array(rows.clone()))).unwrap();
        assert_eq!(back.iter().map(|r| text_of(&r["value"])).collect::<Vec<_>>(), rows.iter().map(|r| text_of(&r["value"])).collect::<Vec<_>>());
        let Ok(Imported::Environment(e)) = import_text(text, ".env.local") else { panic!() };
        assert_eq!(e["name"], "env.local");
        assert_eq!(e["values"].as_array().unwrap().len(), 5);
        // Not .env: YAML, a sentence, an unclosed quote, a bad name.
        assert!(dotenv_rows("openapi: 3.0.0\ninfo:\n  title: x").is_none());
        assert!(dotenv_rows("hello world").is_none());
        assert!(dotenv_rows("A=\"open").is_none());
        assert!(dotenv_rows("1A=x").is_none());
        assert!(dotenv_rows("# only a comment").is_none());
        assert!(dotenv_rows("").is_none());
    }

    #[test]
    fn har_files_become_collections() {
        let har = json!({ "log": { "version": "1.2", "entries": [
            { "_resourceType": "xhr", "request": { "method": "POST", "url": "https://api.shop.test/v1/orders?x=1",
                "headers": [{ "name": ":authority", "value": "api.shop.test" }, { "name": "Content-Type", "value": "application/json" }, { "name": "Content-Length", "value": "9" }, { "name": "Authorization", "value": "Bearer t" }],
                "postData": { "mimeType": "application/json", "text": "{\"id\":1}" } } },
            { "_resourceType": "image", "request": { "method": "GET", "url": "https://cdn.shop.test/a.png", "headers": [] } },
            { "_resourceType": "fetch", "request": { "method": "POST", "url": "https://auth.test/login", "headers": [],
                "postData": { "mimeType": "application/x-www-form-urlencoded", "params": [{ "name": "user", "value": "bob" }] } } },
            { "request": { "method": "POST", "url": "https://api.shop.test/upload", "headers": [],
                "postData": { "mimeType": "multipart/form-data; boundary=x", "params": [{ "name": "f", "fileName": "a.txt" }, { "name": "n", "value": "1" }] } } },
            { "request": { "method": "GET", "url": "data:text/plain,hi", "headers": [] } },
            { "request": { "method": "GET", "url": "chrome-extension://abc/x", "headers": [] } }
        ] } });
        let Ok(Imported::Collection(c)) = import_text(&har.to_string(), "session.har") else { panic!() };
        assert_eq!(c["name"], "session");
        let names: Vec<&str> = c["items"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["api.shop.test", "auth.test"], "a folder per host, images and non-http left out");
        let mut all = vec![];
        requests(&c["items"], &mut all);
        assert_eq!(all.len(), 3);
        let order = &all[0];
        assert_eq!(order["name"], "POST /v1/orders");
        assert_eq!(order["params"][0]["key"], "x");
        let hk: Vec<&str> = order["headers"].as_array().unwrap().iter().map(|h| h["key"].as_str().unwrap()).collect();
        assert_eq!(hk, vec!["Content-Type", "Authorization"]);
        assert_eq!(order["body"]["mode"], "raw");
        assert_eq!(order["body"]["rawLang"], "json");
        let up = &all[1];
        assert_eq!(up["body"]["mode"], "formdata");
        assert_eq!(up["body"]["formdata"][0]["type"], "file");
        assert_eq!(up["body"]["formdata"][0]["fileName"], "a.txt");
        assert_eq!(up["body"]["formdata"][1]["value"], "1");
        assert_eq!(all[2]["body"]["mode"], "urlencoded");
        assert_eq!(all[2]["body"]["urlencoded"][0]["value"], "bob");
        // One host: no folder.
        let one = json!({ "log": { "entries": [{ "request": { "method": "GET", "url": "http://localhost:3000/a", "headers": [] } }] } });
        let Ok(Imported::Collection(c)) = import_text(&one.to_string(), "") else { panic!() };
        assert_eq!(c["items"][0]["type"], "request");
        assert_eq!(c["name"], "HAR import");
        // Nothing to import.
        let none = json!({ "log": { "entries": [{ "_resourceType": "script", "request": { "method": "GET", "url": "https://a.test/x.js" } }] } });
        assert!(import_text(&none.to_string(), "").is_err());
        let long = format!("https://a.test/{}", "é".repeat(200));
        assert!(har_name("GET", &long).chars().count() <= 85);
        assert_eq!(har_name("GET", "https://a.test?next=/x/y"), "GET /");
        assert_eq!(har_name("GET", "https://a.test/p?next=/x"), "GET /p");
        // Multipart with only the text recorded keeps that text.
        let mp = json!({ "log": { "entries": [{ "request": { "method": "POST", "url": "https://a.test/u", "headers": [],
            "postData": { "mimeType": "multipart/form-data; boundary=b", "text": "--b\r\n" } } }] } });
        let Ok(Imported::Collection(c)) = import_text(&mp.to_string(), "") else { panic!() };
        assert_eq!(c["items"][0]["body"]["mode"], "raw");
    }

    #[test]
    fn insomnia_exports_become_collections() {
        let j = json!({ "_type": "export", "__export_format": 4, "resources": [
            { "_id": "wrk_1", "_type": "workspace", "name": "Shop API", "description": "d" },
            { "_id": "env_base", "_type": "environment", "parentId": "wrk_1", "data": { "baseUrl": "https://api.test", "auth": { "token": "t0" } } },
            { "_id": "env_dev", "_type": "environment", "parentId": "env_base", "data": { "baseUrl": "https://dev.test" } },
            { "_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "Users", "metaSortKey": 2 },
            { "_id": "req_2", "_type": "request", "parentId": "fld_1", "name": "Create", "method": "POST", "url": "{{ _.baseUrl }}/users",
              "body": { "mimeType": "application/json", "text": "{\"t\":\"{{_.auth.token}}\"}" },
              "headers": [{ "name": "X-A", "value": "1" }, { "name": "X-Off", "value": "0", "disabled": true }],
              "authentication": { "type": "bearer", "token": "{{ _.auth.token }}" } },
            { "_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Health", "method": "GET", "url": "{{ _.baseUrl }}/health?v=1",
              "parameters": [{ "name": "q", "value": "x" }, { "name": "off", "value": "y", "disabled": true }], "metaSortKey": 1,
              "authentication": { "type": "apikey", "key": "X-Key", "value": "k", "addTo": "queryParams" } },
            { "_id": "req_3", "_type": "request", "parentId": "fld_1", "name": "Form", "method": "POST", "url": "/f",
              "body": { "mimeType": "application/x-www-form-urlencoded", "params": [{ "name": "a", "value": "1" }] }, "authentication": {} },
            { "_id": "req_4", "_type": "request", "parentId": "fld_1", "name": "Gql", "method": "POST", "url": "/g",
              "body": { "mimeType": "application/graphql", "text": "{\"query\":\"{ me { id } }\",\"variables\":{\"a\":1}}" } },
            // A parentId loop must not hang.
            { "_id": "fld_a", "_type": "request_group", "parentId": "fld_b", "name": "A" },
            { "_id": "fld_b", "_type": "request_group", "parentId": "fld_a", "name": "B" },
            { "_id": "ws_9", "_type": "websocket_request", "parentId": "wrk_1", "name": "Live" }
        ] });
        let Ok(Imported::Collection(c)) = import_text(&j.to_string(), "") else { panic!() };
        assert_eq!(c["name"], "Shop API");
        let vars: Vec<(String, String)> = c["variables"].as_array().unwrap().iter().map(|v| (text_of(&v["key"]), text_of(&v["value"]))).collect();
        assert_eq!(vars, vec![("baseUrl".into(), "https://api.test".into()), ("auth.token".into(), "t0".into())]);
        assert_eq!(c["variables"][1]["type"], "secret");
        let items = c["items"].as_array().unwrap();
        assert_eq!(items[0]["name"], "Health", "sorted by metaSortKey");
        assert_eq!(items[0]["url"], "{{baseUrl}}/health?v=1&q=x");
        let pk: Vec<(&str, bool)> = items[0]["params"].as_array().unwrap().iter().map(|p| (p["key"].as_str().unwrap(), p["enabled"] == true)).collect();
        assert_eq!(pk, vec![("v", true), ("q", true), ("off", false)]);
        assert_eq!(items[0]["auth"]["apikey"]["in"], "query");
        // Query rows already in the URL get Relay's `{{name}}` form too.
        let q = insomnia_request(&json!({ "url": "{{ _.base }}/a?t={{ _.tok }}", "parameters": [{ "name": "p", "value": "1" }] }));
        assert_eq!(q["params"][0]["value"], "{{tok}}");
        assert_eq!(q["url"], "{{base}}/a?t={{tok}}&p=1");
        assert_eq!(items[1]["type"], "folder");
        let create = &items[1]["items"][0];
        assert_eq!(create["url"], "{{baseUrl}}/users");
        assert_eq!(create["body"]["raw"], "{\"t\":\"{{auth.token}}\"}");
        assert_eq!(create["auth"]["bearer"]["token"], "{{auth.token}}");
        assert_eq!(create["headers"][1]["enabled"], false);
        assert_eq!(items[1]["items"][1]["body"]["urlencoded"][0]["key"], "a");
        assert_eq!(items[1]["items"][1]["auth"]["type"], "inherit");
        assert_eq!(items[1]["items"][2]["body"]["mode"], "graphql");
        assert_eq!(items[1]["items"][2]["body"]["graphql"]["query"], "{ me { id } }");
        let mut all = vec![];
        requests(&c["items"], &mut all);
        assert_eq!(all.len(), 4);
        assert!(import_text(&json!({ "_type": "export", "resources": [{ "_id": "w", "_type": "workspace", "name": "x" }] }).to_string(), "").is_err());
        assert_eq!(count_requests(&Value::Null), 0);
    }

    #[test]
    fn cookies_follow_domain_path_secure_and_expiry() {
        assert_eq!(mask_cookie("a=1; b={{v}}; c=", false), "a=••••; b={{v}}; c=");
        assert_eq!(mask_cookie("sid=abc; Path=/; Secure", true), "sid=••••; Path=/; Secure");
        let set = |s: &str, url: &str, at: i64| set_cookie(s, url, at);
        // Refused: no name=, a domain the host is not part of.
        assert!(set("justvalue", "https://a.test/", 0).is_none());
        assert!(set("x=1; Domain=evil.test", "https://a.test/", 0).is_none());
        assert!(set("x=1; Domain=a.test", "https://www.a.test/", 0).is_some());
        // Default path is the request's directory.
        let (c, _) = set("x=1", "https://a.test/api/v1/users?q", 0).unwrap();
        assert_eq!(c.unwrap().path, "/api/v1");
        // A past Expires deletes; a future one dates the cookie; Max-Age wins.
        let (c, _) = set("x=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT", "https://a.test/", 1_700_000_000_000).unwrap();
        assert!(c.is_none());
        let (c, _) = set("x=1; Expires=Wed, 21-Oct-2099 07:28:00 GMT", "https://a.test/", 0).unwrap();
        assert!(c.unwrap().expires_at.is_some_and(|e| e > 4_000_000_000_000));
        let (c, _) = set("x=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Max-Age=10", "https://a.test/", 1_700_000_000_000).unwrap();
        assert_eq!(c.unwrap().expires_at, Some(1_700_000_010_000));
        let (c, _) = set("x=1; Max-Age=abc", "https://a.test/", 0).unwrap();
        assert!(c.unwrap().expires_at.is_none(), "a bad Max-Age is ignored");
        assert!(path_match("/api/v1", "/api") && path_match("/api/", "/api/") && path_match("/api", "/api") && !path_match("/apix", "/api") && path_match("/a/b", "/"));
        let h = |at: i64, url: &str, sc: &[&str]| Hist { at, req: json!({ "url": url }), status: "200".into(), ms: 1, resp: Some(json!({ "url": url, "headers": sc.iter().map(|c| json!(["Set-Cookie", c])).collect::<Vec<_>>() })) };
        let hist = vec![
            h(1_000, "https://a.test/login", &["root=1; Path=/", "admin=2; Path=/admin", "short=3; Max-Age=1", "masked=••••; Path=/"]),
            h(2_000, "https://a.test/admin/x", &["deep=4"]),
        ];
        let jar = cookie_jar_at(&hist, 5_000);
        assert!(!jar.iter().any(|c| c.name == "short"), "expired by now");
        assert_eq!(jar_header(&jar, "https://a.test/admin/page"), "admin=2; deep=4; root=1");
        assert_eq!(jar_header(&jar, "https://a.test/other"), "root=1");
        assert!(jar.iter().any(|c| c.name == "masked"), "listed, but its value is not real");
        assert_eq!(cookie_jar_at(&hist, 1_500).iter().filter(|c| c.name == "short").count(), 1);
    }

    #[test]
    fn sse_parser_keeps_split_characters_and_line_ends() {
        let mut p = SseParser::default();
        let text = "event: note\r\ndata: Xin chào\r\n\r\n: keep-alive\ndata\ndata:x\n\ndata: a\rdata: b\r\r";
        let bytes = text.as_bytes();
        let mut got = vec![];
        // Feed one byte at a time: characters and CRLF pairs are split across chunks.
        for b in bytes {
            let (ev, over) = p.feed(std::slice::from_ref(b));
            assert!(!over);
            got.extend(ev);
        }
        assert_eq!(got, vec![("note".to_string(), "Xin chào".to_string()), ("message".into(), "\nx".into()), ("message".into(), "a\nb".into())]);
        let mut q = SseParser::default();
        let (ev, over) = q.feed(&vec![b'a'; SSE_LINE_MAX + 1]);
        assert!(ev.is_empty() && over);
    }

    #[test]
    fn http_files_become_collections() {
        let text = "@base = https://api.test\n@token = abc\n\n### List users\nGET {{base}}/users\n    ?page=2\n    &size=10 HTTP/1.1\nAccept: application/json\n\n### \n# @name create\nPOST {{base}}/users\nContent-Type: application/json\nAuthorization: Bearer {{token}}\n\n{\n  \"name\": \"Lan\"\n}\n\n> {%\n  client.global.set(\"id\", response.body.id);\n%}\n\n###\n// a comment\nPOST {{base}}/login\nContent-Type: application/x-www-form-urlencoded\n\nuser=bob\n&pw=1\n\n###\nhttps://api.test/health\n\n###\n# only a comment, no request\n";
        let Ok(Imported::Collection(c)) = import_text(text, "api.http") else { panic!("{:?}", http_file(text, "api").err()) };
        assert_eq!(c["name"], "api");
        let vars: Vec<(String, String)> = c["variables"].as_array().unwrap().iter().map(|v| (text_of(&v["key"]), text_of(&v["value"]))).collect();
        assert_eq!(vars, vec![("base".into(), "https://api.test".into()), ("token".into(), "abc".into())]);
        let items = c["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0]["name"], "List users");
        assert_eq!(items[0]["url"], "{{base}}/users?page=2&size=10");
        assert_eq!(items[0]["params"][1]["key"], "size");
        assert_eq!(items[0]["headers"][0]["key"], "Accept");
        assert_eq!(items[0]["body"]["mode"], "none");
        let create = &items[1];
        assert_eq!((create["name"].as_str(), create["method"].as_str()), (Some("create"), Some("POST")));
        assert_eq!(create["headers"][1]["value"], "Bearer {{token}}");
        assert_eq!(create["body"]["rawLang"], "json");
        assert_eq!(create["body"]["raw"], "{\n  \"name\": \"Lan\"\n}", "the response handler is left out");
        assert_eq!(items[2]["body"]["mode"], "urlencoded");
        assert_eq!(items[2]["body"]["urlencoded"][1]["key"], "pw");
        assert_eq!((items[3]["method"].as_str(), items[3]["name"].as_str()), (Some("GET"), Some("GET /health")));
        // Without the extension it is still read, when it starts like one.
        assert!(matches!(import_text("GET https://a.test/x\nAccept: */*\n", ""), Ok(Imported::Collection(_))));
        assert!(looks_like_http("// c\n@h = x\nGET {{h}}"));
        assert!(!looks_like_http("hello world") && !looks_like_http("https://a.test"));
        // Not a request: refused with its line.
        let e = http_file("@a = 1\nhello there\n", "x").unwrap_err();
        assert!(e.contains('2'), "{e}");
        assert!(http_file("@a = 1\n### nothing\n", "x").is_err());
        assert_eq!(http_request_line("DELETE /a HTTP/2", false), Some(("DELETE".into(), "/a".into())));
        assert_eq!(http_request_line("get /a", false), None);
    }

    #[test]
    fn openapi_security_per_operation() {
        let spec = json!({ "openapi": "3.0.0", "info": { "title": "S" },
            "components": { "securitySchemes": { "mtls": { "type": "mutualTLS" }, "key": { "type": "apiKey", "in": "header", "name": "X-Key" }, "jwt": { "type": "http", "scheme": "bearer" } } },
            "security": [{ "jwt": [] }],
            "paths": { "/a": { "get": { "summary": "Private" }, "post": { "summary": "Public", "security": [] }, "put": { "summary": "Keyed", "security": [{ "mtls": [] }, { "key": [] }] }, "patch": { "summary": "Same", "security": [{ "jwt": [] }] } } } });
        let c = openapi(&spec);
        assert_eq!(c["auth"]["type"], "bearer");
        let by = |n: &str| c["items"].as_array().unwrap().iter().find(|r| r["name"] == n).unwrap()["auth"]["type"].clone();
        assert_eq!(by("Private"), "inherit");
        assert_eq!(by("Public"), "none");
        assert_eq!(by("Keyed"), "apikey");
        assert_eq!(by("Same"), "inherit");
        let keys: Vec<String> = c["variables"].as_array().unwrap().iter().map(|v| text_of(&v["key"])).collect();
        assert_eq!(keys, ["baseUrl", "token", "apiKey"]);
        // `security: []` at the top: no auth on the collection.
        let open = json!({ "openapi": "3.0.0", "info": {}, "security": [], "components": { "securitySchemes": { "jwt": { "type": "http", "scheme": "bearer" } } }, "paths": { "/x": { "get": {} } } });
        let c = openapi(&open);
        assert_eq!(c["auth"]["type"], "none");
        assert_eq!(c["variables"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn wide_schemas_stay_small() {
        // 30 schemas of 30 properties, each property another schema: 30^6 values uncapped.
        let mut schemas = Map::new();
        for i in 0..30 {
            let props: Map<String, Value> = (0..30).map(|k| (format!("p{k}"), json!({ "$ref": format!("#/components/schemas/S{}", (i + k) % 30) }))).collect();
            schemas.insert(format!("S{i}"), json!({ "type": "object", "properties": props }));
        }
        let spec = json!({ "components": { "schemas": schemas } });
        let t0 = std::time::Instant::now();
        let ex = example(&spec, &json!({ "$ref": "#/components/schemas/S0" }), 0);
        assert!(weight(&ex, usize::MAX) <= EXAMPLE_NODES * 31, "{}", weight(&ex, usize::MAX));
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn export_names_avoid_windows_devices_and_long_paths() {
        assert_eq!(export_file_name("con"), "_con.postman_collection.json");
        assert_eq!(export_file_name("COM3"), "_COM3.postman_collection.json");
        assert_eq!(export_file_name("nul.v2"), "_nul.v2.postman_collection.json");
        assert_eq!(export_file_name("console"), "console.postman_collection.json");
        assert!(export_file_name(&"đ".repeat(500)).chars().count() <= 120 + 25);
    }

    #[test]
    fn many_query_params_and_huge_times() {
        let old: Vec<Value> = (0..1500).map(|i| kv(&format!("k{i}"), "1", "d", true)).collect();
        let url = format!("http://h/?{}", (0..1500).map(|i| format!("k{i}=2")).collect::<Vec<_>>().join("&"));
        let got = merge_query_params(&old, &url);
        assert_eq!(got.len(), 1500);
        assert_eq!((got[7]["key"].as_str(), got[7]["value"].as_str(), got[7]["description"].as_str()), (Some("k7"), Some("2"), Some("d")));
        assert_eq!(time_stats(&[u64::MAX, u64::MAX]).unwrap().max, u64::MAX);
        assert!(json_query(&json!([1]), "$[0").is_err());
    }

    #[test]
    fn html_head_without_its_end_tag_keeps_the_page() {
        assert_eq!(html_to_text("<html><head><title>T</title><meta charset=utf-8><body><p>Hi</p>"), "T\n\nHi");
        assert_eq!(html_to_text("<head><title>T</title><style>p{}</style><p>Hi"), "T\n\nHi");
    }

    #[test]
    fn jsonpath_slices_and_unions() {
        let v = json!({ "a": [0, 1, 2, 3, 4, 5], "o": { "x": 1, "y": 2, "z": 3 } });
        let q = |p: &str| json_query(&v, p).unwrap();
        let nums = |xs: &[i64]| xs.iter().map(|x| json!(x)).collect::<Vec<_>>();
        assert_eq!(q("$.a[1:3]"), nums(&[1, 2]));
        assert_eq!(q("a[:2]"), nums(&[0, 1]));
        assert_eq!(q("$.a[-2:]"), nums(&[4, 5]));
        assert_eq!(q("$.a[::2]"), nums(&[0, 2, 4]));
        assert_eq!(q("$.a[::-1]"), nums(&[5, 4, 3, 2, 1, 0]));
        assert_eq!(q("$.a[4:1:-1]"), nums(&[4, 3, 2]));
        assert_eq!(q("$.a[5:-10:-2]"), nums(&[5, 3, 1]));
        assert_eq!(q("$.a[0:100]").len(), 6);
        assert!(q("$.a[::0]").is_empty());
        assert!(q("$.o[0:1]").is_empty(), "a slice of an object picks nothing");
        assert_eq!(q("$.a[0, -1]"), nums(&[0, 5]));
        assert_eq!(q("$.o['z','x']"), nums(&[3, 1]));
        assert_eq!(q("$.o['x', 'nope']"), nums(&[1]));
        assert_eq!(q("$['o'].y"), nums(&[2]));
        for bad in ["$.a[1:2:3:4]", "$.a[x:1]", "$.a[0,]", "$.a[?(@>1)]", "$.a[]"] {
            assert!(json_query(&v, bad).is_err(), "{bad}");
        }
        assert_eq!(json_query_capped(&v, "$.a[::-1]", 2, usize::MAX).unwrap(), (nums(&[5, 4]), true));
        assert_eq!(slice_indices(3, Some(i64::MIN), Some(i64::MAX), i64::MAX, 10), [0]);
        assert_eq!(slice_indices(3, None, None, i64::MIN, 10), [2]);
        assert!(slice_indices(0, None, None, -1, 10).is_empty());
        // One value from a slice is not at the filter's path.
        assert_eq!(body_view("k".into(), &v.to_string(), "", "$.a[1:2]").base, None);
        // The tree's "more" row names the slice that shows the rest.
        let big = Value::Array((0..1005).map(|i| json!(i)).collect());
        let mut rows = vec![];
        tree_rows(&big, "$", 0, &HashSet::new(), &mut rows);
        assert_eq!(rows[1000].key, "… còn 5 mục nữa: lọc $[1000:] để xem");
        assert_eq!(json_query(&big, "$[1000:]").unwrap().len(), 5);
    }

    #[test]
    fn swagger2_defaults_and_form_examples() {
        let spec = json!({ "swagger": "2.0", "host": "h.test", "info": { "title": "S2" }, "consumes": ["application/x-www-form-urlencoded"],
            "paths": { "/list": {
                "get": { "summary": "List", "parameters": [
                    { "name": "limit", "in": "query", "type": "integer", "default": 20 },
                    { "name": "sort", "in": "query", "type": "string", "enum": ["asc", "desc"] },
                    { "name": "q", "in": "query", "type": "string" },
                    { "name": "ids", "in": "query", "type": "array", "items": { "type": "integer" }, "x-example": [1, 2] } ] },
                "post": { "summary": "Add", "parameters": [{ "name": "name", "in": "formData", "type": "string", "default": "Lan" }] } } } });
        let c = openapi(&spec);
        let vals: Vec<(String, String)> = c["items"][0]["params"].as_array().unwrap().iter().map(|p| (text_of(&p["key"]), text_of(&p["value"]))).collect();
        assert_eq!(vals, vec![("limit".into(), "20".into()), ("sort".into(), "asc".into()), ("q".into(), String::new()), ("ids".into(), "1,2".into())]);
        assert_eq!(c["items"][1]["body"]["mode"], "urlencoded");
        assert_eq!(c["items"][1]["body"]["urlencoded"][0]["value"], "Lan");
        let o3 = json!({ "openapi": "3.0.0", "info": {}, "paths": { "/f": { "post": { "requestBody": { "content": { "application/x-www-form-urlencoded": { "schema": {
            "type": "object", "properties": { "grant_type": { "type": "string", "enum": ["password"] }, "user": { "type": "string" } } } } } } } } } });
        let c = openapi(&o3);
        let rows: Vec<(String, String)> = c["items"][0]["body"]["urlencoded"].as_array().unwrap().iter().map(|p| (text_of(&p["key"]), text_of(&p["value"]))).collect();
        assert_eq!(rows, vec![("grant_type".into(), "password".into()), ("user".into(), String::new())]);
    }

    #[test]
    fn sse_stream_may_start_with_a_bom() {
        let mut p = SseParser::default();
        let (ev, _) = p.feed("\u{feff}data: x\n\n".as_bytes());
        assert_eq!(ev, vec![("message".to_string(), "x".to_string())]);
    }

    #[test]
    fn hoppscotch_exports_become_collections() {
        let j = json!([{ "v": 2, "name": "Shop",
            "folders": [{ "v": 2, "name": "Users", "folders": [], "auth": { "authType": "inherit", "authActive": true }, "requests": [
                { "v": "1", "name": "Create", "method": "POST", "endpoint": "<<base>>/users", "params": [],
                  "headers": [{ "key": "X-A", "value": "<<tok>>", "active": true }, { "key": "X-Off", "value": "0", "active": false }],
                  "auth": { "authType": "bearer", "authActive": true, "token": "<<tok>>" },
                  "body": { "contentType": "application/json", "body": "{\"n\":\"<<name>>\"}" } }] }],
            "requests": [
                { "name": "List", "method": "GET", "endpoint": "{{base}}/items?a=1", "params": [{ "key": "page", "value": "2", "active": true }, { "key": "off", "value": "x", "active": false }],
                  "headers": [], "auth": { "authType": "api-key", "authActive": true, "key": "X-Key", "value": "k", "addTo": "QUERY_PARAMS" }, "body": { "contentType": null, "body": null } },
                { "name": "Login", "method": "POST", "endpoint": "{{base}}/login", "params": [], "headers": [], "auth": { "authType": "basic", "authActive": false },
                  "body": { "contentType": "application/x-www-form-urlencoded", "body": "user: bob\n#pw: 1\n\n" } },
                { "name": "Up", "method": "PUT", "endpoint": "{{base}}/up", "params": [], "headers": [], "auth": { "authType": "none", "authActive": true },
                  "body": { "contentType": "multipart/form-data", "body": [{ "key": "f", "value": [], "active": true, "isFile": true }, { "key": "n", "value": "1", "active": true, "isFile": false }] } } ],
            "auth": { "authType": "bearer", "authActive": true, "token": "<<tok>>" },
            "variables": [{ "key": "base", "initialValue": "https://api.test", "currentValue": "", "secret": false }, { "key": "tok", "initialValue": "t", "currentValue": "t2", "secret": true }] }]);
        let Ok(Imported::Collection(c)) = import_text(&j.to_string(), "hopp.json") else { panic!() };
        assert_eq!(c["name"], "Shop");
        assert_eq!(c["auth"]["bearer"]["token"], "{{tok}}");
        let vars: Vec<(String, String)> = c["variables"].as_array().unwrap().iter().map(|v| (text_of(&v["key"]), text_of(&v["value"]))).collect();
        assert_eq!(vars, vec![("base".into(), "https://api.test".into()), ("tok".into(), "t2".into())]);
        assert_eq!(c["variables"][1]["type"], "secret");
        let items = c["items"].as_array().unwrap();
        assert_eq!((items[0]["type"].as_str(), items[0]["name"].as_str(), items[0]["auth"]["type"].as_str()), (Some("folder"), Some("Users"), Some("inherit")));
        let create = &items[0]["items"][0];
        assert_eq!(create["url"], "{{base}}/users");
        assert_eq!(create["headers"][0]["value"], "{{tok}}");
        assert_eq!(create["headers"][1]["enabled"], false);
        assert_eq!((create["body"]["raw"].as_str(), create["body"]["rawLang"].as_str()), (Some("{\"n\":\"{{name}}\"}"), Some("json")));
        assert_eq!(create["auth"]["bearer"]["token"], "{{tok}}");
        let list = &items[1];
        assert_eq!(list["url"], "{{base}}/items?a=1&page=2");
        let pk: Vec<(&str, bool)> = list["params"].as_array().unwrap().iter().map(|p| (p["key"].as_str().unwrap(), p["enabled"] == true)).collect();
        assert_eq!(pk, vec![("a", true), ("page", true), ("off", false)]);
        assert_eq!(list["body"]["mode"], "none");
        assert_eq!(list["auth"]["apikey"]["in"], "query");
        let login = &items[2];
        assert_eq!(login["auth"]["type"], "none");
        let form: Vec<(&str, &str, bool)> = login["body"]["urlencoded"].as_array().unwrap().iter().map(|p| (p["key"].as_str().unwrap(), p["value"].as_str().unwrap(), p["enabled"] == true)).collect();
        assert_eq!(form, vec![("user", "bob", true), ("pw", "1", false)]);
        let up = &items[3];
        assert_eq!((up["body"]["formdata"][0]["type"].as_str(), up["body"]["formdata"][0]["value"].as_str()), (Some("file"), Some("")));
        assert_eq!(up["body"]["formdata"][1]["value"], "1");
        // Several collections: a folder each.
        let two = json!([{ "name": "A", "folders": [], "requests": [{ "endpoint": "http://a.test/x" }] }, { "name": "B", "folders": [], "requests": [] }]);
        let Ok(Imported::Collection(c)) = import_text(&two.to_string(), "") else { panic!() };
        assert_eq!(c["name"], "Hoppscotch import");
        assert_eq!(c["items"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!((c["items"][0]["items"][0]["method"].as_str(), c["items"][0]["items"][0]["name"].as_str()), (Some("GET"), Some("GET /x")));
        assert!(import_text(&json!({ "name": "E", "folders": [], "requests": [] }).to_string(), "").is_err());
    }

    #[test]
    fn closing_while_connecting_stops_at_once() {
        // A local server that accepts and never answers the WebSocket handshake.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let hold = std::thread::spawn(move || {
            let s = l.accept();
            std::thread::sleep(std::time::Duration::from_secs(2));
            drop(s);
        });
        let ctx = egui::Context::default();
        let mut live = Live::connect(&ctx, &format!("ws://127.0.0.1:{port}"), vec![], "");
        std::thread::sleep(std::time::Duration::from_millis(300));
        live.poll();
        assert!(live.state == LiveState::Connecting);
        live.close();
        assert!(live.state == LiveState::Closed);
        // Nothing the stopped task sent afterwards reopens it.
        std::thread::sleep(std::time::Duration::from_millis(300));
        live.poll();
        assert!(live.state == LiveState::Closed);
        assert_eq!(live.log.iter().filter(|m| m.kind == 0 && m.text == "Đã ngắt kết nối").count(), 1);
        live.close();
        assert_eq!(live.log.iter().filter(|m| m.text == "Đã ngắt kết nối").count(), 1, "a second close adds nothing");
        let _ = hold.join();
    }
}

#[cfg(test)]
mod pass11_tests {
    use super::*;

    #[test]
    fn import_stems_ignore_case() {
        assert_eq!(import_stem("Shop.JSON"), "Shop");
        assert_eq!(import_stem("a.postman_collection.json"), "a");
        assert_eq!(import_stem("Api.Yml"), "Api");
        assert_eq!(import_stem("naïve.json"), "naïve");
        assert_eq!(import_stem(".json"), "");
        assert_eq!(import_stem("x.txt"), "x.txt");
    }

    #[test]
    fn http_files_take_lower_case_methods() {
        let Ok(Imported::Collection(c)) = import_text("post https://a.example/x\nContent-Type: application/json\n\n{\"a\":1}\n", "t.http") else { panic!("not read") };
        assert_eq!((c["items"][0]["method"].as_str(), c["items"][0]["url"].as_str()), (Some("POST"), Some("https://a.example/x")));
        assert_eq!(c["items"][0]["body"]["raw"], "{\"a\":1}");
        // A word that is a method, not followed by a URL, is not a request line.
        assert!(http_request_line("delete this", false).is_none());
        assert!(http_request_line("get {{host}}/a", false).is_some());
    }

    #[test]
    fn file_bodies_survive_postman_export_and_import() {
        let mut col = collection("Files");
        let mut bin = request("Upload", "PUT", "https://h/u");
        bin["body"]["mode"] = json!("binary");
        bin["body"]["file"] = json!("C:/data/a.bin");
        let mut form = request("Form", "POST", "https://h/f");
        form["body"]["mode"] = json!("formdata");
        form["body"]["formdata"] = json!([{ "key": "f", "type": "file", "src": "C:/data/b.png", "value": "", "enabled": true }]);
        col["items"] = json!([bin, form]);
        let (pm, _) = export_postman(&col);
        assert_eq!(pm["item"][0]["request"]["body"], json!({ "mode": "file", "file": { "src": "C:/data/a.bin" } }));
        assert_eq!(pm["item"][1]["request"]["body"]["formdata"][0]["src"], "C:/data/b.png");
        let Ok(Imported::Collection(back)) = import_text(&pm.to_string(), "") else { panic!("does not read back") };
        assert_eq!((back["items"][0]["body"]["mode"].as_str(), back["items"][0]["body"]["file"].as_str()), (Some("binary"), Some("C:/data/a.bin")));
        assert_eq!(back["items"][1]["body"]["formdata"][0]["src"], "C:/data/b.png");
    }

    #[test]
    fn insomnia_v5_yaml_becomes_a_collection() {
        let y = r#"type: collection.insomnia.rest/5.0
name: Shop API
meta:
  id: wrk_1
  description: The shop
collection:
  - name: Users
    meta:
      id: fld_1
    authentication:
      type: bearer
      token: "{{ _.token }}"
    children:
      - url: "{{ _.base }}/users/:id"
        name: Get user
        meta:
          id: req_1
          description: One user
        method: GET
        headers:
          - name: Accept
            value: application/json
        pathParameters:
          - name: id
            value: "7"
      - url: wss://h/feed
        name: Feed
        meta:
          id: ws-req_1
  - url: https://h/upload
    name: Upload
    meta:
      id: req_2
    method: post
    body:
      mimeType: application/octet-stream
      fileName: C:/data/a.bin
environments:
  name: Base Environment
  meta:
    id: env_1
  data:
    base: https://api.example.com
    token: abc
"#;
        let Ok(Imported::Collection(c)) = import_text(y, "shop.yaml") else { panic!("{:?}", yaml(y)) };
        assert_eq!(c["name"], "Shop API");
        assert_eq!(c["description"], "The shop");
        assert_eq!(c["variables"][0], json!({ "key": "base", "value": "https://api.example.com", "description": "", "enabled": true }));
        assert_eq!(c["variables"][1]["type"], "secret");
        let users = &c["items"][0];
        assert_eq!((users["type"].as_str(), users["auth"]["bearer"]["token"].as_str()), (Some("folder"), Some("{{token}}")));
        assert_eq!(users["items"].as_array().unwrap().len(), 1, "the WebSocket request is left out");
        let g = &users["items"][0];
        assert_eq!((g["url"].as_str(), g["description"].as_str()), (Some("{{base}}/users/:id"), Some("One user")));
        assert_eq!(g["headers"][0]["key"], "Accept");
        assert_eq!(g["pathVars"][0]["value"], "7");
        let up = &c["items"][1];
        assert_eq!((up["method"].as_str(), up["body"]["mode"].as_str(), up["body"]["file"].as_str()), (Some("POST"), Some("binary"), Some("C:/data/a.bin")));
    }

    #[test]
    fn yaml_quotes_open_only_at_a_token_start() {
        let v = yaml("a: don't # note\nb: [it's, 'x''y', \"q\\\"r\"]\nc: 1\n'it''s': 2\n").unwrap();
        assert_eq!(v, json!({ "a": "don't", "b": ["it's", "x'y", "q\"r"], "c": 1, "it's": 2 }));
        assert_eq!(strip_comment("k: 'a # b' # c"), "k: 'a # b'");
        assert_eq!(strip_comment("k: \"a\\\" # b\" # c"), "k: \"a\\\" # b\"");
    }
}

#[cfg(test)]
mod pass14_tests {
    use super::*;

    fn read(text: &str, name: &str) -> Value {
        match import_text(text, name) {
            Ok(Imported::Collection(c)) => c,
            Ok(_) => panic!("not a collection"),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn yaml_long_scalars_anchors_and_errors() {
        let v = yaml("a: \"one\n  two: 2\n\n  - three\\\n  four\"\nb: 'x\n  it''s # y'\nc: plain\n  goes on\n\n  here\nd: 1\n").unwrap();
        assert_eq!(v, json!({ "a": "one two: 2\n- threefour", "b": "x it's # y", "c": "plain goes on\nhere", "d": 1 }));
        let v = yaml("base: &b\n  x: 1\n  y: 2\nuse: *b\nmore:\n  <<: *b\n  y: 3\nlist:\n  - &i one\n  - *i\nflow: [*i, {k: *b}]\nnone: *zz\n").unwrap();
        assert_eq!(v["use"], json!({ "x": 1, "y": 2 }));
        assert_eq!(v["more"], json!({ "x": 1, "y": 3 }));
        assert_eq!(v["list"], json!(["one", "one"]));
        assert_eq!(v["flow"], json!(["one", { "k": { "x": 1, "y": 2 } }]));
        assert_eq!(v["none"], Value::Null);
        // Nested aliases that would grow to billions of values.
        let mut bomb = "a0: &a0 [1, 1, 1, 1, 1, 1, 1, 1, 1, 1]\n".to_string();
        for i in 1..12 {
            bomb.push_str(&format!("a{i}: &a{i} [{}]\n", vec![format!("*a{}", i - 1); 10].join(", ")));
        }
        assert!(yaml(&bomb).is_err());
        // What cannot be placed is an error with its line, not a document cut short.
        assert!(yaml("a:\n    b: 1\n  c: 2\nd: 3\n").unwrap_err().contains('3'));
        assert!(yaml("a: \"open\nb: 1\n").unwrap_err().contains('1'));
        assert!(matches!(import_text("openapi: 3.0.0\ninfo:\n    title: x\n  bad: 1\n", "x.yaml"), Err(e) if e.contains('4')));
        assert_eq!(yaml("a: 1\n---\nb: 2\n").unwrap(), json!({ "a": 1 }));
        assert_eq!(yaml("a: >\n  x\n  y\n\n  z\n").unwrap(), json!({ "a": "x y\nz\n" }));
        assert_eq!(yaml("a: \"\\x41\\'\"\n").unwrap(), json!({ "a": "A'" }));
    }

    #[test]
    fn http_file_scripts_files_and_encoded_forms() {
        let c = read("< {%\n  request.variables.set('a', 1)\n%}\nPOST https://a.test/up\n\n< ./data.json\n\n###\nPOST https://a.test/f\nContent-Type: application/x-www-form-urlencoded\n\nq=a%20b+c&t={{tok}}\n\n###\nWEBSOCKET ws://a.test/x\n\n###\nPOST https://a.test/x\n\n<a>1</a>\n", "j.http");
        let items = c["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!((items[0]["body"]["mode"].as_str(), items[0]["body"]["file"].as_str()), (Some("binary"), Some("./data.json")));
        assert_eq!(items[1]["body"]["urlencoded"][0]["value"], "a b c");
        assert_eq!(items[1]["body"]["urlencoded"][1]["value"], "{{tok}}");
        assert_eq!(items[2]["body"]["raw"], "<a>1</a>");
        assert_eq!(form_text("100%&%zz%C3%A9%ff"), "100%&%zz%C3%A9%ff", "not UTF-8 once decoded: kept");
        assert_eq!(form_text("100% %c3%a9"), "100% é");
        let har = json!({ "log": { "entries": [{ "request": { "method": "POST", "url": "https://a.test/l", "headers": [],
            "postData": { "mimeType": "application/x-www-form-urlencoded", "text": "mail=a%40b.test", "params": [{ "name": "mail", "value": "a%40b.test" }] } } }] } });
        assert_eq!(read(&har.to_string(), "")["items"][0]["body"]["urlencoded"][0]["value"], "a@b.test");
    }

    #[test]
    fn openapi_bodies_match_the_spec() {
        let spec = json!({ "openapi": "3.0.0", "info": {}, "components": { "schemas": { "Status": { "type": "string", "enum": ["new"] }, "Base": { "type": "object", "properties": { "name": { "type": "string" } } } } },
            "paths": { "/a": {
                "patch": { "requestBody": { "content": { "application/merge-patch+json": { "schema": {
                    "allOf": [{ "$ref": "#/components/schemas/Base" }],
                    "properties": { "id": { "type": "integer", "readOnly": true }, "status": { "allOf": [{ "$ref": "#/components/schemas/Status" }] } } } } } } },
                "put": { "requestBody": { "content": { "image/png": { "schema": { "type": "string", "format": "binary" } } } } },
                "post": { "requestBody": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Base" } } } } } } } });
        let c = openapi(&spec);
        let by = |m: &str| c["items"].as_array().unwrap().iter().find(|r| r["method"] == m).unwrap().clone();
        let patch = by("PATCH");
        assert_eq!(serde_json::from_str::<Value>(patch["body"]["raw"].as_str().unwrap()).unwrap(), json!({ "name": "string", "status": "new" }));
        assert_eq!((patch["headers"][0]["key"].as_str(), patch["headers"][0]["value"].as_str()), (Some("Content-Type"), Some("application/merge-patch+json")));
        assert_eq!((by("PUT")["body"]["mode"].as_str(), by("PUT")["headers"][0]["value"].as_str()), (Some("binary"), Some("image/png")));
        assert_eq!(by("POST")["headers"], json!([]));
        // Swagger 2: `consumes` on the operation, and multipart is not urlencoded.
        let form = json!([{ "name": "a", "in": "formData", "type": "string" }]);
        let s2 = json!({ "swagger": "2.0", "info": {}, "consumes": ["multipart/form-data"], "paths": { "/f": { "post": { "parameters": form }, "put": { "consumes": ["application/x-www-form-urlencoded"], "parameters": form } } } });
        let c = openapi(&s2);
        assert_eq!((c["items"][0]["body"]["mode"].as_str(), c["items"][1]["body"]["mode"].as_str()), (Some("formdata"), Some("urlencoded")));
    }

    #[test]
    fn xml_bodies_hide_their_passwords() {
        let soap = "<?xml version=\"1.0\"?>\n<s:Envelope xmlns:auth=\"http://a\"><wsse:UsernameToken><wsse:Username>u</wsse:Username>\n  <wsse:Password Type=\"t#Text\"> S3cret é </wsse:Password></wsse:UsernameToken><n>5 &lt; 6</n></s:Envelope>";
        assert_eq!(mask_body_text(soap), soap.replace("S3cret é", MASK));
        let m = |s: &str| mask_body_text(s);
        // Attributes, name/value pairs, lists, CDATA, comments.
        assert_eq!(m("<a token='T' id=\"1\" api_key=K />"), format!("<a token='{MASK}' id=\"1\" api_key={MASK} />"));
        assert_eq!(m("<add key=\"password\" value=\"p\"/><add key=\"n\" value=\"v\"/>"), format!("<add key=\"password\" value=\"{MASK}\"/><add key=\"n\" value=\"v\"/>"));
        assert_eq!(m("<tokens><string>a</string><string>b</string><id>1</id></tokens>"), format!("<tokens><string>{MASK}</string><string>{MASK}</string><id>1</id></tokens>"));
        assert_eq!(m("<p><![CDATA[<pw>x</pw>]]></p><pw><![CDATA[x<y]]></pw><!-- <pw>z</pw> -->"), format!("<p><![CDATA[<pw>{MASK}</pw>]]></p><pw><![CDATA[{MASK}]]></pw><!-- <pw>{MASK}</pw> -->"));
        // A variable stays, a tag left open ends with the one around it, a cut text is read to its end.
        assert_eq!(m("<pw>{{pw}}</pw>"), "<pw>{{pw}}</pw>");
        assert_eq!(m("<div><token><br></div>free"), "<div><token><br></div>free");
        assert_eq!(m("<pw>cut"), format!("<pw>{MASK}"));
        for s in ["<", "</", "<a", "<a b", "<a b=", "<a b='", "<!--", "<![CDATA[", "<é>ü</é>", "<a/", "a<b"] {
            assert_eq!(m(s), s);
        }
    }

    #[test]
    fn postman_form_descriptions_and_several_files() {
        let j = json!({ "info": { "name": "F", "schema": "v2.1.0" }, "item": [{ "name": "u", "request": { "method": "POST", "url": "http://h/u", "body": { "mode": "formdata", "formdata": [
            { "key": "f", "type": "file", "src": ["C:/a.png", "C:/b.png"], "description": "Pictures" }, { "key": "n", "value": "1", "type": "text" }] } } }] });
        let c = read(&j.to_string(), "");
        let rows = &c["items"][0]["body"]["formdata"];
        assert_eq!((rows[0]["src"].as_str(), rows[1]["src"].as_str(), rows[2]["value"].as_str()), (Some("C:/a.png"), Some("C:/b.png"), Some("1")));
        let (pm, _) = export_postman(&c);
        assert_eq!(pm["item"][0]["request"]["body"]["formdata"][1]["description"], "Pictures");
    }

    #[test]
    fn history_masks_named_headers_and_cut_bodies() {
        let req = json!({ "url": "http://h", "auth": { "type": "apikey", "apikey": { "key": "X-Shop", "value": "S1" } }, "headers": [{ "key": "PRIVATE-TOKEN", "value": "S2" }, { "key": "Idempotency-Key", "value": "keep" }] });
        let resp = json!({ "reqHeaders": [["x-shop", "S1"]], "headers": [["WWW-Authenticate", "Bearer realm=x"]], "body": "{\"size\":\"5\\\"\",\"token\":\"S3\",\"cut\":\"ab" });
        let (r, s) = redact_entry(&req, Some(&resp));
        let text = format!("{r} {s}");
        for secret in ["S1", "S2", "S3"] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert_eq!(r["headers"][1]["value"], "keep");
        assert_eq!(s["headers"][0][1], "Bearer realm=x");
    }

    #[test]
    fn tabs_and_history_mask_token_headers_and_messages() {
        let names = ["PRIVATE-TOKEN", "X-Amz-Security-Token", "X-Secret-Key", "Authorization", "X-Session-Id"];
        let rows: Vec<Value> = names.iter().map(|n| json!({ "key": n, "value": "LEAK" })).collect();
        let pairs: Vec<Value> = names.iter().map(|n| json!([n, "LEAK"])).collect();
        let req = json!({ "url": "wss://h", "headers": rows, "message": "{\"type\":\"auth\",\"token\":\"LEAK\"}" });
        let (r, s) = redact_entry(&req, Some(&json!({ "headers": pairs, "reqHeaders": pairs })));
        assert!(!format!("{r} {s}").contains("LEAK"), "{r} {s}");
        assert!(r["message"].as_str().unwrap().contains("auth"));
        // Plain messages stay; a request without one does not gain the field.
        assert_eq!(redact_entry(&json!({ "message": "hello" }), None).0["message"], "hello");
        assert!(redact_entry(&json!({ "url": "http://h" }), None).0.get("message").is_none());
        assert_eq!(redact_entry(&json!({ "headers": [{ "key": "X-T", "value": "a" }, { "key": "Api-Token", "value": "{{tok}}" }] }), None).0["headers"][1]["value"], "{{tok}}");
    }

    #[test]
    fn beautify_never_joins_values() {
        assert_eq!(pretty_json("{\"a\": 1 // note\n, \"b\": 2}", false), None);
        assert_eq!(pretty_json("{\"a\": \"x\" \"b\": 2}", false), None);
        assert_eq!(pretty_json("hello world", false), None);
        assert_eq!(pretty_json("{\"a\":1}\n{\"a\":2}\n", false).unwrap(), "{\n  \"a\": 1\n}\n{\n  \"a\": 2\n}");
        assert_eq!(pretty_json("[{{a}}{{b}}, {} , [ ] ]", false).unwrap(), "[\n  {{a}}{{b}},\n  {},\n  []\n]");
        assert_eq!(pretty_xml("<a><b><![CDATA[x<y]]></b></a>").unwrap(), "<a>\n  <b><![CDATA[x<y]]></b>\n</a>");
    }

    #[test]
    fn filters_look_past_the_first_items() {
        let items: Vec<Value> = (0..5000).map(|i| if i == 4000 { json!({ "id": i, "error": "late" }) } else { json!({ "id": i }) }).collect();
        let root = json!({ "items": items });
        assert_eq!(json_query_capped(&root, "$.items[*].error", QUERY_MAX, QUERY_NODES).unwrap(), (vec![json!("late")], false));
        assert_eq!(json_query_capped(&root, "$..*.error", QUERY_MAX, QUERY_NODES).unwrap().0, [json!("late")]);
    }

    #[test]
    fn html_is_indented_for_reading() {
        let h = pretty_html("<!DOCTYPE html><html><head><meta charset=utf-8><script>if(a<b){\n x()}</script></head><body><h1>Demo</h1><p>Hi  <b>you</b> there</p><ul><li>One<li>Two</ul></body></html>", 10_000);
        assert_eq!(h, "<!DOCTYPE html>\n<html>\n  <head>\n    <meta charset=utf-8>\n    <script>if(a<b){\n x()}</script>\n  </head>\n  <body>\n    <h1>Demo</h1>\n    <p>Hi <b>you</b> there</p>\n    <ul>\n      <li>One\n      <li>Two\n    </ul>\n  </body>\n</html>");
        for odd in ["", "<", "</p></p>", "a < b é", "<é>", "<div", "<!-- open", "<p>é<"] {
            pretty_html(odd, 100);
        }
        assert!(matches!(import_text("openapi: 3.0.0\ninfo:\n  title: x\n", "x.yaml"), Err(e) if e.contains("OpenAPI")));
        let (c, _) = set_cookie("a=1; Max-Age=86400", "https://a.test/", 1_700_000_000_000).unwrap();
        assert!(c.unwrap().expires.contains("/11/2023 "));
    }

    #[test]
    fn html_scripts_do_not_swallow_the_page() {
        assert_eq!(html_to_text("<p>A</p><script>for(i=0;i<n;i++)x()</SCRIPT><p>B</p>"), "A\n\nB");
        assert_eq!(html_to_text("<p>A</p><script>open"), "A");
        // Many '<' and no '>': read once, not once per '<'.
        let t0 = std::time::Instant::now();
        assert_eq!(html_to_text(&"<a".repeat(200_000)).len(), 400_000);
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
    }
}

#[cfg(test)]
mod pass14_fix_tests {
    use super::*;

    fn openapi_of(paths: Value, more: Value) -> Value {
        let mut spec = json!({ "openapi": "3.0.0", "info": {}, "paths": paths });
        for (k, v) in more.as_object().unwrap() {
            spec[k] = v.clone();
        }
        openapi(&spec)
    }

    #[test]
    fn params_typed_with_url_characters_stay_whole() {
        let mut url = "http://h/p?color=#top".to_string();
        let mut rows = vec![kv("color", "", "d", true)];
        for typed in ["#", "#f", "#ff", "#ff0"] {
            rows[0]["value"] = json!(typed);
            url = url_with_params(&url, &rows);
        }
        assert_eq!(url, "http://h/p?color=%23ff0#top");
        let rows = vec![kv("q", "a&b", "", true), kv("x=y", "{{v#1}}&=", "", true)];
        let url = url_with_params("http://h", &rows);
        assert_eq!(url, "http://h?q=a%26b&x%3Dy={{v#1}}%26=");
        // An edit elsewhere in the URL keeps what was typed in the table.
        let rows = vec![kv("q", "a&b", "D", true), kv("k&", "1", "", true)];
        let got = merge_query_params(&rows, "http://h/new?q=a%26b&k%26=2");
        assert_eq!((got[0]["value"].as_str(), got[0]["description"].as_str()), (Some("a&b"), Some("D")));
        assert_eq!((got[1]["key"].as_str(), got[1]["value"].as_str()), (Some("k&"), Some("2")));
    }

    #[test]
    fn graphql_queries_lose_their_secrets() {
        assert_eq!(mask_graphql(r#"mutation { login(email:"a@b.c", password:"hunter2") { token } }"#), r#"mutation { login(email:"a@b.c", password:"••••") { token } }"#);
        assert_eq!(mask_graphql("{ a(token: \"\"\"x \\\"\"\" y\"\"\", n: 1) }"), "{ a(token: \"\"\"••••\"\"\", n: 1) }");
        assert_eq!(mask_graphql("query($password: String! = \"x\", $n: Int = 5) { a(tokens: [\"b\", \"c\"], pw: 123, id: \"é\") }"), "query($password: String! = \"••••\", $n: Int = 5) { a(tokens: [\"••••\", \"••••\"], pw: \"••••\", id: \"é\") }");
        assert_eq!(mask_graphql("{ a(password: \"{{pw}}\", secret: $s) { token } }"), "{ a(password: \"{{pw}}\", secret: $s) { token } }");
        assert_eq!(mask_graphql("# say \"\"\" and \"\n{ a(password: \"cut"), "# say \"\"\" and \"\n{ a(password: \"••••");
        let req = json!({ "url": "http://h", "body": { "mode": "graphql", "graphql": { "query": "{ a(password: \"LEAK\") }", "variables": "" }, "raw": "{\"query\":\"{ a(token: \\\"LEAK\\\") }\"}" } });
        let (r, _) = redact_entry(&req, None);
        assert!(!r.to_string().contains("LEAK"), "{r}");
        assert_eq!(r["body"]["graphql"]["query"], "{ a(password: \"••••\") }");
    }

    #[test]
    fn sent_urls_and_redirects_lose_their_secrets() {
        let req = json!({ "url": "{{base}}/bot{{token}}/list?q=a b&appid={{key}}&page=2", "auth": { "type": "inherit" } });
        let resp = json!({ "url": "https://h/v1/botLEAK/list?q=a%20b&appid=LEAK&page=2&k2=LEAK",
            "headers": [["Location", "https://u:LEAK@app/cb?k2=LEAK&page=3#access_token=LEAK&state=1"], ["Content-Type", "text/plain"]] });
        let (_, s) = redact_entry(&req, Some(&resp));
        assert_eq!(s["url"], "https://h/v1/••••/list?q=a%20b&appid=••••&page=2&k2=••••");
        assert_eq!(s["headers"][0][1], "https://••••@app/cb?k2=••••&page=3#access_token=••••&state=1");
        assert_eq!(s["headers"][1][1], "text/plain");
        assert_eq!(mask_query("https://a/#/cb?code=X&a=1", ""), "https://a/#/cb?code=••••&a=1");
        assert_eq!(mask_query("https://a/p#top", ""), "https://a/p#top");
        assert_eq!(mask_url_path("https://h/reset/T0K?x=1", "https://h/reset/:token"), "https://h/reset/••••?x=1");
        assert_eq!(mask_url_path("https://h", "{{token}}"), "https://h");
    }

    #[test]
    fn more_secret_names_and_lists() {
        for k in ["access_key", "accessKey", "X-Access-Key", "X-Author-Token", "author_password", "authority_token", "Authorization", "oauth"] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["author", "authority", "co_authors", "accessibility"] {
            assert!(!is_secret_key(k), "{k}");
        }
        let mut v = json!({ "tokens": ["abc", 5, ["def"], { "id": 1, "password": "x" }, null], "names": ["n"] });
        assert!(mask_json(&mut v));
        assert_eq!(v, json!({ "tokens": [MASK, MASK, [MASK], { "id": 1, "password": MASK }, null], "names": ["n"] }));
        // The same in a body cut in the middle.
        assert_eq!(mask_body_text(r#"{"tokens":["abc",["d"]],"n":[1],"pw":12,"token":null,"passwords":["x","cu"#), r#"{"tokens": ["••••",["••••"]],"n":[1],"pw": "••••","token":null,"passwords": ["••••","••••""#);
        assert_eq!(mask_body_text(r#"{"password": "{{pw}}", "n": {{n}}}"#), r#"{"password": "{{pw}}", "n": {{n}}}"#);
        assert_eq!(mask_body_text(&format!("{{\"token\":\"ab{CUT_NOTE}")), format!("{{\"token\": \"••••\"{CUT_NOTE}"));
    }

    #[test]
    fn closing_ends_a_session_whose_server_stopped_reading() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let ws = tokio_tungstenite::tungstenite::accept(l.accept().unwrap().0);
            // Connected, but nothing is ever read.
            let _ = wait.recv_timeout(std::time::Duration::from_secs(30));
            drop(ws);
        });
        let ctx = egui::Context::default();
        let mut live = Live::connect(&ctx, &format!("ws://127.0.0.1:{port}"), vec![], "");
        let until = |live: &mut Live, state: LiveState| {
            (0..200).any(|_| {
                live.poll();
                std::thread::sleep(std::time::Duration::from_millis(50));
                live.state == state
            })
        };
        assert!(until(&mut live, LiveState::Open));
        assert!(live.send(&"x".repeat(32 * 1024 * 1024)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        live.close();
        assert!(until(&mut live, LiveState::Closed), "still open 10 s after closing");
        let _ = done.send(());
        let _ = server.join();
    }

    #[test]
    fn pretty_xml_keeps_text_as_written() {
        let kept = "<a>\n  <sep> </sep>\n  <v> a </v>\n  <p>Hi <b>x</b> y</p>\n  <c><![CDATA[ z ]]></c>\n  <s xml:space=\"preserve\"> <i/> </s>\n</a>";
        assert_eq!(pretty_xml(kept).as_deref(), Some(kept));
        assert_eq!(pretty_xml(&kept.replace("\n  ", "").replace("\n", "")).as_deref(), Some(kept));
        assert_eq!(pretty_xml("<a></a></b>"), None);
    }

    #[test]
    fn cookie_dates_with_two_digit_years() {
        let day = cookie_date("Thu, 21 Oct 2027 07:28:00 GMT");
        assert!(day.is_some());
        for s in ["Thu, 21-Oct-27 07:28:00 GMT", "Thursday, 21-Oct-27 07:28:00 GMT", "Thu, 21-Oct-2027 07:28:00 GMT", "21 Oct 27 07:28:00"] {
            assert_eq!(cookie_date(s), day, "{s}");
        }
    }

    #[test]
    fn cut_bodies_compare_in_the_same_form() {
        let rows: Vec<Value> = (0..5000).map(|i| json!({ "z": i, "a": "x, {y" })).collect();
        let full = json!({ "status": 200, "reason": "OK", "body": Value::Array(rows.clone()).to_string() });
        let old = keep_response(&full);
        assert!(diff_cut(&old, &full) && !diff_cut(&full, &full));
        let (a, b) = diff_pair(&old, &full);
        assert_eq!(a, b);
        let mut changed = rows;
        changed[3]["z"] = json!(-1);
        let (a, b) = diff_pair(&old, &json!({ "status": 200, "reason": "OK", "body": Value::Array(changed).to_string() }));
        let n = diff_lines(&a, &b).iter().filter(|x| x.0 != Op::Same).count();
        assert_eq!(n, 2);
        // A body that ends before the cut keeps its own end.
        assert!(diff_pair(&old, &json!({ "status": 200, "body": "[1, 2]" })).1.ends_with("[\n1,\n2]"));
        assert_eq!(diff_pair(&full, &full).0, diff_text(&full));
    }

    #[test]
    fn yaml_text_starting_on_the_next_line() {
        let v = yaml("info:\n  description:\n    First line of the text\n    second line\n  title: x\nlist:\n  -\n    one\n    two\n  - three\n").unwrap();
        assert_eq!(v, json!({ "info": { "description": "First line of the text second line", "title": "x" }, "list": ["one two", "three"] }));
    }

    #[test]
    fn big_broken_json_fails_fast() {
        let mut text = "{\n".to_string();
        for i in 0..60_000 {
            text.push_str(&format!("  \"key {i}\": [\"it's\", \"a\\\"]\"],\n"));
        }
        let t0 = std::time::Instant::now();
        assert!(import_text(&text, "big.json").is_err());
        assert!(dotenv_rows(&format!("A=\"{}", "line\n".repeat(60_000))).is_none());
        assert!(t0.elapsed().as_secs() < 20, "{:?}", t0.elapsed());
        // The line-by-line scan reads quotes and escapes over line ends as before.
        assert_eq!(yaml("a: {k: 'x ]\n  y', j: \"b\\\"}\",\n  l: [1,\n  2]}\nb: 1\n").unwrap(), json!({ "a": { "k": "x ] y", "j": "b\"}", "l": [1, 2] }, "b": 1 }));
    }

    #[test]
    fn imported_params_are_encoded_once() {
        let q = insomnia_request(&json!({ "url": "http://h/s?v=1", "parameters": [
            { "name": "q", "value": "C# & Go" }, { "name": "a=b", "value": "+84 100% {{ _.x }}" }, { "name": "done", "value": "a%20b" }, { "name": "off", "value": "1+1", "disabled": true }] }));
        assert_eq!(q["url"], "http://h/s?v=1&q=C%23 %26 Go&a%3Db=%2B84 100%25 {{x}}&done=a%20b");
        assert_eq!((q["params"][1]["value"].as_str(), q["params"][4]["value"].as_str()), (Some("C%23 %26 Go"), Some("1%2B1")));
        let h = hopp_request(&json!({ "endpoint": "http://h/s", "params": [{ "key": "p", "value": "a=1&admin=1", "active": true }] }));
        assert_eq!((h["url"].as_str(), h["params"][0]["value"].as_str()), (Some("http://h/s?p=a=1%26admin=1"), Some("a=1%26admin=1")));
        let c = openapi_of(json!({ "/a": { "get": { "parameters": [{ "name": "tel", "in": "query", "required": true, "example": "+84&1" }] } } }), json!({}));
        assert_eq!(c["items"][0]["url"], "{{baseUrl}}/a?tel=%2B84%261");
        assert_eq!(c["items"][0]["params"][0]["value"], "%2B84%261");
    }

    #[test]
    fn openapi_headers_leave_the_auth_alone() {
        let head = |n: &str, req: bool, ex: Value| json!({ "name": n, "in": "header", "required": req, "schema": { "type": "string" }, "example": ex });
        let params = json!([head("Authorization", true, json!("Bearer x")), head("Content-Type", false, Value::Null), head("X-Request-Id", false, Value::Null),
            head("X-Lang", false, json!("vi")), head("X-Must", true, Value::Null), head("x-key", true, Value::Null)]);
        let c = openapi_of(json!({ "/a": { "get": { "parameters": params } } }), json!({ "components": { "securitySchemes": { "k": { "type": "apiKey", "in": "header", "name": "X-Key" } } } }));
        let got: Vec<(String, bool)> = c["items"][0]["headers"].as_array().unwrap().iter().map(|h| (text_of(&h["key"]), h["enabled"] == true)).collect();
        assert_eq!(got, [("X-Request-Id".into(), false), ("X-Lang".into(), true), ("X-Must".into(), true), ("x-key".into(), false)]);
        let s2 = json!({ "swagger": "2.0", "info": {}, "paths": { "/a": { "get": { "parameters": [
            { "name": "Accept", "in": "header", "type": "string", "default": "text/csv" }, { "name": "Authorization", "in": "header", "type": "string", "required": true }] } } } });
        let c = openapi(&s2);
        assert_eq!(c["items"][0]["headers"], json!([kv("Accept", "text/csv", "", true)]));
    }

    #[test]
    fn openapi_path_parameters_inside_a_segment() {
        let p = |n: &str, ex: &str| json!({ "name": n, "in": "path", "required": true, "schema": { "type": "string" }, "example": ex });
        let c = openapi_of(
            json!({
                "/Accounts/{Sid}.json": { "get": { "parameters": [p("Sid", "AC1")] } },
                "/v1/{name}:cancel/{id}": { "post": { "parameters": [p("name", "op"), p("id", "7")] } },
                "/{a},{token}/{user.id}": { "get": { "parameters": [p("token", "T")] } },
            }),
            json!({ "components": { "securitySchemes": { "jwt": { "type": "http", "scheme": "bearer" } } } }),
        );
        let by = |u: &str| c["items"].as_array().unwrap().iter().find(|r| r["url"] == u).unwrap_or_else(|| panic!("{u}: {c}")).clone();
        assert_eq!(by("{{baseUrl}}/Accounts/{{Sid}}.json")["pathVars"], json!([]));
        assert_eq!(by("{{baseUrl}}/v1/{{name}}:cancel/:id")["pathVars"][0]["value"], "7");
        by("{{baseUrl}}/{{a}},{{token_path}}/{{user.id}}");
        let mut vars: Vec<(String, String)> = c["variables"].as_array().unwrap().iter().map(|v| (text_of(&v["key"]), text_of(&v["value"]))).collect();
        vars.sort();
        let want = [("Sid", "AC1"), ("a", ""), ("baseUrl", ""), ("name", "op"), ("token", ""), ("token_path", "T"), ("user.id", "")];
        assert_eq!(vars, want.map(|(k, v)| (k.to_string(), v.to_string())));
    }
}
