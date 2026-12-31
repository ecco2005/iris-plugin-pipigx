//! Anonymous guest bootstrap and recommendation-feed request/page helpers.
use std::collections::BTreeSet;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use iris_plugin_sdk::{
    api::v2::source::{BreadcrumbItem, EntryActionSpec, MediaDetails, SourceEntry, SourcePage},
    api::{RemoteResource, SourceEntryKind},
    client::Host,
    serde_json::{Value, json},
};

use crate::parser::{MediaKind, ParsedPost};

pub const SOURCE_ID: &str = "recommend";
pub const REFRESH_ACTION_ID: &str = "refresh_recommendations";
pub const ACCOUNT_ACTION_ID: &str = "manage_pipigx_account";
pub const ACCOUNT_ENTRY_ID: &str = "__pipigx_account__";
pub const REFRESH_FOLDER_ID: &str = "__refresh_recommendations__";
pub const LIKED_FOLDER_ID: &str = "__pipigx_my_likes__";
pub const LIKED_POSTS_FOLDER_ID: &str = "__pipigx_my_liked_posts__";
pub const LIKED_REVIEWS_FOLDER_ID: &str = "__pipigx_my_liked_reviews__";
pub const FAVORITES_FOLDER_ID: &str = "__pipigx_my_favorites__";
pub const HISTORY_FOLDER_ID: &str = "__pipigx_play_history__";
pub const MARK_EYE_FOLDER_ID: &str = "__pipigx_mark_eye__";
pub const FAVORITE_ITEM_PREFIX: &str = "__pipigx_favorite_item__:";
pub const API_BASE: &str = "https://api.ippzone.com";
pub const USER_AGENT: &str = "okhttp/3.12.2 Zuiyou_lite/2.99.425 (Android/35)";
pub const H_UA: &str =
    "Mozilla/5.0 (Linux; Android 14; K) AppleWebKit/537.36 Chrome/132.0.0.0 Mobile Safari/537.36";

#[derive(Clone, Debug)]
pub struct GuestIdentity {
    pub uuid: String,
    pub did: String,
    pub mid: u64,
    pub token: String,
    pub pw: String,
}

#[derive(Clone, Debug)]
pub struct PendingIdentity {
    pub uuid: String,
    pub did: String,
}

#[derive(Clone, Debug)]
pub struct FeedMedia {
    pub post_id: String,
    pub media_id: String,
    pub index: usize,
    pub url: String,
    pub cover: Option<String>,
    pub title: String,
    pub description: String,
    pub author: Option<String>,
    pub kind: MediaKind,
    pub referer: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteFolder {
    pub id: String,
    pub name: String,
    pub post_count: u64,
}

/// Parse the official /favor/list response. The Android client stores
/// favorites in user-created folders, so the folder ID is required before
/// requesting the posts inside it.
pub fn parse_favorite_folders_response(
    raw: &Value,
) -> Result<(Vec<FavoriteFolder>, bool, u64), String> {
    let list = raw
        .pointer("/data/list")
        .and_then(Value::as_array)
        .or_else(|| raw.get("list").and_then(Value::as_array))
        .ok_or_else(|| {
            raw.get("msg")
                .or_else(|| raw.pointer("/data/msg"))
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| "收藏夹接口没有返回收藏夹列表".to_owned())
        })?;

    let mut folders = Vec::new();
    let mut seen = BTreeSet::new();
    for item in list {
        let id = item
            .get("id")
            .or_else(|| item.get("fid"))
            .or_else(|| item.get("folder_id"))
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
            .unwrap_or_default();
        if id.is_empty()
            || !id.bytes().all(|byte| byte.is_ascii_digit())
            || !seen.insert(id.clone())
        {
            continue;
        }
        let name = item
            .get("name")
            .or_else(|| item.get("title"))
            .and_then(Value::as_str)
            .map(|value| crate::parser::sanitize_source_text(value, 160, true))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("收藏夹 {id}"));
        let post_count = item
            .get("post_count")
            .or_else(|| item.get("count"))
            .and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str()?.parse::<u64>().ok())
            })
            .unwrap_or(0);
        folders.push(FavoriteFolder {
            id,
            name,
            post_count,
        });
    }

    let response_value = |key: &str| {
        raw.get(key)
            .or_else(|| raw.pointer(&format!("/data/{key}")))
    };
    let more = response_value("more").is_some_and(|value| {
        value.as_bool() == Some(true)
            || value.as_i64().is_some_and(|number| number > 0)
            || value
                .as_str()
                .is_some_and(|text| text == "1" || text.eq_ignore_ascii_case("true"))
    });
    let timestamp = response_value("t")
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|raw| raw.parse::<u64>().ok()))
        })
        .unwrap_or(0);

    Ok((folders, more, timestamp))
}

/// Show the real favorite folders returned by /favor/list. Each folder is
/// opened separately and its numeric ID is passed to /favor/posts.
pub fn build_favorite_folders_page(
    folders: Vec<FavoriteFolder>,
    next_cursor: Option<String>,
) -> SourcePage {
    let entries = folders
        .into_iter()
        .map(|folder| SourceEntry {
            playback_id: None,
            details: None,
            id: format!("{FAVORITE_ITEM_PREFIX}{}", folder.id),
            name: folder.name,
            kind: SourceEntryKind::Folder,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle: Some(format!("{} 条收藏内容", folder.post_count)),
            variants: Vec::new(),
            thumbnail: None,
            badge: Some("收藏夹".to_owned()),
            description: Some("进入这个收藏夹，查看其中的视频和图片。".to_owned()),
            watched_ratio: None,
            actions: Vec::new(),
            playable_folder: false,
        })
        .collect();
    SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: SOURCE_ID.to_owned(),
        folder_id: Some(FAVORITES_FOLDER_ID.to_owned()),
        parent_id: None,
        title: "我的收藏夹".to_owned(),
        entries,
        next_page: next_cursor,
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
        breadcrumbs: vec![BreadcrumbItem {
            folder_id: None,
            label: "皮皮搞笑 · 推荐".to_owned(),
        }],
    }
}

/// Build an authenticated request body using the same device/account metadata
/// as the native Android client. Endpoint-specific fields are added separately.
pub fn activity_request_body(guest: &GuestIdentity, timestamp: u64, extra: Value) -> String {
    let mut body = json!({
        "h_av": "5.99.425",
        "h_pipi": "2.99.425",
        "h_dt": 0,
        "h_os": 35,
        "h_app": "zuiyou_lite",
        "h_model": "Pixel 6",
        "youth_mode": 0,
        "h_did": guest.did,
        "h_nt": 1,
        "h_m": guest.mid,
        "h_ch": "none",
        "h_ts": timestamp,
        "token": guest.token,
        "h_abi": "arm64",
        "android_id": "0123456789abcdef"
    });
    if let (Some(target), Some(source)) = (body.as_object_mut(), extra.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    body.to_string()
}

/// Convert recent Iris playback records to a secret-store-friendly JSON array.
pub fn history_to_value(items: &[FeedMedia]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|item| {
                json!({
                    "post_id": item.post_id,
                    "media_id": item.media_id,
                    "index": item.index,
                    "url": item.url,
                    "cover": item.cover,
                    "title": item.title,
                    "description": item.description,
                    "author": item.author,
                    "kind": match item.kind {
                        MediaKind::Video => "video",
                        MediaKind::Image => "image"
                    },
                    "referer": item.referer
                })
            })
            .collect(),
    )
}

/// Restore only records previously written by this plugin and only HTTPS URLs.
pub fn history_from_value(value: &Value) -> Vec<FeedMedia> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let post_id = item.get("post_id")?.as_str()?.to_owned();
            let media_id = item.get("media_id")?.as_str()?.to_owned();
            if !post_id.bytes().all(|b| b.is_ascii_digit())
                || !media_id.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .and_then(|raw| crate::parser::normalize_feed_media_url(raw).ok())?;
            let kind = match item.get("kind")?.as_str()? {
                "video" => MediaKind::Video,
                "image" => MediaKind::Image,
                _ => return None,
            };
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .map(|v| crate::parser::sanitize_source_text(v, 900, true))
                .unwrap_or_else(|| format!("皮皮搞笑 · {post_id}"));
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(|v| crate::parser::sanitize_source_text(v, 900, false))
                .unwrap_or_default();
            let author = item
                .get("author")
                .and_then(Value::as_str)
                .map(|v| crate::parser::sanitize_source_text(v, 256, true))
                .filter(|v| !v.is_empty());
            let cover = item
                .get("cover")
                .and_then(Value::as_str)
                .and_then(|raw| crate::parser::normalize_feed_media_url(raw).ok());
            Some(FeedMedia {
                post_id: post_id.clone(),
                media_id,
                index: item.get("index").and_then(Value::as_u64).unwrap_or(0) as usize,
                url,
                cover,
                title,
                description,
                author,
                kind,
                referer: item
                    .get("referer")
                    .and_then(Value::as_str)
                    .filter(|v| v.starts_with("https://"))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("https://h5.ippzone.com/pp/post/{post_id}")),
            })
        })
        .collect()
}

/// Turn the saved play history into normal ParsedPost values so it uses the
/// same entry builder and playback cache as recommendation and personal lists.
pub fn history_as_posts(items: &[FeedMedia]) -> Vec<ParsedPost> {
    items
        .iter()
        .map(|item| ParsedPost {
            id: item.post_id.clone(),
            title: item.title.clone(),
            author: item.author.clone(),
            text: item.description.clone(),
            media: vec![crate::parser::MediaItem {
                kind: item.kind,
                id: item.media_id.clone(),
                url: item.url.clone(),
                cover: item.cover.clone(),
            }],
        })
        .collect()
}

pub fn random_uuid_and_did(
    host: &mut impl Host,
) -> Result<PendingIdentity, iris_plugin_sdk::api::v2::ErrorCode> {
    use iris_plugin_sdk::api::v2::ErrorCode;
    let mut bytes = [0u8; 32];
    host.random(&mut bytes)?;
    let uuid_bytes: [u8; 16] = bytes[..16].try_into().map_err(|_| ErrorCode::Internal)?;
    let uuid = format_uuid(uuid_bytes);
    let did_bytes: [u8; 16] = bytes[16..].try_into().map_err(|_| ErrorCode::Internal)?;
    let did = encode_16_byte_identifier(did_bytes);
    bytes.fill(0);
    Ok(PendingIdentity { uuid, did })
}

/// The app's recommendation session identifier is a java.util.UUID v4 string.
pub fn random_session_id(
    host: &mut impl Host,
) -> Result<String, iris_plugin_sdk::api::v2::ErrorCode> {
    let mut bytes = [0u8; 16];
    host.random(&mut bytes)?;
    Ok(format_uuid(bytes))
}

fn format_uuid(mut bytes: [u8; 16]) -> String {
    // Match java.util.UUID.randomUUID(): RFC 4122 version 4 and variant bits.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn encode_16_byte_identifier(bytes: [u8; 16]) -> String {
    STANDARD.encode(bytes)
}

/// Read Unix milliseconds from Iris' host clock.
/// SystemTime::now() is not available on wasm32-unknown-unknown and panics there.
pub fn timestamp_ms(host: &mut impl Host) -> Result<u64, iris_plugin_sdk::api::v2::ErrorCode> {
    Ok(host.clock(false)?.0)
}

pub fn guest_request_body(identity: &PendingIdentity, timestamp: u64) -> String {
    json!({
        "uuid": identity.uuid,
        "h_av": "5.99.425",
        "h_pipi": "2.99.425",
        "h_dt": 0,
        "h_os": 35,
        "h_app": "zuiyou_lite",
        "h_model": "Pixel 6",
        "youth_mode": 0,
        "h_did": identity.did,
        "h_nt": 1,
        "h_m": 0,
        "h_ch": "none",
        "h_ts": timestamp,
        "token": "",
        "h_abi": "arm64",
        "android_id": "0123456789abcdef"
    })
    .to_string()
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .or_else(|| value.pointer(&format!("/data/{key}")))
}

pub fn parse_guest_response(
    value: &Value,
    identity: PendingIdentity,
) -> Result<GuestIdentity, String> {
    if value
        .get("ret")
        .and_then(Value::as_i64)
        .is_some_and(|ret| ret != 1)
    {
        let message = value
            .get("msg")
            .and_then(Value::as_str)
            .map(|value| crate::parser::sanitize_source_text(value, 1024, false))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "游客注册失败".to_owned());
        return Err(message);
    }
    let mid_value = field(value, "mid").ok_or_else(|| "游客注册没有返回账号 ID".to_owned())?;
    let mid = mid_value
        .as_u64()
        .or_else(|| mid_value.as_str().and_then(|raw| raw.parse().ok()))
        .ok_or_else(|| "游客注册返回的账号 ID 无效".to_owned())?;
    let token = field(value, "token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "游客注册没有返回访问令牌".to_owned())?
        .to_owned();
    let pw = field(value, "pw")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    Ok(GuestIdentity {
        uuid: identity.uuid,
        did: identity.did,
        mid,
        token,
        pw,
    })
}

pub fn parse_account_response(
    value: &Value,
    identity: PendingIdentity,
) -> Result<GuestIdentity, String> {
    if value
        .get("ret")
        .and_then(Value::as_i64)
        .is_some_and(|ret| ret != 1)
        || value.get("success").and_then(Value::as_bool) == Some(false)
    {
        let message = value
            .get("msg")
            .or_else(|| value.get("message"))
            .and_then(Value::as_str)
            .map(|message| crate::parser::sanitize_source_text(message, 1024, false))
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| "皮皮搞笑账号登录失败".to_owned());
        let code = value
            .get("ret")
            .or_else(|| value.get("code"))
            .map(|code| {
                code.as_i64()
                    .map(|number| number.to_string())
                    .or_else(|| code.as_str().map(str::to_owned))
            })
            .flatten()
            .filter(|code| !code.is_empty());
        return Err(match code {
            Some(code) => format!("{message}（服务端代码：{code}）"),
            None => message,
        });
    }
    let mid_value = field(value, "mid")
        .or_else(|| value.pointer("/data/member_info/id"))
        .or_else(|| value.pointer("/member_info/id"))
        .ok_or_else(|| "账号登录没有返回账号 ID".to_owned())?;
    let mid = mid_value
        .as_u64()
        .or_else(|| mid_value.as_i64().filter(|v| *v > 0).map(|v| v as u64))
        .or_else(|| mid_value.as_str().and_then(|raw| raw.parse().ok()))
        .ok_or_else(|| "账号登录返回的账号 ID 无效".to_owned())?;
    let token = field(value, "token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| "账号登录没有返回访问令牌".to_owned())?
        .to_owned();
    Ok(GuestIdentity {
        uuid: identity.uuid,
        did: identity.did,
        mid,
        token,
        // The recommendation API only needs mid/token. Do not retain the account
        // password hash returned by the login endpoint in the live plugin state.
        pw: String::new(),
    })
}

pub fn parse_account_secret(raw: &str, identity: PendingIdentity) -> Result<GuestIdentity, String> {
    let value: Value = iris_plugin_sdk::serde_json::from_str(raw)
        .map_err(|_| "保存的皮皮搞笑账号信息已损坏".to_owned())?;
    parse_account_response(&value, identity)
}

pub fn password_login_request_body(
    phone: &str,
    password: &str,
    region_code: u32,
    guest: &GuestIdentity,
    timestamp: u64,
) -> String {
    // Android's shared XCP interceptor injects these app/device fields into every
    // JSON POST before encryption. Mirror the same values already used by the
    // working guest-registration and recommendation requests.
    json!({
        "phone": phone,
        "pw": crate::auth::password_digest_prefix(password),
        "region_code": region_code,
        "loginfrom": "other",
        "loginto": "wholepage",
        "h_av": "5.99.425",
        "h_pipi": "2.99.425",
        "h_dt": 0,
        "h_os": 35,
        "h_app": "zuiyou_lite",
        "h_model": "Pixel 6",
        "youth_mode": 0,
        "h_did": guest.did,
        "h_nt": 1,
        "h_m": guest.mid,
        "h_ch": "none",
        "h_ts": timestamp,
        "token": guest.token,
        "h_abi": "arm64",
        "android_id": "0123456789abcdef"
    })
    .to_string()
}

pub fn recommend_request_body(
    guest: &GuestIdentity,
    session_id: &str,
    direction: &str,
    timestamp: u64,
) -> String {
    json!({
        "filter": "all",
        "auto": 0,
        "tab": "推荐",
        "direction": direction,
        "c_types": [211, 213, 1, 2, 111, 101, 103, 104, 105, 215, 401, 501, 220, 27],
        "audio": 1,
        "buss_name": "global_rec",
        "h_ua": H_UA,
        "manufacturer": "Google",
        "scenes_type": 1,
        "output_volume": 0.5,
        "h_av": "5.99.425",
        "h_pipi": "2.99.425",
        "h_dt": 0,
        "h_os": 35,
        "h_app": "zuiyou_lite",
        "h_model": "Pixel 6",
        "youth_mode": 0,
        "h_did": guest.did,
        "h_nt": 1,
        "h_m": guest.mid,
        "h_ch": "none",
        "h_ts": timestamp,
        "token": guest.token,
        "h_abi": "arm64",
        "android_id": "0123456789abcdef",
        "session_id": session_id,
        "from_page": "other",
        "cur_page": "other"
    })
    .to_string()
}

/// Convert the Iris page cursor into an upstream direction and a fresh Iris cursor.
/// The upstream API only accepts "up"/"down", but Iris requires every next_page token
/// to be different from the cursor that produced the page.
pub fn recommend_page_request(
    cursor: Option<&str>,
) -> Result<(&'static str, String), &'static str> {
    match cursor.filter(|value| !value.is_empty()) {
        None => Ok(("up", "down:1".to_owned())),
        // Recover a view created by 0.9.4, which used the static "down" cursor.
        Some("down") => Ok(("down", "down:2".to_owned())),
        Some(value) => {
            let current = value
                .strip_prefix("down:")
                .and_then(|raw| raw.parse::<u32>().ok())
                .filter(|page| *page > 0)
                .ok_or("推荐页码游标无效")?;
            let next = current.checked_add(1).ok_or("推荐页码已超出范围")?;
            Ok(("down", format!("down:{next}")))
        }
    }
}

pub fn build_feed_page(
    posts: Vec<ParsedPost>,
    next_cursor: String,
    folder_id: Option<String>,
    account_logged_in: bool,
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    // Keep account management beside refresh on the first row. Iris renders
    // SourceEntry actions as row-level hover buttons; a separate synthetic folder
    // is easy to miss among the feed entries on compact sidebars.
    let mut entries = vec![SourceEntry {
        playback_id: None,
        details: None,
        id: REFRESH_FOLDER_ID.to_owned(),
        name: if folder_id.is_some() {
            "↻ 再刷新推荐".to_owned()
        } else {
            "↻ 刷新推荐".to_owned()
        },
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: Some(if account_logged_in {
            "点击刷新个性化推荐；悬停本行可切换或退出账号".to_owned()
        } else {
            "点击刷新推荐；悬停本行可登录皮皮账号获取个性化推荐".to_owned()
        }),
        variants: Vec::new(),
        thumbnail: None,
        badge: Some(
            if account_logged_in {
                "已登录"
            } else {
                "刷新"
            }
            .to_owned(),
        ),
        description: Some(
            "悬停本行，右侧第一个按钮刷新推荐，第二个按钮打开皮皮账号登录/切换窗口。".to_owned(),
        ),
        watched_ratio: None,
        actions: vec![
            EntryActionSpec {
                id: REFRESH_ACTION_ID.to_owned(),
                label: "刷新推荐".to_owned(),
                icon: Some("refresh".to_owned()),
            },
            EntryActionSpec {
                id: ACCOUNT_ACTION_ID.to_owned(),
                label: "登录 / 切换皮皮账号".to_owned(),
                icon: Some("info".to_owned()),
            },
        ],
        playable_folder: false,
    }];
    let mut cached = Vec::new();
    let mut seen_entry_ids = BTreeSet::new();

    if folder_id.is_none() {
        entries.extend([
            personal_folder_entry(
                LIKED_FOLDER_ID,
                "我的点赞",
                "你点过赞的帖子",
                "读取已登录皮皮搞笑账号的点赞列表。",
            ),
            personal_folder_entry(
                FAVORITES_FOLDER_ID,
                "我的收藏",
                "你收藏的收藏夹",
                "先读取账号收藏夹列表，再进入某个收藏夹查看帖子中的视频和图片。",
            ),
            personal_folder_entry(
                HISTORY_FOLDER_ID,
                "浏览历史",
                "Iris 中播放过的皮皮内容",
                "仅记录通过 Iris 这个插件实际打开过的皮皮搞笑视频和图片；不读取官方 App 的本机私有历史。",
            ),
            personal_folder_entry(
                MARK_EYE_FOLDER_ID,
                "插眼",
                "你标记过的帖子/评论",
                "读取皮皮搞笑账号的插眼记录。",
            ),
        ]);
    }

    for post in posts {
        let post_text = crate::parser::sanitize_source_text(&post.text, 512, false);
        let author = post
            .author
            .as_deref()
            .map(|value| crate::parser::sanitize_source_text(value, 512, true))
            .filter(|value| !value.is_empty());
        for (index, media) in post.media.iter().enumerate() {
            // Duplicate media IDs within one post represent repeated server data,
            // not separate items. Deduplicate before generating the index-based row ID.
            let media_key = format!("{}:{}", post.id, media.id);
            if !seen_entry_ids.insert(media_key) {
                continue;
            }
            let entry_id = format!("feed:{}:{}:{}", post.id, media.id, index);
            let kind = match media.kind {
                MediaKind::Video => SourceEntryKind::Video,
                MediaKind::Image => SourceEntryKind::Photo,
            };
            let label = match media.kind {
                MediaKind::Video => "视频",
                MediaKind::Image => "图片",
            };
            let title = if post_text.is_empty() {
                format!("{label} · {}", post.id)
            } else if post.media.len() == 1 {
                crate::parser::sanitize_source_text(&post_text, 900, true)
            } else {
                let excerpt = crate::parser::sanitize_source_text(&post_text, 700, true);
                format!("{} · {label} {}", excerpt, index + 1)
            };
            let referer = format!("https://h5.ippzone.com/pp/post/{}", post.id);
            let thumb_url = media.cover.as_deref().unwrap_or(&media.url);
            entries.push(SourceEntry {
                playback_id: None,
                details: Some(MediaDetails {
                    creator: author.clone(),
                    collection: None,
                    cover: None,
                    cover_revision: None,
                    unavailable_reason: None,
                }),
                id: entry_id.clone(),
                name: title.clone(),
                kind,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: author.clone(),
                variants: Vec::new(),
                thumbnail: Some(RemoteResource {
                    url: thumb_url.to_owned(),
                    headers: vec![("Referer".into(), referer.clone())],
                    origin_grant: None,
                }),
                badge: Some(label.to_owned()),
                description: (!post_text.is_empty()).then(|| post_text.clone()),
                watched_ratio: None,
                actions: Vec::new(),
                playable_folder: false,
            });
            cached.push((
                entry_id,
                FeedMedia {
                    post_id: post.id.clone(),
                    media_id: media.id.clone(),
                    index,
                    url: media.url.clone(),
                    cover: media.cover.clone(),
                    title,
                    description: post_text.clone(),
                    author: author.clone(),
                    kind: media.kind,
                    referer,
                },
            ));
        }
    }

    let page = SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: SOURCE_ID.to_owned(),
        folder_id: folder_id.clone(),
        parent_id: None,
        title: "皮皮搞笑 · 推荐".to_owned(),
        entries,
        // Pipi's recommendation endpoint advances using direction=down while
        // keeping the same session_id for the entire feed session.
        next_page: Some(next_cursor),
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
        breadcrumbs: folder_id
            .as_ref()
            .map(|_| {
                vec![BreadcrumbItem {
                    folder_id: None,
                    label: "皮皮搞笑 · 推荐".to_owned(),
                }]
            })
            .unwrap_or_default(),
    };
    (page, cached)
}

fn personal_folder_entry(id: &str, name: &str, subtitle: &str, description: &str) -> SourceEntry {
    SourceEntry {
        playback_id: None,
        details: None,
        id: id.to_owned(),
        name: name.to_owned(),
        kind: SourceEntryKind::Folder,
        size: None,
        modified_secs: None,
        duration: None,
        subtitle: Some(subtitle.to_owned()),
        variants: Vec::new(),
        thumbnail: None,
        badge: Some("我的".to_owned()),
        description: Some(description.to_owned()),
        watched_ratio: None,
        actions: Vec::new(),
        playable_folder: false,
    }
}

/// The official Pipi app separates liked posts from liked comments.
pub fn build_liked_categories_page() -> SourcePage {
    SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: SOURCE_ID.to_owned(),
        folder_id: Some(LIKED_FOLDER_ID.to_owned()),
        parent_id: None,
        title: "我的点赞".to_owned(),
        entries: vec![
            personal_folder_entry(
                LIKED_POSTS_FOLDER_ID,
                "帖子",
                "你点过赞的帖子",
                "读取你点赞过的帖子；支持视频和图片。",
            ),
            personal_folder_entry(
                LIKED_REVIEWS_FOLDER_ID,
                "评论",
                "你点过赞的评论",
                "读取你点赞过的评论，并关联到原帖。",
            ),
        ],
        next_page: None,
        authenticated: true,
        auth_hint: None,
        filters: Vec::new(),
        breadcrumbs: vec![BreadcrumbItem {
            folder_id: None,
            label: "皮皮搞笑 · 推荐".to_owned(),
        }],
    }
}

/// Build a content-only page for likes, favorites, mark-eye items or local history.
pub fn build_personal_page(
    posts: Vec<ParsedPost>,
    next_cursor: Option<String>,
    folder_id: String,
    title: &str,
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    let (mut page, cached) = build_feed_page(
        posts,
        next_cursor.clone().unwrap_or_default(),
        Some(folder_id),
        true,
    );
    page.entries.retain(|entry| entry.id != REFRESH_FOLDER_ID);
    page.title = title.to_owned();
    page.next_page = next_cursor;
    (page, cached)
}

#[cfg(test)]
mod tests {
    use super::{
        ACCOUNT_ACTION_ID, FAVORITES_FOLDER_ID, GuestIdentity, HISTORY_FOLDER_ID, LIKED_FOLDER_ID,
        MARK_EYE_FOLDER_ID, PendingIdentity, REFRESH_ACTION_ID, REFRESH_FOLDER_ID, build_feed_page,
        guest_request_body, parse_guest_response, recommend_page_request, recommend_request_body,
    };
    use crate::parser::{MediaItem, MediaKind, ParsedPost};
    use base64::Engine as _;
    use iris_plugin_sdk::{
        api::SourceEntryKind,
        serde_json::{self, json},
    };

    #[test]
    fn parses_official_favorite_folders_and_preserves_folder_ids() {
        let response = json!({
            "ret": 1,
            "data": {
                "list": [
                    {"id": 27, "name": "搞笑收藏", "post_count": 12},
                    {"id": "28", "name": "音乐", "post_count": "3"},
                    {"id": "bad", "name": "无效收藏夹", "post_count": 1}
                ],
                "more": 1,
                "t": 987654
            }
        });
        let (folders, more, timestamp) = super::parse_favorite_folders_response(&response).unwrap();
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].id, "27");
        assert_eq!(folders[0].name, "搞笑收藏");
        assert_eq!(folders[0].post_count, 12);
        assert_eq!(folders[1].id, "28");
        assert_eq!(folders[1].post_count, 3);
        assert!(more);
        assert_eq!(timestamp, 987654);

        let page = super::build_favorite_folders_page(
            folders,
            Some(r#"{"kind":"favorite_folders","t":987654}"#.to_owned()),
        );
        assert_eq!(page.title, "我的收藏夹");
        assert_eq!(page.folder_id.as_deref(), Some(super::FAVORITES_FOLDER_ID));
        assert_eq!(page.entries.len(), 2);
        assert_eq!(
            page.entries[0].id,
            format!("{}27", super::FAVORITE_ITEM_PREFIX)
        );
        assert_eq!(page.entries[0].kind, SourceEntryKind::Folder);
        assert_eq!(
            page.next_page.as_deref(),
            Some(r#"{"kind":"favorite_folders","t":987654}"#)
        );
    }

    #[test]
    fn parses_an_empty_official_favorite_folder_list() {
        let (folders, more, timestamp) =
            super::parse_favorite_folders_response(&json!({"list": [], "more": 0, "t": 0}))
                .unwrap();
        assert!(folders.is_empty());
        assert!(!more);
        assert_eq!(timestamp, 0);
    }

    #[test]
    fn timestamp_uses_the_iris_host_unix_clock() {
        let mut host = iris_plugin_sdk::testing::MockHost::default();
        host.clock_ms = 1_798_500_123_456;
        assert_eq!(super::timestamp_ms(&mut host), Ok(1_798_500_123_456));
    }

    #[test]
    fn guest_bootstrap_and_feed_requests_include_native_metadata() {
        let pending = PendingIdentity {
            uuid: "b452b5d5-c090-4e8e-936a-0e00cc6a57cb".into(),
            did: "0123456789abcdef0123456789abcdef".into(),
        };
        let guest_body: serde_json::Value =
            serde_json::from_str(&guest_request_body(&pending, 1_798_448_396_791)).unwrap();
        assert_eq!(guest_body["uuid"], pending.uuid);
        assert_eq!(guest_body["h_did"], pending.did);
        assert_eq!(guest_body["h_abi"], "arm64");

        let guest = GuestIdentity {
            uuid: pending.uuid,
            did: pending.did,
            mid: 123456,
            token: "guest-token".into(),
            pw: "guest-pw".into(),
        };
        let feed_body: serde_json::Value = serde_json::from_str(&recommend_request_body(
            &guest,
            "feed-session",
            "up",
            1_798_448_396_791,
        ))
        .unwrap();
        assert_eq!(feed_body["direction"], "up");
        assert_eq!(feed_body["session_id"], "feed-session");
        assert_eq!(feed_body["h_m"], 123456);
        assert_eq!(feed_body["token"], "guest-token");
        assert_eq!(feed_body["h_did"], guest.did);
    }

    #[test]
    fn password_login_payload_matches_android_fields_digest_and_device_metadata() {
        let guest = super::GuestIdentity {
            uuid: "guest-uuid".into(),
            did: "device-id".into(),
            mid: 123456,
            token: "guest-token".into(),
            pw: String::new(),
        };
        let body: serde_json::Value = serde_json::from_str(&super::password_login_request_body(
            "13800138000",
            "password",
            86,
            &guest,
            1_798_448_396_791,
        ))
        .unwrap();
        assert_eq!(body["phone"], "13800138000");
        assert_eq!(body["pw"], "5f4dcc3b5aa765d6");
        assert_eq!(body["region_code"], 86);
        assert_eq!(body["loginfrom"], "other");
        assert_eq!(body["loginto"], "wholepage");
        assert_eq!(body["h_av"], "5.99.425");
        assert_eq!(body["h_pipi"], "2.99.425");
        assert_eq!(body["h_dt"], 0);
        assert_eq!(body["h_os"], 35);
        assert_eq!(body["h_app"], "zuiyou_lite");
        assert_eq!(body["h_model"], "Pixel 6");
        assert_eq!(body["youth_mode"], 0);
        assert_eq!(body["h_did"], "device-id");
        assert_eq!(body["h_nt"], 1);
        assert_eq!(body["h_m"], 123456);
        assert_eq!(body["h_ch"], "none");
        assert_eq!(body["h_ts"], 1_798_448_396_791u64);
        assert_eq!(body["token"], "guest-token");
        assert_eq!(body["h_abi"], "arm64");
        assert_eq!(body["android_id"], "0123456789abcdef");
    }

    #[test]
    fn parses_account_login_root_or_data_object_and_persists_only_token_fields() {
        let identity = PendingIdentity {
            uuid: "u".into(),
            did: "d".into(),
        };
        for value in [
            json!({"ret":1,"mid":123,"token":"t","passwd":"p"}),
            json!({"ret":1,"data":{"member_info":{"id":123},"token":"t","passwd":"p"}}),
        ] {
            let account = super::parse_account_response(&value, identity.clone()).unwrap();
            assert_eq!(account.mid, 123);
            assert_eq!(account.token, "t");
            assert!(account.pw.is_empty());
        }
        let error = super::parse_account_response(
            &json!({"ret":-1001,"msg":"请求参数错误"}),
            identity.clone(),
        )
        .unwrap_err();
        assert_eq!(error, "请求参数错误（服务端代码：-1001）");

        let saved = json!({"mid":123,"token":"t"}).to_string();
        let account = super::parse_account_secret(&saved, identity).unwrap();
        assert_eq!(account.mid, 123);
        assert_eq!(account.token, "t");
        assert!(account.pw.is_empty());
    }

    #[test]
    fn parses_guest_register_root_or_data_object() {
        for value in [
            json!({"ret":1,"mid":123,"token":"t","pw":"p"}),
            json!({"ret":1,"data":{"mid":123,"token":"t","pw":"p"}}),
        ] {
            let guest = parse_guest_response(
                &value,
                PendingIdentity {
                    uuid: "u".into(),
                    did: "d".into(),
                },
            )
            .unwrap();
            assert_eq!(guest.mid, 123);
            assert_eq!(guest.token, "t");
            assert_eq!(guest.pw, "p");
        }
    }

    #[test]
    fn creates_playable_feed_entries_and_cache_keys() {
        let post = ParsedPost {
            id: "123".into(),
            title: "标题".into(),
            author: Some("皮友".into()),
            text: "视频和图片".into(),
            media: vec![
                MediaItem {
                    kind: MediaKind::Video,
                    id: "9001".into(),
                    url: "http://video03.szsttkj.com/video/test.mp4".into(),
                    cover: Some("http://file.ippzone.com/img/frame/id/9001".into()),
                },
                MediaItem {
                    kind: MediaKind::Image,
                    id: "9002".into(),
                    url: "http://file.ippzone.com/img/view/id/9002".into(),
                    cover: None,
                },
            ],
        };
        let (page, media) = build_feed_page(vec![post], "down:1".to_owned(), None, false);
        assert_eq!(page.source_id, "recommend");
        assert_eq!(page.entries.len(), 7);
        assert_eq!(page.entries[0].id, REFRESH_FOLDER_ID);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Folder);
        assert_eq!(page.entries[0].name, "↻ 刷新推荐");
        assert_eq!(page.entries[0].actions.len(), 2);
        assert_eq!(page.entries[0].actions[0].id, REFRESH_ACTION_ID);
        assert_eq!(page.entries[0].actions[0].label, "刷新推荐");
        assert_eq!(page.entries[0].actions[0].icon.as_deref(), Some("refresh"));
        assert_eq!(page.entries[0].actions[1].id, ACCOUNT_ACTION_ID);
        assert_eq!(page.entries[0].actions[1].label, "登录 / 切换皮皮账号");
        assert_eq!(page.entries[0].actions[1].icon.as_deref(), Some("info"));
        assert!(
            page.entries[0]
                .subtitle
                .as_deref()
                .unwrap()
                .contains("悬停本行")
        );
        assert_eq!(page.next_page.as_deref(), Some("down:1"));
        assert_eq!(page.entries[1].id, LIKED_FOLDER_ID);
        assert_eq!(page.entries[2].id, FAVORITES_FOLDER_ID);
        assert_eq!(page.entries[3].id, HISTORY_FOLDER_ID);
        assert_eq!(page.entries[4].id, MARK_EYE_FOLDER_ID);
        assert_eq!(page.entries[5].kind, SourceEntryKind::Video);
        assert_eq!(page.entries[6].kind, SourceEntryKind::Photo);
        assert_eq!(media[0].0, "feed:123:9001:0");
        assert_eq!(media[0].1.url, "http://video03.szsttkj.com/video/test.mp4");
    }

    #[test]
    fn refresh_folder_page_keeps_a_home_breadcrumb_and_an_action_icon() {
        let (page, _) = build_feed_page(
            Vec::new(),
            "down:3".to_owned(),
            Some(REFRESH_FOLDER_ID.to_owned()),
            false,
        );

        assert_eq!(page.folder_id.as_deref(), Some(REFRESH_FOLDER_ID));
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].id, REFRESH_FOLDER_ID);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Folder);
        assert_eq!(page.entries[0].name, "↻ 再刷新推荐");
        assert_eq!(page.entries[0].actions[0].id, REFRESH_ACTION_ID);
        assert_eq!(page.entries[0].actions[1].id, ACCOUNT_ACTION_ID);
        assert_eq!(page.breadcrumbs.len(), 1);
        assert_eq!(page.breadcrumbs[0].folder_id, None);
    }

    #[test]
    fn recommendation_page_cursors_advance_and_never_repeat() {
        let (first_direction, first_cursor) = recommend_page_request(None).unwrap();
        assert_eq!(first_direction, "up");
        assert_eq!(first_cursor, "down:1");

        let (second_direction, second_cursor) =
            recommend_page_request(Some(&first_cursor)).unwrap();
        assert_eq!(second_direction, "down");
        assert_eq!(second_cursor, "down:2");

        let (third_direction, third_cursor) = recommend_page_request(Some(&second_cursor)).unwrap();
        assert_eq!(third_direction, "down");
        assert_eq!(third_cursor, "down:3");
        assert_ne!(first_cursor, second_cursor);
        assert_ne!(second_cursor, third_cursor);
    }

    #[test]
    fn recommendation_page_cursor_recovers_legacy_static_down_token() {
        assert_eq!(
            recommend_page_request(Some("down")).unwrap(),
            ("down", "down:2".to_owned())
        );
    }

    #[test]
    fn recommendation_page_cursor_treats_empty_value_as_a_fresh_root() {
        assert_eq!(
            recommend_page_request(Some("")).unwrap(),
            ("up", "down:1".to_owned())
        );
    }

    #[test]
    fn recommendation_page_cursor_rejects_invalid_tokens() {
        for cursor in ["up", "down:0", "down:abc", "down:-1"] {
            assert!(recommend_page_request(Some(cursor)).is_err(), "{cursor}");
        }
    }

    #[test]
    fn feed_page_sanitizes_untrusted_text_and_bounds_descriptions() {
        let long_text = format!("{}\u{202e}\u{0001}", "搞笑".repeat(400));
        let post = ParsedPost {
            id: "123".into(),
            title: "标题".into(),
            author: Some("作者\u{202e}\u{0001}".into()),
            text: long_text,
            media: vec![MediaItem {
                kind: MediaKind::Video,
                id: "9001".into(),
                url: "https://video03.szsttkj.com/a.mp4".into(),
                cover: None,
            }],
        };
        let (page, cached) = build_feed_page(vec![post], "down:1".to_owned(), None, false);
        let entry = page
            .entries
            .iter()
            .find(|entry| entry.id.starts_with("feed:"))
            .unwrap();
        assert!(entry.description.as_ref().unwrap().len() <= 512);
        assert!(!entry.description.as_ref().unwrap().contains('\u{202e}'));
        assert_eq!(entry.subtitle.as_deref(), Some("作者"));
        assert_eq!(
            entry.details.as_ref().unwrap().creator.as_deref(),
            Some("作者")
        );
        assert!(!entry.name.contains('\u{202e}'));
        assert_eq!(cached[0].1.author.as_deref(), Some("作者"));
    }

    #[test]
    fn duplicate_feed_entry_ids_are_removed_before_page_validation() {
        let post = ParsedPost {
            id: "123".into(),
            title: "标题".into(),
            author: None,
            text: "内容".into(),
            media: vec![
                MediaItem {
                    kind: MediaKind::Video,
                    id: "9001".into(),
                    url: "https://video03.szsttkj.com/a.mp4".into(),
                    cover: None,
                },
                MediaItem {
                    kind: MediaKind::Video,
                    id: "9001".into(),
                    url: "https://video03.szsttkj.com/a.mp4".into(),
                    cover: None,
                },
            ],
        };
        let (page, cached) = build_feed_page(vec![post], "down:1".to_owned(), None, false);
        assert_eq!(
            page.entries
                .iter()
                .filter(|entry| entry.id.starts_with("feed:"))
                .count(),
            1
        );
        assert_eq!(cached.len(), 1);
    }

    #[test]
    fn session_id_matches_java_uuid_v4_format() {
        assert_eq!(
            super::format_uuid([0u8; 16]),
            "00000000-0000-4000-8000-000000000000"
        );
    }

    #[test]
    fn device_id_uses_android_base64_no_wrap_format() {
        let bytes = [0x42u8; 16];
        let encoded = super::encode_16_byte_identifier(bytes);
        assert_eq!(encoded.len(), 24);
        assert!(encoded.ends_with("=="));
        let decoded = super::STANDARD.decode(encoded).unwrap();
        assert_eq!(decoded.as_slice(), &bytes[..]);
    }
}
