//! Verified endpoint-specific JSON fields for Pipi Gaoxiao comment APIs.
//!
//! These helpers intentionally contain only fields proven by the Android
//! request builders. Device/account metadata and encryption are added by the
//! shared authenticated HTTP pipeline in `feed::activity_request_body`.

use iris_plugin_sdk::serde_json::{Value, json};

/// Build the request-specific fields for `/review/flat_sub_reviews`.
///
/// Android's `l7.a.c(postId, parentCommentId, nextCb)` writes `pid`, `prid`,
/// and adds `next_cb` only when a non-empty cursor is available.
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

/// Parameters confirmed in Android's `l7.a.b` builder for
/// `/review/sub_reviews_v3`.
///
/// The third-party static field used for `sdk_context_value` is not resolved
/// yet. Keep its key explicit and optional until that constant is confirmed;
/// never guess it as `type`, `source`, or another field name.
#[derive(Clone, Copy, Debug)]
pub struct SubReviewsV3Request<'a> {
    pub post_id: u64,
    pub parent_comment_id: u64,
    pub status: u64,
    pub get_post: i32,
    pub offset: u64,
    pub from: &'a str,
    pub review_ids: &'a [u64],
    pub sdk_context_key: Option<&'a str>,
    pub sdk_context_value: &'a str,
    pub second_level_comment_id: Option<u64>,
    pub page: i32,
}

/// Build the known request-specific fields for `/review/sub_reviews_v3`.
///
/// `pid`, `prid`, `status`, `getpost`, `offset`, and `from` are always sent;
/// `rids` is sent only when non-empty; `psid` and `page` are sent together
/// only for a positive second-level comment ID. The optional SDK key maps the
/// obfuscated `com.hihonor...a.E1` constant once recovered.
pub fn sub_reviews_v3_fields(request: SubReviewsV3Request<'_>) -> Value {
    let mut fields = json!({
        "pid": request.post_id,
        "prid": request.parent_comment_id,
        "status": request.status,
        "getpost": request.get_post,
        "offset": request.offset,
        "from": request.from,
        "audio": 1,
        "scenes_type": 3,
    });
    if !request.review_ids.is_empty() {
        fields["rids"] = json!(request.review_ids);
    }
    if let Some(key) = request.sdk_context_key.filter(|key| !key.is_empty()) {
        fields[key] = json!(request.sdk_context_value);
    }
    if let Some(comment_id) = request.second_level_comment_id.filter(|id| *id > 0) {
        fields["psid"] = json!(comment_id);
        fields["page"] = json!(request.page);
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

    #[test]
    fn sub_reviews_v3_maps_confirmed_fields_and_optional_lists() {
        let fields = sub_reviews_v3_fields(SubReviewsV3Request {
            post_id: 10,
            parent_comment_id: 20,
            status: 2,
            get_post: 0,
            offset: 30,
            from: "",
            review_ids: &[31, 32],
            sdk_context_key: None,
            sdk_context_value: "ct",
            second_level_comment_id: Some(40),
            page: 1,
        });
        assert_eq!(fields["pid"], json!(10));
        assert_eq!(fields["prid"], json!(20));
        assert_eq!(fields["status"], json!(2));
        assert_eq!(fields["getpost"], json!(0));
        assert_eq!(fields["offset"], json!(30));
        assert_eq!(fields["from"], json!(""));
        assert_eq!(fields["rids"], json!([31, 32]));
        assert_eq!(fields["audio"], json!(1));
        assert_eq!(fields["scenes_type"], json!(3));
        assert_eq!(fields["psid"], json!(40));
        assert_eq!(fields["page"], json!(1));
        assert!(fields.get("type").is_none());
        assert!(fields.get("source").is_none());
    }

    #[test]
    fn sub_reviews_v3_adds_sdk_constant_only_when_key_is_known() {
        let fields = sub_reviews_v3_fields(SubReviewsV3Request {
            post_id: 10,
            parent_comment_id: 20,
            status: 0,
            get_post: 0,
            offset: 0,
            from: "",
            review_ids: &[],
            sdk_context_key: Some("verified_sdk_key"),
            sdk_context_value: "ct",
            second_level_comment_id: None,
            page: 0,
        });
        assert_eq!(fields["verified_sdk_key"], json!("ct"));
        assert!(fields.get("rids").is_none());
        assert!(fields.get("psid").is_none());
        assert!(fields.get("page").is_none());
    }
}
