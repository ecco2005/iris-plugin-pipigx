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

The Rust helper now emits the verified `sort` key and can merge these page-source fields only when the caller supplies verified context. The authenticated comment browse handler is still not connected.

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

`pid` is the post ID, `prid` is the parent comment ID, and `next_cb` is omitted on the first page (the Java builder only adds it when non-empty). The plugin now has a tested endpoint-field builder for this exact mapping.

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
- `imgs` and `svideos` for comment media;
- reply collections such as `reply_reviews` / `subreview`.

The plugin parser already has separate response parsers for first-level comments, detail replies, and flat replies. The missing implementation work is to add the authenticated/encrypted comment HTTP request state, connect the `comments:<post_id>` folder to it, and cache comment media separately from the post's media rows.

## Implementation guardrail

Do not ship a request body assembled from guessed keys such as `post_id`, `rid`, `offset`, or `next_cb` just because similarly named response fields exist. Only `next_cb` and `offset` are verified response pagination keys here. Exact request keys must come from the APK request-builder source or a captured successful request/response pair.
