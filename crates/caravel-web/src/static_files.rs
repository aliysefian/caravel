use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use caravel_http::{ApiError, if_none_match};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rust_embed::RustEmbed;
use sha2::{Digest, Sha256};

use crate::PageError;

/// Hex digits of the content hash in a file's URL.
const HASH_CHARS: usize = 12;
const PATH: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~').remove(b'/');

/// Why static files could not be loaded, or a URL could not be given.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StaticFileError {
    #[error("there is no static file {0:?}")]
    Unknown(String),
    #[error("two static files would be served as {0:?}")]
    Ambiguous(String),
    #[error("cannot read static file {name:?} from disk: {reason}")]
    Read { name: String, reason: String },
    #[error("reading static files from disk is only available in debug builds")]
    ReloadUnavailable,
}

/// The application's static files, embedded in the binary and served below `/static/`. Cheap to clone.
///
/// `css/site.css` is served as `/static/css/site.<hash of its content>.css`, which browsers may keep for a year: when
/// the file changes, so does its URL. [`StaticFiles::url`] and, after
/// [`Templates::with_static`](crate::Templates::with_static), `{{ static("css/site.css") }}` give that URL. The plain
/// name answers too, but must be revalidated on every use; it is what `url()` inside a stylesheet refers to.
#[derive(Clone)]
pub struct StaticFiles(Arc<Inner>);

struct Inner {
    files: BTreeMap<String, Asset>,
    #[cfg(debug_assertions)]
    reload_from: Option<std::path::PathBuf>,
}

#[derive(Clone)]
struct Asset {
    /// The name with the hash in it.
    hashed: String,
    etag: String,
    body: Bytes,
}

impl StaticFiles {
    /// The files a `RustEmbed` type embeds at build time, named by their path below its folder.
    ///
    /// Files and folders whose name starts with a dot, and names ending in `~`, are left out: they are `.gitkeep`,
    /// `.DS_Store`, `.env` or an editor's backup, and nobody meant to publish them.
    ///
    /// ```
    /// # use caravel_web::StaticFiles;
    /// #[derive(caravel_web::rust_embed::RustEmbed)]
    /// #[crate_path = "caravel_web::rust_embed"]
    /// #[folder = "tests/static/"] // "static/" in your project
    /// struct Assets;
    ///
    /// let files = StaticFiles::embedded::<Assets>()?;
    /// # Ok::<(), caravel_web::StaticFileError>(())
    /// ```
    pub fn embedded<E: RustEmbed>() -> Result<Self, StaticFileError> {
        let private = |name: &str| name.split('/').any(|part| part.starts_with('.') || part.ends_with('~'));
        Self::build(E::iter().filter(|name| !private(name)).filter_map(|name| {
            let body = match E::get(&name)?.data {
                std::borrow::Cow::Borrowed(bytes) => Bytes::from_static(bytes),
                std::borrow::Cow::Owned(bytes) => Bytes::from(bytes),
            };
            Some((name.into_owned(), body))
        }))
    }

    /// `(name, content)` pairs, for tests and applications with a file or two in `include_bytes!`.
    pub fn from_files(
        files: impl IntoIterator<Item = (&'static str, &'static [u8])>,
    ) -> Result<Self, StaticFileError> {
        Self::build(files.into_iter().map(|(name, body)| (name.to_owned(), Bytes::from_static(body))))
    }

    /// Development only: read the files from `dir` again for every use, so edits show without a rebuild.
    ///
    /// Only the names already loaded are read, so a new file still needs a rebuild and no other file can be reached.
    /// In a build without debug assertions the code that reads the disk does not exist and this returns
    /// [`StaticFileError::ReloadUnavailable`].
    pub fn reload_from(self, dir: impl Into<std::path::PathBuf>) -> Result<Self, StaticFileError> {
        #[cfg(debug_assertions)]
        {
            let dir = dir.into();
            for name in self.0.files.keys() {
                Asset::read(&dir, name)?;
            }
            Ok(Self(Arc::new(Inner { files: self.0.files.clone(), reload_from: Some(dir) })))
        }
        #[cfg(not(debug_assertions))]
        {
            let _ = dir;
            Err(StaticFileError::ReloadUnavailable)
        }
    }

    /// The URL of a file, with its hash: `/static/css/site.3fa9c1d2b07e.css`. An unknown name is an error, so call this
    /// at startup for names used in code.
    pub fn url(&self, name: &str) -> Result<String, StaticFileError> {
        Ok(format!("/static/{}", utf8_percent_encode(&self.asset(name)?.hashed, PATH)))
    }

    /// `GET` and `HEAD` for `/static/...`. Merge it into the application's own router, inside
    /// [`caravel_http::apply_base_layers`].
    pub fn router<S: Clone + Send + Sync + 'static>(&self) -> Router<S> {
        Router::new().route("/static/{*path}", get(serve)).with_state(self.clone())
    }

    fn build(files: impl IntoIterator<Item = (String, Bytes)>) -> Result<Self, StaticFileError> {
        let mut map = BTreeMap::new();
        for (name, body) in files {
            let asset = Asset::new(&name, body);
            if map.insert(name.clone(), asset).is_some() {
                return Err(StaticFileError::Ambiguous(name));
            }
        }
        if let Some(asset) = map.values().find(|asset| map.contains_key(&asset.hashed)) {
            return Err(StaticFileError::Ambiguous(asset.hashed.clone()));
        }
        Ok(Self(Arc::new(Inner {
            files: map,
            #[cfg(debug_assertions)]
            reload_from: None,
        })))
    }

    fn asset(&self, name: &str) -> Result<Asset, StaticFileError> {
        let asset = self.0.files.get(name).ok_or_else(|| StaticFileError::Unknown(name.to_owned()))?;
        #[cfg(debug_assertions)]
        if let Some(dir) = &self.0.reload_from {
            return Asset::read(dir, name);
        }
        Ok(asset.clone())
    }

    /// The file behind a requested path, and whether the path names exactly this content.
    fn find(&self, path: &str) -> Option<(Asset, bool)> {
        if let Ok(asset) = self.asset(path) {
            return Some((asset, false));
        }
        without_hash(path)
            .filter_map(|name| self.asset(&name).ok())
            .find(|asset| asset.hashed == path)
            .map(|asset| (asset, true))
    }
}

impl Asset {
    fn new(name: &str, body: Bytes) -> Self {
        let hash = Sha256::digest(&body).iter().take(16).fold(String::with_capacity(32), |mut hex, byte| {
            use std::fmt::Write;
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        let short = &hash[..HASH_CHARS];
        let hashed = match extension(name) {
            Some((stem, extension)) => format!("{stem}.{short}.{extension}"),
            None => format!("{name}.{short}"),
        };
        Self { hashed, etag: format!("\"{hash}\""), body }
    }

    #[cfg(debug_assertions)]
    fn read(dir: &std::path::Path, name: &str) -> Result<Self, StaticFileError> {
        std::fs::read(dir.join(name))
            .map(|body| Self::new(name, body.into()))
            .map_err(|e| StaticFileError::Read { name: name.to_owned(), reason: e.to_string() })
    }
}

/// `css/site.min.css` is `css/site.min` and `css`; a dot in a folder's name does not count.
fn extension(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('.').filter(|(_, extension)| !extension.contains('/'))
}

/// The names that could be served as `path`: `a.<hash>.css` is `a.css`, `a.<hash>` is `a`.
fn without_hash(path: &str) -> impl Iterator<Item = String> {
    let is_hash = |s: &str| s.len() == HASH_CHARS && s.bytes().all(|b| b.is_ascii_hexdigit());
    let last = extension(path);
    let plain = last.filter(|(_, hash)| is_hash(hash)).map(|(name, _)| name.to_owned());
    let extended = last.and_then(|(rest, extension)| {
        let (stem, _) = rest.rsplit_once('.').filter(|(_, hash)| is_hash(hash))?;
        Some(format!("{stem}.{extension}"))
    });
    extended.into_iter().chain(plain)
}

/// The content type, and whether a browser may open the file as a page of this site.
///
/// Everything that can carry a script when opened by itself (HTML, SVG, XML) and everything unknown is sent as a
/// download. `<img>`, `<link>` and CSS ignore that, so an SVG still works as an image, where scripts never run.
fn content_type(name: &str) -> (&'static str, bool) {
    let extension = extension(name).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let content_type = match extension.as_str() {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "svg" => return ("image/svg+xml", false),
        "html" | "htm" => return ("text/html; charset=utf-8", false),
        "xml" => return ("application/xml", false),
        _ => return ("application/octet-stream", false),
    };
    (content_type, true)
}

async fn serve(
    State(files): State<StaticFiles>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> Response {
    // Only ever a lookup among the loaded names, so no spelling of `..` leads anywhere.
    let Some((asset, immutable)) = path.ok().and_then(|Path(path)| files.find(&path)) else {
        return PageError::from(ApiError::NotFound).into_response();
    };
    let cache = if immutable { "public, max-age=31536000, immutable" } else { "no-cache" };
    let fresh = if_none_match(&headers, &asset.etag);
    let mut response =
        if fresh { StatusCode::NOT_MODIFIED.into_response() } else { asset.body.into_response() };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Ok(etag) = HeaderValue::try_from(asset.etag) {
        h.insert(header::ETAG, etag);
    }
    if !fresh {
        let (content_type, inline) = content_type(&asset.hashed);
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        if !inline {
            h.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
        }
    }
    response
}
