use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

/// The suite UI (`web/public`, including vendored Monaco and xterm.js). In debug builds
/// rust-embed reads straight from disk, so UI edits only need a page reload.
#[derive(RustEmbed)]
#[folder = "../../web/public"]
#[allow_missing = true]
struct WebAssets;

/// A request path that may name an embedded file: relative, "/" separated, no "..", no drive or
/// stream colons, no backslashes. (Debug builds read the folder from disk, so this matters there.)
fn asset_path(path: &str) -> Option<&str> {
    let path = path.trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let bad = path.contains(['\\', ':', '\0']) || path.split('/').any(|s| s == ".." || s == "." || s.is_empty());
    (!bad).then_some(path)
}

pub async fn static_handler(uri: Uri) -> Response {
    let Some(path) = asset_path(uri.path()) else { return (StatusCode::NOT_FOUND, "not found").into_response() };
    if let Some(file) = WebAssets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("vendor/") { "public, max-age=86400" } else { "no-cache" };
        return ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], file.data)
            .into_response();
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}

#[cfg(test)]
mod tests {
    use super::asset_path;

    #[test]
    fn asset_paths() {
        assert_eq!(asset_path("/"), Some("index.html"));
        assert_eq!(asset_path(""), Some("index.html"));
        assert_eq!(asset_path("/js/core.js"), Some("js/core.js"));
        assert_eq!(asset_path("/vendor/monaco/vs/loader.js"), Some("vendor/monaco/vs/loader.js"));
        for bad in ["/../Cargo.toml", "/js/../../x", "/js\\..\\x", "/C:/Windows/win.ini", "/js//core.js", "/./index.html", "/a\0b"] {
            assert_eq!(asset_path(bad), None, "{bad}");
        }
    }
}
