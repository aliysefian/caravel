//! Uploaded files (ADR-0028): where they are kept, how they are named, checked, and served.
//!
//! A model field marked `#[admin(image)]` or `#[admin(file, accept = "...")]` holds a [`MediaKey`]. The REST and
//! admin upload endpoints do the same four things with this module: read one bounded multipart part
//! ([`Upload::read`]), check it against the field ([`Upload::check`]), store it ([`Storage::put`]), and only then
//! point the record at it.
//!
//! What a client sends decides neither where a file is stored nor how it is served:
//!
//! * the key contains 128 random bits; of the client's file name only `[a-z0-9-]` survives, as its last part;
//! * images are recognised by their content. SVG is not an image here, because it can contain scripts;
//! * only images are shown by browsers. Everything else is a download, whatever it contains.
//!
//! Files are read and written whole, at most [`MAX_FILE_BYTES`]. There are no range requests: this is for pictures
//! and documents, not for video.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::multipart::MultipartError;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path as UrlPath, Request};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use caravel_core::{FieldKind, FieldMeta, JsonMap, ModelMeta};

use crate::{ApiError, if_none_match};

/// No field may accept more: every upload and download is in memory once.
pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
/// What a multipart body may be larger than its file: boundaries and headers.
pub const MULTIPART_OVERHEAD_BYTES: usize = 64 * 1024;
/// The name of the multipart part.
pub const PART_NAME: &str = "file";
/// The column length of file fields.
const MAX_KEY_CHARS: usize = 200;
const MAX_STEM_CHARS: usize = 40;

// ----- keys -------------------------------------------------------------------

/// Names a stored file: `posts/cover/2026/12/3f…9a-sunset.png`. Always a relative path of plain ASCII names, so it
/// can be used in a URL and below a directory as it is. A key is never used for other content again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaKey(String);

impl MediaKey {
    /// `None` for anything that [`Upload::check`] could not have made, `..` and absolute paths included.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > MAX_KEY_CHARS {
            return None;
        }
        let parts: Vec<&str> = raw.split('/').collect();
        let [model, field, year, month, name] = parts.as_slice() else { return None };
        let word = |s: &str| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
        let (stem, extension) = name.split_once('.')?;
        let (random, _) = stem.split_once('-')?;
        let valid = word(model)
            && word(field)
            && digits(year, 4)
            && digits(month, 2)
            && word(stem)
            && random.len() == 32
            && random.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && is_extension(extension);
        valid.then(|| Self(raw.to_owned()))
    }

    fn new(model: &str, field: &str, file_name: &str, extension: &str) -> Option<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).expect("OS random number generator unavailable");
        let random: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let prefix = format!("{model}/{field}/{}/{random}-", chrono::Utc::now().format("%Y/%m"));
        let room = MAX_KEY_CHARS.checked_sub(prefix.len() + 1 + extension.len())?;
        Self::parse(&format!("{prefix}{}.{extension}", slug(file_name, room.min(MAX_STEM_CHARS))))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name offered for a download: what is left of the uploaded file's name.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().and_then(|n| n.split_once('-')).map_or("", |(_, name)| name)
    }

    fn extension(&self) -> &str {
        self.0.rsplit('.').next().unwrap_or("")
    }

    fn belongs_to(&self, model: &str, field: &str) -> bool {
        let mut parts = self.0.split('/');
        parts.next() == Some(model) && parts.next() == Some(field)
    }

    /// Content never changes under a key, so the key is the validator.
    fn etag(&self) -> String {
        let name = self.0.rsplit('/').next().unwrap_or("");
        format!("\"{}\"", name.split('-').next().unwrap_or(name))
    }
}

impl std::fmt::Display for MediaKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn is_extension(s: &str) -> bool {
    (1..=10).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// `My photo (1).PNG` as `my-photo-1`; `file` if nothing is left.
fn slug(file_name: &str, max: usize) -> String {
    let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
    let mut out = String::new();
    for c in stem.chars() {
        if out.len() >= max {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { "file".to_owned() } else { out.to_owned() }
}

// ----- types ------------------------------------------------------------------

/// The formats recognised by content, as the extension they are stored with.
fn sniff(content: &[u8]) -> Option<&'static str> {
    if content.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if content.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if content.starts_with(b"GIF87a") || content.starts_with(b"GIF89a") {
        Some("gif")
    } else if content.starts_with(b"RIFF") && content.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else if content.starts_with(b"%PDF-") {
        Some("pdf")
    } else {
        None
    }
}

fn is_sniffed(extension: &str) -> bool {
    matches!(extension, "png" | "jpg" | "gif" | "webp" | "pdf")
}

/// The `Content-Type` files with this extension are served with. Also what the API documents.
pub fn content_type(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "txt" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        "zip" => "application/zip",
        // Never `text/html` or `image/svg+xml`: those would run as a page of this site.
        _ => "application/octet-stream",
    }
}

fn is_image(extension: &str) -> bool {
    matches!(extension, "png" | "jpg" | "gif" | "webp")
}

// ----- uploads ----------------------------------------------------------------

/// Why an upload was refused. Messages are for the client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum UploadError {
    #[error("Expected Content-Type: multipart/form-data.")]
    NotMultipart,
    #[error("The file is too large.")]
    TooLarge,
    /// Not one part named `file`.
    #[error("{0}")]
    Malformed(&'static str),
    /// The file itself does not fit the field.
    #[error("{0}")]
    Rejected(String),
}

/// One uploaded file, not yet checked.
pub struct Upload {
    file_name: String,
    content: Bytes,
}

impl Upload {
    /// Read a `multipart/form-data` body with exactly one part, `file`, of at most `max_bytes`. Call it after the
    /// caller's permission was checked: nothing of the body is read before. The route needs a body limit of
    /// `max_bytes` + [`MULTIPART_OVERHEAD_BYTES`] ([`UploadRoutes`](crate::UploadRoutes)).
    pub async fn read(mut req: Request, max_bytes: usize) -> Result<Self, UploadError> {
        DefaultBodyLimit::max(max_bytes.saturating_add(MULTIPART_OVERHEAD_BYTES)).apply(&mut req);
        let mut parts = Multipart::from_request(req, &()).await.map_err(|_| UploadError::NotMultipart)?;
        const ONE_FILE: UploadError =
            UploadError::Malformed("Send exactly one file, in a part named `file`.");
        let mut part = parts.next_field().await.map_err(malformed)?.ok_or(ONE_FILE)?;
        if part.name() != Some(PART_NAME) {
            return Err(ONE_FILE);
        }
        let file_name = part.file_name().ok_or(ONE_FILE)?.to_owned();
        let mut content = Vec::new();
        while let Some(chunk) = part.chunk().await.map_err(malformed)? {
            if content.len() + chunk.len() > max_bytes {
                return Err(UploadError::TooLarge);
            }
            content.extend_from_slice(&chunk);
        }
        drop(part);
        if parts.next_field().await.map_err(malformed)?.is_some() {
            return Err(ONE_FILE);
        }
        Ok(Self { file_name, content: content.into() })
    }

    /// Check the file against `field` of `model` and give it a new key.
    pub fn check(self, model: &ModelMeta, field: &FieldMeta) -> Result<(MediaKey, Bytes), UploadError> {
        let reject = |m: String| Err(UploadError::Rejected(m));
        if self.content.is_empty() {
            return reject("The file is empty.".into());
        }
        if field.max_bytes.is_none_or(|max| self.content.len() > max.min(MAX_FILE_BYTES)) {
            return Err(UploadError::TooLarge);
        }
        let found = sniff(&self.content);
        let allowed = field.accept.join(", ");
        let extension = match field.kind {
            FieldKind::Image => match found.filter(|e| is_image(e) && field.accept.contains(e)) {
                Some(extension) => extension.to_owned(),
                None => return reject(format!("Not a supported image. Allowed: {allowed}.")),
            },
            FieldKind::File => {
                let given = self.file_name.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
                let given = if given == "jpeg" { "jpg".to_owned() } else { given };
                if !field.accept.contains(&given.as_str()) {
                    return reject(format!("This type of file is not allowed. Allowed: {allowed}."));
                }
                if is_sniffed(&given) && found != Some(given.as_str()) {
                    return reject(format!("The content is not a valid {given} file."));
                }
                given
            }
            _ => return reject("This field does not take files.".into()),
        };
        match MediaKey::new(model.slug, field.name, &self.file_name, &extension) {
            Some(key) => Ok((key, self.content)),
            None => reject("This file cannot be stored.".into()),
        }
    }
}

fn malformed(e: MultipartError) -> UploadError {
    // The route's own limit is wrapped too deeply for `status()` to see it.
    let mut cause: Option<&dyn std::error::Error> = Some(&e);
    let mut too_large = e.status() == StatusCode::PAYLOAD_TOO_LARGE;
    while let Some(error) = cause {
        too_large |= error.is::<http_body_util::LengthLimitError>();
        cause = error.source();
    }
    if too_large { UploadError::TooLarge } else { UploadError::Malformed("The multipart body is malformed.") }
}

impl From<UploadError> for ApiError {
    fn from(e: UploadError) -> Self {
        match e {
            UploadError::NotMultipart => ApiError::ExpectedMultipart,
            UploadError::TooLarge => ApiError::PayloadTooLarge,
            UploadError::Malformed(m) => ApiError::BadRequest(m.into()),
            UploadError::Rejected(m) => {
                let mut errors = caravel_core::ValidationErrors::new();
                errors.add(PART_NAME, m);
                ApiError::Validation(errors)
            }
        }
    }
}

// ----- storage ----------------------------------------------------------------

/// Where files are kept. Implement it for an object store; [`LocalStorage`] is a directory.
#[async_trait]
pub trait Storage: Send + Sync {
    /// Store a file completely or not at all.
    async fn put(&self, key: &MediaKey, content: Bytes) -> io::Result<()>;
    /// `None` if there is no such file.
    async fn get(&self, key: &MediaKey) -> io::Result<Option<Bytes>>;
    /// Deleting a file that does not exist is not an error.
    async fn delete(&self, key: &MediaKey) -> io::Result<()>;
}

/// A media directory on this machine. Several server processes need the same directory, e.g. a shared volume.
#[derive(Debug, Clone)]
pub struct LocalStorage {
    root: Arc<Path>,
}

impl LocalStorage {
    /// The directory is created by the first upload. Keep it outside anything another web server publishes.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into().into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, key: &MediaKey) -> PathBuf {
        let mut path = self.root.to_path_buf();
        path.extend(key.as_str().split('/'));
        path
    }
}

#[async_trait]
impl Storage for LocalStorage {
    async fn put(&self, key: &MediaKey, content: Bytes) -> io::Result<()> {
        let path = self.path(key);
        blocking(move || {
            let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
            std::fs::create_dir_all(dir)?;
            // Under another name until it is complete. The key is random, so nobody else uses this one.
            let partial = path.with_extension("partial");
            let written = (|| {
                let mut file = std::fs::File::create_new(&partial)?;
                file.write_all(&content)?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&partial, &path)
            })();
            if written.is_err() {
                let _ = std::fs::remove_file(&partial);
            }
            written
        })
        .await
    }

    async fn get(&self, key: &MediaKey) -> io::Result<Option<Bytes>> {
        let path = self.path(key);
        blocking(move || match std::fs::read(path) {
            Ok(content) => Ok(Some(content.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .await
    }

    async fn delete(&self, key: &MediaKey) -> io::Result<()> {
        let path = self.path(key);
        blocking(move || match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(io::Error::other)?
}

/// The stored files a record refers to.
pub fn files_of(model: &ModelMeta, record: &JsonMap) -> Vec<MediaKey> {
    model.fields.iter().filter(|f| f.kind.is_file()).filter_map(|f| key_of(record, f.name)).collect()
}

/// The file in one field of a record.
pub fn key_of(record: &JsonMap, field: &str) -> Option<MediaKey> {
    MediaKey::parse(record.get(field)?.as_str()?)
}

/// Delete files nothing refers to any more. The change that made them unused is already committed, so a failure is
/// logged and leaves the file behind.
pub async fn discard(storage: &dyn Storage, keys: impl IntoIterator<Item = MediaKey> + Send) {
    let keys: Vec<_> = keys.into_iter().collect();
    for key in keys {
        if let Err(error) = storage.delete(&key).await {
            tracing::warn!(%error, %key, "an unused media file could not be deleted");
        }
    }
}

// ----- serving ----------------------------------------------------------------

/// Who may keep a copy of a served file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// The answer depends on the caller: caches must ask again.
    Private,
    /// Anyone who knows the address may read it: caches keep it for a day.
    Public,
}

/// The response for a stored file; `None` if it does not exist.
///
/// Images are shown, everything else is a download. No file can run as a page of this site: its policy forbids
/// everything and puts it in a sandbox.
pub async fn serve(
    storage: &dyn Storage,
    key: &MediaKey,
    headers: &HeaderMap,
    visibility: Visibility,
) -> io::Result<Option<Response>> {
    let Some(content) = storage.get(key).await? else { return Ok(None) };
    let etag = key.etag();
    let mut res = if if_none_match(headers, &etag) {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut res = Body::from(content).into_response();
        let disposition = if is_image(key.extension()) { "inline" } else { "attachment" };
        let disposition = format!("{disposition}; filename=\"{}\"", key.file_name());
        for (name, value) in [
            (header::CONTENT_TYPE, content_type(key.extension())),
            (header::CONTENT_DISPOSITION, &disposition),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
        ] {
            res.headers_mut().insert(name, HeaderValue::from_str(value).map_err(io::Error::other)?);
        }
        res
    };
    let cache = match visibility {
        Visibility::Private => "private, no-cache",
        Visibility::Public => "public, max-age=86400",
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res.headers_mut().insert(header::ETAG, HeaderValue::from_str(&etag).map_err(io::Error::other)?);
    Ok(Some(res))
}

/// `GET {prefix}/{key}` for the files of exactly these `(model slug, field)` pairs, **without any permission
/// check**: whoever knows an address may read the file. Addresses cannot be guessed, but they can be passed on, and
/// they work whether or not the record is visible. Fields that are not listed answer 404.
///
/// The routes have no base layers of their own ([`apply_base_layers`](crate::apply_base_layers)).
pub fn public_router<S>(prefix: &str, storage: Arc<dyn Storage>, fields: &[(&str, &str)]) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let fields: Arc<[(String, String)]> =
        fields.iter().map(|(m, f)| ((*m).to_owned(), (*f).to_owned())).collect();
    let handler = move |UrlPath(raw): UrlPath<String>, headers: HeaderMap| {
        let (storage, fields) = (storage.clone(), fields.clone());
        async move {
            let key = MediaKey::parse(&raw)
                .filter(|k| fields.iter().any(|(m, f)| k.belongs_to(m, f)))
                .ok_or(ApiError::NotFound)?;
            match serve(&*storage, &key, &headers, Visibility::Public).await {
                Ok(res) => res.ok_or(ApiError::NotFound),
                Err(error) => {
                    tracing::error!(%error, %key, "a media file could not be read");
                    Err(ApiError::Internal)
                }
            }
        }
    };
    Router::new().route(&format!("{}/{{*key}}", prefix.trim_end_matches('/')), get(handler))
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use tower::ServiceExt;

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest of the picture";

    fn field(kind: FieldKind, accept: &'static [&'static str]) -> FieldMeta {
        FieldMeta {
            name: "cover",
            label: "Cover",
            kind,
            max_length: Some(200),
            max_digits: None,
            decimal_places: None,
            min_value: None,
            max_value: None,
            pattern: None,
            choices: &[],
            nullable: true,
            primary_key: false,
            auto: false,
            editable: false,
            blank: false,
            sortable: false,
            filterable: false,
            searchable: false,
            foreign_key: None,
            unique: false,
            max_bytes: Some(1000),
            accept,
        }
    }

    const POSTS: ModelMeta = ModelMeta {
        name: "Post",
        slug: "posts",
        verbose_name: "Post",
        verbose_name_plural: "Posts",
        fields: &[],
        unique_together: &[],
        full_text: None,
        nested: &[],
    };

    fn check(f: &FieldMeta, name: &str, content: &'static [u8]) -> Result<MediaKey, UploadError> {
        let upload = Upload { file_name: name.into(), content: Bytes::from_static(content) };
        upload.check(&POSTS, f).map(|(key, _)| key)
    }

    #[test]
    fn keys_round_trip_and_nothing_else_parses() {
        let hex = "0123456789abcdef0123456789abcdef";
        let good = format!("posts/cover/2026/12/{hex}-sunset.png");
        let key = MediaKey::parse(&good).unwrap();
        assert_eq!((key.as_str(), key.file_name()), (good.as_str(), "sunset.png"));
        for bad in [
            String::new(),
            format!("/posts/cover/2026/12/{hex}-a.png"),
            format!("../cover/2026/12/{hex}-a.png"),
            format!("posts/../2026/12/{hex}-a.png"),
            format!("posts/cover/2026/12/../{hex}-a.png"),
            format!("posts\\cover/2026/12/{hex}-a.png"),
            format!("posts/cover/2026/12/{hex}-a.b.png"),
            format!("posts/cover/2026/12/{hex}-a.partial/"),
            format!("posts/cover/2026/12/{hex}-a.png\0"),
            format!("posts/cover/2026/12/{hex}-ä.png"),
            format!("posts/cover/2026/12/{hex}.png"),
            format!("posts/cover/2026/12/{}-a.png", &hex[1..]),
            format!("posts/cover/2026/12/{}-a.png", hex.to_uppercase()),
            format!("posts/cover/26/12/{hex}-a.png"),
            format!("{}/cover/2026/12/{hex}-a.png", "p".repeat(200)),
        ] {
            assert_eq!(MediaKey::parse(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn client_file_names_are_reduced_to_a_harmless_part() {
        let f = field(FieldKind::Image, &["png"]);
        for (name, stored) in [
            ("My photo (1).PNG", "my-photo-1.png"),
            ("../../etc/passwd", "file.png"),
            ("../etc/passwd.png", "etc-passwd.png"),
            ("C:\\Users\\me\\x.png", "c-users-me-x.png"),
            ("shell.php.png", "shell-php.png"),
            ("a\"; filename=evil.html", "a-filename-evil.png"),
            ("عکس.png", "file.png"),
            ("", "file.png"),
            (".png", "file.png"),
        ] {
            let key = check(&f, name, PNG).unwrap();
            assert_eq!(key.file_name(), stored, "{name}");
            assert!(key.as_str().starts_with("posts/cover/20"), "{key}");
        }
        let long: &'static str = Box::leak("x".repeat(5000).into_boxed_str());
        assert!(check(&f, long, PNG).unwrap().as_str().len() <= MAX_KEY_CHARS);
        assert_ne!(check(&f, "a.png", PNG).unwrap(), check(&f, "a.png", PNG).unwrap());
    }

    #[test]
    fn images_are_recognised_by_content_not_by_name() {
        let f = field(FieldKind::Image, &["png", "jpg", "webp"]);
        assert!(check(&f, "really-a.gif", PNG).unwrap().as_str().ends_with("-really-a.png"));
        assert!(check(&f, "x", b"RIFF\x10\0\0\0WEBPVP8 ").unwrap().as_str().ends_with(".webp"));
        for (name, content) in [
            ("a.png", &b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"[..]),
            ("a.png", b"<html><script>alert(1)</script>"),
            ("a.png", b"MZ\x90\0"),
            ("a.png", b" \x89PNG\r\n\x1a\n"),
            ("a.webp", b"RIFF\x10\0\0\0WAVEfmt "),
            ("a.webp", b"RIFF"),
            ("a.pdf", b"%PDF-1.7"),
            ("a.gif", b"GIF89a: a real one, but this field does not list it"),
        ] {
            assert!(matches!(check(&f, name, content), Err(UploadError::Rejected(_))), "{name}");
        }
        assert!(matches!(check(&f, "a.png", b""), Err(UploadError::Rejected(_))));
        let big: &'static [u8] = Box::leak([PNG, &[0; 1000]].concat().into_boxed_slice());
        assert_eq!(check(&f, "a.png", big), Err(UploadError::TooLarge));
    }

    #[test]
    fn files_need_a_listed_extension_and_matching_content() {
        let f = field(FieldKind::File, &["pdf", "txt", "jpg"]);
        assert!(check(&f, "a.PDF", b"%PDF-1.7").is_ok());
        assert!(check(&f, "a.txt", b"<script>").is_ok(), "served as a plain text download");
        assert!(check(&f, "a.jpeg", b"\xff\xd8\xff\xe0").unwrap().as_str().ends_with(".jpg"));
        for (name, content) in [
            ("a.html", &b"<script>"[..]),
            ("a.pdf", b"<script>"),
            ("a.jpg", PNG),
            ("txt", b"no extension"),
            ("a.pdf.exe", b"%PDF-1.7"),
            ("a.txt ", b"a space is not part of the extension"),
        ] {
            assert!(matches!(check(&f, name, content), Err(UploadError::Rejected(_))), "{name}");
        }
        let text = field(FieldKind::String, &[]);
        assert!(check(&text, "a.png", PNG).is_err());
    }

    fn body(parts: &[(&str, &str, &[u8])]) -> Request {
        let mut body = Vec::new();
        for (headers, name, content) in parts {
            body.extend_from_slice(
                format!("--B\r\nContent-Disposition: form-data; name=\"{name}\"{headers}\r\n\r\n").as_bytes(),
            );
            body.extend_from_slice(content);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--B--\r\n");
        Request::builder()
            .method(Method::PUT)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap()
    }

    #[tokio::test]
    async fn a_body_is_exactly_one_bounded_file() {
        let name = "; filename=\"a.png\"";
        let read = Upload::read(body(&[(name, "file", b"1234")]), 4).await.ok().unwrap();
        assert_eq!((read.file_name.as_str(), &read.content[..]), ("a.png", &b"1234"[..]));

        let error = |r: Result<Upload, UploadError>| r.err().unwrap();
        assert_eq!(error(Upload::read(body(&[(name, "file", b"12345")]), 4).await), UploadError::TooLarge);
        let huge = vec![0; MULTIPART_OVERHEAD_BYTES + 100];
        assert_eq!(error(Upload::read(body(&[(name, "file", &huge)]), 4).await), UploadError::TooLarge);
        for parts in [
            vec![],
            vec![("", "file", "no file name")],
            vec![(name, "other", "1")],
            vec![(name, "file", "1"), (name, "file", "2")],
            vec![(name, "file", "1"), ("", "published", "true")],
        ] {
            let parts: Vec<_> = parts.into_iter().map(|(h, n, c)| (h, n, c.as_bytes())).collect();
            let e = error(Upload::read(body(&parts), 100).await);
            assert!(matches!(e, UploadError::Malformed(_)), "{e:?}");
        }
        let mut json = body(&[]);
        json.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        assert_eq!(error(Upload::read(json, 100).await), UploadError::NotMultipart);
        let mut cut = body(&[]);
        *cut.body_mut() =
            Body::from("--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\nabc");
        assert!(matches!(error(Upload::read(cut, 100).await), UploadError::Malformed(_)));
    }

    #[tokio::test]
    async fn a_directory_stores_complete_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let storage = LocalStorage::new(dir.path().join("media"));
        let key = MediaKey::new("posts", "cover", "a.png", "png").unwrap();
        assert_eq!(storage.get(&key).await.unwrap(), None);
        storage.delete(&key).await.unwrap();
        storage.put(&key, Bytes::from_static(PNG)).await.unwrap();
        assert_eq!(storage.get(&key).await.unwrap().unwrap(), PNG);
        let folder = storage.path(&key).parent().unwrap().to_owned();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "nothing partial is left");
        storage.delete(&key).await.unwrap();
        assert_eq!(storage.get(&key).await.unwrap(), None);

        // The target is a directory: the write fails and cleans up after itself.
        std::fs::create_dir(storage.path(&key)).unwrap();
        assert!(storage.put(&key, Bytes::from_static(PNG)).await.is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn the_public_route_serves_only_the_listed_fields_and_never_a_page() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(LocalStorage::new(dir.path()));
        let image = MediaKey::new("posts", "cover", "a.png", "png").unwrap();
        let page = MediaKey::new("posts", "attachment", "a.html", "html").unwrap();
        let hidden = MediaKey::new("invoices", "scan", "a.png", "png").unwrap();
        for key in [&image, &page, &hidden] {
            storage.put(key, Bytes::from_static(PNG)).await.unwrap();
        }
        std::fs::write(dir.path().join("secret.txt"), "x").unwrap();
        let app: Router = crate::apply_base_layers(public_router(
            "/media",
            storage,
            &[("posts", "cover"), ("posts", "attachment")],
        ));
        let get = |path: String, etag: Option<String>| {
            let mut req = Request::get(path);
            if let Some(etag) = etag {
                req = req.header(header::IF_NONE_MATCH, etag);
            }
            app.clone().oneshot(req.body(Body::empty()).unwrap())
        };

        let res = get(format!("/media/{image}"), None).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers();
        assert_eq!(h[header::CONTENT_TYPE], "image/png");
        assert_eq!(h[header::CONTENT_DISPOSITION], "inline; filename=\"a.png\"");
        assert_eq!(h[header::CONTENT_SECURITY_POLICY], "default-src 'none'; sandbox");
        assert_eq!(h["x-content-type-options"], "nosniff");
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=86400");
        let etag = h[header::ETAG].to_str().unwrap().to_owned();
        let res = get(format!("/media/{image}"), Some(etag)).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_MODIFIED);

        let res = get(format!("/media/{page}"), None).await.unwrap();
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/octet-stream");
        assert_eq!(res.headers()[header::CONTENT_DISPOSITION], "attachment; filename=\"a.html\"");

        for path in [
            format!("/media/{hidden}"),
            "/media/secret.txt".into(),
            "/media/".into(),
            "/media/posts/cover".into(),
            "/media/posts/cover/../../secret.txt".into(),
            "/media/..%2fsecret.txt".into(),
            "/media/%2e%2e/secret.txt".into(),
            format!("/media/{}", image.as_str().replace("-a.png", "-b.png")),
        ] {
            assert_eq!(get(path.clone(), None).await.unwrap().status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
