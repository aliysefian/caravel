use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use rust_embed::RustEmbed;

/// The compiled admin UI (`frontend/dist`), embedded in the binary — in debug
/// builds too (`debug-embed`), so what tests see is what ships.
#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
pub struct Assets;

pub(crate) async fn redirect_to_slash() -> Redirect {
    Redirect::permanent("/admin/")
}

pub(crate) async fn index() -> Response {
    serve("index.html", false)
}

pub(crate) async fn asset(Path(path): Path<String>) -> Response {
    if Assets::get(&path).is_some() {
        return serve(&path, path.starts_with("assets/"));
    }
    // Client-side routes (no file extension) fall back to the SPA shell.
    let last = path.rsplit('/').next().unwrap_or("");
    if last.contains('.') { StatusCode::NOT_FOUND.into_response() } else { index().await }
}

fn serve(path: &str, immutable: bool) -> Response {
    let Some(file) = Assets::get(path) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "The admin UI is not embedded in this build. Run `npm run build` in \
             crates/caravel-admin/frontend and rebuild.",
        )
            .into_response();
    };
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    let mut res = file.data.into_owned().into_response();
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(file.metadata.mimetype()) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res
}
