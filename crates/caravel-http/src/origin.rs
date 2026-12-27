//! Where did this request come from? One implementation, shared by the admin's session check and by HTML forms
//! (`caravel-web`), so the two cannot drift apart.

use axum::http::{HeaderMap, header};

/// `Origin` must be same-host (or explicitly trusted) when present. An absent `Origin` is accepted: non-browser
/// clients do not send one, and callers with a session still need its CSRF token.
pub fn origin_allowed(headers: &HeaderMap, trusted_origins: &[String]) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    if trusted_origins.iter().any(|t| t == origin) {
        return true;
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match (origin.split_once("://"), host) {
        (Some((_, o_host)), Some(h)) => o_host.eq_ignore_ascii_case(h),
        _ => false,
    }
}

/// Did a browser send this request on behalf of another site? For state-changing requests of **anonymous** callers,
/// who have no session and therefore no CSRF token to present. True when
///
/// * [`origin_allowed`] refuses the `Origin`, or
/// * `Sec-Fetch-Site` says `cross-site` and the `Origin` was not explicitly trusted, or
/// * there is no `Origin` and `Sec-Fetch-Site` names another origin (`cross-site` or `same-site`).
///
/// A request with neither header is not from a current browser and is let through, as there is nobody to protect:
/// it carries no ambient credentials.
pub fn is_cross_site(headers: &HeaderMap, trusted_origins: &[String]) -> bool {
    if !origin_allowed(headers, trusted_origins) {
        return true;
    }
    let site = headers.get("sec-fetch-site").map(|v| v.as_bytes().to_ascii_lowercase());
    let origin = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok());
    match (site.as_deref(), origin) {
        (Some(b"cross-site"), Some(o)) => !trusted_origins.iter().any(|t| t == o),
        (Some(b"cross-site" | b"same-site"), None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderName, HeaderValue};

    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| {
                (
                    HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    HeaderValue::from_bytes(v.as_bytes()).unwrap(),
                )
            })
            .collect()
    }

    const HOST: (&str, &str) = ("host", "localhost:8000");

    #[test]
    fn origin_rules() {
        let trusted = ["https://admin.example.com".to_owned()];
        for (origin, ok) in [
            ("http://localhost:8000", true),
            ("http://LOCALHOST:8000", true),
            ("https://admin.example.com", true),
            ("http://localhost:8001", false),
            ("http://evil.test", false),
            ("http://localhost:8000.evil.test", false),
            ("https://admin.example.com.evil.test", false),
            ("null", false),
            ("", false),
            ("\u{ff}", false),
        ] {
            assert_eq!(origin_allowed(&headers(&[HOST, ("origin", origin)]), &trusted), ok, "{origin:?}");
        }
        assert!(origin_allowed(&headers(&[HOST]), &trusted), "no Origin is allowed");
        assert!(!origin_allowed(&headers(&[("origin", "http://localhost:8000")]), &trusted), "no Host");
    }

    #[test]
    fn cross_site_rules() {
        let trusted = ["https://www.example.com".to_owned()];
        let own = ("origin", "http://localhost:8000");
        let cases: &[(&[(&str, &str)], bool)] = &[
            (&[HOST], false),
            (&[HOST, own], false),
            (&[HOST, own, ("sec-fetch-site", "same-origin")], false),
            (&[HOST, ("sec-fetch-site", "same-origin")], false),
            (&[HOST, ("sec-fetch-site", "none")], false),
            (&[HOST, ("origin", "https://www.example.com"), ("sec-fetch-site", "cross-site")], false),
            (&[HOST, ("origin", "http://evil.test")], true),
            (&[HOST, ("origin", "null")], true),
            (&[HOST, ("sec-fetch-site", "cross-site")], true),
            (&[HOST, ("sec-fetch-site", "Cross-Site")], true),
            (&[HOST, ("sec-fetch-site", "same-site")], true),
            // Same host over another scheme: the browser knows better than the host comparison.
            (&[HOST, own, ("sec-fetch-site", "cross-site")], true),
        ];
        for (pairs, refused) in cases {
            assert_eq!(is_cross_site(&headers(pairs), &trusted), *refused, "{pairs:?}");
        }
    }
}
