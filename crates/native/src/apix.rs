//! Extras for the native API tool (Relay): import of Postman collections and OpenAPI / Swagger
//! files (JSON or YAML), a request history kept on disk and grouped by day, a line diff of two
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
        return Err(tr("Không có gì để nhập").into());
    }
    let j: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(je) => match yaml(text) {
            Ok(v) if v.is_object() => v,
            _ => return Err(tf(format!("Không phải JSON hay YAML mà Relay đọc được ({je})"))),
        },
    };
    let stem = file_name.trim_end_matches(".json").trim_end_matches(".yaml").trim_end_matches(".yml").trim_end_matches(".postman_collection").trim_end_matches(".postman_environment");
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
    Err(tr("Không nhận ra tệp: cần một collection hoặc môi trường Postman, hay một tài liệu OpenAPI / Swagger").into())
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
                "urlencoded" => r["body"] = json!({ "mode": "urlencoded", "urlencoded": pm_rows(&b["urlencoded"], false) }),
                "formdata" => {
                    let rows: Vec<Value> = b["formdata"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .filter(|x| x["key"].as_str().is_some_and(|k| !k.is_empty()))
                        .map(|x| {
                            let mut o = if x["type"] == "file" { json!({ "key": text_of(&x["key"]), "type": "file", "src": text_of(&x["fileName"]) }) } else { json!({ "key": text_of(&x["key"]), "value": text_of(&x["value"]), "type": "text" }) };
                            if x["enabled"].as_bool() == Some(false) {
                                o["disabled"] = json!(true);
                            }
                            o
                        })
                        .collect();
                    r["body"] = json!({ "mode": "formdata", "formdata": rows });
                }
                "graphql" => r["body"] = json!({ "mode": "graphql", "graphql": { "query": text_of(&b["graphql"]["query"]), "variables": text_of(&b["graphql"]["variables"]) } }),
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
    let clean = clean.trim().trim_end_matches('.').trim();
    format!("{}.postman_collection.json", if clean.is_empty() { "collection" } else { clean })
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
    let mut r = r.clone();
    if let Some(b) = r["body"].as_str() {
        if b.len() > BODY_KEEP {
            let cut = b.floor_char_boundary(BODY_KEEP);
            r["body"] = json!(format!("{}\n… (cut at 64 KB in history)", &b[..cut]));
        }
    }
    // An image's bytes stay only when small.
    if r["bodyB64"].as_str().is_some_and(|b| b.len() > BODY_KEEP) {
        if let Some(o) = r.as_object_mut() {
            o.remove("bodyB64");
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
                if is_secret_json_key(k) && !matches!(x, Value::Null | Value::Bool(_) | Value::Object(_) | Value::Array(_)) {
                    let masked = json!(mask_secret(&text_of(x)));
                    if *x != masked {
                        *x = masked;
                        changed = true;
                    }
                } else {
                    changed |= mask_json(x);
                }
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
        Some((k, v)) if !v.is_empty() && is_secret_param(k, "") => format!("{k}={}", mask_secret(v)),
        _ => kv.to_string(),
    }).collect::<Vec<_>>().join("&"))
}

/// A body text (JSON or a form) with its secret values masked; other text as it is.
fn mask_body_text(s: &str) -> String {
    let t = s.trim_start();
    if t.starts_with(['{', '[']) {
        if let Ok(mut v) = serde_json::from_str::<Value>(s) {
            return if mask_json(&mut v) { serde_json::to_string_pretty(&v).unwrap_or_default() } else { s.to_string() };
        }
        // Cut or broken JSON: mask "secret": "value" pairs found in the text.
        return mask_json_like(s);
    }
    mask_form_text(s).unwrap_or_else(|| s.to_string())
}

/// `"secretName": "value"` pairs in text that is not valid JSON (a body cut in the middle).
fn mask_json_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(q) = rest.find('"') {
        out.push_str(&rest[..q]);
        let after = &rest[q + 1..];
        let Some(e) = after.find('"') else {
            out.push_str(&rest[q..]);
            return out;
        };
        let key = &after[..e];
        let tail = &after[e + 1..];
        let colon = tail.trim_start();
        if is_secret_json_key(key) && colon.starts_with(':') {
            let val = colon[1..].trim_start();
            if let Some(v) = val.strip_prefix('"') {
                // Skip the string value (escapes included); an unclosed one runs to the end.
                let mut end = v.len();
                let mut esc = false;
                for (i, c) in v.char_indices() {
                    match c {
                        _ if esc => esc = false,
                        '\\' => esc = true,
                        '"' => {
                            end = i;
                            break;
                        }
                        _ => {}
                    }
                }
                out.push_str(&format!("\"{key}\": \"{MASK}\""));
                rest = if end < v.len() { &v[end + 1..] } else { "" };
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

/// A history entry as written to disk: auth secrets, credential headers (request and response,
/// Set-Cookie included), passwords in URLs, secret-named query parameters, path variables, form
/// fields and JSON keys in both bodies masked (a token reply keeps its shape, not its token).
/// Kept in memory as sent.
pub fn redact_entry(req: &Value, resp: Option<&Value>) -> (Value, Value) {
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
    if let Some(hs) = req["headers"].as_array_mut() {
        for h in hs {
            if h["key"].as_str().is_some_and(is_secret_header) {
                if let Some(v) = h["value"].as_str().map(mask_secret) {
                    h["value"] = json!(v);
                }
            }
        }
    }
    let mut resp = resp.cloned().unwrap_or(Value::Null);
    if !resp.is_object() {
        return (req, resp);
    }
    // The final URL may carry an API key in its query (auth "in query", maybe inherited).
    if let Some(u) = resp["url"].as_str().map(|u| mask_query(&mask_userinfo(u), &key_name)) {
        resp["url"] = json!(u);
    }
    // A token reply ({"access_token": …} or access_token=…&…) keeps its shape, not its secrets.
    if let Some(b) = resp["body"].as_str().map(mask_body_text) {
        resp["body"] = json!(b);
    }
    for side in ["headers", "reqHeaders", "requestHeaders"] {
        if let Some(hs) = resp[side].as_array_mut() {
            for h in hs {
                if h[0].as_str().is_some_and(is_secret_header) {
                    if let Some(v) = h[1].as_str().map(mask_secret) {
                        h[1] = json!(v);
                    }
                }
            }
        }
    }
    (req, resp)
}

/// A URL with the values of secret-looking query parameters (or the one named `also`) masked.
pub fn mask_query(url: &str, also: &str) -> String {
    let Some((base, rest)) = url.split_once('?') else { return url.to_string() };
    let (query, frag) = rest.split_once('#').map_or((rest, None), |(q, f)| (q, Some(f)));
    let parts: Vec<String> = query
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) if !v.is_empty() && is_secret_param(k, also) => format!("{k}={}", mask_secret(v)),
            _ => kv.to_string(),
        })
        .collect();
    let mut out = format!("{base}?{}", parts.join("&"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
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
    let v = history_json(h);
    let n = HIST_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let _guard = HIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if HIST_SEQ.load(std::sync::atomic::Ordering::SeqCst) != n {
            return;
        }
        let _ = crate::theme::write_atomic(&hist_path(), &v.to_string());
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
        let waiting = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dropped = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (w2, d2) = (waiting.clone(), dropped.clone());
        let emit = move |e: Ev| {
            use std::sync::atomic::Ordering;
            let shown = shown_lately(PAGE_DRAWN.load(Ordering::Relaxed), ctx2.cumulative_frame_nr_for(egui::ViewportId::ROOT));
            if !keep_event(matches!(e, Ev::In(..)), shown, w2.load(Ordering::Relaxed)) {
                d2.fetch_add(1, Ordering::Relaxed);
                return;
            }
            w2.fetch_add(1, Ordering::Relaxed);
            let _ = etx.send(e);
            // Only while the API page is on screen, and at most ~30 times a second: a busy
            // stream in the background costs no frames (the page polls when it is shown again).
            if shown {
                ctx2.request_repaint_after_for(std::time::Duration::from_millis(33), egui::ViewportId::ROOT);
            }
        };
        let task = crate::backend::spawn_task(async move {
            let emit2 = emit.clone();
            let inner = if sse { tokio::spawn(run_sse(url2, headers, emit)) } else { tokio::spawn(run_ws(url2, headers, protos, cmd_rx, emit)) };
            if let Err(e) = inner.await {
                if e.is_panic() {
                    emit2(Ev::Err(tr("Tác vụ kết nối dừng bất ngờ (lỗi thiết lập TLS?)").into()));
                    emit2(Ev::Closed(String::new()));
                }
            }
        });
        let mut l = Live { state: LiveState::Connecting, sse, log: vec![], waiting, dropped, rx, tx: Some(ctx_tx), task: Some(task) };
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
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Close);
        }
        if self.sse {
            if let Some(t) = self.task.take() {
                t.abort();
            }
            self.state = LiveState::Closed;
            self.note(0, tr("Đã ngắt kết nối").into(), "");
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
    let warn = if ct.contains("event-stream") { String::new() } else { tf(format!(" · content-type là {ct}, không phải text/event-stream")) };
    emit(Ev::Open(tf(format!("Đã kết nối sau {} ms · {}{warn}", t0.elapsed().as_millis(), r.status()))));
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
    let keys: Vec<&str> = live.iter().map(|&i| old[i]["key"].as_str().unwrap_or("")).collect();
    let (n, m) = (keys.len(), pairs.len());
    // Longest common subsequence of the keys; between two matches, unmatched rows and pairs
    // pair up in order (a renamed key).
    let mut t = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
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
    while i < n && j < m {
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
                r["key"] = json!(pairs[j].0);
                r["value"] = json!(pairs[j].1);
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
    let q: Vec<String> = params.iter().filter(|x| x["enabled"].as_bool() != Some(false) && x["key"].as_str().is_some_and(|k| !k.is_empty())).map(|x| format!("{}={}", x["key"].as_str().unwrap_or(""), x["value"].as_str().unwrap_or(""))).collect();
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
    while i < b.len() {
        if out.len() > max {
            return Some(out);
        }
        let c = b[i];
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
            c if c.is_ascii_whitespace() => i += 1,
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

#[derive(Clone, Copy)]
enum XTok<'a> {
    Open(&'a str),
    Close(&'a str),
    Single(&'a str),
    Text(&'a str),
}

/// Indents XML (2 spaces); an element holding only text stays on one line. None when a tag is
/// not closed or the nesting does not add up.
pub fn pretty_xml(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut toks = vec![];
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
            toks.push(if tag.starts_with("</") {
                XTok::Close(tag)
            } else if tag.starts_with("<!") || tag.starts_with("<?") || tag.ends_with("/>") {
                XTok::Single(tag)
            } else {
                XTok::Open(tag)
            });
            i += end;
        } else {
            let end = s[i..].find('<').map_or(s.len(), |k| i + k);
            let t = s[i..end].trim();
            if !t.is_empty() {
                toks.push(XTok::Text(t));
            }
            i = end;
        }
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
        match toks[k] {
            XTok::Open(o) => match (toks.get(k + 1), toks.get(k + 2)) {
                (Some(XTok::Text(t)), Some(XTok::Close(c))) => {
                    line(&mut out, depth, &format!("{o}{t}{c}"));
                    k += 3;
                    continue;
                }
                (Some(XTok::Close(c)), _) => {
                    line(&mut out, depth, &format!("{o}{c}"));
                    k += 2;
                    continue;
                }
                _ => {
                    line(&mut out, depth, o);
                    depth += 1;
                }
            },
            XTok::Close(c) => {
                depth = depth.checked_sub(1)?;
                line(&mut out, depth, c);
            }
            XTok::Single(t) | XTok::Text(t) => line(&mut out, depth, t),
        }
        k += 1;
    }
    (depth == 0 && !out.is_empty()).then_some(out)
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
}

fn path_name(b: &[char], mut i: usize) -> (String, usize) {
    let start = i;
    while i < b.len() && b[i] != '.' && b[i] != '[' {
        i += 1;
    }
    (b[start..i].iter().collect::<String>().trim().to_string(), i)
}

/// `[…]` at `i`: `['name']`, `["name"]`, `[2]`, `[-1]` or `[*]`.
fn path_bracket(b: &[char], i: usize) -> Result<(Step, usize), String> {
    let mut j = i + 1;
    while b.get(j) == Some(&' ') {
        j += 1;
    }
    if let Some(&q) = b.get(j).filter(|c| **c == '\'' || **c == '"') {
        let (mut k, mut key) = (j + 1, String::new());
        while k < b.len() && b[k] != q {
            if b[k] == '\\' && k + 1 < b.len() {
                k += 1;
            }
            key.push(b[k]);
            k += 1;
        }
        if k >= b.len() {
            return Err(tr("Có dấu nháy chưa đóng").into());
        }
        k += 1;
        while b.get(k) == Some(&' ') {
            k += 1;
        }
        if b.get(k) != Some(&']') {
            return Err(tr("Cần ] sau tên").into());
        }
        return Ok((Step::Key(key), k + 1));
    }
    let close = (j..b.len()).find(|&k| b[k] == ']').ok_or_else(|| "Expected ]".to_string())?;
    let inner = b[j..close].iter().collect::<String>().trim().to_string();
    let step = if inner == "*" {
        Step::All
    } else if let Ok(n) = inner.parse::<i64>() {
        Step::Index(n)
    } else {
        return Err(tf(format!("[{inner}] chưa được hỗ trợ: dùng [0], [-1], [*] hoặc ['name']")));
    };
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
/// `.*`, and `..name` / `..*` at any depth. The `$.` may be left out.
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
    let limit = max.saturating_add(1);
    let mut cur: Vec<&Value> = vec![root];
    for st in &steps {
        let mut next = vec![];
        for v in cur {
            match st {
                Step::Key(k) => next.extend(v.as_object().and_then(|o| o.get(k))),
                Step::Index(n) => {
                    if let Some(a) = v.as_array() {
                        let i = if *n < 0 { a.len() as i64 + n } else { *n };
                        next.extend(usize::try_from(i).ok().and_then(|i| a.get(i)));
                    }
                }
                Step::All => match v {
                    Value::Object(o) => next.extend(o.values()),
                    Value::Array(a) => next.extend(a.iter()),
                    _ => {}
                },
                Step::Deep(name) => deep(v, name.as_deref(), &mut next, limit),
            }
            if next.len() >= limit && !matches!(st, Step::Deep(_)) {
                next.truncate(limit);
            }
        }
        cur = next;
    }
    let mut cut = cur.len() > max;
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
        out.push(TreeRow { depth, key: format!("… {} more (use the filter to see them)", total - TREE_CAP), index: false, path: String::new(), v: None });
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
                v.base = (one && !filter.contains('*') && !filter.contains("..")).then(|| {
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
            v.pretty = if xml { pretty_xml(shown).unwrap_or_else(|| shown.to_string()) } else { shown.to_string() };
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

/// An HTML page as readable text: the words on the page with paragraphs, line breaks, list
/// bullets and table cells; scripts, styles and comments left out; entities decoded.
pub fn html_to_text(html: &str) -> String {
    const SKIP: [&str; 6] = ["script", "style", "noscript", "template", "svg", "head"];
    const PARA: [&str; 12] = ["p", "h1", "h2", "h3", "h4", "h5", "h6", "table", "ul", "ol", "blockquote", "pre"];
    const LINE: [&str; 22] = ["div", "br", "tr", "li", "dt", "dd", "section", "article", "header", "footer", "nav", "main", "aside", "form", "hr", "figure", "figcaption", "address", "details", "summary", "title", "dl"];
    let mut out = String::new();
    let mut skip: Option<String> = None;
    let mut pre = 0usize;
    let mut first_cell = true;
    let mut i = 0;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |j| j + 3);
            continue;
        }
        if rest.starts_with('<') {
            let tagish = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?');
            if let (true, Some(j)) = (tagish, rest.find('>')) {
                let inner = &rest[1..j];
                i += j + 1;
                let closing = inner.starts_with('/');
                let name: String = inner.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
                if let Some(s) = &skip {
                    if closing && *s == name {
                        skip = None;
                    }
                    continue;
                }
                // <title> lives in <head>: keep it as the first line.
                if name == "head" && !closing && !inner.ends_with('/') {
                    let end = html[i..].to_ascii_lowercase().find("</head").map_or(html.len(), |e| i + e);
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
                    skip = Some(name);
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
        if skip.is_some() {
            i += c.len_utf8();
            continue;
        }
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
    if k.contains("author") && !k.contains("authorization") {
        return false;
    }
    ["token", "secret", "password", "passwd", "pwd", "apikey", "api_key", "api-key", "private", "credential", "auth", "session", "signature", "cookie", "bearer", "jwt"].iter().any(|w| k.contains(w))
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
    Some(Stats { min: v[0], avg: (v.iter().sum::<u64>() as f64 / n as f64).round() as u64, p95, max: v[n - 1] })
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
}

fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once('@').map_or(auth, |x| x.1);
    let host = if host.starts_with('[') { host.split_once(']').map_or(host, |x| x.0).trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    host.to_ascii_lowercase()
}

/// One `Set-Cookie` value read against the host that sent it. None when it deletes the cookie
/// (Max-Age 0 or less) or has no name.
fn set_cookie(s: &str, host: &str, at: i64) -> (Option<JarCookie>, (String, String, String)) {
    let mut parts = s.split(';').map(str::trim);
    let (name, value) = parts.next().and_then(|kv| kv.split_once('=')).unwrap_or((s.trim(), ""));
    let mut c = JarCookie { domain: host.to_string(), path: "/".into(), name: name.trim().to_string(), value: value.trim().to_string(), expires: String::new(), http_only: false, secure: false, host_only: true, at };
    let mut gone = false;
    for a in parts {
        let (k, v) = a.split_once('=').unwrap_or((a, ""));
        match k.trim().to_ascii_lowercase().as_str() {
            "domain" if !v.trim().is_empty() => {
                c.domain = v.trim().trim_start_matches('.').to_ascii_lowercase();
                c.host_only = false;
            }
            "path" if !v.trim().is_empty() => c.path = v.trim().to_string(),
            "expires" => {
                if c.expires.is_empty() {
                    c.expires = v.trim().to_string();
                }
            }
            "max-age" => {
                let n: i64 = v.trim().parse().unwrap_or(1);
                gone = n <= 0;
                c.expires = format!("{n} s");
            }
            "httponly" => c.http_only = true,
            "secure" => c.secure = true,
            _ => {}
        }
    }
    let key = (c.domain.clone(), c.path.clone(), c.name.clone());
    (Some(c).filter(|c| !gone && !c.name.is_empty()), key)
}

/// The cookies the history's responses set, oldest first: a later Set-Cookie for the same
/// domain, path and name replaces the earlier one, and Max-Age=0 removes it. Sorted by domain
/// and name.
pub fn cookie_jar(hist: &[Hist]) -> Vec<JarCookie> {
    let mut jar: Vec<JarCookie> = vec![];
    for h in hist {
        let Some(r) = &h.resp else { continue };
        let url = r["url"].as_str().filter(|u| !u.is_empty()).or(h.req["url"].as_str()).unwrap_or("");
        let host = url_host(url);
        for hd in r["headers"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            if !hd[0].as_str().unwrap_or("").eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let (c, key) = set_cookie(hd[1].as_str().unwrap_or(""), &host, h.at);
            jar.retain(|x| (&x.domain, &x.path, &x.name) != (&key.0, &key.1, &key.2));
            if let Some(c) = c {
                jar.push(c);
            }
        }
    }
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

/// A `Cookie:` header value with the jar's cookies for the URL's host.
pub fn jar_header(jar: &[JarCookie], url: &str) -> String {
    let host = url_host(url);
    jar.iter().filter(|c| sent_to(c, &host)).map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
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
        let jar = cookie_jar(&h);
        let names: Vec<(&str, &str, &str)> = jar.iter().map(|c| (c.domain.as_str(), c.name.as_str(), c.value.as_str())).collect();
        assert_eq!(names, vec![("api.test", "sid", "two"), ("shop.test", "cart", "3"), ("shop.test", "theme", "light")]);
        assert!(jar[0].secure && jar[0].http_only && jar[0].at == 2);
        assert_eq!(jar[1].expires, "60 s");
        assert_eq!(jar_header(&jar, "https://www.shop.test/a"), "cart=3");
        assert_eq!(jar_header(&jar, "https://shop.test/a"), "cart=3; theme=light");
        assert!(jar[2].host_only && !jar[1].host_only);
        assert_eq!(jar_header(&jar, "http://api.test"), "sid=two");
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
        assert_eq!(r["headers"][1]["value"], MASK);
        assert_eq!(r["headers"][2]["value"], "*/*");
        assert_eq!(s["headers"][0][1], MASK);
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
        assert!(!text.contains("s3") && !text.contains("sid=") && !text.contains("Ym9i"), "{text}");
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
        assert_eq!(got, "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>hi</b>\n  <c/>\n  <!-- note -->\n  <d>\n    <e>1</e>\n  </d>\n  <f></f>\n</a>");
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
