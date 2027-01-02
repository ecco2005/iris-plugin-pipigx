//! Verified endpoint-specific JSON fields for Pipi Gaoxiao comment APIs.
//!
//! These helpers contain fields recovered from the supplied Android APK.
//! Device/account metadata and encryption are added by the shared authenticated
//! HTTP pipeline in `feed::activity_request_body`.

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

/// Page-source values consumed by Android's `d1.a.i(JSONObject, Object)`.
#[derive(Clone, Copy, Debug)]
pub struct ReviewsV2PageSource<'a> {
    /// PageSourceBean.from, written as `from_page`.
    pub from_page: Option<&'a str>,
    /// PageSourceBean.page, written as `cur_page`.
    pub cur_page: Option<&'a str>,
    /// True for fullplayer/fullplayerdetail, or reviewdetail opened from one.
    pub root_is_fullplayer: bool,
    /// PageSourceBean.getIsBodan() == 1 changes `from` to `playlist`.
    pub from_playlist: bool,
}

/// Merge exactly the optional fields emitted by Android's shared page-source
/// helper. If the caller has no PageSourceBean, it should pass None.
pub fn merge_page_source_fields(fields: &mut Value, context: ReviewsV2PageSource<'_>) {
    if let Some(value) = context.from_page.filter(|value| !value.is_empty()) {
        fields["from_page"] = json!(value);
    }
    if let Some(value) = context.cur_page.filter(|value| !value.is_empty()) {
        fields["cur_page"] = json!(value);
    }
    if context.root_is_fullplayer {
        fields["root_page"] = json!("fullplayer");
    }
    if context.from_playlist {
        fields["from"] = json!("playlist");
    }
}

/// Parameters recovered from Android's `z7.c.i` builder for
/// `/review/reviewsV2` (called through `z7.c.h`).
#[derive(Clone, Copy, Debug)]
pub struct ReviewsV2Request<'a> {
    pub post_id: u64,
    pub page: i32,
    pub next_cb: Option<&'a str>,
    pub review_ids: &'a [u64],
    pub sort: &'a str,
    pub page_source: Option<ReviewsV2PageSource<'a>>,
    pub first_page_fullplayer: bool,
    pub last_rid: Option<u64>,
    pub jump_to_rid: Option<u64>,
    pub pre_rid: Option<u64>,
}

/// Build the APK-confirmed fields for `/review/reviewsV2`.
///
/// Cursor precedence mirrors Android exactly: `pre_rid` > `last_rid` >
/// non-empty `next_cb`. `jump_to_rid` is independent. The Honor SDK
/// constant resolves to the literal key `sort`.
pub fn reviews_v2_fields(request: ReviewsV2Request<'_>) -> Value {
    let mut fields = json!({
        "pid": request.post_id,
        "page": request.page,
        "sort": request.sort,
        "scenes_type": 3,
        "audio": 1,
    });
    if let Some(context) = request.page_source {
        merge_page_source_fields(&mut fields, context);
    }
    if let Some(id) = request.pre_rid.filter(|id| *id > 0) {
        fields["pre_rid"] = json!(id);
    } else if let Some(id) = request.last_rid.filter(|id| *id > 0) {
        fields["last_rid"] = json!(id);
    } else if let Some(cursor) = request.next_cb.filter(|cursor| !cursor.is_empty()) {
        fields["next_cb"] = json!(cursor);
    }
    if let Some(id) = request.jump_to_rid.filter(|id| *id > 0) {
        fields["jump_to_rid"] = json!(id);
    }
    if request.first_page_fullplayer {
        fields["action"] = json!("fullplayer");
    }
    if !request.review_ids.is_empty() {
        fields["rids"] = json!(request.review_ids);
    }
    fields
}

/// Parameters confirmed in Android's `l7.a.b` builder for
/// `/review/sub_reviews_v3`.
#[derive(Clone, Copy, Debug)]
pub struct SubReviewsV3Request<'a> {
    pub post_id: u64,
    pub parent_comment_id: u64,
    pub status: u64,
    pub get_post: i32,
    pub offset: u64,
    pub from: &'a str,
    pub review_ids: &'a [u64],
    pub sort: &'a str,
    pub page_source: Option<ReviewsV2PageSource<'a>>,
    pub second_level_comment_id: Option<u64>,
    pub page: i32,
}

/// Build the known request-specific fields for `/review/sub_reviews_v3`.
///
/// `pid`, `prid`, `status`, `getpost`, `offset`, `from`, `sort`,
/// `audio`, and `scenes_type` follow the APK builder. `rids` is sent only
/// when non-empty; `psid` and `page` are sent together only for a positive
/// second-level comment ID.
pub fn sub_reviews_v3_fields(request: SubReviewsV3Request<'_>) -> Value {
    let mut fields = json!({
        "pid": request.post_id,
        "prid": request.parent_comment_id,
        "status": request.status,
        "getpost": request.get_post,
        "offset": request.offset,
        "from": request.from,
        "sort": request.sort,
        "audio": 1,
        "scenes_type": 3,
    });
    if !request.review_ids.is_empty() {
        fields["rids"] = json!(request.review_ids);
    }
    if let Some(context) = request.page_source {
        merge_page_source_fields(&mut fields, context);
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
    fn reviews_v2_first_page_maps_confirmed_fields() {
        let fields = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 0,
            next_cb: Some(""),
            review_ids: &[7, 8],
            sort: "hot",
            page_source: None,
            first_page_fullplayer: true,
            last_rid: None,
            jump_to_rid: None,
            pre_rid: None,
        });
        assert_eq!(fields["pid"], json!(123));
        assert_eq!(fields["page"], json!(0));
        assert_eq!(fields["sort"], json!("hot"));
        assert_eq!(fields["scenes_type"], json!(3));
        assert_eq!(fields["audio"], json!(1));
        assert_eq!(fields["action"], json!("fullplayer"));
        assert_eq!(fields["rids"], json!([7, 8]));
        assert!(fields.get("next_cb").is_none());
    }

    #[test]
    fn reviews_v2_first_page_without_target_review_omits_rids() {
        let fields = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 0,
            next_cb: None,
            review_ids: &[],
            sort: "hot",
            page_source: None,
            first_page_fullplayer: true,
            last_rid: None,
            jump_to_rid: None,
            pre_rid: None,
        });
        assert_eq!(fields["action"], json!("fullplayer"));
        assert!(fields.get("rids").is_none());
    }

    #[test]
    fn reviews_v2_cursor_precedence_matches_android_builder() {
        let fields = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 2,
            next_cb: Some("next"),
            review_ids: &[],
            sort: "hot",
            page_source: None,
            first_page_fullplayer: false,
            last_rid: Some(20),
            jump_to_rid: Some(30),
            pre_rid: Some(10),
        });
        assert_eq!(fields["pre_rid"], json!(10));
        assert_eq!(fields["jump_to_rid"], json!(30));
        assert!(fields.get("last_rid").is_none());
        assert!(fields.get("next_cb").is_none());

        let last = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 3,
            next_cb: Some("next"),
            review_ids: &[],
            sort: "new",
            page_source: None,
            first_page_fullplayer: false,
            last_rid: Some(20),
            jump_to_rid: None,
            pre_rid: None,
        });
        assert_eq!(last["last_rid"], json!(20));
        assert!(last.get("next_cb").is_none());
    }

    #[test]
    fn reviews_v2_normal_comment_pagination_uses_next_cb_without_anchor_ids() {
        let fields = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 1,
            next_cb: Some("opaque"),
            review_ids: &[],
            sort: "hot",
            page_source: None,
            first_page_fullplayer: false,
            last_rid: None,
            jump_to_rid: None,
            pre_rid: None,
        });
        assert_eq!(fields["next_cb"], json!("opaque"));
        assert_eq!(fields["sort"], json!("hot"));
        assert!(fields.get("action").is_none());
        assert!(fields.get("rids").is_none());
    }

    #[test]
    fn reviews_v2_merges_only_verified_page_source_fields() {
        let fields = reviews_v2_fields(ReviewsV2Request {
            post_id: 123,
            page: 0,
            next_cb: None,
            review_ids: &[],
            sort: "hot",
            page_source: Some(ReviewsV2PageSource {
                from_page: Some("fullplayer"),
                cur_page: Some("reviewdetail"),
                root_is_fullplayer: true,
                from_playlist: true,
            }),
            first_page_fullplayer: false,
            last_rid: None,
            jump_to_rid: None,
            pre_rid: None,
        });
        assert_eq!(fields["from_page"], json!("fullplayer"));
        assert_eq!(fields["cur_page"], json!("reviewdetail"));
        assert_eq!(fields["root_page"], json!("fullplayer"));
        assert_eq!(fields["from"], json!("playlist"));
    }

    #[test]
    fn flat_replies_first_page_omits_empty_cursor() {
        assert_eq!(
            flat_sub_reviews_fields(123, 456, None),
            json!({"pid":123,"prid":456})
        );
        assert_eq!(
            flat_sub_reviews_fields(123, 456, Some("")),
            json!({"pid":123,"prid":456})
        );
    }

    #[test]
    fn flat_replies_next_page_preserves_opaque_cursor() {
        assert_eq!(
            flat_sub_reviews_fields(123, 456, Some("opaque-next-cursor")),
            json!({"pid":123,"prid":456,"next_cb":"opaque-next-cursor"})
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
            sort: "ct",
            page_source: None,
            second_level_comment_id: Some(40),
            page: 1,
        });
        assert_eq!(fields["pid"], json!(10));
        assert_eq!(fields["prid"], json!(20));
        assert_eq!(fields["status"], json!(2));
        assert_eq!(fields["getpost"], json!(0));
        assert_eq!(fields["offset"], json!(30));
        assert_eq!(fields["from"], json!(""));
        assert_eq!(fields["sort"], json!("ct"));
        assert_eq!(fields["rids"], json!([31, 32]));
        assert_eq!(fields["audio"], json!(1));
        assert_eq!(fields["scenes_type"], json!(3));
        assert_eq!(fields["psid"], json!(40));
        assert_eq!(fields["page"], json!(1));
    }

    #[test]
    fn sub_reviews_v3_omits_optional_fields_when_not_present() {
        let fields = sub_reviews_v3_fields(SubReviewsV3Request {
            post_id: 10,
            parent_comment_id: 20,
            status: 0,
            get_post: 0,
            offset: 0,
            from: "",
            review_ids: &[],
            sort: "ct",
            page_source: None,
            second_level_comment_id: None,
            page: 0,
        });
        assert!(fields.get("rids").is_none());
        assert!(fields.get("psid").is_none());
        assert!(fields.get("page").is_none());
    }
}
