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

**Still unverified:** the exact JSON property names written by `z7.c.h`. The APK inspection workflow that prints `z7/c.java` has not yet passed its APK-download step. Keep this as a blocked mapping item rather than inventing field names.

## Flat reply call chain

`PostDetailViewModel.g0(postId, comment, cursor)` calls the comment repository method `l7.a.c(postId, comment.commentId, cursor)`, which is declared against `/review/flat_sub_reviews`. This endpoint returns `PostReviewListJson`, so the reply cursor is `next_cb`, not `offset`.

Verified positional arguments: post ID, parent comment ID, current `next_cb` cursor.

**Still unverified:** exact JSON property names emitted by `l7.a.c`.

## Nested/detail reply call chain

`PostDetailViewModel.a0(...)` and `CommentDetailModel` call `l7.a.b(context, commentId, postId, optionalCommentIds, status, mode, offset, source, extra, anchorId, depth)`, which produces the `CommentDetailJson` response used by the app's comment-detail UI.

The inspected call sites confirm the order of arguments and show the literal source value `"ct"` in one reply expansion path. The detail response advances with `offset`, and child-reply loading also stores an offset per parent comment.

**Still unverified:** exact JSON property names and the conditions selecting `sub_reviews` versus `sub_reviews_v3`; the request builder `l7.a.b` must be printed before implementing this body.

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
