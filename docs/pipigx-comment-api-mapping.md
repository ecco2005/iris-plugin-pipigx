# Pipi Gaoxiao comment API mapping

This note records the request call chain recovered from the supplied Pipi Gaoxiao APK (the plugin's current User-Agent identifies the inspected client as 2.99.425). It deliberately distinguishes verified Java call arguments from JSON key names that have not yet been recovered. Do not turn the argument labels below into HTTP body keys until the request-builder source confirms them.

## Confirmed service routes and response DTOs

| Use | Service method | Route | Response DTO | Pagination field |
|---|---|---|---|---|
| First-level comments | `PostDetailService.postReviewList(JSONObject)` | `/review/reviewsV2` | `PostReviewListJson` | `next_cb` |
| Thread/detail replies | `CommentService.loadCommentDetail(JSONObject)` | `/review/sub_reviews` | `CommentDetailJson` | `offset` |
| Thread/detail replies (v3) | `CommentService.loadCommentDetailV3(JSONObject)` | `/review/sub_reviews_v3` | `CommentDetailJson` | `offset` |
| Flat replies | `CommentService.loadFlatSubReviews(JSONObject)` | `/review/flat_sub_reviews` | `PostReviewListJson` | `next_cb` |

The first-level/flat response DTO exposes `list`, `more`, `next_cb`, and `pre_rid`. The detail DTO exposes `child_reviews`, `preview`, `list`, `more`, `offset`, `post`, `remain`, and `disable_reply_off`.

## First-level comment call chain

1. `ActivityPostComment` obtains the post ID via `getPostId()`.
2. Its first-page loader calls `PostDetailViewModel.m0(activity, postId, d2(), true)`.
3. `PostDetailViewModel.m0(context, postId, reviewIds, firstPage)` delegates to `z7.c.h(context, postId, 0, "", reviewIds, sort, firstPage, 0L, 0L)`.
4. The subsequent-page method `PostDetailViewModel.O(context, postId, anchorId)` delegates to `z7.c.h(context, postId, currentPage, next_cb, null, sort, false, 0L, anchorId)`.
5. The result is modelled as `PostReviewListJson`; the view model stores `nextCB` and `more`.

Verified positional meanings: post ID; page index; current `next_cb`; an optional list of review IDs; current sort value; first-page/reload boolean; and two trailing long values (zero on the initial call, the final anchor value supplied on the later call).

The APK's concrete `z7.c.i` request builder (called by `z7.c.h`) now confirms these direct JSON fields for `/review/reviewsV2`:

| JSON key | Exact behavior |
|---|---|
| `pid` | post ID (the same `TombstoneParser.keyProcessId` constant used by the confirmed `pid` field on other comment endpoints) |
| `page` | page index, including `0` on the first page |
| `pre_rid` | emitted when the final anchor argument is positive; takes precedence over the other cursors |
| `last_rid` | otherwise emitted when the previous-anchor argument is positive |
| `next_cb` | otherwise emitted only when the cursor is non-empty |
| `jump_to_rid` | emitted when the jump/anchor argument is positive |
| `scenes_type` | constant `3` |
| `action` | `"fullplayer"` only when the first-page/full-player boolean is true |
| `audio` | constant `1` |
| `rids` | review ID list, only when non-empty |

The APK inspection now resolves both previously unknown pieces:

- `com.hihonor.adsdk.adsconversiontools.report.c.a.E1` is the literal JSON key `sort` (the Honor SDK source declares `E1 = "sort"`).
- `d1.a.i(json, obj)` resolves a `PageSourceBean` and conditionally adds `from_page` = bean.from and `cur_page` = bean.page. It adds `root_page: "fullplayer"` when page is `fullplayer` or `fullplayerdetail`, or when page is `reviewdetail` opened from either full-player page. If `getIsBodan() == 1`, it also sets `from: "playlist"`.

The Rust helper emits the verified `sort` key and can merge page-source fields only when the caller supplies verified context. The plugin now connects each post's `comments:<post_id>` folder to the encrypted `/review/reviewsV2` request, parses the first-level list, and exposes comment image/video assets as separate Iris entries. It carries the returned `next_cb` into the next request.

The latest APK trace confirms the normal comment request's sort-selection logic in `PostDetailViewModel`: it passes `sortInfo.sort` when a `ReviewsSortConfig.SortInfo` is selected, otherwise it falls back to `f29519p`, which is explicitly initialized to `"hot"`. `ActivityPostComment` extends `PostCommentParentActivity` and calls `m0(this, postId, d2(), true)` for its initial request. The `m0` signature confirms its third argument is `List<Long>` (the request builder's `rids`), not the sort value; the selected sort comes from the ViewModel's sort-info field. The initial boolean maps to `action="fullplayer"`; subsequent-page `O(...)` calls pass `false`. The plugin now sends `sort="hot"` and the first-page action only for page zero. The APK body for `ActivityPostComment.d2()` is now confirmed: it starts with an empty `ArrayList` and adds `getReviewId()` only when that value is positive. Thus `rids` is an optional target-review selector, not a required comment-list parameter. The plugin's generic `comments:<post_id>` folder has no selected target review, so it correctly omits `rids`. Run #23 also confirmed the normal `ActivityPostComment` scroll-pagination call is `c2().O(activity, postId, 0L)`: the final anchor argument is zero on that path. Normal later-page requests therefore advance using the saved `page` and `next_cb` values without sending anchor IDs; the plugin's `next_cb`-only pagination matches this behavior.

## Flat reply call chain

`PostDetailViewModel.g0(postId, comment, cursor)` calls the comment repository method `l7.a.c(postId, comment.commentId, cursor)`, which is declared against `/review/flat_sub_reviews`. This endpoint returns `PostReviewListJson`, so the reply cursor is `next_cb`, not `offset`.

Verified positional arguments: post ID, parent comment ID, current `next_cb` cursor.

The APK's concrete builder writes these request fields:

```json
{
  "pid": 123456,
  "prid": 987654,
  "next_cb": "opaque-cursor"
}
```

`pid` is the post ID, `prid` is the parent comment ID, and `next_cb` is omitted on the first page (the Java builder only adds it when non-empty). The plugin has a tested endpoint-field builder for this exact mapping. Comment entries are navigable folders (`comment:<post_id>:<comment_id>`); opening one submits the encrypted flat-reply request and parses the returned `PostReviewListJson`. Reply media is exposed as separate playable entries, and `next_cb` is retained for reply pagination. Video payloads are collected even when the same comment also contains images; both object-keyed and array-shaped video collections are handled, with duplicate media IDs suppressed. Comment-video entries also expose direct-video and original-post copy actions. Parser regression tests cover mixed image/video comments, and a page-builder test covers playable/shareable comment-video entries. Nested replies can be opened recursively through the same folder route, but their real-world depth/response behavior still needs device validation.

## Nested/detail reply call chain

`PostDetailViewModel.a0(...)` and `CommentDetailModel` call `l7.a.b(context, commentId, postId, optionalCommentIds, status, mode, offset, source, extra, anchorId, depth)`. The builder calls `CommentService.loadCommentDetailV3`, so this path uses `/review/sub_reviews_v3` and returns `CommentDetailJson`.

The exact confirmed request-body mapping from `l7.a.b` is:

| JSON key | Java argument/value |
|---|---|
| `pid` | post ID (`j12`) |
| `prid` | parent/root comment ID (`j11`) |
| `status` | `j13` |
| `getpost` | `i11` |
| `offset` | `j14` |
| `from` | `str2` |
| `rids` | `list`, only when non-empty |
| `audio` | constant `1` |
| `psid` | `j15`, only when positive |
| `page` | `i12`, only when `j15` is positive |
| `scenes_type` | constant `3` |
| unresolved SDK constant | `str`; one call site supplies `"ct"` |

The Honor SDK constant is confirmed as `sort`. This builder also calls `d1.a.i`, so the optional page-source fields described above are merged when a PageSourceBean is available. The call sites show that the normal thread/detail response advances with `offset`, and child-reply loading stores an offset per parent comment.

## Comment model fields already used by the parser

The APK's `CommentBean` serialization includes:
- `id` / `_id` for the comment identifier;
- `mid` and `mname` for author identity/name;
- `review` for comment text;
- `prid` and `psid` for parent/second-level comment relationships;
- `imgs` paired with the `videos` map for media attached to the comment itself;
- `simgs` paired with the separate `svideos` map for source/quoted-comment media;
- `subreviewcnt`, `subreview`, and `reply_reviews` for reply-count / reply-list information.

The parser now consumes both media buckets independently. It joins image-side video markers to the corresponding bucket's video map, then also retains standalone video-map entries that have no image placeholder. Media IDs are de-duplicated across both buckets so the same asset is not shown twice. When a reply count is absent, the parser can derive it from either `subreview` or `reply_reviews`.

The plugin parser already has separate response parsers for first-level comments, detail replies, and flat replies. Implemented in the current PR: encrypted request continuations exist for first-level comments and flat replies; comment and reply media are cached independently from the post's own media rows. Remaining validation is to confirm the server's actual response shape, media resolution, cursor progression, and nested-reply behavior in Iris on a real device. The sort default, first-page action, optional `rids` rule, and normal next-page cursor behavior are now mapped from the APK.

## Implementation guardrail

Do not ship a request body assembled from guessed keys such as `post_id`, `rid`, `offset`, or `next_cb` just because similarly named response fields exist. Only `next_cb` and `offset` are verified response pagination keys here. Exact request keys must come from the APK request-builder source or a captured successful request/response pair. For `/review/reviewsV2`, include `rids` only when a positive target review ID is actually present; a generic post-comments listing omits it.
