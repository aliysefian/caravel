use sha2::{Digest, Sha256};

use crate::JsonMap;

/// Strong validator for a record: SHA-256 of its JSON serialisation, truncated to
/// 128 bits and hex-encoded. Two reads of an unchanged row yield the same value;
/// any field change yields a different one. Not quoted (the HTTP layer adds quotes).
pub fn etag(record: &JsonMap) -> String {
    use std::fmt::Write;
    let json = serde_json::to_string(record).unwrap_or_default();
    Sha256::digest(json.as_bytes()).iter().take(16).fold(String::with_capacity(32), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn stable_and_sensitive() {
        let a = json!({"id": 1, "t": "x"}).as_object().unwrap().clone();
        let b = json!({"id": 1, "t": "y"}).as_object().unwrap().clone();
        assert_eq!(etag(&a), etag(&a.clone()));
        assert_ne!(etag(&a), etag(&b));
        assert_eq!(etag(&a).len(), 32);
    }
}
