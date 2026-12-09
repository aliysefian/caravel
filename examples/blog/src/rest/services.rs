//! Business rules, independent of HTTP.

use caravel_rest::RestError;

use crate::post;

/// A post may be published once, and only if it has content.
pub fn check_publishable(post: &post::Model) -> Result<(), RestError> {
    if post.published {
        return Err(RestError::Conflict("This post is already published.".into()));
    }
    if post.content.trim().is_empty() {
        return Err(RestError::field("content", "A post needs content before it can be published."));
    }
    Ok(())
}
