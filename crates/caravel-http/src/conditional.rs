use axum::http::{HeaderMap, header};

/// Whether an `If-None-Match` header matches the current quoted ETag.
///
/// GET uses weak comparison, so both `"tag"` and `W/"tag"` match. Invalid
/// header items are ignored; `*` matches any existing representation.
pub fn if_none_match(headers: &HeaderMap, quoted_etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|value| value.to_str().ok()).any(|line| {
        line.split(',').any(|item| {
            let item = item.trim();
            item == "*" || item.strip_prefix("W/").unwrap_or(item) == quoted_etag
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_lists_wildcards_and_weak_tags() {
        for value in ["\"abc\"", "W/\"abc\"", "\"other\", W/\"abc\"", "*"] {
            let mut headers = HeaderMap::new();
            headers.insert(header::IF_NONE_MATCH, value.parse().unwrap());
            assert!(if_none_match(&headers, "\"abc\""), "{value}");
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, "\"other\"".parse().unwrap());
        assert!(!if_none_match(&headers, "\"abc\""));
    }
}
