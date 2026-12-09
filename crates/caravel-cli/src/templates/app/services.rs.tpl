//! Business rules, independent of HTTP. Called from the views.

pub fn normalize_title(title: &str) -> String {
    title.trim().to_owned()
}
