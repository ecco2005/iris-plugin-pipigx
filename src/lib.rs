//! Pipi Gaoxiao share-link resolver and minimal media browser for Iris.
mod auth;
mod comments;
mod crypto;
mod feed;
mod parser;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use iris_plugin_sdk::ui::{self, ModalBuilder};
use iris_plugin_sdk::{
    api::{
        RemoteResource, SourceEntryKind, SourceErrorKind,
        v2::{
            ErrorCode, Generation, HostCommand, HostEvent, Id,
            source::{BreadcrumbItem, EntryActionSpec, MediaDetails, SourceEntry, SourcePage},
            task::{CredentialBucket, Task},
            task_result::{HttpResult, ReadResult, StoreRead, StoreWrite},
        },
    },
    client::{Host, completed},
    serde_json::{Value, json},
    source::{StreamBuilder, source_error},
};

const ACCOUNT_MODAL_ID: &str = "pipigx.account";

const SOURCE_ID: &str = "share";
const SHARE_API_URL: &str = "https://h5.pipigx.com/ppapi/share/fetch_content";
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const READ_CHUNK_BYTES: u32 = 256 * 1024;
const USER_AGENT: &str =
    "Mozilla/5.0 (Linux; Android 14; K) AppleWebKit/537.36 Chrome/132.0.0.0 Mobile Safari/537.36";

#[derive(Default)]
pub struct Plugin {
    windows: BTreeMap<Id, WindowState>,
}

#[derive(Default)]
struct WindowState {
    generation: Generation,
    pending: BTreeMap<Id, PendingRequest>,
    crypto: Option<crypto::CryptoSession>,
    guest: Option<feed::GuestIdentity>,
    feed_session_id: Option<String>,
    feed_tab: Option<String>,
    waterfall_tags: Vec<feed::NavigatorTag>,
    waterfall_tags_loaded: bool,
    /// Upstream cursor and exact root page to restore when leaving comments/personal pages.
    feed_cursor: Option<String>,
    recommendation_page: Option<SourcePage>,
    feed_media: BTreeMap<String, feed::FeedMedia>,
    comment_preview_batches: BTreeMap<Id, CommentPreviewBatch>,
    account_loaded: bool,
    account_logged_in: bool,
    secret_pending: BTreeMap<Id, SecretContinuation>,
    history_pending: BTreeMap<Id, HistoryContinuation>,
    history_write_dirty: bool,
    play_history: Vec<feed::FeedMedia>,
    history_loaded: bool,
}

fn reset_recommendation_session(state: &mut WindowState) {
    state.feed_session_id = None;
    state.feed_cursor = None;
    state.recommendation_page = None;
    state.feed_media.clear();
    state.comment_preview_batches.clear();
}

struct SecretContinuation {
    request_id: Id,
    identity: feed::PendingIdentity,
    direction: String,
    next_cursor: String,
    folder_id: Option<String>,
    tab: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryTaskKind {
    Read,
    Write,
}

struct HistoryContinuation {
    request_id: Option<Id>,
    kind: HistoryTaskKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivityKind {
    LikedPosts,
    LikedReviews,
    Favorites,
    MarkEye,
    Following,
}

struct PendingRequest {
    request_id: Id,
    kind: PendingKind,
    stream: Option<Id>,
    body: Vec<u8>,
    response_headers: Vec<(String, String)>,
}

struct CommentPreviewBatch {
    page: SourcePage,
    queued_posts: VecDeque<String>,
    in_flight: usize,
}

enum PendingKind {
    GuestRegister {
        identity: feed::PendingIdentity,
        direction: String,
        next_cursor: String,
        folder_id: Option<String>,
        tab: String,
    },
    HotConfig {
        direction: String,
        next_cursor: String,
        folder_id: Option<String>,
        tab: String,
    },
    RecommendFeed {
        next_cursor: String,
        folder_id: Option<String>,
        tab: String,
    },
    PlaylistCatalog {
        offset: u64,
    },
    PlaylistFolder {
        folder_id: String,
        title: String,
        page_index: u32,
    },
    LiveSquare {
        append: bool,
    },
    LiveStreamUri {
        media: feed::FeedMedia,
    },
    Resolve {
        referer: String,
        post_id: String,
        media_id: Option<String>,
    },
    BrowseShare {
        referer: String,
        post_id: String,
        mid: Option<String>,
    },
    PasswordLogin {
        identity: feed::PendingIdentity,
    },
    PersonalList {
        kind: ActivityKind,
        folder_id: String,
        title: String,
        cursor: String,
    },
    Comments {
        post_id: String,
        page_index: u32,
    },
    CommentReplies {
        post_id: String,
        parent_comment_id: String,
        page_index: u32,
    },
    CommentPreview {
        batch_id: Id,
        post_id: String,
    },
    FavoriteMutation {
        added: bool,
        post_id: String,
    },
    CopyImage,
}

impl Plugin {
    pub fn on_event<H: Host>(
        &mut self,
        host: &mut H,
        event: HostEvent<Value>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        match event {
            HostEvent::WorkspaceChanged { .. } => {
                // Merely reopening the Browse sidebar must not fetch a new feed.
                // Recommendation updates are explicit through the top-bar Refresh menu.
                Ok(Vec::new())
            }
            HostEvent::WindowClosed { window } => {
                self.windows.remove(&window);
                Ok(Vec::new())
            }
            HostEvent::Shutdown => {
                self.windows.clear();
                Ok(Vec::new())
            }
            HostEvent::Window {
                window,
                generation,
                body,
            } => {
                let state = self.windows.entry(window).or_default();
                if state.generation != generation {
                    state.pending.clear();
                    state.secret_pending.clear();
                    state.history_pending.clear();
                    state.account_loaded = false;
                    state.generation = generation;
                }
                match *body {
                    HostEvent::ResolveUrl { request_id, url } => {
                        Self::begin_resolve(host, state, request_id, url)
                    }
                    HostEvent::SourceEntryAction {
                        source_id,
                        action_id,
                        ..
                    } if source_id == feed::SOURCE_ID && action_id == feed::REFRESH_ACTION_ID => {
                        reset_recommendation_session(state);
                        Ok(vec![HostCommand::RefreshSource {
                            source_id: feed::SOURCE_ID.to_owned(),
                        }])
                    }
                    HostEvent::SourceEntryAction {
                        source_id,
                        action_id,
                        ..
                    } if source_id == feed::SOURCE_ID && action_id == feed::ACCOUNT_ACTION_ID => {
                        Ok(vec![Self::account_modal(state)])
                    }
                    HostEvent::SourceEntryAction {
                        source_id,
                        action_id,
                        entry_id,
                        ..
                    } if source_id == feed::SOURCE_ID
                        && (action_id == feed::FAVORITE_ACTION_ID
                            || action_id == feed::UNFAVORITE_ACTION_ID) =>
                    {
                        let Some(media) = state.feed_media.get(&entry_id).cloned() else {
                            return Ok(vec![ui::toast("收藏操作已失效，请刷新列表后重试")]);
                        };
                        if !state.account_logged_in {
                            return Ok(vec![
                                ui::toast("收藏需要登录皮皮搞笑账号，登录后可与手机 App 同步"),
                                Self::account_modal(state),
                            ]);
                        }
                        Self::begin_favorite_mutation(
                            host,
                            state,
                            &media.post_id,
                            action_id == feed::FAVORITE_ACTION_ID,
                        )
                    }
                    HostEvent::SourceEntryAction {
                        source_id,
                        action_id,
                        entry_id,
                        ..
                    } if source_id == feed::SOURCE_ID && action_id == feed::COMMENTS_ACTION_ID => {
                        if let Some(media) = state.feed_media.get(&entry_id) {
                            Ok(vec![HostCommand::OpenSourceFolder {
                                source_id: feed::SOURCE_ID.to_owned(),
                                folder_id: Some(format!(
                                    "{}{}",
                                    feed::COMMENTS_FOLDER_PREFIX,
                                    media.post_id
                                )),
                            }])
                        } else {
                            Ok(vec![ui::toast("评论入口已失效，请刷新列表后重试")])
                        }
                    }
                    HostEvent::SourceEntryAction {
                        source_id,
                        action_id,
                        entry_id,
                        ..
                    } if (source_id == feed::SOURCE_ID || source_id == SOURCE_ID)
                        && (action_id == feed::SHARE_VIDEO_ACTION_ID
                            || action_id == feed::COPY_IMAGE_ACTION_ID
                            || action_id == feed::SHARE_POST_ACTION_ID) =>
                    {
                        if let Some(media) = state.feed_media.get(&entry_id) {
                            let (share_text, message) = match action_id.as_str() {
                                feed::SHARE_POST_ACTION_ID => (
                                    media.referer.clone(),
                                    "已复制原帖链接；直链无法播放时可使用此链接",
                                ),
                                feed::SHARE_VIDEO_ACTION_ID
                                    if media.kind == parser::MediaKind::Video
                                        && !media.url.trim().is_empty() =>
                                {
                                    (media.url.clone(), "已复制视频直链")
                                }
                                feed::COPY_IMAGE_ACTION_ID
                                    if media.kind == parser::MediaKind::Image
                                        && !media.url.trim().is_empty() =>
                                {
                                    return Self::begin_copy_image(
                                        host,
                                        state,
                                        media.url.clone(),
                                        media.referer.clone(),
                                    );
                                }
                                _ => {
                                    return Ok(vec![ui::toast(
                                        "此操作与媒体类型不匹配，或媒体地址不可用",
                                    )]);
                                }
                            };
                            Ok(vec![
                                HostCommand::CopyToClipboard { text: share_text },
                                ui::toast(message),
                            ])
                        } else {
                            Ok(vec![ui::toast("分享链接已失效，请刷新列表后重试")])
                        }
                    }
                    HostEvent::ModalSubmit { id, values, action } if id == ACCOUNT_MODAL_ID => {
                        match action.as_deref() {
                            Some("logout") => Self::logout_account(host, state),
                            None => {
                                let phone =
                                    values.get("phone").map(String::as_str).unwrap_or("").trim();
                                let password =
                                    values.get("password").map(String::as_str).unwrap_or("");
                                let region = values
                                    .get("region_code")
                                    .map(String::as_str)
                                    .unwrap_or("86");
                                let region_code = match region.parse::<u32>() {
                                    Ok(code) if code > 0 && code <= 999 => code,
                                    _ => return Ok(vec![ui::toast("国家/地区区号无效")]),
                                };
                                if phone.is_empty() || !phone.bytes().all(|b| b.is_ascii_digit()) {
                                    return Ok(vec![ui::toast("请输入有效的手机号")]);
                                }
                                if password.is_empty() {
                                    return Ok(vec![ui::toast("请输入皮皮搞笑账号密码")]);
                                }
                                Self::begin_password_login(
                                    host,
                                    state,
                                    phone,
                                    password,
                                    region_code,
                                )
                            }
                            Some(_) => Ok(vec![ui::toast("不支持这个账号操作")]),
                        }
                    }
                    HostEvent::SourceBrowse {
                        request_id,
                        source_id,
                        folder_id,
                        query,
                        page,
                        filters,
                    } => {
                        if source_id == feed::SOURCE_ID {
                            // The single visible source handles both the recommendation feed
                            // and pasted share links. Keep the share parser behind the source's
                            // search field instead of allocating a second top-level source.
                            if folder_id.is_none() {
                                if let Some(share_url) = query
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    return Self::begin_share_browse(
                                        host,
                                        state,
                                        request_id,
                                        share_url.to_owned(),
                                    );
                                }
                            }
                            if folder_id.as_deref() == Some(feed::ACCOUNT_ENTRY_ID) {
                                return Ok(vec![Self::account_modal(state)]);
                            }
                            if folder_id.as_deref() == Some(feed::HISTORY_FOLDER_ID) {
                                return Self::begin_history_browse(host, state, request_id);
                            }
                            if folder_id.as_deref() == Some(feed::LIKED_FOLDER_ID) {
                                return Ok(vec![HostCommand::ProvideSourcePage {
                                    request_id,
                                    page: Box::new(feed::build_liked_categories_page()),
                                }]);
                            }
                            if let Some(folder) = folder_id.as_deref() {
                                if let Some((_, _, _)) = feed::parse_playlist_folder_id(folder) {
                                    state.feed_tab = Some("播单".to_owned());
                                    return Self::begin_feed_browse(
                                        host,
                                        state,
                                        request_id,
                                        "down",
                                        page.clone().unwrap_or_default(),
                                        Some(folder.to_owned()),
                                    );
                                }
                                if let Some(post_id) =
                                    folder.strip_prefix(feed::COMMENTS_FOLDER_PREFIX)
                                {
                                    return Self::begin_comments_browse(
                                        host,
                                        state,
                                        request_id,
                                        post_id,
                                        page.as_deref(),
                                    );
                                }
                                if let Some(rest) = folder.strip_prefix("comment:") {
                                    let mut parts = rest.splitn(2, ':');
                                    if let (Some(post_id), Some(parent_id)) =
                                        (parts.next(), parts.next())
                                    {
                                        return Self::begin_comment_replies(
                                            host,
                                            state,
                                            request_id,
                                            post_id,
                                            parent_id,
                                            page.as_deref(),
                                        );
                                    }
                                }
                                let activity = match folder {
                                    feed::LIKED_POSTS_FOLDER_ID => {
                                        Some((ActivityKind::LikedPosts, "我的点赞 · 帖子"))
                                    }
                                    feed::LIKED_REVIEWS_FOLDER_ID => {
                                        Some((ActivityKind::LikedReviews, "我的点赞 · 评论"))
                                    }
                                    feed::FAVORITES_FOLDER_ID => {
                                        Some((ActivityKind::Favorites, "收藏"))
                                    }
                                    feed::MARK_EYE_FOLDER_ID => {
                                        Some((ActivityKind::MarkEye, "插眼"))
                                    }
                                    feed::FOLLOWING_FOLDER_ID => {
                                        Some((ActivityKind::Following, "关注"))
                                    }
                                    _ => None,
                                };
                                if let Some((kind, title)) = activity {
                                    return Self::begin_personal_list(
                                        host,
                                        state,
                                        request_id,
                                        kind,
                                        folder.to_owned(),
                                        title,
                                        page.as_deref(),
                                    );
                                }
                                if folder != feed::REFRESH_FOLDER_ID {
                                    return Ok(vec![source_error(
                                        request_id,
                                        "皮皮搞笑个人列表没有这个子目录",
                                        SourceErrorKind::Config,
                                        None,
                                    )]);
                                }
                            }
                            if folder_id.is_none() {
                                let category_selection =
                                    filters.get(feed::FEED_TAB_FILTER_ID).map(String::as_str);
                                // Refresh is an option in 分类. Preserve the active category
                                // when that action is selected instead of treating it as a feed tab.
                                let selected_tab =
                                    if category_selection == Some(feed::REFRESH_ACTION_ID) {
                                        state
                                            .feed_tab
                                            .as_deref()
                                            .map(|tab| feed::normalize_feed_selection(Some(tab)))
                                            .unwrap_or_else(|| "推荐".to_owned())
                                    } else {
                                        feed::normalize_feed_selection(
                                            category_selection.or(state.feed_tab.as_deref()),
                                        )
                                    };
                                if category_selection == Some(feed::REFRESH_ACTION_ID) {
                                    reset_recommendation_session(state);
                                    state.feed_tab = Some(selected_tab.clone());
                                    if selected_tab == "直播" {
                                        return Self::begin_live_square(host, state, request_id, 0, None);
                                    }
                                    if selected_tab == "播单" {
                                        return Self::begin_feed_browse(
                                            host,
                                            state,
                                            request_id,
                                            "down",
                                            "0".to_owned(),
                                            None,
                                        );
                                    }
                                    return match feed::feed_page_request(&selected_tab, None) {
                                        Ok((direction, next_cursor)) => Self::begin_feed_browse(
                                            host,
                                            state,
                                            request_id,
                                            direction,
                                            next_cursor,
                                            None,
                                        ),
                                        Err(message) => Ok(vec![source_error(
                                            request_id,
                                            message,
                                            SourceErrorKind::Config,
                                            None,
                                        )]),
                                    };
                                }
                                match filters.get(feed::PERSONAL_FILTER_ID).map(String::as_str) {
                                    Some(feed::ACCOUNT_ACTION_ID) => {
                                        let page = state
                                            .recommendation_page
                                            .clone()
                                            .unwrap_or_else(|| {
                                                feed::build_feed_page_with_tags(
                                                    Vec::new(),
                                                    state
                                                        .feed_cursor
                                                        .clone()
                                                        .unwrap_or_else(|| "down:1".to_owned()),
                                                    None,
                                                    state.account_logged_in,
                                                    &selected_tab,
                                                    &state.waterfall_tags,
                                                )
                                                .0
                                            });
                                        return Ok(vec![
                                            HostCommand::ProvideSourcePage {
                                                request_id,
                                                page: Box::new(page),
                                            },
                                            Self::account_modal(state),
                                        ]);
                                    }
                                    Some("likes") => {
                                        return Ok(vec![HostCommand::ProvideSourcePage {
                                            request_id,
                                            page: Box::new(feed::build_liked_categories_page()),
                                        }]);
                                    }
                                    Some("favorites") => {
                                        return Self::begin_personal_list(
                                            host,
                                            state,
                                            request_id,
                                            ActivityKind::Favorites,
                                            feed::FAVORITES_FOLDER_ID.to_owned(),
                                            "收藏",
                                            page.as_deref(),
                                        );
                                    }
                                    Some("history") => {
                                        return Self::begin_history_browse(host, state, request_id);
                                    }
                                    Some("mark_eye") => {
                                        return Self::begin_personal_list(
                                            host,
                                            state,
                                            request_id,
                                            ActivityKind::MarkEye,
                                            feed::MARK_EYE_FOLDER_ID.to_owned(),
                                            "插眼",
                                            page.as_deref(),
                                        );
                                    }
                                    Some("following") => {
                                        return Self::begin_personal_list(
                                            host,
                                            state,
                                            request_id,
                                            ActivityKind::Following,
                                            feed::FOLLOWING_FOLDER_ID.to_owned(),
                                            "关注",
                                            page.as_deref(),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            let selected_tab = feed::normalize_feed_selection(
                                filters
                                    .get(feed::FEED_TAB_FILTER_ID)
                                    .map(String::as_str)
                                    .or(state.feed_tab.as_deref()),
                            );
                            // Returning from a comment/reply page (or revisiting the root)
                            // restores the exact root snapshot and its row IDs/media cache.
                            // Only a category change, a new window, or the explicit Refresh
                            // menu action should discard this snapshot.
                            if folder_id.is_none()
                                && page.as_deref().is_none_or(str::is_empty)
                                && state.feed_tab.as_deref() == Some(selected_tab.as_str())
                            {
                                if selected_tab != "播单" {
                                    if let Some(cached_page) = state.recommendation_page.clone() {
                                        return Ok(vec![HostCommand::ProvideSourcePage {
                                            request_id,
                                            page: Box::new(cached_page),
                                        }]);
                                    }
                                }
                            }
                            if should_reset_recommendation_session(
                                folder_id.as_deref(),
                                page.as_deref(),
                            ) || state.feed_tab.as_deref() != Some(selected_tab.as_str())
                            {
                                reset_recommendation_session(state);
                            }
                            state.feed_tab = Some(selected_tab.clone());
                            if selected_tab == "直播" {
                                return Self::begin_live_square(
                                    host,
                                    state,
                                    request_id,
                                    0,
                                    page.as_deref().filter(|cursor| !cursor.is_empty()),
                                );
                            }
                            if selected_tab == "播单" {
                                let offset = page
                                    .as_deref()
                                    .filter(|value| !value.is_empty())
                                    .and_then(|value| value.parse::<u64>().ok())
                                    .unwrap_or(0);
                                return Self::begin_feed_browse(
                                    host,
                                    state,
                                    request_id,
                                    "down",
                                    offset.to_string(),
                                    None,
                                );
                            }
                            match recommendation_page_request(state, page.as_deref()) {
                                Ok((direction, next_cursor)) => Self::begin_feed_browse(
                                    host,
                                    state,
                                    request_id,
                                    direction,
                                    next_cursor,
                                    folder_id,
                                ),
                                Err(message) => Ok(vec![source_error(
                                    request_id,
                                    message,
                                    SourceErrorKind::Config,
                                    None,
                                )]),
                            }
                        } else if source_id != SOURCE_ID {
                            Ok(vec![source_error(
                                request_id,
                                "未知的皮皮搞笑播放源",
                                SourceErrorKind::Config,
                                None,
                            )])
                        } else if folder_id.is_some() {
                            Ok(vec![source_error(
                                request_id,
                                "请返回分享入口并粘贴皮皮搞笑分享链接",
                                SourceErrorKind::Config,
                                None,
                            )])
                        } else if let Some(share_url) = query
                            .map(|value| value.trim().to_owned())
                            .filter(|value| !value.is_empty())
                        {
                            Self::begin_share_browse(host, state, request_id, share_url)
                        } else {
                            Ok(vec![HostCommand::ProvideSourcePage {
                                request_id,
                                page: Box::new(build_prompt_page()),
                            }])
                        }
                    }
                    HostEvent::SourceResolve {
                        request_id,
                        entry_id,
                        ..
                    } => {
                        if let Some(media) = state.feed_media.get(&entry_id).cloned() {
                            if let Some(mid) = media
                                .media_id
                                .strip_prefix("live-mid:")
                                .and_then(|value| value.parse::<u64>().ok())
                            {
                                return Self::begin_live_stream_resolution(
                                    host,
                                    state,
                                    request_id,
                                    media,
                                    mid,
                                );
                            }
                            let history_commands =
                                Self::record_played_media(host, state, media.clone());
                            let kind = match media.kind {
                                parser::MediaKind::Video => SourceEntryKind::Video,
                                parser::MediaKind::Image => SourceEntryKind::Photo,
                            };
                            let resource = RemoteResource {
                                url: media.url.clone(),
                                headers: vec![
                                    ("User-Agent".into(), USER_AGENT.into()),
                                    ("Referer".into(), media.referer.clone()),
                                ],
                                origin_grant: None,
                            };
                            let cover = media.cover.as_ref().map(|url| RemoteResource {
                                url: url.clone(),
                                headers: vec![("Referer".into(), media.referer.clone())],
                                origin_grant: None,
                            });
                            let mut commands = vec![
                                StreamBuilder::direct_http(resource)
                                    .title(media.title)
                                    .kind(kind)
                                    .details(MediaDetails {
                                        creator: media.author,
                                        cover,
                                        ..MediaDetails::default()
                                    })
                                    .into_command(request_id),
                            ];
                            commands.extend(history_commands);
                            Ok(commands)
                        } else {
                            let Some(rest) = entry_id.strip_prefix("asset:") else {
                                return Ok(vec![source_error(
                                    request_id,
                                    "不支持的皮皮搞笑媒体条目",
                                    SourceErrorKind::Config,
                                    None,
                                )]);
                            };
                            let parts: Vec<_> = rest.split(':').collect();
                            if parts.len() < 4
                                || parts[0].is_empty()
                                || !parts[0].bytes().all(|b| b.is_ascii_digit())
                                || !parts[2].bytes().all(|b| b.is_ascii_digit())
                            {
                                Ok(vec![source_error(
                                    request_id,
                                    "媒体条目 ID 无效",
                                    SourceErrorKind::Config,
                                    None,
                                )])
                            } else {
                                let post_id = parts[0];
                                let mid = parts[1];
                                let media_id = parts[2];
                                let referer = canonical_referer(post_id, mid);
                                Self::begin_resolve_selected(
                                    host,
                                    state,
                                    request_id,
                                    referer,
                                    Some(media_id.to_owned()),
                                )
                            }
                        }
                    }
                    HostEvent::Completed {
                        operation_id,
                        result,
                        ..
                    } => Self::complete(host, state, operation_id, result),
                    _ => Ok(Vec::new()),
                }
            }
            _ => Ok(Vec::new()),
        }
    }

    fn begin_resolve<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        referer: String,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        Self::begin_resolve_selected(host, state, request_id, referer, None)
    }

    fn begin_resolve_selected<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        referer: String,
        media_id: Option<String>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let referer = match parser::normalize_share_url(&referer) {
            Ok(value) => value,
            Err(message) => {
                return Ok(vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let (post_id, _) = match parser::extract_post_identity(&referer) {
            Ok(value) => value,
            Err(message) => {
                return Ok(vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let body = share_request_body(&post_id, &referer);
        Self::begin_http(
            host,
            state,
            request_id,
            SHARE_API_URL,
            "https://h5.pipigx.com".to_owned(),
            referer.clone(),
            body,
            PendingKind::Resolve {
                post_id,
                referer,
                media_id,
            },
        )
    }

    fn begin_share_browse<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        referer: String,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let referer = match parser::normalize_share_url(&referer) {
            Ok(value) => value,
            Err(_) => {
                // This source does not require login, so Iris does not render auth_hint.
                // Return the guidance in the visible breadcrumb instead of an empty/error page.
                return Ok(vec![HostCommand::ProvideSourcePage {
                    request_id,
                    page: Box::new(build_prompt_page_with_hint(
                        "此处不支持关键词搜索。请在搜索框粘贴完整的皮皮搞笑视频或图集分享链接，再按 Enter。",
                    )),
                }]);
            }
        };
        let (post_id, mid) = match parser::extract_post_identity(&referer) {
            Ok(value) => value,
            Err(_) => {
                return Ok(vec![HostCommand::ProvideSourcePage {
                    request_id,
                    page: Box::new(build_prompt_page_with_hint(
                        "分享链接格式不正确。请粘贴完整的皮皮搞笑视频或图集分享链接。",
                    )),
                }]);
            }
        };
        let body = share_request_body(&post_id, &referer);
        Self::begin_http(
            host,
            state,
            request_id,
            SHARE_API_URL,
            "https://h5.pipigx.com".to_owned(),
            referer.clone(),
            body,
            PendingKind::BrowseShare {
                referer,
                post_id,
                mid,
            },
        )
    }

    fn begin_feed_browse<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        direction: &str,
        next_cursor: String,
        folder_id: Option<String>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("初始化皮皮搞笑加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let tab = state.feed_tab.clone().unwrap_or_else(|| "推荐".to_owned());
        if state.guest.is_none() && !state.account_loaded {
            state.account_loaded = true;
            let identity = match feed::random_uuid_and_did(host) {
                Ok(identity) => identity,
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("创建皮皮搞笑身份失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            };
            let operation_id = match host.submit(&Task::SecretRead {
                bucket: CredentialBucket::Plugin,
                key: "pipigx-account".into(),
            }) {
                Ok(operation_id) => operation_id,
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("读取已保存的皮皮账号失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            };
            state.secret_pending.insert(
                operation_id,
                SecretContinuation {
                    request_id,
                    identity,
                    direction: direction.to_owned(),
                    next_cursor,
                    folder_id,
                    tab: tab.clone(),
                },
            );
            return Ok(Vec::new());
        }
        if state.guest.is_none() {
            let identity = match feed::random_uuid_and_did(host) {
                Ok(identity) => identity,
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("创建皮皮搞笑游客身份失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            };
            return Self::begin_guest_register(
                host,
                state,
                request_id,
                identity,
                direction,
                next_cursor,
                folder_id,
                &tab,
            );
        }
        Self::begin_recommend_feed(
            host,
            state,
            request_id,
            direction,
            next_cursor,
            folder_id,
            &tab,
        )
    }

    fn begin_guest_register<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        identity: feed::PendingIdentity,
        direction: &str,
        next_cursor: String,
        folder_id: Option<String>,
        tab: &str,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let timestamp = match feed::timestamp_ms(host) {
            Ok(timestamp) => timestamp,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取 Iris 系统时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let body = feed::guest_request_body(&identity, timestamp);
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/account/register_guest", feed::API_BASE),
            body,
            PendingKind::GuestRegister {
                identity,
                direction: direction.to_owned(),
                next_cursor,
                folder_id,
                tab: tab.to_owned(),
            },
            0,
        )
    }

    fn begin_password_login<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        phone: &str,
        password: &str,
        region_code: u32,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        // Android uses the current device identity, mid, and token for the login
        // request. Reuse the active guest/account session rather than creating a
        // new device id only for this login attempt.
        let guest = match state.guest.as_ref() {
            Some(guest) => guest.clone(),
            None => {
                return Ok(vec![ui::toast(
                    "皮皮搞笑游客会话尚未初始化，请先打开推荐列表再登录".to_owned(),
                )]);
            }
        };
        let identity = feed::PendingIdentity {
            uuid: guest.uuid.clone(),
            did: guest.did.clone(),
        };
        let timestamp = match feed::timestamp_ms(host) {
            Ok(timestamp) => timestamp,
            Err(error) => {
                return Ok(vec![ui::toast(format!("读取登录时间失败：{error:?}"))]);
            }
        };
        let body =
            feed::password_login_request_body(phone, password, region_code, &guest, timestamp);
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![ui::toast(format!(
                        "初始化皮皮搞笑加密会话失败：{error:?}"
                    ))]);
                }
            }
        }
        // AccountService.login is transformed by the native OkHttp interceptor:
        // app/device metadata is injected, then the JSON is wrapped in XCP/AES.
        Self::begin_encrypted_http(
            host,
            state,
            Id(0),
            &format!("{}/account/login", feed::API_BASE),
            body,
            PendingKind::PasswordLogin { identity },
            guest.mid,
        )
    }

    fn account_modal(state: &WindowState) -> HostCommand {
        let mut modal = ModalBuilder::new(ACCOUNT_MODAL_ID, "皮皮搞笑账号")
            .subtitle(if state.account_logged_in {
                "当前已登录。填写另一个手机号可切换账号；也可以退出登录。密码只在本次请求中使用。"
            } else {
                "使用皮皮搞笑手机号和密码登录，启用账号个性化推荐。密码不会保存到插件配置中。"
            })
            .input("phone", "手机号", "", "输入绑定皮皮搞笑的手机号")
            .secret_input("password", "登录密码", "输入皮皮搞笑账号密码")
            .select_pairs(
                "region_code",
                Some("国家/地区区号".to_owned()),
                "86",
                [
                    ("86", "中国大陆 +86"),
                    ("65", "新加坡 +65"),
                    ("1", "美国/加拿大 +1"),
                    ("852", "中国香港 +852"),
                    ("886", "中国台湾 +886"),
                ],
                None,
            )
            .label(
                "短信验证码登录暂未开放：官方流程需要数美安全验证，当前 Iris 插件无法承载该验证码网页。",
                true,
                false,
            )
            .submit_label("密码登录");
        if state.account_logged_in {
            let mid = state.guest.as_ref().map(|g| g.mid).unwrap_or_default();
            modal = modal
                .status(format!("账号已登录 · ID {mid}"), None)
                .secondary_action("logout", "退出登录");
        }
        modal.into_command()
    }

    fn logout_account<H: Host>(
        host: &mut H,
        state: &mut WindowState,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        state.guest = None;
        state.account_logged_in = false;
        state.account_loaded = true;
        reset_recommendation_session(state);
        let saved = host.submit(&Task::SecretWrite {
            bucket: CredentialBucket::Plugin,
            key: "pipigx-account".into(),
            value: None,
        });
        let mut commands = vec![
            ui::close_modal(Some(ACCOUNT_MODAL_ID.to_owned())),
            ui::toast("已退出皮皮搞笑账号，改用游客推荐"),
            HostCommand::RefreshSource {
                source_id: feed::SOURCE_ID.to_owned(),
            },
        ];
        if let Err(error) = saved {
            commands.push(ui::toast(format!(
                "本次已退出，但清除保存令牌失败：{error:?}"
            )));
        }
        Ok(commands)
    }

    fn complete_secret_read<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        result: Value,
        pending: SecretContinuation,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let saved = completed::<Value>(result).ok().and_then(|value| {
            value
                .get("store_value")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        if let Some(raw) = saved {
            if let Ok(account) = feed::parse_account_secret(&raw, pending.identity.clone()) {
                state.guest = Some(account);
                state.account_logged_in = true;
                return Self::begin_recommend_feed(
                    host,
                    state,
                    pending.request_id,
                    &pending.direction,
                    pending.next_cursor,
                    pending.folder_id,
                    &pending.tab,
                );
            }
        }
        state.account_logged_in = false;
        Self::begin_guest_register(
            host,
            state,
            pending.request_id,
            pending.identity,
            &pending.direction,
            pending.next_cursor,
            pending.folder_id,
            &pending.tab,
        )
    }

    fn begin_hot_config<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        direction: &str,
        next_cursor: String,
        folder_id: Option<String>,
        tab: &str,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑会话尚未建立，无法读取首页热配置",
                SourceErrorKind::Network,
                None,
            )]);
        };
        // Android m7.a.b(manufacturer) calls ConfigService.getConfigHot;
        // its Retrofit route is /config/get_hot_config and the body contains
        // only the manufacturer key before the shared XCP request interceptor.
        let body = json!({"manufacturer": "Google"}).to_string();
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/config/get_hot_config", feed::API_BASE),
            body,
            PendingKind::HotConfig {
                direction: direction.to_owned(),
                next_cursor,
                folder_id,
                tab: tab.to_owned(),
            },
            guest.mid,
        )
    }

    fn begin_recommend_feed<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        direction: &str,
        next_cursor: String,
        folder_id: Option<String>,
        tab: &str,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("初始化皮皮搞笑加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        if state.feed_session_id.is_none() {
            match feed::random_session_id(host) {
                Ok(session_id) => state.feed_session_id = Some(session_id),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("创建推荐流会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑游客会话尚未建立，请重新打开推荐源",
                SourceErrorKind::Network,
                None,
            )]);
        };
        if let Some(folder) = folder_id.as_deref() {
            if let Some((fid, mid, title)) = feed::parse_playlist_folder_id(folder) {
                return Self::begin_playlist_folder(
                    host,
                    state,
                    request_id,
                    folder,
                    &title,
                    fid,
                    mid,
                    &next_cursor,
                );
            }
        }
        if tab == "播单" {
            let offset = next_cursor.parse::<u64>().unwrap_or(0);
            return Self::begin_playlist_catalog(host, state, request_id, offset);
        }
        let session_id = state
            .feed_session_id
            .as_deref()
            .ok_or(ErrorCode::BadState)?;
        // Fetch the native HomeTabConfig once before the first recommendation
        // request so all server-defined waterfall channels are available in
        // the 分类 selector, not just after a user somehow selects one.
        if !state.waterfall_tags_loaded {
            return Self::begin_hot_config(
                host,
                state,
                request_id,
                direction,
                next_cursor,
                folder_id,
                tab,
            );
        }
        if tab == "皮友拍" {
            let Some(tag) = state
                .waterfall_tags
                .iter()
                .find(|tag| tag.title == "皮友拍" && tag.is_waterfall())
                .cloned()
            else {
                return Ok(vec![source_error(
                    request_id,
                    "热配置中没有找到皮友拍对应的 waterfall NavigatorTag",
                    SourceErrorKind::Config,
                    None,
                )]);
            };
            let selection = tag.selection_value();
            state.feed_tab = Some(selection.clone());
            return Self::begin_recommend_feed(
                host,
                state,
                request_id,
                direction,
                next_cursor,
                folder_id,
                &selection,
            );
        }
        let waterfall_tag = feed::NavigatorTag::from_selection_value(tab);
        if tab == "皮友拍" && waterfall_tag.is_none() {
            return Ok(vec![source_error(
                request_id,
                "皮友拍是服务端动态 waterfall 分类；尚未取得该条 NavigatorTag，已阻止回退到普通推荐",
                SourceErrorKind::Config,
                None,
            )]);
        }
        let body = if let Some(tag) = waterfall_tag.as_ref() {
            match feed::waterfall_request_body(tag, direction, 0) {
                Ok(body) => body,
                Err(message) => {
                    return Ok(vec![source_error(
                        request_id,
                        message,
                        SourceErrorKind::Config,
                        None,
                    )]);
                }
            }
        } else {
            let timestamp = match feed::timestamp_ms(host) {
                Ok(timestamp) => timestamp,
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("读取 Iris 系统时间失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            };
            feed::recommend_request_body(&guest, session_id, direction, tab, timestamp)
        };
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/index/recommend", feed::API_BASE),
            body,
            PendingKind::RecommendFeed {
                next_cursor,
                folder_id,
                tab: tab.to_owned(),
            },
            guest.mid,
        )
    }

    fn begin_playlist_catalog<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        offset: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑会话尚未建立，无法读取播单",
                SourceErrorKind::Network,
                None,
            )]);
        };
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取播单请求时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let body = feed::activity_request_body(
            &guest,
            timestamp,
            feed::playlist_request_fields(0, offset),
        );
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/misc/tab_playlist_v2", feed::API_BASE),
            body,
            PendingKind::PlaylistCatalog { offset },
            guest.mid,
        )
    }

    fn begin_playlist_folder<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        folder_id: &str,
        title: &str,
        fid: u64,
        mid: u64,
        requested_cursor: &str,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let cursor: Value = if requested_cursor.is_empty() {
            json!({})
        } else {
            match iris_plugin_sdk::serde_json::from_str(requested_cursor) {
                Ok(value) => value,
                Err(_) => {
                    return Ok(vec![source_error(
                        request_id,
                        "播单分页游标无效",
                        SourceErrorKind::Config,
                        None,
                    )]);
                }
            }
        };
        let page_index = cursor.get("page").and_then(Value::as_u64).unwrap_or(0) as u32;
        let next_cb = cursor.get("next_cb").and_then(Value::as_str).unwrap_or("");
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑会话尚未建立，无法读取播单内容",
                SourceErrorKind::Network,
                None,
            )]);
        };
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取播单内容请求时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let body = feed::activity_request_body(
            &guest,
            timestamp,
            feed::playlist_folder_request_fields(mid, fid, next_cb),
        );
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/misc/playlist_folder_landing_page", feed::API_BASE),
            body,
            PendingKind::PlaylistFolder {
                folder_id: folder_id.to_owned(),
                title: title.to_owned(),
                page_index,
            },
            guest.mid,
        )
    }

    fn start_comment_preview_batch<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        page: SourcePage,
        post_ids: Vec<String>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let queued_posts = post_ids.into_iter().collect::<VecDeque<_>>();
        if queued_posts.is_empty() {
            return Ok(vec![HostCommand::ProvideSourcePage {
                request_id,
                page: Box::new(page),
            }]);
        }
        state.comment_preview_batches.insert(
            request_id,
            CommentPreviewBatch {
                page,
                queued_posts,
                in_flight: 0,
            },
        );
        Self::launch_comment_previews(host, state)
    }

    /// Keep comment preview traffic below Iris' HTTP-connection budget. Failed preview
    /// lookups are intentionally silent: the compact 评论 action remains usable.
    fn launch_comment_previews<H: Host>(
        host: &mut H,
        state: &mut WindowState,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        const MAX_IN_FLIGHT: usize = 6;
        loop {
            let in_flight = state
                .comment_preview_batches
                .values()
                .map(|batch| batch.in_flight)
                .sum::<usize>();
            if in_flight >= MAX_IN_FLIGHT {
                break;
            }
            let next = state
                .comment_preview_batches
                .iter_mut()
                .find_map(|(batch_id, batch)| {
                    batch
                        .queued_posts
                        .pop_front()
                        .map(|post_id| (batch_id.clone(), post_id))
                });
            let Some((batch_id, post_id)) = next else {
                break;
            };
            match Self::begin_comment_preview(host, state, batch_id.clone(), &post_id) {
                Ok(commands) if commands.is_empty() => {
                    if let Some(batch) = state.comment_preview_batches.get_mut(&batch_id) {
                        batch.in_flight += 1;
                    }
                }
                // The preview is best-effort. Do not fail or delay the feed because
                // one comment endpoint rejects the request or the session is unavailable.
                Ok(_) | Err(_) => {}
            }
        }

        let completed_batches = state
            .comment_preview_batches
            .iter()
            .filter(|(_, batch)| batch.queued_posts.is_empty() && batch.in_flight == 0)
            .map(|(batch_id, _)| batch_id.clone())
            .collect::<Vec<_>>();
        let mut commands = Vec::with_capacity(completed_batches.len());
        for batch_id in completed_batches {
            if let Some(batch) = state.comment_preview_batches.remove(&batch_id) {
                commands.push(HostCommand::ProvideSourcePage {
                    request_id: batch_id,
                    page: Box::new(batch.page),
                });
            }
        }
        Ok(commands)
    }

    fn begin_comment_preview<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        batch_id: Id,
        post_id: &str,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let post_id_num = match post_id.parse::<u64>() {
            Ok(id) if id > 0 => id,
            _ => {
                return Ok(vec![source_error(
                    batch_id,
                    "评论预览的帖子 ID 无效",
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                batch_id,
                "皮皮搞笑会话尚未建立",
                SourceErrorKind::Network,
                None,
            )]);
        };
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        batch_id,
                        format!("初始化评论预览加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![source_error(
                    batch_id,
                    format!("读取评论预览时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let fields = comments::reviews_v2_fields(comments::ReviewsV2Request {
            post_id: post_id_num,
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
        let body = feed::activity_request_body(&guest, timestamp, fields);
        Self::begin_encrypted_http(
            host,
            state,
            batch_id,
            &format!("{}/review/reviewsV2", feed::API_BASE),
            body,
            PendingKind::CommentPreview {
                batch_id,
                post_id: post_id.to_owned(),
            },
            guest.mid,
        )
    }

    fn finish_comment_preview<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        batch_id: Id,
        _post_id: String,
        _preview: Option<String>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        // A first-comment preview must never replace the stable "_O" action label.
        if let Some(batch) = state.comment_preview_batches.get_mut(&batch_id) {
            batch.in_flight = batch.in_flight.saturating_sub(1);
        }
        Self::launch_comment_previews(host, state)
    }

    fn pending_failed<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        pending: PendingRequest,
        message: impl Into<String>,
        kind: SourceErrorKind,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if matches!(&pending.kind, PendingKind::CopyImage) {
            return Ok(vec![ui::toast(format!("复制图片失败：{}", message.into()))]);
        }
        if let PendingKind::FavoriteMutation { added, .. } = &pending.kind {
            return Ok(vec![ui::toast(format!(
                "{}失败：{}",
                if *added { "收藏" } else { "取消收藏" },
                message.into()
            ))]);
        }
        if let PendingKind::CommentPreview { batch_id, post_id } = &pending.kind {
            return Self::finish_comment_preview(
                host,
                state,
                batch_id.clone(),
                post_id.clone(),
                None,
            );
        }
        Ok(vec![pending_error(
            pending.request_id,
            matches!(&pending.kind, PendingKind::PasswordLogin { .. }),
            message,
            kind,
        )])
    }

    fn begin_favorite_mutation<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        post_id: &str,
        added: bool,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if !state.account_logged_in {
            return Ok(vec![
                ui::toast("收藏需要先登录皮皮搞笑账号"),
                Self::account_modal(state),
            ]);
        }
        let post_id_num = match post_id.parse::<u64>() {
            Ok(id) if id > 0 => id,
            _ => return Ok(vec![ui::toast("收藏失败：帖子 ID 无效")]),
        };
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![ui::toast("皮皮搞笑登录会话已失效，请重新登录")]);
        };
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![ui::toast(format!("初始化收藏加密会话失败：{error:?}"))]);
                }
            }
        }
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![ui::toast(format!("读取收藏请求时间失败：{error:?}"))]);
            }
        };
        let fields = if added {
            feed::favorite_add_request_fields(post_id_num)
        } else {
            feed::favorite_remove_request_fields(post_id_num)
        };
        let body = feed::activity_request_body(&guest, timestamp, fields);
        let endpoint = if added { "add" } else { "remove" };
        Self::begin_encrypted_http(
            host,
            state,
            Id(0),
            &format!("{}/favorites/post/{endpoint}", feed::API_BASE),
            body,
            PendingKind::FavoriteMutation {
                added,
                post_id: post_id.to_owned(),
            },
            guest.mid,
        )
    }

    fn begin_comments_browse<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        post_id: &str,
        requested_cursor: Option<&str>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let post_id_num = match post_id.parse::<u64>() {
            Ok(id) if id > 0 => id,
            _ => {
                return Ok(vec![source_error(
                    request_id,
                    "评论列表的帖子 ID 无效",
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑会话尚未建立，请先打开推荐列表",
                SourceErrorKind::Network,
                None,
            )]);
        };
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("初始化皮皮搞笑加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取 Iris 系统时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let cursor: Value = match requested_cursor.filter(|v| !v.is_empty()) {
            Some(raw) => match iris_plugin_sdk::serde_json::from_str(raw) {
                Ok(value) => value,
                Err(_) => {
                    return Ok(vec![source_error(
                        request_id,
                        "评论列表分页游标无效",
                        SourceErrorKind::Config,
                        None,
                    )]);
                }
            },
            None => json!({}),
        };
        let page_index = cursor.get("page").and_then(Value::as_u64).unwrap_or(0) as u32;
        let next_cb = cursor.get("next_cb").and_then(Value::as_str);
        let fields = comments::reviews_v2_fields(comments::ReviewsV2Request {
            post_id: post_id_num,
            page: page_index as i32,
            next_cb,
            // APK d2() adds only a positive getReviewId(); this generic post folder
            // has no target comment ID, so keep the optional rids field omitted.
            review_ids: &[],
            // The APK's PostDetailViewModel defaults to "hot" unless a
            // ReviewsSortConfig.SortInfo overrides it.
            sort: "hot",
            page_source: None,
            // ActivityPostComment calls m0(..., true) on the initial request;
            // subsequent O(...) pagination calls pass false. Its normal scroll
            // path calls O(activity, post_id, 0L), so no anchor IDs are sent.
            // Later pages advance with the saved page index and next_cb.
            first_page_fullplayer: page_index == 0,
            last_rid: None,
            jump_to_rid: None,
            pre_rid: None,
        });
        let body = feed::activity_request_body(&guest, timestamp, fields);
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/review/reviewsV2", feed::API_BASE),
            body,
            PendingKind::Comments {
                post_id: post_id.to_owned(),
                page_index,
            },
            guest.mid,
        )
    }

    fn begin_comment_replies<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        post_id: &str,
        parent_comment_id: &str,
        requested_cursor: Option<&str>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let post_id_num = match post_id.parse::<u64>() {
            Ok(id) if id > 0 => id,
            _ => {
                return Ok(vec![source_error(
                    request_id,
                    "评论所属帖子 ID 无效",
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let parent_id_num = match parent_comment_id.parse::<u64>() {
            Ok(id) if id > 0 => id,
            _ => {
                return Ok(vec![source_error(
                    request_id,
                    "评论 ID 无效",
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "皮皮搞笑会话尚未建立，请先打开推荐列表",
                SourceErrorKind::Network,
                None,
            )]);
        };
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("初始化皮皮搞笑加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let timestamp = match feed::timestamp_ms(host) {
            Ok(value) => value,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取 Iris 系统时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let cursor: Value = match requested_cursor.filter(|v| !v.is_empty()) {
            Some(raw) => match iris_plugin_sdk::serde_json::from_str(raw) {
                Ok(value) => value,
                Err(_) => {
                    return Ok(vec![source_error(
                        request_id,
                        "评论回复分页游标无效",
                        SourceErrorKind::Config,
                        None,
                    )]);
                }
            },
            None => json!({}),
        };
        let page_index = cursor.get("page").and_then(Value::as_u64).unwrap_or(0) as u32;
        let next_cb = cursor.get("next_cb").and_then(Value::as_str);
        let fields = comments::flat_sub_reviews_fields(post_id_num, parent_id_num, next_cb);
        let body = feed::activity_request_body(&guest, timestamp, fields);
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}/review/flat_sub_reviews", feed::API_BASE),
            body,
            PendingKind::CommentReplies {
                post_id: post_id.to_owned(),
                parent_comment_id: parent_comment_id.to_owned(),
                page_index,
            },
            guest.mid,
        )
    }

    fn begin_personal_list<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        kind: ActivityKind,
        folder_id: String,
        title: &str,
        requested_cursor: Option<&str>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if !state.account_logged_in {
            return Ok(vec![source_error(
                request_id,
                "请先在皮皮搞笑账号面板登录，再查看个人列表",
                SourceErrorKind::Config,
                None,
            )]);
        }
        let Some(guest) = state.guest.as_ref().cloned() else {
            return Ok(vec![source_error(
                request_id,
                "账号会话尚未初始化，请返回推荐列表后重试",
                SourceErrorKind::Network,
                None,
            )]);
        };
        if state.crypto.is_none() {
            match crypto::CryptoSession::new(host) {
                Ok(session) => state.crypto = Some(session),
                Err(error) => {
                    return Ok(vec![source_error(
                        request_id,
                        format!("初始化皮皮搞笑加密会话失败：{error:?}"),
                        SourceErrorKind::Network,
                        None,
                    )]);
                }
            }
        }
        let timestamp = match feed::timestamp_ms(host) {
            Ok(timestamp) => timestamp,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("读取 Iris 系统时间失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };

        let cursor = match activity_cursor(requested_cursor, kind) {
            Ok(cursor) => cursor,
            Err(message) => {
                return Ok(vec![source_error(
                    request_id,
                    message,
                    SourceErrorKind::Config,
                    None,
                )]);
            }
        };
        let (endpoint, extra) = match kind {
            ActivityKind::LikedPosts => {
                let offset = cursor.get("offset").and_then(Value::as_u64).unwrap_or(0);
                (
                    "/my/likedposts",
                    json!({
                        "mid": guest.mid,
                        "offset": offset,
                        "c_types": [1, 2, 111, 101, 103, 104, 107, 108],
                        "scenes_type": 4
                    }),
                )
            }
            ActivityKind::LikedReviews => {
                let next_cb = cursor.get("next_cb").and_then(Value::as_str).unwrap_or("");
                ("/user/get_user_like_reviews", json!({"next_cb": next_cb}))
            }
            ActivityKind::Favorites => {
                let next_cb = cursor.get("next_cb").and_then(Value::as_str).unwrap_or("");
                (
                    "/favorites/post/list",
                    json!({
                        "next_cb": next_cb,
                        "mid": guest.mid,
                        "c_types": [1, 2],
                        "scenes_type": 4
                    }),
                )
            }
            ActivityKind::MarkEye => {
                let next_cb = cursor.get("next_cb").and_then(Value::as_str).unwrap_or("");
                let sort = cursor.get("sort").and_then(Value::as_str).unwrap_or("rule");
                let next = cursor.get("next").and_then(Value::as_i64).unwrap_or(0);
                (
                    "/user_mark/mark_list",
                    json!({
                        "next_cb": next_cb,
                        "sort": sort,
                        "next": next
                    }),
                )
            }
            ActivityKind::Following => {
                let offset = cursor.get("offset").and_then(Value::as_str).unwrap_or("");
                (
                    "/attention/follow_list",
                    feed::following_request_fields(offset),
                )
            }
        };
        let body = if kind == ActivityKind::Favorites {
            // Native CollectionModel calls z7.d.e(next_cb, mid, ""), whose
            // request body contains only these four fields before API signing.
            feed::favorites_request_body(
                guest.mid,
                cursor.get("next_cb").and_then(Value::as_str).unwrap_or(""),
            )
        } else {
            feed::activity_request_body(&guest, timestamp, extra)
        };
        Self::begin_encrypted_http(
            host,
            state,
            request_id,
            &format!("{}{endpoint}", feed::API_BASE),
            body,
            PendingKind::PersonalList {
                kind,
                folder_id,
                title: title.to_owned(),
                cursor: requested_cursor.unwrap_or_default().to_owned(),
            },
            guest.mid,
        )
    }

    fn begin_history_browse<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if state.history_loaded {
            return Ok(Self::history_page(state, request_id));
        }
        match host.submit(&Task::SecretRead {
            bucket: CredentialBucket::Plugin,
            key: "pipigx-play-history".into(),
        }) {
            Ok(operation_id) => {
                state.history_pending.insert(
                    operation_id,
                    HistoryContinuation {
                        request_id: Some(request_id),
                        kind: HistoryTaskKind::Read,
                    },
                );
                Ok(Vec::new())
            }
            Err(error) => {
                // Leave history_loaded false so the next browse/playback can retry.
                let mut commands = Self::history_page(state, request_id);
                commands.push(ui::toast(format!(
                    "读取 Iris 播放历史失败，旧记录未覆盖：{error:?}"
                )));
                Ok(commands)
            }
        }
    }

    fn complete_history_read<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        result: Value,
        pending: HistoryContinuation,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let stored = match completed::<StoreRead>(result) {
            Ok(stored) => stored,
            Err(error) => {
                let mut commands = pending
                    .request_id
                    .map(|request_id| Self::history_page(state, request_id))
                    .unwrap_or_default();
                commands.push(ui::toast(format!(
                    "读取 Iris 播放历史失败，原有记录未覆盖：{error:?}"
                )));
                return Ok(commands);
            }
        };

        let mut saved = if let Some(raw) = stored.store_value {
            let value = match iris_plugin_sdk::serde_json::from_str::<Value>(&raw) {
                Ok(value) if value.is_array() => value,
                _ => {
                    let mut commands = pending
                        .request_id
                        .map(|request_id| Self::history_page(state, request_id))
                        .unwrap_or_default();
                    commands.push(ui::toast(
                        "Iris 播放历史数据格式异常，已保留当前记录且没有覆盖旧数据",
                    ));
                    return Ok(commands);
                }
            };
            let restored = feed::history_from_value(&value);
            if value
                .as_array()
                .is_some_and(|items| !items.is_empty() && restored.is_empty())
            {
                let mut commands = pending
                    .request_id
                    .map(|request_id| Self::history_page(state, request_id))
                    .unwrap_or_default();
                commands.push(ui::toast(
                    "Iris 播放历史记录均无法识别，已保留旧数据且没有覆盖",
                ));
                return Ok(commands);
            }
            restored
        } else {
            Vec::new()
        };

        // Preserve items played during this runtime while merging the saved history.
        let mut merged = std::mem::take(&mut state.play_history);
        for item in saved.drain(..) {
            if !merged.iter().any(|existing| {
                existing.post_id == item.post_id && existing.media_id == item.media_id
            }) {
                merged.push(item);
            }
        }
        merged.truncate(100);
        state.play_history = merged;
        state.history_loaded = true;
        let mut commands = Self::persist_play_history(host, state);
        if let Some(request_id) = pending.request_id {
            let mut page_commands = Self::history_page(state, request_id);
            page_commands.append(&mut commands);
            commands = page_commands;
        }
        Ok(commands)
    }

    fn complete_history_write(
        host: &mut impl Host,
        state: &mut WindowState,
        result: Value,
        _pending: HistoryContinuation,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let mut commands = match completed::<StoreWrite>(result) {
            Ok(write) if write.stored => Vec::new(),
            Ok(_) => vec![ui::toast("Iris 未能保存皮皮搞笑播放历史")],
            Err(error) => vec![ui::toast(format!("保存皮皮搞笑播放历史失败：{error:?}"))],
        };

        // Coalesce multiple rapid playback updates into a final write containing
        // the newest 100 entries. Never let an older snapshot overwrite a newer one.
        if state.history_write_dirty {
            state.history_write_dirty = false;
            commands.extend(Self::persist_play_history(host, state));
        }
        Ok(commands)
    }

    fn history_page(state: &mut WindowState, request_id: Id) -> Vec<HostCommand> {
        let posts = feed::history_as_posts(&state.play_history);
        let (page, cached) = feed::build_personal_page(
            posts,
            None,
            feed::HISTORY_FOLDER_ID.to_owned(),
            "浏览历史 · Iris 播放记录",
        );
        // History entries use the same generated entry IDs as personal lists.
        // Keep their media records in the window cache so selecting a history
        // item can resolve and play it instead of producing an unavailable entry.
        for (entry_id, media) in cached {
            state.feed_media.insert(entry_id, media);
        }
        let mut commands = vec![HostCommand::ProvideSourcePage {
            request_id,
            page: Box::new(page),
        }];
        if state.play_history.is_empty() {
            commands.push(ui::toast(
                "暂无 Iris 播放历史；播放过的视频和图片会自动记录在这里",
            ));
        }
        commands
    }

    fn record_played_media<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        media: feed::FeedMedia,
    ) -> Vec<HostCommand> {
        state.play_history.retain(|existing| {
            existing.post_id != media.post_id || existing.media_id != media.media_id
        });
        state.play_history.insert(0, media);
        state.play_history.truncate(100);
        if state.history_loaded {
            return Self::persist_play_history(host, state);
        }
        if state
            .history_pending
            .values()
            .any(|pending| pending.kind == HistoryTaskKind::Read)
        {
            return Vec::new();
        }

        // Load and merge the old history before persisting the newly played item;
        // otherwise the first playback after every Iris restart would be lost.
        match host.submit(&Task::SecretRead {
            bucket: CredentialBucket::Plugin,
            key: "pipigx-play-history".into(),
        }) {
            Ok(operation_id) => {
                state.history_pending.insert(
                    operation_id,
                    HistoryContinuation {
                        request_id: None,
                        kind: HistoryTaskKind::Read,
                    },
                );
                Vec::new()
            }
            Err(error) => vec![ui::toast(format!(
                "读取 Iris 播放历史失败，本次播放已继续但尚未保存：{error:?}"
            ))],
        }
    }

    fn persist_play_history(host: &mut impl Host, state: &mut WindowState) -> Vec<HostCommand> {
        if state
            .history_pending
            .values()
            .any(|pending| pending.kind == HistoryTaskKind::Write)
        {
            state.history_write_dirty = true;
            return Vec::new();
        }
        let value = feed::history_to_value(&state.play_history).to_string();
        match host.submit(&Task::SecretWrite {
            bucket: CredentialBucket::Plugin,
            key: "pipigx-play-history".into(),
            value: Some(value),
        }) {
            Ok(operation_id) => {
                state.history_pending.insert(
                    operation_id,
                    HistoryContinuation {
                        request_id: None,
                        kind: HistoryTaskKind::Write,
                    },
                );
                Vec::new()
            }
            Err(error) => vec![ui::toast(format!("保存皮皮搞笑播放历史失败：{error:?}"))],
        }
    }

    fn begin_encrypted_http<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        url: &str,
        body: String,
        kind: PendingKind,
        mid: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let encrypted = match state
            .crypto
            .as_ref()
            .ok_or(ErrorCode::BadState)?
            .encode_request(host, body.as_bytes())
        {
            Ok(encrypted) => encrypted,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("准备皮皮搞笑加密请求失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let signature = state
            .crypto
            .as_ref()
            .ok_or(ErrorCode::BadState)?
            .sign_request(url, &encrypted);
        let protocol = state
            .crypto
            .as_ref()
            .ok_or(ErrorCode::BadState)?
            .protocol_header(host)?
            .to_owned();
        let body_blob = match host.blob(&encrypted) {
            Ok(blob) => blob,
            Err(error) => {
                return Ok(vec![source_error(
                    request_id,
                    format!("创建皮皮搞笑请求数据失败：{error:?}"),
                    SourceErrorKind::Network,
                    None,
                )]);
            }
        };
        let submit = host.submit(&Task::HttpStart {
            method: "POST".into(),
            url: format!("{url}?sign={signature}"),
            headers: vec![
                ("Content-Type".into(), "application/xcp".into()),
                ("Request-Type".into(), "text/json".into()),
                ("X-Xc-Proto-Req".into(), protocol),
                ("X-Xc-Agent".into(), "av=2.99.425,dt=0".into()),
                ("ZYP".into(), format!("mid={mid}")),
                ("User-Agent".into(), feed::USER_AGENT.into()),
                ("Accept".into(), "application/json, text/plain, */*".into()),
                ("Accept-Encoding".into(), "identity".into()),
            ],
            body_handle: Some(body_blob),
            stream_body: false,
            follow_redirects: true,
            timeout_ms: Some(30_000),
            origin_grant: None,
        });
        host.close(body_blob);
        let operation_id = match submit {
            Ok(operation_id) => operation_id,
            Err(error) => {
                return Ok(vec![pending_error(
                    request_id,
                    false,
                    format!("Iris 拒绝提交皮皮搞笑请求：{error:?}"),
                    SourceErrorKind::Network,
                )]);
            }
        };
        state.pending.insert(
            operation_id,
            PendingRequest {
                request_id,
                kind,
                stream: None,
                body: Vec::new(),
                response_headers: Vec::new(),
            },
        );
        Ok(Vec::new())
    }

    fn begin_copy_image<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        url: String,
        referer: String,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Ok(vec![ui::toast("图片地址无效，无法复制")]);
        }
        let operation_id = match host.submit(&Task::HttpStart {
            method: "GET".into(),
            url,
            headers: vec![
                (
                    "Accept".into(),
                    "image/png,image/jpeg,image/webp,*/*;q=0.8".into(),
                ),
                ("Accept-Encoding".into(), "identity".into()),
                ("Referer".into(), referer),
                ("User-Agent".into(), feed::H_UA.into()),
            ],
            body_handle: None,
            stream_body: false,
            follow_redirects: true,
            timeout_ms: Some(20_000),
            origin_grant: None,
        }) {
            Ok(operation_id) => operation_id,
            Err(error) => return Ok(vec![ui::toast(format!("启动图片下载失败：{error:?}"))]),
        };
        state.pending.insert(
            operation_id,
            PendingRequest {
                request_id: Id(0),
                kind: PendingKind::CopyImage,
                stream: None,
                body: Vec::new(),
                response_headers: Vec::new(),
            },
        );
        Ok(Vec::new())
    }

    fn begin_live_json_http<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        url: &str,
        body: Value,
        kind: PendingKind,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let body_blob = match host.blob(body.to_string().as_bytes()) {
            Ok(blob) => blob,
            Err(error) => {
                return Ok(vec![pending_error(
                    request_id,
                    false,
                    format!("创建直播请求数据失败：{error:?}"),
                    SourceErrorKind::Network,
                )]);
            }
        };
        let submit = host.submit(&Task::HttpStart {
            method: "POST".into(),
            url: url.to_owned(),
            headers: vec![
                ("Content-Type".into(), "application/json;charset=utf-8".into()),
                ("Accept".into(), "application/json".into()),
                ("User-Agent".into(), feed::USER_AGENT.into()),
                ("Referer".into(), "https://h5.ippzone.com/".into()),
            ],
            body_handle: Some(body_blob),
            stream_body: false,
            follow_redirects: true,
            timeout_ms: Some(25_000),
            origin_grant: None,
        });
        host.close(body_blob);
        let operation_id = match submit {
            Ok(operation_id) => operation_id,
            Err(error) => {
                return Ok(vec![pending_error(
                    request_id,
                    false,
                    format!("提交直播请求失败：{error:?}"),
                    SourceErrorKind::Network,
                )]);
            }
        };
        state.pending.insert(
            operation_id,
            PendingRequest {
                request_id,
                kind,
                stream: None,
                body: Vec::new(),
                response_headers: Vec::new(),
            },
        );
        Ok(Vec::new())
    }

    fn begin_live_square<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        tab_type: u32,
        next_cb: Option<&str>,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let append = next_cb.is_some();
        Self::begin_live_json_http(
            host,
            state,
            request_id,
            &format!("{}/room/index_type", feed::LIVE_API_BASE),
            feed::live_square_request_fields(tab_type, next_cb),
            PendingKind::LiveSquare { append },
        )
    }

    fn begin_live_stream_resolution<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        media: feed::FeedMedia,
        mid: u64,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        Self::begin_live_json_http(
            host,
            state,
            request_id,
            &format!("{}/room/get_stream_urls", feed::LIVE_API_BASE),
            feed::live_stream_request_fields(mid),
            PendingKind::LiveStreamUri { media },
        )
    }

    fn begin_http<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        request_id: Id,
        url: &str,
        origin: String,
        referer: String,
        body: String,
        kind: PendingKind,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        let is_password_login = matches!(&kind, PendingKind::PasswordLogin { .. });
        let body_blob = match host.blob(body.as_bytes()) {
            Ok(blob) => blob,
            Err(error) => {
                return Ok(vec![pending_error(
                    request_id,
                    is_password_login,
                    format!("创建皮皮搞笑请求数据失败：{error:?}"),
                    SourceErrorKind::Network,
                )]);
            }
        };
        // Match the official native Android client for the account endpoint.
        // The other Pipi endpoints are browser-style H5 requests and keep their
        // Origin/Referer and mobile Chrome user agent.
        let mut headers = vec![
            (
                "Content-Type".into(),
                "application/json;charset=utf-8".into(),
            ),
            ("Accept".into(), "application/json".into()),
        ];
        if is_password_login {
            headers.push(("User-Agent".into(), feed::USER_AGENT.into()));
        } else {
            headers.push(("Origin".into(), origin));
            headers.push(("Referer".into(), referer));
            headers.push(("User-Agent".into(), feed::H_UA.into()));
        }
        let submit = host.submit(&Task::HttpStart {
            method: "POST".into(),
            url: url.into(),
            headers,
            body_handle: Some(body_blob),
            stream_body: false,
            follow_redirects: true,
            timeout_ms: Some(20_000),
            origin_grant: None,
        });
        host.close(body_blob);
        let operation_id = match submit {
            Ok(operation_id) => operation_id,
            Err(error) => {
                return Ok(vec![pending_error(
                    request_id,
                    is_password_login,
                    format!("Iris 拒绝提交皮皮搞笑请求：{error:?}"),
                    SourceErrorKind::Network,
                )]);
            }
        };
        state.pending.insert(
            operation_id,
            PendingRequest {
                request_id,
                kind,
                stream: None,
                body: Vec::new(),
                response_headers: Vec::new(),
            },
        );
        Ok(Vec::new())
    }

    fn complete<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        operation_id: Id,
        result: Value,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if let Some(history_pending) = state.history_pending.remove(&operation_id) {
            return match history_pending.kind {
                HistoryTaskKind::Read => {
                    Self::complete_history_read(host, state, result, history_pending)
                }
                HistoryTaskKind::Write => {
                    Self::complete_history_write(host, state, result, history_pending)
                }
            };
        }
        if let Some(secret_pending) = state.secret_pending.remove(&operation_id) {
            return Self::complete_secret_read(host, state, result, secret_pending);
        }
        let Some(mut pending) = state.pending.remove(&operation_id) else {
            return Ok(Vec::new());
        };

        if pending.stream.is_none() {
            match completed::<HttpResult>(result) {
                Ok(HttpResult::Response {
                    stream_handle,
                    status,
                    headers,
                    ..
                }) => {
                    pending.response_headers = headers;
                    if !(200..300).contains(&status) {
                        host.close(stream_handle);
                        return Self::pending_failed(
                            host,
                            state,
                            pending,
                            format!("皮皮搞笑接口返回 HTTP {status}"),
                            SourceErrorKind::Network,
                        );
                    }
                    match host.submit(&Task::HttpRead {
                        handle: stream_handle,
                        len: READ_CHUNK_BYTES,
                    }) {
                        Ok(read_op) => {
                            pending.stream = Some(stream_handle);
                            state.pending.insert(read_op, pending);
                            Ok(Vec::new())
                        }
                        Err(error) => {
                            host.close(stream_handle);
                            Self::pending_failed(
                                host,
                                state,
                                pending,
                                format!("启动皮皮搞笑响应读取失败：{error:?}"),
                                SourceErrorKind::Network,
                            )
                        }
                    }
                }
                Ok(HttpResult::Upload { stream_handle, .. }) => {
                    host.close(stream_handle);
                    Self::pending_failed(
                        host,
                        state,
                        pending,
                        "皮皮搞笑接口没有返回响应",
                        SourceErrorKind::Network,
                    )
                }
                Err(error) => Self::pending_failed(
                    host,
                    state,
                    pending,
                    format!("读取皮皮搞笑接口响应失败：{error}"),
                    SourceErrorKind::Network,
                ),
            }
        } else {
            match completed::<ReadResult>(result) {
                Ok(read) => {
                    let chunk = match host.take_blob(read.blob) {
                        Ok(chunk) => chunk,
                        Err(error) => {
                            if let Some(stream) = pending.stream.take() {
                                host.close(stream);
                            }
                            return Self::pending_failed(
                                host,
                                state,
                                pending,
                                format!("读取皮皮搞笑响应数据失败：{error:?}"),
                                SourceErrorKind::Network,
                            );
                        }
                    };
                    if pending.body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                        if let Some(stream) = pending.stream.take() {
                            host.close(stream);
                        }
                        return Self::pending_failed(
                            host,
                            state,
                            pending,
                            "皮皮搞笑返回内容过大，已停止读取",
                            SourceErrorKind::Network,
                        );
                    }
                    pending.body.extend_from_slice(&chunk);
                    if read.eof {
                        if let Some(stream) = pending.stream.take() {
                            host.close(stream);
                        }
                        return Self::finish_response(host, state, pending);
                    }
                    let stream = pending.stream.ok_or(ErrorCode::StaleHandle)?;
                    match host.submit(&Task::HttpRead {
                        handle: stream,
                        len: READ_CHUNK_BYTES,
                    }) {
                        Ok(next_op) => {
                            state.pending.insert(next_op, pending);
                            Ok(Vec::new())
                        }
                        Err(error) => {
                            host.close(stream);
                            Self::pending_failed(
                                host,
                                state,
                                pending,
                                format!("继续读取皮皮搞笑响应失败：{error:?}"),
                                SourceErrorKind::Network,
                            )
                        }
                    }
                }
                Err(error) => {
                    if let Some(stream) = pending.stream.take() {
                        host.close(stream);
                    }
                    Self::pending_failed(
                        host,
                        state,
                        pending,
                        format!("读取帖子数据失败：{error}"),
                        SourceErrorKind::Network,
                    )
                }
            }
        }
    }

    fn finish_response<H: Host>(
        host: &mut H,
        state: &mut WindowState,
        pending: PendingRequest,
    ) -> Result<Vec<HostCommand>, ErrorCode> {
        if matches!(&pending.kind, PendingKind::CopyImage) {
            if pending.body.is_empty() {
                return Self::pending_failed(
                    host,
                    state,
                    pending,
                    "服务器返回了空图片",
                    SourceErrorKind::Network,
                );
            }
            let image = match host.blob(&pending.body) {
                Ok(image) => image,
                Err(error) => {
                    return Ok(vec![ui::toast(format!("图片太大或无法暂存：{error:?}"))]);
                }
            };
            return Ok(vec![HostCommand::CopyImageToClipboard { image }]);
        }
        let is_password_login = matches!(&pending.kind, PendingKind::PasswordLogin { .. });
        let encrypted = matches!(
            &pending.kind,
            PendingKind::GuestRegister { .. }
                | PendingKind::RecommendFeed { .. }
                | PendingKind::HotConfig { .. }
                | PendingKind::PlaylistCatalog { .. }
                | PendingKind::PlaylistFolder { .. }
                | PendingKind::PasswordLogin { .. }
                | PendingKind::PersonalList { .. }
                | PendingKind::Comments { .. }
                | PendingKind::CommentReplies { .. }
                | PendingKind::CommentPreview { .. }
                | PendingKind::FavoriteMutation { .. }
        );
        let response_bytes = if encrypted {
            let content_type =
                response_header(&pending.response_headers, "content-type").unwrap_or("");
            let gzip = content_type
                .to_ascii_lowercase()
                .contains("application/xcp");
            let response_protocol = response_header(&pending.response_headers, "x-xc-proto-res");
            match state
                .crypto
                .as_mut()
                .ok_or(ErrorCode::BadState)?
                .decode_api_response(host, &pending.body, response_protocol, gzip)
            {
                Ok(bytes) => bytes,
                Err(error) => {
                    return Self::pending_failed(
                        host,
                        state,
                        pending,
                        format!("解密皮皮搞笑响应失败：{error}"),
                        SourceErrorKind::Network,
                    );
                }
            }
        } else {
            pending.body.clone()
        };

        let value: Value = match iris_plugin_sdk::serde_json::from_slice(&response_bytes) {
            Ok(value) => value,
            Err(_) => {
                return Self::pending_failed(
                    host,
                    state,
                    pending,
                    "皮皮搞笑返回了无法识别的数据",
                    SourceErrorKind::Network,
                );
            }
        };

        match pending.kind {
            PendingKind::FavoriteMutation { added, post_id } => {
                let failed = value
                    .get("ret")
                    .and_then(Value::as_i64)
                    .is_some_and(|ret| ret != 1)
                    || value.get("success").and_then(Value::as_bool) == Some(false);
                if failed {
                    let message = value
                        .get("msg")
                        .or_else(|| value.get("message"))
                        .and_then(Value::as_str)
                        .map(|text| parser::sanitize_source_text(text, 512, false))
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "服务器未确认收藏状态".to_owned());
                    return Ok(vec![ui::toast(format!(
                        "{}失败：{message}",
                        if added { "收藏" } else { "取消收藏" }
                    ))]);
                }
                let _ = post_id;
                Ok(vec![
                    ui::toast(if added {
                        "已收藏到皮皮搞笑账号，可与手机 App 同步"
                    } else {
                        "已从皮皮搞笑收藏中移除"
                    }),
                    HostCommand::RefreshSource {
                        source_id: feed::SOURCE_ID.to_owned(),
                    },
                ])
            }
            PendingKind::HotConfig {
                direction,
                next_cursor,
                folder_id,
                tab,
            } => {
                let tags = feed::parse_waterfall_tags(&value);
                state.waterfall_tags = tags;
                state.waterfall_tags_loaded = true;
                let selection = if tab == "皮友拍" {
                    let Some(tag) = state
                        .waterfall_tags
                        .iter()
                        .find(|tag| tag.title == "皮友拍" && tag.is_waterfall())
                    else {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            "皮皮搞笑热配置未下发皮友拍 waterfall 标签",
                            SourceErrorKind::Config,
                        )]);
                    };
                    tag.selection_value()
                } else {
                    tab
                };
                state.feed_tab = Some(selection.clone());
                Self::begin_recommend_feed(
                    host,
                    state,
                    pending.request_id,
                    &direction,
                    next_cursor,
                    folder_id,
                    &selection,
                )
            }
            PendingKind::GuestRegister {
                identity,
                direction,
                next_cursor,
                folder_id,
                tab,
            } => {
                let guest = match feed::parse_guest_response(&value, identity) {
                    Ok(guest) => guest,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::Network,
                        )]);
                    }
                };
                state.guest = Some(guest);
                state.account_logged_in = false;
                state.account_loaded = true;
                Self::begin_recommend_feed(
                    host,
                    state,
                    pending.request_id,
                    &direction,
                    next_cursor,
                    folder_id,
                    &tab,
                )
            }
            PendingKind::PasswordLogin { identity } => {
                let account = match feed::parse_account_response(&value, identity) {
                    Ok(account) => account,
                    Err(message) => {
                        return Ok(vec![ui::toast(message)]);
                    }
                };
                state.guest = Some(account.clone());
                state.account_logged_in = true;
                state.account_loaded = true;
                reset_recommendation_session(state);
                let saved_value = json!({"mid": account.mid, "token": account.token}).to_string();
                let save_result = host.submit(&Task::SecretWrite {
                    bucket: CredentialBucket::Plugin,
                    key: "pipigx-account".into(),
                    value: Some(saved_value),
                });
                let mut commands = vec![
                    ui::close_modal(Some(ACCOUNT_MODAL_ID.to_owned())),
                    ui::toast(format!("皮皮搞笑登录成功 · 账号 ID {}", account.mid)),
                    HostCommand::RefreshSource {
                        source_id: feed::SOURCE_ID.to_owned(),
                    },
                ];
                if let Err(error) = save_result {
                    commands.push(ui::toast(format!("登录成功，但保存令牌失败：{error:?}")));
                }
                Ok(commands)
            }
            PendingKind::RecommendFeed {
                next_cursor,
                folder_id,
                tab,
            } => {
                let posts = match parser::parse_recommend_response(&value) {
                    Ok(posts) => posts,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let preview_posts = posts
                    .iter()
                    .filter(|post| {
                        post.media
                            .iter()
                            .any(|media| media.kind == parser::MediaKind::Video)
                    })
                    .map(|post| post.id.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                // Persist the cursor we just received so a fresh root browse continues
                // with direction=down instead of starting over at the same first page.
                state.feed_cursor = Some(next_cursor.clone());
                let is_root_page = folder_id.is_none();
                let (page, cached) = feed::build_feed_page_with_tags(
                    posts,
                    next_cursor,
                    folder_id,
                    state.account_logged_in,
                    &tab,
                    &state.waterfall_tags,
                );
                if is_root_page {
                    let mut snapshot = state
                        .recommendation_page
                        .take()
                        .filter(|cached| cached.folder_id.is_none() && cached.title == page.title)
                        .unwrap_or_else(|| page.clone());
                    let mut seen: BTreeSet<String> = snapshot
                        .entries
                        .iter()
                        .map(|entry| entry.id.clone())
                        .collect();
                    for entry in &page.entries {
                        if seen.insert(entry.id.clone()) {
                            snapshot.entries.push(entry.clone());
                        }
                    }
                    snapshot.next_page = page.next_page.clone();
                    snapshot.filters = page.filters.clone();
                    snapshot.title = page.title.clone();
                    state.recommendation_page = Some(snapshot);
                }
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                // Keep the recent pages playable without allowing an unbounded cache.
                while state.feed_media.len() > 512 {
                    let Some(oldest) = state.feed_media.keys().next().cloned() else {
                        break;
                    };
                    state.feed_media.remove(&oldest);
                }
                Self::start_comment_preview_batch(
                    host,
                    state,
                    pending.request_id,
                    page,
                    preview_posts,
                )
            }
            PendingKind::PlaylistCatalog { offset } => {
                let parsed = match parser::parse_playlist_catalog_response(&value) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let page = feed::build_playlist_catalog_page(
                    parsed.folders,
                    parsed.next_offset,
                    parsed.has_more,
                    state.account_logged_in,
                );
                state.feed_cursor = page.next_page.clone();
                let mut snapshot = state
                    .recommendation_page
                    .take()
                    .filter(|cached| cached.folder_id.is_none() && cached.title == page.title)
                    .unwrap_or_else(|| page.clone());
                if offset > 0 {
                    let mut seen: BTreeSet<String> = snapshot
                        .entries
                        .iter()
                        .map(|entry| entry.id.clone())
                        .collect();
                    for entry in &page.entries {
                        if seen.insert(entry.id.clone()) {
                            snapshot.entries.push(entry.clone());
                        }
                    }
                } else {
                    snapshot = page.clone();
                }
                snapshot.next_page = page.next_page.clone();
                snapshot.filters = page.filters.clone();
                snapshot.title = page.title.clone();
                state.recommendation_page = Some(snapshot);
                Ok(vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }])
            }
            PendingKind::PlaylistFolder {
                folder_id,
                title,
                page_index,
            } => {
                let parsed = match parser::parse_playlist_folder_response(&value) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let preview_posts = parsed
                    .posts
                    .iter()
                    .filter(|post| {
                        post.media
                            .iter()
                            .any(|media| media.kind == parser::MediaKind::Video)
                    })
                    .map(|post| post.id.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                let (page, cached) = feed::build_playlist_folder_page(
                    parsed.posts,
                    folder_id,
                    &title,
                    page_index,
                    parsed.next_cursor,
                    parsed.has_more,
                    state.account_logged_in,
                );
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                Self::start_comment_preview_batch(
                    host,
                    state,
                    pending.request_id,
                    page,
                    preview_posts,
                )
            }
            PendingKind::LiveSquare { append } => {
                let parsed = match parser::parse_live_square_response(&value) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let (page, cached) = feed::build_live_square_page(
                    parsed.rooms,
                    parsed.next_cursor,
                    parsed.has_more,
                    state.account_logged_in,
                );
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                let mut snapshot = state
                    .recommendation_page
                    .take()
                    .filter(|cached| cached.folder_id.is_none() && cached.title == page.title)
                    .unwrap_or_else(|| page.clone());
                if append {
                    let mut seen: BTreeSet<String> = snapshot
                        .entries
                        .iter()
                        .map(|entry| entry.id.clone())
                        .collect();
                    for entry in &page.entries {
                        if seen.insert(entry.id.clone()) {
                            snapshot.entries.push(entry.clone());
                        }
                    }
                } else {
                    snapshot = page.clone();
                }
                snapshot.next_page = page.next_page.clone();
                snapshot.filters = page.filters.clone();
                snapshot.title = page.title.clone();
                snapshot.auth_hint = page.auth_hint.clone();
                snapshot.authenticated = false;
                state.feed_cursor = page.next_page.clone();
                state.feed_tab = Some("直播".to_owned());
                state.recommendation_page = Some(snapshot);
                Ok(vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }])
            }
            PendingKind::LiveStreamUri { media } => {
                let url = match parser::parse_live_stream_response(&value) {
                    Ok(url) => url,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let resource = RemoteResource {
                    url,
                    headers: vec![
                        ("User-Agent".into(), feed::USER_AGENT.into()),
                        ("Referer".into(), media.referer.clone()),
                    ],
                    origin_grant: None,
                };
                let cover = media.cover.as_ref().map(|url| RemoteResource {
                    url: url.clone(),
                    headers: vec![("Referer".into(), media.referer.clone())],
                    origin_grant: None,
                });
                Ok(vec![
                    StreamBuilder::direct_http(resource)
                        .title(media.title)
                        .kind(SourceEntryKind::Video)
                        .details(MediaDetails {
                            creator: media.author,
                            cover,
                            ..MediaDetails::default()
                        })
                        .into_command(pending.request_id),
                ])
            }
            PendingKind::CommentPreview { batch_id, post_id } => Self::finish_comment_preview(
                host,
                state,
                batch_id,
                post_id,
                first_comment_preview(&value),
            ),
            PendingKind::CopyImage => {
                unreachable!("image response is handled before JSON decoding")
            }
            PendingKind::Comments {
                post_id,
                page_index,
            } => {
                let comments = match parser::parse_review_response(&value) {
                    Ok(page) => page,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let (page, cached) = build_comments_page(&post_id, page_index, comments);
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                while state.feed_media.len() > 512 {
                    let Some(oldest) = state.feed_media.keys().next().cloned() else {
                        break;
                    };
                    state.feed_media.remove(&oldest);
                }
                Ok(vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }])
            }
            PendingKind::CommentReplies {
                post_id,
                parent_comment_id,
                page_index,
            } => {
                let replies = match parser::parse_flat_sub_reviews_response(&value) {
                    Ok(page) => page,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let (page, cached) =
                    build_comment_replies_page(&post_id, &parent_comment_id, page_index, replies);
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                while state.feed_media.len() > 512 {
                    let Some(oldest) = state.feed_media.keys().next().cloned() else {
                        break;
                    };
                    state.feed_media.remove(&oldest);
                }
                Ok(vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }])
            }
            PendingKind::PersonalList {
                kind,
                folder_id,
                title,
                cursor,
            } => {
                let posts_result = match kind {
                    ActivityKind::Favorites => parser::parse_favorites_response(&value),
                    ActivityKind::Following => parser::parse_recommend_response(&value),
                    _ => parser::parse_activity_response(&value),
                };
                let posts = match posts_result {
                    Ok(posts) => posts,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            false,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let more = response_has_more(&value);
                let cursor_value = activity_cursor(Some(&cursor), kind)
                    .unwrap_or_else(|_| json!({"kind": activity_kind_key(kind)}));
                let next_cursor = match kind {
                    ActivityKind::LikedPosts => {
                        if !more {
                            None
                        } else {
                            let current = cursor_value
                                .get("offset")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            let next = response_u64(&value, "offset")
                                .filter(|offset| *offset > current)
                                .unwrap_or_else(|| {
                                    current.saturating_add(response_list_len(&value) as u64)
                                });
                            (next > current)
                                .then(|| json!({"kind": "liked_posts", "offset": next}).to_string())
                        }
                    }
                    ActivityKind::LikedReviews => {
                        let next_cb = response_string(&value, "next_cb").unwrap_or_default();
                        if more && !next_cb.is_empty() {
                            Some(
                                json!({
                                    "kind": "liked_reviews",
                                    "next_cb": next_cb
                                })
                                .to_string(),
                            )
                        } else {
                            None
                        }
                    }
                    ActivityKind::Favorites => {
                        let next_cb = response_string(&value, "next_cb").unwrap_or_default();
                        if more && !next_cb.is_empty() {
                            Some(
                                json!({
                                    "kind": "favorites",
                                    "next_cb": next_cb
                                })
                                .to_string(),
                            )
                        } else {
                            None
                        }
                    }
                    ActivityKind::MarkEye => {
                        let next_cb = response_string(&value, "next_cb").unwrap_or_default();
                        if more && !next_cb.is_empty() {
                            let sort = response_string(&value, "sort").unwrap_or("rule");
                            let next = response_u64(&value, "next").unwrap_or(0);
                            Some(
                                json!({
                                    "kind": "mark_eye",
                                    "next_cb": next_cb,
                                    "sort": sort,
                                    "next": next
                                })
                                .to_string(),
                            )
                        } else {
                            None
                        }
                    }
                    ActivityKind::Following => {
                        let offset = response_value(&value, "offset")
                            .and_then(|v| v.as_str().map(str::to_owned)
                                .or_else(|| v.as_u64().map(|n| n.to_string())))
                            .unwrap_or_default();
                        if more && !offset.is_empty() {
                            Some(json!({"kind": "following", "offset": offset}).to_string())
                        } else {
                            None
                        }
                    }
                };
                let no_items = posts.is_empty();
                let (page, cached) =
                    feed::build_personal_page(posts, next_cursor, folder_id, &title);
                for (entry_id, media) in cached {
                    state.feed_media.insert(entry_id, media);
                }
                while state.feed_media.len() > 512 {
                    let Some(oldest) = state.feed_media.keys().next().cloned() else {
                        break;
                    };
                    state.feed_media.remove(&oldest);
                }
                let mut commands = vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }];
                if no_items {
                    commands.push(ui::toast("这个列表暂时没有可播放的视频或图片"));
                }
                Ok(commands)
            }
            PendingKind::Resolve {
                referer,
                post_id,
                media_id,
            } => {
                let post = match parser::parse_share_response(&value, &post_id) {
                    Ok(post) => post,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let Some(item) = select_media(&post, media_id.as_deref()) else {
                    return Ok(vec![pending_error(
                        pending.request_id,
                        is_password_login,
                        "帖子中没有可用的视频或图片",
                        SourceErrorKind::NotFound,
                    )]);
                };
                let kind = match item.kind {
                    parser::MediaKind::Video => SourceEntryKind::Video,
                    parser::MediaKind::Image => SourceEntryKind::Photo,
                };
                let media_index = post
                    .media
                    .iter()
                    .position(|candidate| candidate.id == item.id)
                    .unwrap_or(0);
                let history_item = feed::FeedMedia {
                    post_id: post_id.clone(),
                    media_id: item.id.clone(),
                    index: media_index,
                    url: item.url.clone(),
                    cover: item.cover.clone(),
                    title: if post.text.is_empty() {
                        post.title.clone()
                    } else {
                        post.text.clone()
                    },
                    description: post.text.clone(),
                    author: post.author.clone(),
                    kind: item.kind,
                    referer: referer.clone(),
                };
                let history_commands = Self::record_played_media(host, state, history_item);
                let resource = RemoteResource {
                    url: item.url.clone(),
                    headers: vec![
                        ("User-Agent".into(), USER_AGENT.into()),
                        ("Referer".into(), referer),
                    ],
                    origin_grant: None,
                };
                let cover = item.cover.as_ref().map(|url| RemoteResource {
                    url: url.clone(),
                    headers: Vec::new(),
                    origin_grant: None,
                });
                let details = MediaDetails {
                    creator: post.author,
                    cover,
                    ..MediaDetails::default()
                };
                let title = if post.text.is_empty() {
                    parser::sanitize_source_text(&post.title, 1024, true)
                } else {
                    parser::sanitize_source_text(&post.text, 1024, true)
                };
                let mut commands = vec![
                    StreamBuilder::direct_http(resource)
                        .title(title)
                        .kind(kind)
                        .details(details)
                        .into_command(pending.request_id),
                ];
                commands.extend(history_commands);
                Ok(commands)
            }
            PendingKind::BrowseShare {
                referer,
                post_id,
                mid,
            } => {
                let post = match parser::parse_share_response(&value, &post_id) {
                    Ok(post) => post,
                    Err(message) => {
                        return Ok(vec![pending_error(
                            pending.request_id,
                            is_password_login,
                            message,
                            SourceErrorKind::NotFound,
                        )]);
                    }
                };
                let page = build_share_page(state, &post, &post_id, mid.as_deref(), &referer);
                Ok(vec![HostCommand::ProvideSourcePage {
                    request_id: pending.request_id,
                    page: Box::new(page),
                }])
            }
        }
    }
}

fn build_comments_page(
    post_id: &str,
    page_index: u32,
    comments: parser::ParsedCommentPage,
) -> (SourcePage, Vec<(String, feed::FeedMedia)>) {
    let referer = format!("https://h5.ippzone.com/pp/post/{post_id}");
    let mut entries = Vec::new();
    let mut cached = Vec::new();
    for comment in comments.comments {
        let author = comment
            .author
            .as_deref()
            .map(|value| parser::sanitize_source_text(value, 128, true))
            .filter(|value| !value.is_empty());
        let text = parser::sanitize_source_text(&comment.text, 700, false);
        entries.push(SourceEntry {
            playback_id: None,
            details: None,
            id: format!("comment:{post_id}:{}", comment.id),
            name: author
                .as_ref()
                .map(|name| format!("{name}：{}", if text.is_empty() { "评论" } else { &text }))
                .unwrap_or_else(|| {
                    if text.is_empty() {
                        format!("评论 {}", comment.id)
                    } else {
                        text.clone()
                    }
                }),
            kind: SourceEntryKind::Folder,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle: author.clone(),
            variants: Vec::new(),
            thumbnail: None,
            badge: Some(if comment.reply_count > 0 {
                format!("评论 · {} 条回复", comment.reply_count.min(999_999))
            } else {
                "评论".to_owned()
            }),
            description: (!text.is_empty())
                .then(|| parser::sanitize_source_text(&text, 500, false)),
            watched_ratio: None,
            actions: Vec::new(),
            playable_folder: false,
        });
        for (index, media) in comment.media.iter().enumerate() {
            let entry_id = format!(
                "comment-media:{post_id}:{}:{}:{index}",
                comment.id, media.id
            );
            let kind = match media.kind {
                parser::MediaKind::Video => SourceEntryKind::Video,
                parser::MediaKind::Image => SourceEntryKind::Photo,
            };
            let media_title = if text.is_empty() {
                format!(
                    "{} · 评论媒体 {}",
                    author.as_deref().unwrap_or("皮友"),
                    index + 1
                )
            } else {
                format!(
                    "{} · {}",
                    author.as_deref().unwrap_or("皮友"),
                    parser::sanitize_source_text(&text, 300, true)
                )
            };
            entries.push(SourceEntry {
                playback_id: None,
                details: Some(MediaDetails {
                    creator: author.clone(),
                    cover: None,
                    ..MediaDetails::default()
                }),
                id: entry_id.clone(),
                name: media_title.clone(),
                kind,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: author.clone(),
                variants: Vec::new(),
                thumbnail: Some(RemoteResource {
                    url: media.cover.as_deref().unwrap_or(&media.url).to_owned(),
                    headers: vec![("Referer".into(), referer.clone())],
                    origin_grant: None,
                }),
                badge: Some(
                    if media.kind == parser::MediaKind::Video {
                        "评论视频"
                    } else {
                        "评论图片"
                    }
                    .to_owned(),
                ),
                description: (!text.is_empty())
                    .then(|| parser::sanitize_source_text(&text, 500, false)),
                watched_ratio: None,
                actions: if media.kind == parser::MediaKind::Video {
                    vec![
                        EntryActionSpec {
                            id: feed::SHARE_VIDEO_ACTION_ID.to_owned(),
                            label: "复制视频直链".to_owned(),
                            icon: Some("share".to_owned()),
                        },
                        EntryActionSpec {
                            id: feed::SHARE_POST_ACTION_ID.to_owned(),
                            label: "复制原帖链接".to_owned(),
                            icon: Some("link".to_owned()),
                        },
                    ]
                } else {
                    Vec::new()
                },
                playable_folder: false,
            });
            cached.push((
                entry_id,
                feed::FeedMedia {
                    post_id: post_id.to_owned(),
                    media_id: format!("comment-{}-{}", comment.id, media.id),
                    index,
                    url: media.url.clone(),
                    cover: media.cover.clone(),
                    title: media_title,
                    description: text.clone(),
                    author: author.clone(),
                    kind: media.kind,
                    referer: referer.clone(),
                },
            ));
        }
    }
    let next_page = if comments.has_more {
        comments
            .next_cursor
            .as_deref()
            .filter(|cursor| !cursor.is_empty())
            .map(|cursor| {
                json!({"page": page_index.saturating_add(1), "next_cb": cursor}).to_string()
            })
    } else {
        None
    };
    let page = SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: feed::SOURCE_ID.to_owned(),
        folder_id: Some(format!("{}{}", feed::COMMENTS_FOLDER_PREFIX, post_id)),
        parent_id: None,
        title: format!("评论 · 帖子 {post_id}"),
        entries,
        next_page,
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
        breadcrumbs: vec![BreadcrumbItem {
            folder_id: None,
            label: "皮皮搞笑 · 推荐".to_owned(),
        }],
    };
    (page, cached)
}

fn build_comment_replies_page(
    post_id: &str,
    parent_comment_id: &str,
    page_index: u32,
    replies: parser::ParsedCommentPage,
) -> (SourcePage, Vec<(String, feed::FeedMedia)>) {
    let (mut page, cached) = build_comments_page(post_id, page_index, replies);
    page.folder_id = Some(format!("comment:{post_id}:{parent_comment_id}"));
    page.parent_id = Some(format!("{}{}", feed::COMMENTS_FOLDER_PREFIX, post_id));
    page.title = format!("评论回复 · {parent_comment_id}");
    (page, cached)
}

fn activity_kind_key(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::LikedPosts => "liked_posts",
        ActivityKind::LikedReviews => "liked_reviews",
        ActivityKind::Favorites => "favorites",
        ActivityKind::MarkEye => "mark_eye",
        ActivityKind::Following => "following",
    }
}

fn activity_cursor(raw: Option<&str>, kind: ActivityKind) -> Result<Value, &'static str> {
    let expected = activity_kind_key(kind);
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return Ok(json!({"kind": expected}));
    };
    let value: Value =
        iris_plugin_sdk::serde_json::from_str(raw).map_err(|_| "个人列表分页游标无效")?;
    if value.get("kind").and_then(Value::as_str) != Some(expected) {
        return Err("个人列表分页游标与当前列表不匹配");
    }
    Ok(value)
}

fn response_value<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .or_else(|| value.pointer(&format!("/data/{key}")))
}

fn response_u64(value: &Value, key: &str) -> Option<u64> {
    response_value(value, key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|raw| raw.parse::<u64>().ok()))
    })
}

fn response_string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    response_value(value, key).and_then(Value::as_str)
}

fn response_list_len(value: &Value) -> usize {
    value
        .pointer("/data/list")
        .or_else(|| value.get("list"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn response_has_more(value: &Value) -> bool {
    response_value(value, "more").is_some_and(|more| {
        more.as_bool() == Some(true)
            || more.as_i64().is_some_and(|number| number > 0)
            || more
                .as_str()
                .is_some_and(|text| text == "1" || text.eq_ignore_ascii_case("true"))
    })
}

/// Resolve an upstream cursor after the caller has reset state for a fresh root visit.
/// Explicit non-empty Iris cursors continue the current recommendation session.
fn should_reset_recommendation_session(folder_id: Option<&str>, page: Option<&str>) -> bool {
    folder_id == Some(feed::REFRESH_FOLDER_ID)
        || (folder_id.is_none() && page.is_none_or(str::is_empty))
}

/// Resolve an upstream cursor after the caller has reset state for a fresh root visit.
/// Explicit non-empty Iris cursors continue the current recommendation session.
fn recommendation_page_request(
    state: &WindowState,
    requested_cursor: Option<&str>,
) -> Result<(&'static str, String), &'static str> {
    let cursor = requested_cursor
        .filter(|value| !value.is_empty())
        .or(state.feed_cursor.as_deref());
    let selection = state.feed_tab.as_deref().unwrap_or("推荐");
    feed::feed_page_request(selection, cursor)
}

fn first_comment_preview(raw: &Value) -> Option<String> {
    let page = parser::parse_review_response(raw).ok()?;
    let comment = page.comments.into_iter().next()?;
    let text = parser::sanitize_source_text(&comment.text, 108, true);
    if !text.is_empty() {
        return Some(text);
    }
    comment.media.first().map(|media| match media.kind {
        parser::MediaKind::Video => "含视频评论".to_owned(),
        parser::MediaKind::Image => "含图片评论".to_owned(),
    })
}

fn pending_error(
    request_id: Id,
    is_password_login: bool,
    message: impl Into<String>,
    kind: SourceErrorKind,
) -> HostCommand {
    let message = message.into();
    if is_password_login {
        ui::toast(message)
    } else {
        source_error(request_id, message, kind, None)
    }
}

fn response_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn select_media<'a>(
    post: &'a parser::ParsedPost,
    media_id: Option<&str>,
) -> Option<&'a parser::MediaItem> {
    match media_id {
        Some(id) => post.media.iter().find(|item| item.id == id),
        None => post.media.first(),
    }
}

fn share_request_body(post_id: &str, referer: &str) -> String {
    let mid = parser::extract_post_identity(referer)
        .ok()
        .and_then(|(_, mid)| mid)
        .map_or("null".to_owned(), |value| value);
    format!(r#"{{"mid":{mid},"pid":{post_id},"type":"post"}}"#)
}

fn canonical_referer(post_id: &str, mid: &str) -> String {
    if !mid.is_empty() && mid.bytes().all(|b| b.is_ascii_digit()) {
        format!("https://h5.ippzone.com/pp/post/{post_id}?pid={post_id}&mid={mid}&type=post")
    } else {
        format!("https://h5.ippzone.com/pp/post/{post_id}?pid={post_id}&type=post")
    }
}

fn build_prompt_page() -> SourcePage {
    build_prompt_page_with_hint(
        "在同一内容源顶部的搜索框中粘贴完整皮皮搞笑分享链接并按 Enter；支持视频、单图和多图图集。",
    )
}

fn build_prompt_page_with_hint(hint: &str) -> SourcePage {
    SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: feed::SOURCE_ID.to_owned(),
        folder_id: None,
        parent_id: None,
        title: "分享链接".to_owned(),
        entries: Vec::new(),
        next_page: None,
        // This source is public and needs no login. Iris only renders auth_hint
        // inside its login card, so put the usage instruction in a visible breadcrumb.
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
        breadcrumbs: vec![BreadcrumbItem {
            folder_id: None,
            label: hint.to_owned(),
        }],
    }
}

fn build_share_page(
    state: &mut WindowState,
    post: &parser::ParsedPost,
    post_id: &str,
    mid: Option<&str>,
    referer: &str,
) -> SourcePage {
    let description = parser::sanitize_source_text(&post.text, 512, false);
    let author = post
        .author
        .as_deref()
        .map(|value| parser::sanitize_source_text(value, 512, true))
        .filter(|value| !value.is_empty());
    let page_title = if description.is_empty() {
        parser::sanitize_source_text(&post.title, 1024, false)
    } else {
        parser::sanitize_source_text(&post.text, 1024, false)
    };
    let mut entries = Vec::with_capacity(post.media.len());
    for (index, media) in post.media.iter().enumerate() {
        let (kind, name, badge) = match media.kind {
            parser::MediaKind::Video => (
                SourceEntryKind::Video,
                if post
                    .media
                    .iter()
                    .filter(|item| item.kind == parser::MediaKind::Video)
                    .count()
                    > 1
                {
                    format!("视频 {}", index + 1)
                } else {
                    "视频".to_owned()
                },
                "视频",
            ),
            parser::MediaKind::Image => (
                SourceEntryKind::Photo,
                format!("图片 {}", index + 1),
                "图片",
            ),
        };
        let thumb = media.cover.as_deref().unwrap_or(&media.url);
        let entry_id = format!("asset:{post_id}:{}:{}:{index}", mid.unwrap_or(""), media.id);
        let media_title = if description.is_empty() {
            format!("皮皮搞笑 · {post_id}")
        } else {
            parser::sanitize_source_text(&description, 900, true)
        };
        let actions = match media.kind {
            parser::MediaKind::Video => vec![
                EntryActionSpec {
                    id: feed::SHARE_VIDEO_ACTION_ID.to_owned(),
                    label: "复制视频直链".to_owned(),
                    icon: Some("share".to_owned()),
                },
                EntryActionSpec {
                    id: feed::SHARE_POST_ACTION_ID.to_owned(),
                    label: "复制原帖链接".to_owned(),
                    icon: Some("link".to_owned()),
                },
                EntryActionSpec {
                    id: feed::COMMENTS_ACTION_ID.to_owned(),
                    label: "_O".to_owned(),
                    icon: None,
                },
            ],
            parser::MediaKind::Image => vec![
                EntryActionSpec {
                    id: feed::COPY_IMAGE_ACTION_ID.to_owned(),
                    label: "复制图片".to_owned(),
                    icon: Some("image".to_owned()),
                },
                EntryActionSpec {
                    id: feed::SHARE_POST_ACTION_ID.to_owned(),
                    label: "复制原帖链接".to_owned(),
                    icon: Some("link".to_owned()),
                },
                EntryActionSpec {
                    id: feed::COMMENTS_ACTION_ID.to_owned(),
                    label: "_O".to_owned(),
                    icon: None,
                },
            ],
        };
        entries.push(SourceEntry {
            playback_id: None,
            details: None,
            id: entry_id.clone(),
            name,
            kind,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle: author.clone(),
            variants: Vec::new(),
            thumbnail: Some(RemoteResource {
                url: thumb.to_owned(),
                headers: vec![("Referer".into(), referer.to_owned())],
                origin_grant: None,
            }),
            badge: Some(badge.to_owned()),
            description: (!description.is_empty()).then(|| description.clone()),
            watched_ratio: None,
            actions,
            playable_folder: false,
        });
        state.feed_media.insert(
            entry_id,
            feed::FeedMedia {
                post_id: post_id.to_owned(),
                media_id: media.id.clone(),
                index,
                url: media.url.clone(),
                cover: media.cover.clone(),
                title: media_title,
                description: description.clone(),
                author: author.clone(),
                kind: media.kind,
                referer: referer.to_owned(),
            },
        );
    }
    SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: feed::SOURCE_ID.to_owned(),
        folder_id: None,
        parent_id: None,
        title: page_title,
        entries,
        next_page: None,
        authenticated: false,
        auth_hint: Some("选择视频或图片即可交给 Iris 原生播放器；多图帖子会逐张列出。".to_owned()),
        filters: Vec::new(),
        breadcrumbs: Vec::new(),
    }
}

iris_plugin_sdk::export_typed_plugin!(Plugin, |plugin, event| {
    let mut host = iris_plugin_sdk::client::WasmHost;
    plugin.on_event(&mut host, event)
});

#[cfg(test)]
mod tests {
    use super::{
        build_prompt_page, build_prompt_page_with_hint, build_share_page, canonical_referer,
        share_request_body,
    };
    use crate::feed;
    use crate::parser;
    use crate::parser::{MediaItem, MediaKind, ParsedPost};
    use iris_plugin_sdk::{
        api::SourceEntryKind,
        serde_json::{self, Value},
    };

    #[test]
    fn comment_video_entries_are_playable_and_shareable() {
        let comments = crate::parser::ParsedCommentPage {
            comments: vec![crate::parser::ParsedComment {
                id: "71001".to_owned(),
                author: Some("评论作者".to_owned()),
                text: "评论中的视频".to_owned(),
                parent_id: None,
                reply_count: 2,
                media: vec![MediaItem {
                    kind: MediaKind::Video,
                    id: "81001".to_owned(),
                    url: "https://video03.szsttkj.com/comment/81001.mp4".to_owned(),
                    cover: Some("https://file.ippzone.com/img/frame/id/81001".to_owned()),
                }],
            }],
            next_cursor: None,
            has_more: false,
        };

        let (page, cached) = super::build_comments_page("12345", 0, comments);
        assert_eq!(page.entries.len(), 2);
        let video = &page.entries[1];
        assert_eq!(video.kind, SourceEntryKind::Video);
        assert_eq!(video.actions.len(), 2);
        assert_eq!(video.actions[0].id, feed::SHARE_VIDEO_ACTION_ID);
        assert_eq!(video.actions[1].id, feed::SHARE_POST_ACTION_ID);
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].0, video.id);
        assert_eq!(
            cached[0].1.url,
            "https://video03.szsttkj.com/comment/81001.mp4"
        );
        assert_eq!(cached[0].1.referer, "https://h5.ippzone.com/pp/post/12345");
    }

    #[test]
    fn comments_page_preserves_opaque_pagination_and_reply_folder_identity() {
        let comments = crate::parser::ParsedCommentPage {
            comments: vec![crate::parser::ParsedComment {
                id: "71020".to_owned(),
                author: Some("楼主".to_owned()),
                text: "带有楼中楼回复".to_owned(),
                parent_id: Some("71000".to_owned()),
                reply_count: 4,
                media: Vec::new(),
            }],
            next_cursor: Some("opaque-next-cursor".to_owned()),
            has_more: true,
        };

        let (page, cached) = super::build_comments_page("12345", 2, comments);
        assert!(cached.is_empty());
        assert_eq!(page.folder_id.as_deref(), Some("comments:12345"));
        let cursor: Value = serde_json::from_str(page.next_page.as_deref().unwrap()).unwrap();
        assert_eq!(cursor["page"], 3);
        assert_eq!(cursor["next_cb"], "opaque-next-cursor");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].id, "comment:12345:71020");
        assert_eq!(page.entries[0].kind, SourceEntryKind::Folder);
        assert!(
            page.entries[0]
                .badge
                .as_deref()
                .unwrap()
                .contains("4 条回复")
        );
    }

    #[test]
    fn comment_replies_page_keeps_parent_folder_and_media_actions() {
        let replies = crate::parser::ParsedCommentPage {
            comments: vec![crate::parser::ParsedComment {
                id: "71021".to_owned(),
                author: Some("回复作者".to_owned()),
                text: "回复中的视频".to_owned(),
                parent_id: Some("71020".to_owned()),
                reply_count: 0,
                media: vec![MediaItem {
                    kind: MediaKind::Video,
                    id: "81021".to_owned(),
                    url: "https://video03.szsttkj.com/comment/81021.mp4".to_owned(),
                    cover: None,
                }],
            }],
            next_cursor: Some("reply-next".to_owned()),
            has_more: true,
        };

        let (page, cached) = super::build_comment_replies_page("12345", "71020", 4, replies);
        assert_eq!(page.folder_id.as_deref(), Some("comment:12345:71020"));
        assert_eq!(page.parent_id.as_deref(), Some("comments:12345"));
        assert_eq!(page.title, "评论回复 · 71020");
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[0].id, "comment:12345:71021");
        assert_eq!(page.entries[1].kind, SourceEntryKind::Video);
        assert_eq!(page.entries[1].actions.len(), 2);
        assert_eq!(cached.len(), 1);
        let cursor: Value = serde_json::from_str(page.next_page.as_deref().unwrap()).unwrap();
        assert_eq!(cursor["page"], 5);
        assert_eq!(cursor["next_cb"], "reply-next");
    }

    #[test]
    fn comments_page_does_not_advertise_a_cursor_when_server_says_no_more() {
        let comments = crate::parser::ParsedCommentPage {
            comments: Vec::new(),
            next_cursor: Some("stale-cursor".to_owned()),
            has_more: false,
        };

        let (page, _) = super::build_comments_page("12345", 0, comments);
        assert!(page.next_page.is_none());
    }

    #[test]
    fn first_playback_loads_existing_history_before_persisting_new_item() {
        use iris_plugin_sdk::{
            api::v2::task::{CredentialBucket, Task},
            serde_json::json,
            testing::MockHost,
        };

        let mut host = MockHost::default();
        let mut state = super::WindowState::default();
        let media = feed::FeedMedia {
            post_id: "123".to_owned(),
            media_id: "9001".to_owned(),
            index: 0,
            url: "https://video03.szsttkj.com/video/test.mp4".to_owned(),
            cover: None,
            title: "测试视频".to_owned(),
            description: "测试视频".to_owned(),
            author: Some("皮友".to_owned()),
            kind: MediaKind::Video,
            referer: "https://h5.ippzone.com/pp/post/123".to_owned(),
        };

        let record_commands = super::Plugin::record_played_media(&mut host, &mut state, media);
        assert!(record_commands.is_empty());
        assert_eq!(state.play_history.len(), 1);
        assert!(!state.history_loaded);

        let (read_operation, read_task) = host.pop();
        assert!(state.history_pending.remove(&read_operation).is_some());
        assert!(matches!(
            read_task,
            Task::SecretRead {
                bucket: CredentialBucket::Plugin,
                ref key,
            } if key == "pipigx-play-history"
        ));

        let commands = super::Plugin::complete_history_read(
            &mut host,
            &mut state,
            json!({"ok":{"store_value":null,"revision":null}}),
            super::HistoryContinuation {
                request_id: None,
                kind: super::HistoryTaskKind::Read,
            },
        )
        .unwrap();
        assert!(commands.is_empty());
        assert!(state.history_loaded);
        assert_eq!(state.play_history.len(), 1);
        assert_eq!(state.play_history[0].post_id, "123");

        let (write_operation, write_task) = host.pop();
        assert!(state.history_pending.remove(&write_operation).is_some());
        assert!(matches!(
            write_task,
            Task::SecretWrite {
                bucket: CredentialBucket::Plugin,
                ref key,
                ref value,
            } if key == "pipigx-play-history"
                && value.as_deref().is_some_and(|raw| raw.contains(r#""post_id":"123""#))
                && value.as_deref().is_some_and(|raw| raw.contains(r#""media_id":"9001""#))
        ));
        let write_commands = super::Plugin::complete_history_write(
            &mut host,
            &mut state,
            json!({"ok":{"stored":true,"revision":null}}),
            super::HistoryContinuation {
                request_id: None,
                kind: super::HistoryTaskKind::Write,
            },
        )
        .unwrap();
        assert!(write_commands.is_empty());
        assert!(state.history_pending.is_empty());
        let _ = (read_operation, write_operation);
    }

    #[test]
    fn failed_or_corrupt_history_reads_never_overwrite_saved_records() {
        use iris_plugin_sdk::{serde_json::json, testing::MockHost};

        for result in [
            json!({"error":{"code":-1,"message":"secret read denied"}}),
            json!({"ok":{"store_value":"not valid json","revision":null}}),
            json!({"ok":{"store_value":"{}","revision":null}}),
        ] {
            let mut host = MockHost::default();
            let mut state = super::WindowState::default();
            let media = feed::FeedMedia {
                post_id: "123".to_owned(),
                media_id: "9001".to_owned(),
                index: 0,
                url: "https://video03.szsttkj.com/video/test.mp4".to_owned(),
                cover: None,
                title: "测试视频".to_owned(),
                description: "测试视频".to_owned(),
                author: None,
                kind: MediaKind::Video,
                referer: "https://h5.ippzone.com/pp/post/123".to_owned(),
            };
            let commands = super::Plugin::record_played_media(&mut host, &mut state, media);
            assert!(commands.is_empty());
            let (read_operation, _read_task) = host.pop();
            assert!(state.history_pending.remove(&read_operation).is_some());

            let commands = super::Plugin::complete_history_read(
                &mut host,
                &mut state,
                result,
                super::HistoryContinuation {
                    request_id: None,
                    kind: super::HistoryTaskKind::Read,
                },
            )
            .unwrap();
            assert!(
                !commands.is_empty(),
                "a history read failure should be visible"
            );
            assert!(!state.history_loaded, "failed reads must remain retryable");
            assert_eq!(state.play_history.len(), 1);
            assert!(
                host.pop_task().is_none(),
                "a failed history read must not submit a destructive empty write"
            );
        }
    }

    #[test]
    fn browse_guest_and_recommend_events_roundtrip_through_the_typed_reply_codec() {
        use iris_plugin_sdk::serde_json::json;
        use iris_plugin_sdk::{
            api::v2::{
                Generation, HostCommand, HostEvent, Id, MESSAGE_LIMIT, Reply, Role,
                task::{CredentialBucket, Task},
            },
            json::{decode, encode},
            testing::{MockHost, init_event},
        };

        fn scoped(
            window: u64,
            generation: Generation,
            body: HostEvent<iris_plugin_sdk::serde_json::Value>,
        ) -> HostEvent<iris_plugin_sdk::serde_json::Value> {
            HostEvent::Window {
                window: Id(window),
                generation,
                body: Box::new(body),
            }
        }

        // Exercise the SDK's real event JSON decoder before plugin dispatch.
        fn dispatch_event(
            plugin: &mut super::Plugin,
            host: &mut MockHost,
            event: HostEvent<iris_plugin_sdk::serde_json::Value>,
        ) -> Vec<HostCommand> {
            let input = encode(&event, MESSAGE_LIMIT).unwrap();
            let decoded: HostEvent<iris_plugin_sdk::serde_json::Value> =
                decode(&input, MESSAGE_LIMIT).unwrap();
            plugin.on_event(host, decoded).unwrap()
        }

        fn complete_response_at(
            plugin: &mut super::Plugin,
            host: &mut MockHost,
            window: u64,
            generation: Generation,
            request_op: Id,
            stream_handle: Id,
            blob_id: Id,
            response_url: &str,
            body: &[u8],
        ) -> Vec<HostCommand> {
            let response = HostEvent::Completed {
                operation_id: request_op,
                generation,
                result: json!({ "ok": {
                    "state": "response",
                    "stream_handle": stream_handle.0.to_string(),
                    "status": 200,
                    "url": response_url,
                    "headers": [],
                    "written": null
                }}),
            };
            let commands = dispatch_event(plugin, host, scoped(window, generation, response));
            assert!(commands.is_empty());

            let (read_op, read_task) = host.pop();
            assert!(matches!(read_task, Task::HttpRead { handle, .. } if handle == stream_handle));
            host.insert_blob(blob_id, body.to_vec());
            let read = HostEvent::Completed {
                operation_id: read_op,
                generation,
                result: json!({ "ok": {
                    "eof": true,
                    "text": false,
                    "blob": blob_id.0.to_string()
                }}),
            };
            dispatch_event(plugin, host, scoped(window, generation, read))
        }

        fn complete_response(
            plugin: &mut super::Plugin,
            host: &mut MockHost,
            window: u64,
            generation: Generation,
            request_op: Id,
            stream_handle: Id,
            blob_id: Id,
            body: &[u8],
        ) -> Vec<HostCommand> {
            complete_response_at(
                plugin,
                host,
                window,
                generation,
                request_op,
                stream_handle,
                blob_id,
                "https://h5.ippzone.com/index/recommend",
                body,
            )
        }

        let mut plugin = super::Plugin::default();
        let mut host = MockHost::with_random_fill(7);
        let window = 42;
        let generation = Generation::default();
        let init = init_event(Role::Control);
        assert!(dispatch_event(&mut plugin, &mut host, init).is_empty());

        let browse = HostEvent::SourceBrowse {
            request_id: Id(100),
            source_id: "recommend".into(),
            folder_id: None,
            page: None,
            query: None,
            filters: Default::default(),
        };
        let commands = dispatch_event(&mut plugin, &mut host, scoped(window, generation, browse));
        assert!(commands.is_empty());
        let (secret_op, secret_task) = host.pop();
        assert!(matches!(
            secret_task,
            Task::SecretRead {
                bucket: CredentialBucket::Plugin,
                ref key,
            } if key == "pipigx-account"
        ));
        let secret_result = HostEvent::Completed {
            operation_id: secret_op,
            generation,
            result: json!({ "ok": { "store_value": null, "revision": null } }),
        };
        let commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, secret_result),
        );
        assert!(commands.is_empty());
        let (guest_op, guest_task) = host.pop();
        assert!(matches!(guest_task, Task::HttpStart { method, .. } if method == "POST"));

        let guest_json =
            r#"{"ret":1,"mid":123456,"token":"guest-token","pw":"guest-pw"}"#.as_bytes();
        let commands = complete_response(
            &mut plugin,
            &mut host,
            window,
            generation,
            guest_op,
            Id(501),
            Id(601),
            guest_json,
        );
        assert!(commands.is_empty());

        let (config_op, config_task) = host.pop();
        let config_url = match config_task {
            Task::HttpStart { method, url, .. } if method == "POST" => url,
            other => panic!("expected hot-config POST, got {other:?}"),
        };
        assert!(config_url.contains("/config/get_hot_config"));
        let hot_config_json = json!({
            "ret": 1,
            "hot_config": json!({
                "config": {
                    "homeTab": {
                        "items": [{
                            "ename": "creator_channel",
                            "tab_id": 991,
                            "name": "皮友拍",
                            "type": "waterfall"
                        }]
                    }
                }
            }).to_string()
        }).to_string();
        let commands = complete_response_at(
            &mut plugin,
            &mut host,
            window,
            generation,
            config_op,
            Id(504),
            Id(604),
            &config_url,
            hot_config_json.as_bytes(),
        );
        assert!(commands.is_empty());

        let (feed_op, feed_task) = host.pop();
        assert!(matches!(feed_task, Task::HttpStart { method, url, .. } if
            method == "POST" && url.contains("/index/recommend")));
        let feed_json = r#"{"ret":1,"data":{"list":[
            {"id":123,"content":"测试视频","member":{"name":"皮友"},
             "imgs":[{"id":9001,"video":1}],
             "videos":{"9001":{"url":"https://video03.szsttkj.com/video/test.mp4"}}},
            {"id":124,"content":"测试图片","member":{"name":"皮友B"},
             "imgs":[{"id":9002,"video":0,
               "url":"https://file.ippzone.com/img/view/id/9002.jpg"}]}
        ]}}"#
            .as_bytes();
        let commands = complete_response(
            &mut plugin,
            &mut host,
            window,
            generation,
            feed_op,
            Id(502),
            Id(602),
            feed_json,
        );
        assert!(commands.is_empty());
        let (preview_op, preview_task) = host.pop();
        assert!(
            matches!(preview_task, Task::HttpStart { url, .. } if url.contains("/review/reviewsV2"))
        );
        let first_comment_json = r#"{"ret":1,"data":{"list":[
            {"id":555,"review":"这条评论值得一看","mname":"评论皮友","subreviewcnt":0,"imgs":[]}
        ],"more":0,"next_cb":""}}"#
            .as_bytes();
        let commands = complete_response(
            &mut plugin,
            &mut host,
            window,
            generation,
            preview_op,
            Id(503),
            Id(603),
            first_comment_json,
        );
        assert_eq!(commands.len(), 1);
        assert!(matches!(
            &commands[0],
            HostCommand::ProvideSourcePage { page, .. }
                if page.entries.len() == 2
                    && page.entries[0].kind == SourceEntryKind::Video
                    && page.entries[0].actions.iter().any(|action|
                        action.id == feed::COMMENTS_ACTION_ID
                            && action.label == "_O"
                            && action.icon.is_none())
                    && page.entries[1].kind == SourceEntryKind::Photo
                    && page.entries[1].actions.iter().any(|action|
                        action.id == feed::COPY_IMAGE_ACTION_ID && action.label == "复制图片")
                    && page.entries[1].actions.iter().any(|action| action.id == feed::SHARE_POST_ACTION_ID)
                    && page.entries[1].actions.iter().any(|action| action.id == feed::COMMENTS_ACTION_ID)
                    && page.filters.len() == 2
                    && page.filters[0].label == "分类"
                    && page.filters[0].options.iter().any(|option|
                        option.label == "皮友拍" && option.value.starts_with("navtag:"))
                    && page.filters[0].options.last().is_some_and(|option|
                        option.value == feed::REFRESH_ACTION_ID && option.label == "刷新列表")
                    && page.filters[1].id == feed::PERSONAL_FILTER_ID
                    && page.filters[1].label == "我的"
                    && page.filters[1].required
                    && page.filters[1].options.last().is_some_and(|option|
                        option.value == feed::ACCOUNT_ACTION_ID && option.label == "登录 / 切换账号")
        ));

        // Exercise the same Reply<HostCommand> JSON boundary used by iris_on_event.
        let bytes = encode(&Reply::Ok { ok: commands }, 64 * 1024).unwrap();
        let decoded: Reply<HostCommand> =
            iris_base::bounded_json::decode_exact(&bytes, 64 * 1024).unwrap();
        assert!(matches!(decoded, Reply::Ok { ok }
            if matches!(ok.as_slice(), [HostCommand::ProvideSourcePage { page, .. }]
                if page.entries.len() == 2
                    && page.entries[0].actions.iter().any(|action|
                        action.id == feed::COMMENTS_ACTION_ID
                            && action.label == "_O" && action.icon.is_none())
                    && page.entries[1].kind == SourceEntryKind::Photo
                    && page.entries[1].actions.iter().any(|action| action.id == feed::COPY_IMAGE_ACTION_ID)
                    && page.entries[1].actions.iter().any(|action| action.id == feed::SHARE_POST_ACTION_ID)
                    && page.entries[1].actions.iter().any(|action| action.id == feed::COMMENTS_ACTION_ID)
                    && page.filters.len() == 2
                    && page.filters[0].label == "分类"
                    && page.filters[0].options.last().is_some_and(|option|
                        option.value == feed::REFRESH_ACTION_ID && option.label == "刷新列表")
                    && page.filters[1].id == feed::PERSONAL_FILTER_ID
                    && page.filters[1].label == "我的"
                    && page.filters[1].required
                    && page.filters[1].options.last().is_some_and(|option|
                        option.value == feed::ACCOUNT_ACTION_ID && option.label == "登录 / 切换账号"))));

        // Choosing the account option under 我的 keeps the recommendation page and opens the account dialog.
        let account_selection = HostEvent::SourceBrowse {
            request_id: Id(149),
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            page: None,
            query: None,
            filters: [(
                feed::PERSONAL_FILTER_ID.to_owned(),
                feed::ACCOUNT_ACTION_ID.to_owned(),
            )]
            .into(),
        };
        let account_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, account_selection),
        );
        assert_eq!(account_commands.len(), 2);
        assert!(matches!(
            account_commands.first(),
            Some(HostCommand::ProvideSourcePage { page, .. })
                if page.filters.len() == 2 && page.filters[1].label == "我的"
        ));
        // Opening a comment page and returning to the root must restore the
        // exact recommendation snapshot without starting another upstream request.
        let comments_browse = HostEvent::SourceBrowse {
            request_id: Id(150),
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: Some(format!("{}123", feed::COMMENTS_FOLDER_PREFIX)),
            page: None,
            query: None,
            filters: Default::default(),
        };
        let commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, comments_browse),
        );
        assert!(commands.is_empty());
        let (_, comment_task) = host.pop();
        assert!(
            matches!(comment_task, Task::HttpStart { url, .. } if url.contains("/review/reviewsV2"))
        );

        let return_to_root = HostEvent::SourceBrowse {
            request_id: Id(151),
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            page: None,
            query: None,
            filters: Default::default(),
        };
        let restored = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, return_to_root),
        );
        assert!(matches!(
            restored.as_slice(),
            [HostCommand::ProvideSourcePage { page, .. }]
                if page.entries.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>()
                    == ["feed:123:9001:0", "feed:124:9002:0"]
        ));

        let share_video = HostEvent::SourceEntryAction {
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "feed:123:9001:0".to_owned(),
            action_id: feed::SHARE_VIDEO_ACTION_ID.to_owned(),
        };
        let share_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, share_video),
        );
        assert!(matches!(
            share_commands.first(),
            Some(HostCommand::CopyToClipboard { text })
                if text == "https://video03.szsttkj.com/video/test.mp4"
        ));

        let copy_image = HostEvent::SourceEntryAction {
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "feed:124:9002:0".to_owned(),
            action_id: feed::COPY_IMAGE_ACTION_ID.to_owned(),
        };
        let copy_image_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, copy_image),
        );
        assert!(copy_image_commands.is_empty());
        let (copy_image_op, copy_image_task) = host.pop();
        assert!(matches!(
            copy_image_task,
            Task::HttpStart { method, url, .. }
                if method == "GET" && url == "https://file.ippzone.com/img/view/id/9002.jpg"
        ));
        let image_commands = complete_response(
            &mut plugin,
            &mut host,
            window,
            generation,
            copy_image_op,
            Id(710),
            Id(711),
            b"\x89PNG\r\n\x1a\n",
        );
        assert!(matches!(
            image_commands.as_slice(),
            [HostCommand::CopyImageToClipboard { image }] if image.0 > 0
        ));

        let open_image_comments = HostEvent::SourceEntryAction {
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "feed:124:9002:0".to_owned(),
            action_id: feed::COMMENTS_ACTION_ID.to_owned(),
        };
        let image_comments_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, open_image_comments),
        );
        assert!(matches!(
            image_comments_commands.as_slice(),
            [HostCommand::OpenSourceFolder { source_id, folder_id: Some(folder) }]
                if source_id == feed::SOURCE_ID && folder == "comments:124"
        ));
        let open_comments = HostEvent::SourceEntryAction {
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "feed:123:9001:0".to_owned(),
            action_id: feed::COMMENTS_ACTION_ID.to_owned(),
        };
        let open_comments_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, open_comments),
        );
        assert!(matches!(
            open_comments_commands.as_slice(),
            [HostCommand::OpenSourceFolder { source_id, folder_id: Some(folder) }]
                if source_id == feed::SOURCE_ID && folder == "comments:123"
        ));

        let window_id = Id(window);
        {
            let state = plugin.windows.get_mut(&window_id).unwrap();
            let media = state.feed_media.get("feed:123:9001:0").cloned().unwrap();
            state
                .feed_media
                .insert("asset:123:42:9001:0".to_owned(), media);
        }
        let share_source_action = HostEvent::SourceEntryAction {
            source_id: super::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "asset:123:42:9001:0".to_owned(),
            action_id: feed::SHARE_VIDEO_ACTION_ID.to_owned(),
        };
        let share_source_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, share_source_action),
        );
        assert!(matches!(
            share_source_commands.first(),
            Some(HostCommand::CopyToClipboard { text })
                if text == "https://video03.szsttkj.com/video/test.mp4"
        ));

        let copy_original_post = HostEvent::SourceEntryAction {
            source_id: super::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: "asset:123:42:9001:0".to_owned(),
            action_id: feed::SHARE_POST_ACTION_ID.to_owned(),
        };
        let original_post_commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, copy_original_post),
        );
        assert!(matches!(
            original_post_commands.first(),
            Some(HostCommand::CopyToClipboard { text })
                if text == "https://h5.ippzone.com/pp/post/123"
        ));

        let refresh = HostEvent::SourceEntryAction {
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            entry_id: feed::REFRESH_FOLDER_ID.to_owned(),
            action_id: feed::REFRESH_ACTION_ID.to_owned(),
        };
        let commands = dispatch_event(&mut plugin, &mut host, scoped(window, generation, refresh));
        assert!(matches!(
            commands.as_slice(),
            [HostCommand::RefreshSource { source_id }] if source_id == feed::SOURCE_ID
        ));
        {
            let state = plugin.windows.get(&window_id).unwrap();
            assert!(state.feed_session_id.is_none());
            assert!(state.feed_cursor.is_none());
            assert!(state.feed_media.is_empty());
        }

        // When the host reopens the root after RefreshSource, a new session is created.
        let refresh_browse = HostEvent::SourceBrowse {
            request_id: Id(200),
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            page: None,
            query: None,
            filters: [(feed::FEED_TAB_FILTER_ID.to_owned(), "视频".to_owned())].into(),
        };
        let commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, refresh_browse),
        );
        assert!(commands.is_empty());
        let (_, task) = host.pop();
        assert!(matches!(task, Task::HttpStart { url, .. } if url.contains("/index/recommend")));
        let state = plugin.windows.get(&window_id).unwrap();
        assert!(state.feed_session_id.is_some());
        assert_eq!(state.feed_tab.as_deref(), Some("视频"));
        assert_eq!(
            feed::recommend_page_request(state.feed_cursor.as_deref()).unwrap(),
            ("up", "down:1".to_owned())
        );

        // The refresh option lives inside 分类 and must retain the active category.
        let refresh_from_category = HostEvent::SourceBrowse {
            request_id: Id(201),
            source_id: feed::SOURCE_ID.to_owned(),
            folder_id: None,
            page: None,
            query: None,
            filters: [(
                feed::FEED_TAB_FILTER_ID.to_owned(),
                feed::REFRESH_ACTION_ID.to_owned(),
            )]
            .into(),
        };
        let commands = dispatch_event(
            &mut plugin,
            &mut host,
            scoped(window, generation, refresh_from_category),
        );
        assert!(commands.is_empty());
        let (_, task) = host.pop();
        assert!(matches!(task, Task::HttpStart { url, .. } if url.contains("/index/recommend")));
        let state = plugin.windows.get(&window_id).unwrap();
        assert!(state.feed_session_id.is_some());
        assert_eq!(state.feed_tab.as_deref(), Some("视频"));
    }

    #[test]
    fn share_link_search_uses_the_single_recommendation_source() {
        use iris_plugin_sdk::{
            api::v2::{Generation, HostEvent, Id, task::Task},
            testing::MockHost,
        };

        let mut plugin = super::Plugin::default();
        let mut host = MockHost::default();
        let event = HostEvent::Window {
            window: Id(7),
            generation: Generation::default(),
            body: Box::new(HostEvent::SourceBrowse {
                request_id: Id(8),
                source_id: feed::SOURCE_ID.to_owned(),
                folder_id: None,
                query: Some("https://h5.ippzone.com/pp/post/123?pid=123&mid=42".to_owned()),
                page: None,
                filters: Default::default(),
            }),
        };

        let commands = plugin.on_event(&mut host, event).unwrap();
        assert!(commands.is_empty());
        let (_, task) = host.pop();
        assert!(matches!(
            task,
            Task::HttpStart { url, method, .. }
                if url == super::SHARE_API_URL && method == "POST"
        ));
    }

    #[test]
    fn builds_share_request_for_posts_with_or_without_member_id() {
        let referer = "https://h5.ippzone.com/spacey/post/123?pid=123&mid=42";
        let body = share_request_body("123", referer);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(value["pid"], 123);
        assert_eq!(value["mid"], 42);
        assert_eq!(value["type"], "post");

        let referer = "https://h5.ippzone.com/pp/post/123?pid=123";
        let body = share_request_body("123", referer);
        let value: Value = serde_json::from_str(&body).unwrap();
        assert!(value["mid"].is_null());
    }

    #[test]
    fn builds_an_empty_landing_page_with_visible_usage_guidance() {
        let page = build_prompt_page();
        assert_eq!(page.source_id, feed::SOURCE_ID);
        assert!(page.entries.is_empty());
        assert_eq!(page.title, "分享链接");
        assert!(page.auth_hint.is_none());
        assert!(
            page.breadcrumbs
                .iter()
                .any(|crumb| crumb.label.contains("按 Enter"))
        );
    }

    #[test]
    fn prompt_page_shows_usage_hint_in_visible_breadcrumbs() {
        let page = build_prompt_page();
        assert!(page.entries.is_empty());
        assert!(page.authenticated);
        assert!(page.auth_hint.is_none());
        assert!(
            page.breadcrumbs
                .iter()
                .any(|crumb| crumb.label.contains("搜索框") && crumb.label.contains("分享链接"))
        );
    }

    #[test]
    fn unsupported_keyword_queries_are_rejected_by_link_parser() {
        for query in ["我", "搞笑视频"] {
            assert!(crate::parser::extract_post_identity(query).is_err());
        }
        let page = build_prompt_page_with_hint(
            "暂不支持关键词搜索。请粘贴完整的皮皮搞笑视频或图集分享链接，再按 Enter。",
        );
        assert!(
            page.breadcrumbs
                .iter()
                .any(|crumb| crumb.label.contains("不支持关键词搜索"))
        );
    }

    #[test]
    fn lists_video_and_every_image_in_a_shared_album() {
        let post = ParsedPost {
            id: "123".to_owned(),
            title: "测试帖子".to_owned(),
            author: Some("皮友".to_owned()),
            text: "测试内容".to_owned(),
            media: vec![
                MediaItem {
                    kind: MediaKind::Video,
                    id: "9001".to_owned(),
                    url: "https://cdn.ippzone.com/video/test.mp4".to_owned(),
                    cover: Some("https://file.ippzone.com/img/frame/id/9001".to_owned()),
                },
                MediaItem {
                    kind: MediaKind::Image,
                    id: "9002".to_owned(),
                    url: "https://file.ippzone.com/img/view/id/9002".to_owned(),
                    cover: None,
                },
                MediaItem {
                    kind: MediaKind::Image,
                    id: "9003".to_owned(),
                    url: "https://file.ippzone.com/img/view/id/9003".to_owned(),
                    cover: None,
                },
            ],
        };
        let mut state = super::WindowState::default();
        let page = build_share_page(
            &mut state,
            &post,
            "123",
            Some("42"),
            "https://h5.ippzone.com/pp/post/123?pid=123&mid=42",
        );
        assert_eq!(page.source_id, feed::SOURCE_ID);
        assert_eq!(page.entries.len(), 3);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Video);
        assert_eq!(page.entries[1].kind, SourceEntryKind::Photo);
        assert_eq!(page.entries[2].kind, SourceEntryKind::Photo);
        assert_eq!(page.entries[0].id, "asset:123:42:9001:0");
        assert_eq!(page.entries[0].actions.len(), 3);
        assert_eq!(page.entries[0].actions[0].id, feed::SHARE_VIDEO_ACTION_ID);
        assert_eq!(page.entries[0].actions[1].id, feed::SHARE_POST_ACTION_ID);
        assert_eq!(page.entries[0].actions[2].id, feed::COMMENTS_ACTION_ID);
        for image_entry in &page.entries[1..] {
            assert_eq!(image_entry.actions.len(), 3);
            assert_eq!(image_entry.actions[0].id, feed::COPY_IMAGE_ACTION_ID);
            assert_eq!(image_entry.actions[0].label, "复制图片");
            assert_eq!(image_entry.actions[1].id, feed::SHARE_POST_ACTION_ID);
            assert_eq!(image_entry.actions[2].id, feed::COMMENTS_ACTION_ID);
        }
        assert_eq!(page.entries[2].id, "asset:123:42:9003:2");
        assert_eq!(
            state
                .feed_media
                .get("asset:123:42:9001:0")
                .map(|media| media.url.as_str()),
            Some("https://cdn.ippzone.com/video/test.mp4")
        );
    }

    #[test]
    fn selected_media_does_not_fall_back_to_first_item() {
        let post = ParsedPost {
            id: "123".to_owned(),
            title: "测试".to_owned(),
            author: None,
            text: String::new(),
            media: vec![
                MediaItem {
                    kind: MediaKind::Video,
                    id: "1".to_owned(),
                    url: "https://cdn.ippzone.com/1.mp4".to_owned(),
                    cover: None,
                },
                MediaItem {
                    kind: MediaKind::Image,
                    id: "2".to_owned(),
                    url: "https://file.ippzone.com/2.jpg".to_owned(),
                    cover: None,
                },
            ],
        };
        assert_eq!(
            super::select_media(&post, Some("2")).map(|item| item.id.as_str()),
            Some("2")
        );
        assert!(super::select_media(&post, Some("missing")).is_none());
        assert_eq!(
            super::select_media(&post, None).map(|item| item.id.as_str()),
            Some("1")
        );
    }

    #[test]
    fn creates_canonical_referer_for_an_album_item() {
        assert_eq!(
            canonical_referer("123", "42"),
            "https://h5.ippzone.com/pp/post/123?pid=123&mid=42&type=post"
        );
        assert_eq!(
            canonical_referer("123", ""),
            "https://h5.ippzone.com/pp/post/123?pid=123&type=post"
        );
    }

    #[test]
    fn reopening_recommend_source_resets_session_but_pagination_keeps_it() {
        let mut state = super::WindowState::default();
        state.feed_session_id = Some("old-session".to_owned());
        state.feed_cursor = Some("down:2".to_owned());
        state.feed_media.insert(
            "old-entry".to_owned(),
            crate::feed::FeedMedia {
                post_id: "1".to_owned(),
                media_id: "1".to_owned(),
                index: 0,
                url: "https://example.com/old.mp4".to_owned(),
                cover: None,
                title: "old".to_owned(),
                description: String::new(),
                author: None,
                kind: crate::parser::MediaKind::Video,
                referer: "https://h5.ippzone.com/pp/post/1".to_owned(),
            },
        );

        // Reopening the root is a fresh visit, not a continuation of the old cursor.
        assert!(super::should_reset_recommendation_session(None, None));
        assert!(super::should_reset_recommendation_session(None, Some("")));
        assert!(!super::should_reset_recommendation_session(
            None,
            Some("down:2")
        ));
        assert!(super::should_reset_recommendation_session(
            Some(crate::feed::REFRESH_FOLDER_ID),
            None
        ));
        super::reset_recommendation_session(&mut state);
        let (direction, next_cursor) = super::recommendation_page_request(&state, None).unwrap();
        assert_eq!(direction, "up");
        assert_eq!(next_cursor, "down:1");
        assert!(state.feed_session_id.is_none());
        assert!(state.feed_cursor.is_none());
        assert!(state.feed_media.is_empty());

        // An explicit Iris pagination cursor still continues the current feed.
        state.feed_session_id = Some("current-session".to_owned());
        state.feed_cursor = Some("down:1".to_owned());
        let (direction, next_cursor) =
            super::recommendation_page_request(&state, Some("down:1")).unwrap();
        assert_eq!(direction, "down");
        assert_eq!(next_cursor, "down:2");
        assert_eq!(state.feed_session_id.as_deref(), Some("current-session"));
    }

    #[test]
    fn explicit_pagination_cursor_takes_precedence_over_saved_root_cursor() {
        let mut state = super::WindowState::default();
        state.feed_cursor = Some("down:2".to_owned());

        let (direction, next_cursor) =
            super::recommendation_page_request(&state, Some("down:5")).unwrap();

        assert_eq!(direction, "down");
        assert_eq!(next_cursor, "down:6");
    }

    #[test]
    fn first_root_browse_still_starts_at_the_upstream_first_page() {
        let state = super::WindowState::default();

        let (direction, next_cursor) = super::recommendation_page_request(&state, None).unwrap();

        assert_eq!(direction, "up");
        assert_eq!(next_cursor, "down:1");
    }

    #[test]
    fn empty_root_browse_is_reset_before_resolving_its_cursor() {
        let mut state = super::WindowState::default();
        state.feed_cursor = Some("down:4".to_owned());
        state.feed_session_id = Some("old-session".to_owned());

        super::reset_recommendation_session(&mut state);
        let (direction, next_cursor) =
            super::recommendation_page_request(&state, Some("")).unwrap();

        assert_eq!(direction, "up");
        assert_eq!(next_cursor, "down:1");
        assert!(state.feed_session_id.is_none());
    }
    #[test]
    fn reopening_browse_sidebar_never_refreshes_the_recommendation_feed() {
        use iris_plugin_sdk::{
            api::v2::{HostEvent, SidebarTab},
            testing::MockHost,
        };

        let mut plugin = super::Plugin::default();
        let mut host = MockHost::default();
        let update = |sidebar_open, sidebar_mode| HostEvent::WorkspaceChanged {
            locale: "zh-CN".into(),
            theme_mode: "dark".into(),
            active_theme_id: "graphite".into(),
            fullscreen: false,
            always_on_top: false,
            sidebar_open,
            sidebar_mode,
        };

        for event in [
            update(true, SidebarTab::Browse),
            update(false, SidebarTab::Browse),
            update(true, SidebarTab::Browse),
            update(true, SidebarTab::Browse),
            update(true, SidebarTab::Playlist),
            update(true, SidebarTab::Browse),
        ] {
            assert!(
                plugin.on_event(&mut host, event).unwrap().is_empty(),
                "workspace visibility changes must not fetch or refresh a feed"
            );
        }
        assert!(host.tasks.is_empty());
    }
    #[test]
    fn long_comment_descriptions_stay_within_host_validation_limit() {
        let comments = parser::ParsedCommentPage {
            comments: vec![parser::ParsedComment {
                id: "71099".to_owned(),
                author: Some("长评论作者".to_owned()),
                text: "评论内容".repeat(180),
                parent_id: None,
                reply_count: 1,
                media: vec![parser::MediaItem {
                    kind: parser::MediaKind::Video,
                    id: "81099".to_owned(),
                    url: "https://video03.szsttkj.com/comment/81099.mp4".to_owned(),
                    cover: None,
                }],
            }],
            next_cursor: None,
            has_more: false,
        };
        let (page, _) = super::build_comments_page("123456", 0, comments);
        for entry in &page.entries {
            if let Some(description) = entry.description.as_ref() {
                assert!(
                    description.len() <= 512,
                    "{}: {} bytes",
                    entry.id,
                    description.len()
                );
            }
        }
    }
}
