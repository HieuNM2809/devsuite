//! Extras for the native API tool (Relay): import of Postman collections and OpenAPI / Swagger
//! files (JSON or YAML), a request history kept on disk and grouped by day, a line diff of two
//! responses, request timing phases, and live WebSocket / Server-Sent Events sessions.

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

/// What an import produced.
pub enum Imported {
    Collection(Value),
    Environment(Value),
    Globals(Vec<Value>),
}

/// Reads a Postman collection (v2.0 / v2.1), a Postman environment or globals file, or an
/// OpenAPI 3 / Swagger 2 document, as JSON or YAML.
pub fn import_text(text: &str, file_name: &str) -> Result<Imported, String> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Err("Nothing to import".into());
    }
    let j: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(je) => match yaml(text) {
            Ok(v) if v.is_object() => v,
            _ => return Err(format!("Not JSON or YAML that Relay knows ({je})")),
        },
    };
    let stem = file_name.trim_end_matches(".json").trim_end_matches(".yaml").trim_end_matches(".yml").trim_end_matches(".postman_collection").trim_end_matches(".postman_environment");
    if j["info"].is_object() && j["item"].is_array() {
        let schema = j["info"]["schema"].as_str().unwrap_or("v2");
        if !schema.contains("v2") {
            return Err("Only Postman Collection v2.0 / v2.1 can be imported".into());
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
            if v["type"] == "secret" {
                r["secret"] = json!(true);
            }
            r
        }).collect();
        if j["_postman_variable_scope"] == "globals" {
            return Ok(Imported::Globals(rows));
        }
        return Ok(Imported::Environment(json!({ "id": uid(), "name": text_of(&j["name"]), "values": rows })));
    }
    if j["openapi"].is_string() || j["swagger"].is_string() || j["openapi"].is_number() || j["swagger"].is_number() {
        return Ok(Imported::Collection(openapi(&j)));
    }
    Err("Unrecognized file: expected a Postman collection or environment, or an OpenAPI / Swagger document".into())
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
        "" => json!({ "type": "inherit" }),
        _ => json!({ "type": "none" }),
    }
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
    let url = q["url"].as_str().map(str::to_string).or_else(|| q["url"]["raw"].as_str().map(str::to_string)).unwrap_or_default();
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
            r["body"]["urlencoded"] = Value::Array(b["urlencoded"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|x| kv(x["key"].as_str().unwrap_or(""), &text_of(&x["value"]), "", x["disabled"].as_bool() != Some(true))).collect());
        }
        "formdata" => {
            r["body"]["mode"] = json!("formdata");
            r["body"]["formdata"] = Value::Array(b["formdata"].as_array().map(Vec::as_slice).unwrap_or(&[]).iter().map(|x| {
                let mut row = kv(x["key"].as_str().unwrap_or(""), &text_of(&x["value"]), "", x["disabled"].as_bool() != Some(true));
                if x["type"] == "file" {
                    row["type"] = json!("file");
                    row["fileName"] = json!(x["src"].as_array().and_then(|a| a.first()).map(text_of).unwrap_or_else(|| text_of(&x["src"])));
                } else {
                    row["type"] = json!("text");
                }
                row
            }).collect());
        }
        "graphql" => {
            r["body"]["mode"] = json!("graphql");
            r["body"]["graphql"] = json!({ "query": text_of(&b["graphql"]["query"]), "variables": text_of(&b["graphql"]["variables"]) });
        }
        _ => {}
    }
    r["auth"] = if q["auth"].is_object() { postman_auth(&q["auth"]) } else { json!({ "type": "inherit" }) };
    r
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

/// An example value built from a JSON schema.
fn example(spec: &Value, schema: &Value, depth: usize) -> Value {
    let s = deref(spec, schema);
    if depth > 6 {
        return Value::Null;
    }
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
                for p in parts {
                    if let Value::Object(o) = example(spec, p, depth + 1) {
                        out.extend(o);
                    }
                }
                return Value::Object(out);
            }
            if let Some(first) = parts.first() {
                return example(spec, first, depth + 1);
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
            if let Some(props) = s["properties"].as_object() {
                for (k, v) in props {
                    out.insert(k.clone(), example(spec, v, depth + 1));
                }
            }
            Value::Object(out)
        }
        "array" => json!([example(spec, &s["items"], depth + 1)]),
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
    // A bearer or API-key scheme becomes the collection's auth, with a variable to fill in.
    let schemes = spec["components"]["securitySchemes"].as_object().or_else(|| spec["securityDefinitions"].as_object());
    if let Some(schemes) = schemes {
        for (_, s) in schemes {
            let s = deref(spec, s);
            let ty = s["type"].as_str().unwrap_or("");
            if (ty == "http" && s["scheme"].as_str().is_some_and(|x| x.eq_ignore_ascii_case("bearer"))) || ty == "oauth2" || ty == "openIdConnect" {
                c["auth"] = json!({ "type": "bearer", "bearer": { "token": "{{token}}" } });
                vars.push(kv("token", "", "", true));
                break;
            }
            if ty == "http" && s["scheme"].as_str().is_some_and(|x| x.eq_ignore_ascii_case("basic")) || ty == "basic" {
                c["auth"] = json!({ "type": "basic", "basic": { "username": "{{username}}", "password": "{{password}}" } });
                vars.push(kv("username", "", "", true));
                vars.push(kv("password", "", "", true));
                break;
            }
            if ty == "apiKey" {
                c["auth"] = json!({ "type": "apikey", "apikey": { "key": s["name"].as_str().unwrap_or("X-API-Key"), "value": "{{apiKey}}", "in": if s["in"] == "query" { "query" } else { "header" } } });
                vars.push(kv("apiKey", "", "", true));
                break;
            }
        }
    }
    c["variables"] = Value::Array(vars);
    let mut folders: Vec<(String, Value)> = vec![];
    let mut loose = vec![];
    let consumes_form = spec["consumes"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str().is_some_and(|s| s.contains("form"))));
    for (path, ops) in spec["paths"].as_object().into_iter().flatten() {
        let ops = deref(spec, ops);
        let shared: Vec<Value> = ops["parameters"].as_array().cloned().unwrap_or_default();
        for m in METHODS {
            let Some(op) = ops.get(m).filter(|o| o.is_object()) else { continue };
            let mut url = format!("{{{{baseUrl}}}}{}", path_colon(path));
            let name = op["summary"].as_str().or(op["operationId"].as_str()).map(str::to_string).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{} {path}", m.to_uppercase()));
            let mut r = request(&name, &m.to_uppercase(), &url);
            r["description"] = json!(op["description"].as_str().unwrap_or(""));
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
                let ex = if !p["example"].is_null() { text_of(&p["example"]) } else if p["schema"].is_object() { text_of(&example(spec, &p["schema"], 0)).trim_matches('"').to_string() } else { String::new() };
                let ex = if ex == "string" || ex == "0" && !p["required"].as_bool().unwrap_or(false) { String::new() } else { ex };
                let d = p["description"].as_str().unwrap_or("");
                match p["in"].as_str().unwrap_or("") {
                    "query" => qs.push(kv(pname, &ex, d, p["required"].as_bool() == Some(true))),
                    "header" => hs.push(kv(pname, &ex, d, true)),
                    "path" => pv.push(kv(pname, &ex, d, true)),
                    "formData" => {
                        let mut row = kv(pname, "", d, true);
                        row["type"] = json!(if p["type"] == "file" { "file" } else { "text" });
                        form.push(row);
                    }
                    "body" => body = Some(example(spec, &p["schema"], 0)),
                    _ => {}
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
                let pick = media.iter().find(|(k, _)| k.contains("json")).or_else(|| media.iter().next());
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
                            let mut row = kv(k, "", s["description"].as_str().unwrap_or(""), true);
                            row["type"] = json!(if s["format"] == "binary" { "file" } else { "text" });
                            row
                        }).collect();
                        if ct.contains("multipart") {
                            form = rows;
                        } else {
                            r["body"]["mode"] = json!("urlencoded");
                            r["body"]["urlencoded"] = Value::Array(rows);
                        }
                    } else if ct.contains("json") {
                        body = Some(ex);
                    } else {
                        r["body"]["mode"] = json!("raw");
                        r["body"]["rawLang"] = json!(if ct.contains("xml") { "xml" } else { "text" });
                        r["body"]["raw"] = json!(text_of(&ex));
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
    c
}

/// `/users/{id}` → `/users/:id`.
fn path_colon(path: &str) -> String {
    let re = regex::Regex::new(r"\{([A-Za-z0-9_.-]+)\}").unwrap();
    re.replace_all(path, ":$1").into_owned()
}

// ---------------------------------------------------------------------------------------------
// YAML (the subset OpenAPI files use): block maps and lists, plain / quoted scalars, block
// scalars (| and >), flow [..] and {..}, comments. Anchors and tags are skipped.

struct Line<'a> {
    indent: usize,
    text: &'a str,
    raw: &'a str,
}

/// Cuts a ` #` comment outside quotes.
fn strip_comment(s: &str) -> &str {
    let (mut sq, mut dq) = (false, false);
    let b = s.as_bytes();
    for i in 0..b.len() {
        match b[i] {
            b'\'' if !dq => sq = !sq,
            b'"' if !sq && (i == 0 || b[i - 1] != b'\\') => dq = !dq,
            b'#' if !sq && !dq && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') => return s[..i].trim_end(),
            _ => {}
        }
    }
    s.trim_end()
}

pub fn yaml(text: &str) -> Result<Value, String> {
    let lines: Vec<Line> = text
        .lines()
        .map(|raw| {
            let indent = raw.len() - raw.trim_start_matches(' ').len();
            Line { indent, text: strip_comment(&raw[indent..]), raw }
        })
        .collect();
    let mut p = Yaml { lines, i: 0 };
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
    Ok(v)
}

struct Yaml<'a> {
    lines: Vec<Line<'a>>,
    i: usize,
}

/// Finds the `key:` separator of a mapping line, outside quotes and brackets.
fn key_split(s: &str) -> Option<(String, &str)> {
    let b = s.as_bytes();
    if b.first().is_some_and(|c| *c == b'"' || *c == b'\'') {
        let q = b[0];
        let mut i = 1;
        while i < b.len() && b[i] != q {
            i += if b[i] == b'\\' && q == b'"' { 2 } else { 1 };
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
            let v = self.inline(self.lines[self.i].text.to_string(), indent)?;
            Ok(v)
        }
    }

    fn seq(&mut self, indent: usize) -> Result<Value, String> {
        let mut out = vec![];
        loop {
            self.skip_blank();
            if self.i >= self.lines.len() || self.lines[self.i].indent != indent || !is_item(self.lines[self.i].text) {
                break;
            }
            let text = self.lines[self.i].text;
            let rest = text[1..].trim_start();
            if rest.is_empty() {
                self.i += 1;
                self.skip_blank();
                if self.i < self.lines.len() && self.lines[self.i].indent > indent {
                    let ni = self.lines[self.i].indent;
                    out.push(self.node(ni)?);
                } else {
                    out.push(Value::Null);
                }
                continue;
            }
            let offset = indent + (text.len() - rest.len());
            if is_item(rest) || key_split(rest).is_some() {
                // The item is a map or list starting on this line: re-read the line at its own indent.
                self.lines[self.i].indent = offset;
                self.lines[self.i].text = rest;
                out.push(self.node(offset)?);
            } else {
                out.push(self.inline(rest.to_string(), indent)?);
            }
        }
        Ok(Value::Array(out))
    }

    fn map(&mut self, indent: usize) -> Result<Value, String> {
        let mut out = Map::new();
        loop {
            self.skip_blank();
            if self.i >= self.lines.len() || self.lines[self.i].indent != indent || is_item(self.lines[self.i].text) {
                break;
            }
            let Some((key, rest)) = key_split(self.lines[self.i].text) else {
                return Err(format!("line {}: expected `key: value`", self.i + 1));
            };
            let key = key.trim_matches(|c| c == '"' || c == '\'').to_string();
            let rest = strip_anchor(rest);
            if rest.is_empty() {
                self.i += 1;
                self.skip_blank();
                let v = if self.i < self.lines.len() && self.lines[self.i].indent > indent {
                    let ni = self.lines[self.i].indent;
                    self.node(ni)?
                } else if self.i < self.lines.len() && self.lines[self.i].indent == indent && is_item(self.lines[self.i].text) {
                    self.seq(indent)?
                } else {
                    Value::Null
                };
                out.insert(key, v);
            } else {
                let v = self.inline(rest.to_string(), indent)?;
                out.insert(key, v);
            }
        }
        Ok(Value::Object(out))
    }

    /// A value written after `key:` or `- ` (the current line); moves past what it reads.
    fn inline(&mut self, rest: String, indent: usize) -> Result<Value, String> {
        let rest = strip_anchor(&rest).to_string();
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
                    if k > 0 {
                        s.push(if l.is_empty() || body[k - 1].is_empty() || l.starts_with(' ') { '\n' } else { ' ' });
                    }
                    s.push_str(l);
                }
                s
            } else {
                body.join("\n")
            };
            if !strip {
                s.push('\n');
            }
            return Ok(Value::String(s));
        }
        if rest.starts_with('[') || rest.starts_with('{') {
            let mut text = rest.clone();
            self.i += 1;
            while !balanced(&text) && self.i < self.lines.len() {
                text.push(' ');
                text.push_str(self.lines[self.i].text);
                self.i += 1;
            }
            let mut f = Flow { b: text.as_bytes(), i: 0 };
            return f.value();
        }
        self.i += 1;
        // A plain or quoted scalar may continue on more indented lines.
        let mut s = rest;
        while self.i < self.lines.len() && self.lines[self.i].indent > indent && !self.lines[self.i].text.is_empty() && key_split(self.lines[self.i].text).is_none() && !is_item(self.lines[self.i].text) {
            s.push(' ');
            s.push_str(self.lines[self.i].text);
            self.i += 1;
        }
        Ok(scalar(&s))
    }
}

fn strip_anchor(s: &str) -> &str {
    let mut s = s.trim();
    loop {
        if (s.starts_with('&') || s.starts_with("!")) && !s.starts_with("!=") {
            s = s.split_once(' ').map(|x| x.1.trim_start()).unwrap_or("");
        } else {
            return s;
        }
    }
}

fn balanced(s: &str) -> bool {
    let (mut depth, mut sq, mut dq) = (0i32, false, false);
    for c in s.chars() {
        match c {
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            '[' | '{' if !sq && !dq => depth += 1,
            ']' | '}' if !sq && !dq => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

fn scalar(s: &str) -> Value {
    let s = s.trim();
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        return serde_json::from_str::<Value>(s).unwrap_or_else(|_| Value::String(s[1..s.len() - 1].to_string()));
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
}

impl Flow<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && (self.b[self.i] as char).is_whitespace() {
            self.i += 1;
        }
    }

    fn value(&mut self) -> Result<Value, String> {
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
                        _ => return Err("unclosed [ in YAML".into()),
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
                        _ => return Err("unclosed { in YAML".into()),
                    }
                }
                Ok(Value::Object(out))
            }
            _ => Ok(self.atom(false)),
        }
    }

    fn atom(&mut self, key: bool) -> Value {
        self.ws();
        let start = self.i;
        if let Some(&q) = self.b.get(self.i).filter(|c| **c == b'"' || **c == b'\'') {
            self.i += 1;
            while self.i < self.b.len() && self.b[self.i] != q {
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

fn hist_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-api-history.json")
}

pub fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

pub fn load_history() -> Vec<Hist> {
    let Ok(text) = std::fs::read_to_string(hist_path()) else { return vec![] };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|h| Hist { at: h["at"].as_i64().unwrap_or(0), req: h["req"].clone(), status: text_of(&h["status"]), ms: h["ms"].as_u64().unwrap_or(0), resp: Some(h["resp"].clone()).filter(|r| r.is_object()) })
                .collect()
        })
        .unwrap_or_default()
}

/// Trims the response for storage.
pub fn keep_response(r: &Value) -> Value {
    let mut r = r.clone();
    if let Some(b) = r["body"].as_str() {
        if b.len() > BODY_KEEP {
            let cut = b.floor_char_boundary(BODY_KEEP);
            r["body"] = json!(format!("{}\n… (cut at 64 KB in history)", &b[..cut]));
        }
    }
    r
}

pub fn push_history(h: &mut Vec<Hist>, e: Hist) {
    h.push(e);
    if h.len() > HIST_MAX {
        let extra = h.len() - HIST_MAX;
        h.drain(..extra);
    }
}

/// Writes the history file on a worker thread.
pub fn save_history(h: &[Hist]) {
    let v = Value::Array(h.iter().map(|e| json!({ "at": e.at, "req": e.req, "status": e.status, "ms": e.ms, "resp": e.resp.clone().unwrap_or(Value::Null) })).collect());
    std::thread::spawn(move || {
        let path = hist_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    });
}

/// "Today", "Yesterday", the weekday this week, else the date.
pub fn day_label(at: i64, now: i64) -> String {
    use chrono::{Datelike, TimeZone};
    let (Some(d), Some(n)) = (chrono::Local.timestamp_millis_opt(at).single(), chrono::Local.timestamp_millis_opt(now).single()) else { return String::new() };
    let days = (n.date_naive() - d.date_naive()).num_days();
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => format!("{} · {}", d.weekday(), d.format("%d/%m")),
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
    format!("HTTP {} {}\n\n{body}", text_of(&r["status"]), r["reason"].as_str().unwrap_or(""))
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

pub struct Live {
    pub state: LiveState,
    pub sse: bool,
    pub log: Vec<Msg>,
    rx: std::sync::mpsc::Receiver<Ev>,
    tx: Option<tokio::sync::mpsc::UnboundedSender<Cmd>>,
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
        let sse = !(url.starts_with("ws://") || url.starts_with("wss://"));
        let (ctx_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let emit = move |e: Ev| {
            let _ = etx.send(e);
            ctx2.request_repaint();
        };
        let task = crate::backend::spawn_task(async move {
            let emit2 = emit.clone();
            let inner = if sse { tokio::spawn(run_sse(url2, headers, emit)) } else { tokio::spawn(run_ws(url2, headers, protos, cmd_rx, emit)) };
            if let Err(e) = inner.await {
                if e.is_panic() {
                    emit2(Ev::Err("The connection task stopped unexpectedly (TLS setup?)".into()));
                    emit2(Ev::Closed(String::new()));
                }
            }
        });
        let mut l = Live { state: LiveState::Connecting, sse, log: vec![], rx, tx: Some(ctx_tx), task: Some(task) };
        l.note(0, format!("Connecting to {url}"), "");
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
        let mut any = false;
        while let Ok(e) = self.rx.try_recv() {
            any = true;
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
                    self.note(0, if why.is_empty() { "Disconnected".into() } else { format!("Disconnected · {why}") }, "");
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
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Close);
        }
        if self.sse {
            if let Some(t) = self.task.take() {
                t.abort();
            }
            self.state = LiveState::Closed;
            self.note(0, "Disconnected".into(), "");
        }
    }

}

async fn run_ws(url: String, headers: Vec<(String, String)>, protocols: String, mut cmds: tokio::sync::mpsc::UnboundedReceiver<Cmd>, emit: impl Fn(Ev) + Send + Clone + 'static) {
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
            emit(Ev::Err("Timed out after 20 s".into()));
            emit(Ev::Closed(String::new()));
            return;
        }
    };
    let proto = resp.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).map(|p| format!(" · protocol {p}")).unwrap_or_default();
    emit(Ev::Open(format!("Connected in {} ms{proto}", t0.elapsed().as_millis())));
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
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    });
    let mut why = String::new();
    while let Some(m) = read.next().await {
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

async fn run_sse(url: String, headers: Vec<(String, String)>, emit: impl Fn(Ev) + Send + Clone + 'static) {
    let client = match reqwest::Client::builder().user_agent("DevSuite").build() {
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
    let mut r = match rq.send().await {
        Ok(r) => r,
        Err(e) => {
            emit(Ev::Err(e.to_string()));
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
    emit(Ev::Open(format!("Connected in {} ms · {}{}", t0.elapsed().as_millis(), r.status(), if ct.contains("event-stream") { String::new() } else { format!(" · content-type is {ct}, not text/event-stream") })));
    let mut buf = String::new();
    let (mut event, mut data): (String, Vec<String>) = (String::new(), vec![]);
    loop {
        match r.chunk().await {
            Ok(Some(c)) => {
                buf.push_str(&String::from_utf8_lossy(&c));
                while let Some(nl) = buf.find('\n') {
                    let line = buf[..nl].trim_end_matches('\r').to_string();
                    buf.drain(..=nl);
                    if line.is_empty() {
                        if !data.is_empty() {
                            emit(Ev::In(if event.is_empty() { "message".into() } else { event.clone() }, data.join("\n")));
                        }
                        event.clear();
                        data.clear();
                    } else if let Some(v) = line.strip_prefix("data:") {
                        data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
                    } else if let Some(v) = line.strip_prefix("event:") {
                        event = v.trim().to_string();
                    }
                }
            }
            Ok(None) => {
                emit(Ev::Closed("the server ended the stream".into()));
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

#[cfg(test)]
mod tests {
    use super::*;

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
