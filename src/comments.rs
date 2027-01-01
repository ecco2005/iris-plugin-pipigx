//! Verified endpoint-specific JSON fields for Pipi Gaoxiao comment APIs.
//!
//! These helpers intentionally contain only the fields proven by the Android
//! request builder. Device/account metadata and encryption are added by the
//! shared authenticated HTTP pipeline in `feed::activity_request_body`.

use iris_plugin_sdk::serde_json::{Value, json};

/// Build the request-specific fields for `/review/flat_sub_reviews`.
///
/// Android's `l7.a.c(postId, parentCommentId, nextCb)` writes:
/// - `pid`: post ID
/// - `prid`: parent/root comment ID
/// - `next_cb`: only when a non-empty cursor is available
pub fn flat_sub_reviews_fields(
    post_id: u64,
    parent_comment_id: u64,
    next_cb: Option<&str>,
) -> Value {
    let mut fields = json!({
        "pid": post_id,
        "prid": parent_comment_id,
    });
    if let Some(cursor) = next_cb.filter(|cursor| !cursor.is_empty()) {
        fields["next_cb"] = json!(cursor);
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_replies_first_page_omits_empty_cursor() {
        assert_eq!(
            flat_sub_reviews_fields(123, 456, None),
            json!({"pid": 123, "prid": 456})
        );
        assert_eq!(
            flat_sub_reviews_fields(123, 456, Some("")),
            json!({"pid": 123, "prid": 456})
        );
    }

    #[test]
    fn flat_replies_next_page_preserves_opaque_cursor() {
        assert_eq!(
            flat_sub_reviews_fields(123, 456, Some("opaque-next-cursor")),
            json!({
                "pid": 123,
                "prid": 456,
                "next_cb": "opaque-next-cursor"
            })
        );
    }
}
