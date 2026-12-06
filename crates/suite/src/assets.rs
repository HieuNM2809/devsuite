use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

/// The suite UI (`web/public`, including vendored Monaco and xterm.js). In debug builds
/// rust-embed reads straight from disk, so UI edits only need a page reload.
#[derive(RustEmbed)]
#[folder = "../../web/public"]
#[allow_missing = true]
struct WebAssets;

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = WebAssets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("vendor/") { "public, max-age=86400" } else { "no-cache" };
        return ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], file.data)
            .into_response();
    }
    (StatusCode::NOT_FOUND, "not found").into_response()
}
