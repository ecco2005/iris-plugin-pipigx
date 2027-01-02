//! Anonymous guest bootstrap and recommendation-feed request/page helpers.
use std::collections::BTreeSet;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use iris_plugin_sdk::{
    api::v2::source::{
        BreadcrumbItem, EntryActionSpec, MediaDetails, SourceEntry, SourceFilter, SourcePage,
    },
    api::{RemoteResource, SelectOption, SourceEntryKind},
    client::Host,
    serde_json::{Value, json},
};

use crate::parser::{MediaKind, ParsedPost};

pub const SOURCE_ID: &str = "recommend";
pub const REFRESH_ACTION_ID: &str = "refresh_recommendations";
pub const FEED_TAB_FILTER_ID: &str = "pipi_tab";
pub const PERSONAL_FILTER_ID: &str = "pipi_personal";
pub const FEED_TABS: [&str; 5] = ["推荐", "图文", "视频", "直播", "播单"];

pub fn normalize_feed_tab(raw: Option<&str>) -> &'static str {
    match raw {
        Some("图文") => "图文",
        Some("视频") => "视频",
        Some("直播") => "直播",
        Some("皮友拍") => "皮友拍",
        Some("播单") => "播单",
        _ => "推荐",
    }
}
/// Preserve serialized NavigatorTag choices as filter values; ordinary tabs
/// continue to use their short labels for backwards compatibility.
pub fn normalize_feed_selection(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "推荐".to_owned();
    };
    if NavigatorTag::from_selection_value(raw).is_some() {
        raw.to_owned()
    } else {
        normalize_feed_tab(Some(raw)).to_owned()
    }
}

pub fn display_feed_tab(selection: &str) -> String {
    NavigatorTag::from_selection_value(selection)
        .map(|tag| tag.title)
        .unwrap_or_else(|| selection.to_owned())
}
pub const SHARE_VIDEO_ACTION_ID: &str = "share_video_url";
pub const COPY_IMAGE_ACTION_ID: &str = "copy_image_url";
pub const SHARE_POST_ACTION_ID: &str = "share_post_url";
pub const COMMENTS_ACTION_ID: &str = "open_post_comments";
pub const FAVORITE_ACTION_ID: &str = "favorite_post";
pub const UNFAVORITE_ACTION_ID: &str = "unfavorite_post";
pub const ACCOUNT_ACTION_ID: &str = "manage_pipigx_account";
pub const ACCOUNT_ENTRY_ID: &str = "__pipigx_account__";
pub const REFRESH_FOLDER_ID: &str = "__refresh_recommendations__";
pub const LIKED_FOLDER_ID: &str = "__pipigx_my_likes__";
pub const LIKED_POSTS_FOLDER_ID: &str = "__pipigx_my_liked_posts__";
pub const LIKED_REVIEWS_FOLDER_ID: &str = "__pipigx_my_liked_reviews__";
pub const FAVORITES_FOLDER_ID: &str = "__pipigx_my_favorites__";
pub const FOLLOWING_FOLDER_ID: &str = "__pipigx_my_following__";
pub const HISTORY_FOLDER_ID: &str = "__pipigx_play_history__";
pub const COMMENTS_FOLDER_PREFIX: &str = "comments:";
pub const PLAYLIST_FOLDER_PREFIX: &str = "__pipigx_playlist__:";
pub const MARK_EYE_FOLDER_ID: &str = "__pipigx_mark_eye__";
pub const API_BASE: &str = "https://api.ippzone.com";
pub const LIVE_API_BASE: &str = "https://liveapi.ippzone.com";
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

/// Mirror the exact POST body used by the Android CollectionModel via z7.d.e/f.
pub fn favorites_request_body(mid: u64, next_cb: &str) -> String {
    json!({
        "next_cb": next_cb,
        "mid": mid,
        // Native z7.d.f uses the shared post type list for /favorites/post/list.
        "c_types": [1, 2, 111, 101, 103, 104, 107, 108],
        "scenes_type": 4
    })
    .to_string()
}

/// Mirror z7.e.l(PostDataBean, folder, page, from_page, cur_page) from the
/// Android client. The desktop plugin has no native Android navigation context,
/// so it labels the originating page as "other" and does not attach a folder.
pub fn favorite_add_request_fields(post_id: u64) -> Value {
    json!({
        "pid": post_id,
        "page": "other",
        "from_page": "other",
        "cur_page": "other"
    })
}

/// Mirror z7.e.d(PostDataBean), used by the native client to remove a favorite.
pub fn favorite_remove_request_fields(post_id: u64) -> Value {
    json!({"pid": post_id})
}

/// The Android FollowPostModel delegates to z7.d.i(offset), which sends these
/// three endpoint-specific fields to /attention/follow_list. Account/device
/// fields are added by activity_request_body separately.
pub fn following_request_fields(offset: &str) -> Value {
    json!({
        "offset": offset,
        "c_types": [1, 2, 111, 101, 103, 104, 107, 108],
        "scenes_type": 4
    })
}

/// Android PlayListModel passes the selected part ID and numeric offset to
/// PlaylistService.loadFeedPlaylistInfo (/misc/tab_playlist_v2).
pub fn playlist_request_fields(part_id: u64, offset: u64) -> Value {
    json!({
        "part_id": part_id,
        "offset": offset
    })
}

/// LiveSquare.buildRequest() on Android sends only the selected server tab type
/// and, after the first page, its opaque next_cb cursor.
pub fn live_square_request_fields(tab_type: u32, next_cb: Option<&str>) -> Value {
    let mut fields = json!({ "type": tab_type });
    if let Some(cursor) = next_cb.filter(|value| !value.is_empty()) {
        fields["next_cb"] = Value::String(cursor.to_owned());
    }
    fields
}

/// AuthPlayUriItem.refreshAuthUri() requests a fresh stream using this exact body.
pub fn live_stream_request_fields(mid: u64) -> Value {
    json!({ "mid": mid, "type": 2 })
}

/// The Android cloud-video wrapper sends the playlist owner's mid together
/// with the folder id and opaque next_cb cursor to its landing-page endpoint.
pub fn playlist_folder_request_fields(mid: u64, fid: u64, next_cb: &str) -> Value {
    json!({
        "mid": mid,
        "fid": fid,
        "next_cb": next_cb
    })
}

/// Playlist folder IDs retain the upstream numeric IDs and the display name.
pub fn playlist_folder_id(folder: &crate::parser::ParsedPlaylistFolder) -> String {
    format!(
        "{PLAYLIST_FOLDER_PREFIX}{}:{}:{}",
        folder.id, folder.mid, folder.name
    )
}

pub fn parse_playlist_folder_id(raw: &str) -> Option<(u64, u64, String)> {
    let rest = raw.strip_prefix(PLAYLIST_FOLDER_PREFIX)?;
    let mut fields = rest.splitn(3, ':');
    let fid = fields.next()?.parse::<u64>().ok()?;
    let mid = fields.next()?.parse::<u64>().ok()?;
    let name = fields.next().filter(|name| !name.is_empty()).unwrap_or("播单").to_owned();
    (fid > 0 && mid > 0).then_some((fid, mid, name))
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

/// Map fixed home tabs to Android FeedTypeConstants: the first field is
/// getEname() (sent as "filter") and the second is getType() (sent as "tab").
/// Dynamic channels such as "皮友拍" must be resolved separately from the
/// server-provided NavigatorTag; they must never silently inherit "all".
fn native_feed_type(tab: &str) -> Option<(&'static str, &'static str)> {
    match tab {
        "推荐" => Some(("all", "recommend")),
        "图文" => Some(("imgtxt", "recommend")),
        "视频" => Some(("video", "recommend")),
        "直播" => Some(("live", "living")),
        "播单" => Some(("bodan", "bodan")),
        _ => None,
    }
}

/// A server-provided Android NavigatorTag. The APK serializes these fields as
/// filter, tab_id, title and type; tab_id is retained for identity but is not
/// part of the /index/recommend request body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigatorTag {
    pub tab_id: u64,
    pub ename: String,
    pub title: String,
    pub kind: String,
}

impl NavigatorTag {
    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        // HomeTabConfigJson carries the original NavigatorTag member names.
        // Do not confuse these with the normalized names used inside our
        // serialized Iris filter value: ename -> filter, name -> title,
        // f18654id -> tab_id. Accept both shapes so selections round-trip.
        let ename = object
            .get("ename")
            .or_else(|| object.get("filter"))?
            .as_str()?
            .trim();
        let title = object
            .get("name")
            .or_else(|| object.get("title"))?
            .as_str()?
            .trim();
        let kind = object.get("type")?.as_str()?.trim();
        let tab_id = object
            .get("f18654id")
            .or_else(|| object.get("tab_id"))
            .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
            .unwrap_or_default();
        if ename.is_empty() || title.is_empty() || kind.is_empty() {
            return None;
        }
        Some(Self {
            tab_id,
            ename: ename.to_owned(),
            title: title.to_owned(),
            kind: kind.to_owned(),
        })
    }

    pub fn is_waterfall(&self) -> bool {
        self.kind.eq_ignore_ascii_case("waterfall")
    }

    /// Encode the complete server menu item into a stable Iris filter value.
    /// This lets the request carry ename/title while preserving tab_id for identity.
    pub fn selection_value(&self) -> String {
        let value = json!({
            "filter": self.ename,
            "tab_id": self.tab_id,
            "title": self.title,
            "type": self.kind
        })
        .to_string();
        format!("navtag:{}", STANDARD.encode(value.as_bytes()))
    }

    pub fn from_selection_value(raw: &str) -> Option<Self> {
        let encoded = raw.strip_prefix("navtag:")?;
        let bytes = STANDARD.decode(encoded).ok()?;
        let value: Value = iris_plugin_sdk::serde_json::from_slice(&bytes).ok()?;
        Self::from_value(&value)
    }
}

/// Extract waterfall menu entries from the hot-config DTO. Android's current
/// model exposes them through config.homeTab.items; builds that wrap the same
/// navigation collection under tabbar.items are accepted as well.
pub fn parse_waterfall_tags(raw: &Value) -> Vec<NavigatorTag> {
    // ConfigService.getConfigHot returns an envelope whose hot_config member
    // is itself the serialized AppConfigJsonHot document.
    let parsed_hot_config;
    let config = if let Some(encoded) = raw
        .get("hot_config")
        .or_else(|| raw.pointer("/data/hot_config"))
        .and_then(Value::as_str)
    {
        let Ok(parsed) = iris_plugin_sdk::serde_json::from_str::<Value>(encoded) else {
            return Vec::new();
        };
        parsed_hot_config = parsed;
        &parsed_hot_config
    } else {
        raw
    };
    let paths = [
        "/config/homeTab/items",
        "/config/tabbar/items",
        "/data/config/homeTab/items",
        "/data/config/tabbar/items",
        "/homeTab/items",
        "/tabbar/items",
    ];
    let items = paths
        .iter()
        .find_map(|path| config.pointer(path).and_then(Value::as_array));
    let Some(items) = items else {
        return Vec::new();
    };

    let mut tags = Vec::new();
    let mut seen = BTreeSet::new();
    for item in items {
        let Some(tag) = NavigatorTag::from_value(item).filter(NavigatorTag::is_waterfall) else {
            continue;
        };
        let key = format!("{}:{}", tag.tab_id, tag.ename);
        if seen.insert(key) {
            tags.push(tag);
        }
    }
    tags
}

/// Build the native FragmentRecommendFlow request. Its Retrofit service still
/// calls /index/recommend; the key differences from the standard home feed are
/// the dynamic NavigatorTag filter/title, scenes_type=10 and this c_types set.
/// The returned DTO is RecommendPostListJson (list + next_cb + topic metadata).
pub fn waterfall_request_body(
    guest: &GuestIdentity,
    tag: &NavigatorTag,
    direction: &str,
    auto: u8,
    timestamp: u64,
) -> Result<String, &'static str> {
    if !tag.is_waterfall() {
        return Err("NavigatorTag 类型不是 waterfall");
    }
    if tag.ename.trim().is_empty() || tag.title.trim().is_empty() {
        return Err("waterfall NavigatorTag 缺少 filter/title");
    }
    if !matches!(direction, "up" | "down") {
        return Err("waterfall direction 只允许 up/down");
    }
    if auto > 1 {
        return Err("waterfall auto 参数无效");
    }

    // Keep the same guest/device identity envelope used by the other feed
    // requests, while matching the native FragmentRecommendFlow body fields.
    Ok(json!({
        "filter": tag.ename,
        "auto": auto,
        "tab": tag.title,
        "direction": direction,
        "c_types": [1, 101, 103, 104, 211, 213, 111],
        "audio": 1,
        "scenes_type": 10,
        "buss_name": "global_rec",
        "h_ua": H_UA,
        "manufacturer": "Google",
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
        "from_page": "other",
        "cur_page": "other"
    })
    .to_string())
}

/// The waterfall model asks for the newest segment with direction=down, then
/// requests subsequent segments with direction=up. The app uses direction
/// rather than sending next_cb back to the same endpoint for this fragment.
/// Dispatch pagination according to the selected tab's native NavigatorTag.
pub fn feed_page_request(
    selection: &str,
    cursor: Option<&str>,
) -> Result<(&'static str, String), &'static str> {
    if NavigatorTag::from_selection_value(selection)
        .is_some_and(|tag| tag.is_waterfall())
    {
        waterfall_page_request(cursor)
    } else if selection == "皮友拍" {
        // This is a navigation placeholder only. begin_recommend_feed fetches
        // the native hot-config NavigatorTag before issuing any feed request.
        waterfall_page_request(cursor)
    } else {
        recommend_page_request(cursor)
    }
}

pub fn waterfall_page_request(
    cursor: Option<&str>,
) -> Result<(&'static str, String), &'static str> {
    match cursor.filter(|value| !value.is_empty()) {
        None => Ok(("down", "waterfall:up:1".to_owned())),
        Some(value) => {
            let current = value
                .strip_prefix("waterfall:up:")
                .and_then(|raw| raw.parse::<u32>().ok())
                .filter(|page| *page > 0)
                .ok_or("waterfall 页码游标无效")?;
            let next = current
                .checked_add(1)
                .ok_or("waterfall 页码已超出范围")?;
            Ok(("up", format!("waterfall:up:{next}")))
        }
    }
}

pub fn recommend_request_body(
    guest: &GuestIdentity,
    session_id: &str,
    direction: &str,
    tab: &str,
    timestamp: u64,
) -> String {
    let (filter, native_tab) = native_feed_type(tab).unwrap_or(("all", "recommend"));
    json!({
        "filter": filter,
        "auto": 0,
        "tab": native_tab,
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
    tab: &str,
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    build_feed_page_with_tags(
        posts,
        next_cursor,
        folder_id,
        account_logged_in,
        tab,
        &[],
    )
}

/// Build a feed page with the server-delivered waterfall NavigatorTags exposed
/// as selectable categories. The static tabs remain fixed; all waterfall tabs
/// are dynamic and retain their exact filter/tab_id/title/type identity.
pub fn build_feed_page_with_tags(
    posts: Vec<ParsedPost>,
    next_cursor: String,
    folder_id: Option<String>,
    _account_logged_in: bool,
    tab: &str,
    waterfall_tags: &[NavigatorTag],
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    // Refresh and account controls live in the top filter bar, not as a row in
    // the recommendation list.
    let mut entries = Vec::new();
    let mut cached = Vec::new();
    let mut seen_entry_ids = BTreeSet::new();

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
            let mut actions = match media.kind {
                MediaKind::Video => vec![
                    EntryActionSpec {
                        id: SHARE_VIDEO_ACTION_ID.to_owned(),
                        label: "复制视频直链".to_owned(),
                        icon: Some("share".to_owned()),
                    },
                    EntryActionSpec {
                        id: SHARE_POST_ACTION_ID.to_owned(),
                        label: "复制原帖链接".to_owned(),
                        icon: Some("link".to_owned()),
                    },
                    EntryActionSpec {
                        id: COMMENTS_ACTION_ID.to_owned(),
                        label: "_O".to_owned(),
                        icon: None,
                    },
                ],
                MediaKind::Image => vec![
                    EntryActionSpec {
                        id: COPY_IMAGE_ACTION_ID.to_owned(),
                        label: "复制图片".to_owned(),
                        icon: Some("image".to_owned()),
                    },
                    EntryActionSpec {
                        id: SHARE_POST_ACTION_ID.to_owned(),
                        label: "复制原帖链接".to_owned(),
                        icon: Some("link".to_owned()),
                    },
                    EntryActionSpec {
                        id: COMMENTS_ACTION_ID.to_owned(),
                        label: "_O".to_owned(),
                        icon: None,
                    },
                ],
            };
            let is_favorites_list = folder_id.as_deref() == Some(FAVORITES_FOLDER_ID);
            actions.push(EntryActionSpec {
                id: if is_favorites_list {
                    UNFAVORITE_ACTION_ID
                } else {
                    FAVORITE_ACTION_ID
                }
                .to_owned(),
                label: if is_favorites_list { "取消收藏" } else { "收藏" }.to_owned(),
                icon: Some("star".to_owned()),
            });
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
                actions,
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

    let navigator_tag = NavigatorTag::from_selection_value(tab);
    let display_tab = navigator_tag
        .as_ref()
        .map(|tag| tag.title.as_str())
        .unwrap_or(tab);
    let page = SourcePage {
        siblings: Vec::new(),
        revision: None,
        source_id: SOURCE_ID.to_owned(),
        folder_id: folder_id.clone(),
        parent_id: None,
        title: format!("皮皮搞笑 · {display_tab}"),
        entries,
        // Pipi's recommendation endpoint advances using direction=down while
        // keeping the same session_id for the entire feed session.
        next_page: Some(next_cursor),
        authenticated: true,
        auth_hint: None,
        filters: if folder_id.is_none() || folder_id.as_deref() == Some(REFRESH_FOLDER_ID) {
            vec![
                SourceFilter {
                    id: FEED_TAB_FILTER_ID.to_owned(),
                    label: "分类".to_owned(),
                    options: {
                        let mut options = FEED_TABS
                            .iter()
                            .map(|value| SelectOption {
                                value: (*value).to_owned(),
                                label: (*value).to_owned(),
                            })
                            .collect::<Vec<_>>();
                        for tag in waterfall_tags.iter().filter(|tag| tag.is_waterfall()) {
                            let value = tag.selection_value();
                            if !options.iter().any(|option| option.value == value) {
                                options.push(SelectOption {
                                    value,
                                    label: tag.title.clone(),
                                });
                            }
                        }
                        if let Some(tag) = navigator_tag.as_ref() {
                            let value = tag.selection_value();
                            if !options.iter().any(|option| option.value == value) {
                                options.push(SelectOption {
                                    value,
                                    label: tag.title.clone(),
                                });
                            }
                        }
                        options.push(SelectOption {
                            value: REFRESH_ACTION_ID.to_owned(),
                            label: "刷新列表".to_owned(),
                        });
                        options
                    },
                    selected: Some(tab.to_owned()),
                    required: true,
                },
                SourceFilter {
                    id: PERSONAL_FILTER_ID.to_owned(),
                    label: "我的".to_owned(),
                    options: vec![
                        SelectOption {
                            value: "likes".to_owned(),
                            label: "点赞".to_owned(),
                        },
                        SelectOption {
                            value: "favorites".to_owned(),
                            label: "收藏".to_owned(),
                        },
                        SelectOption {
                            value: "history".to_owned(),
                            label: "浏览历史".to_owned(),
                        },
                        SelectOption {
                            value: "mark_eye".to_owned(),
                            label: "插眼".to_owned(),
                        },
                        SelectOption {
                            value: "following".to_owned(),
                            label: "关注".to_owned(),
                        },
                        SelectOption {
                            value: ACCOUNT_ACTION_ID.to_owned(),
                            label: "登录 / 切换账号".to_owned(),
                        },
                    ],
                    selected: None,
                    required: true,
                },
            ]
        } else {
            Vec::new()
        },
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

/// Build a playlist folder's media page while retaining the native next_cb cursor.
pub fn build_playlist_folder_page(
    posts: Vec<ParsedPost>,
    folder_id: String,
    folder_name: &str,
    page_index: u32,
    next_cursor: Option<String>,
    has_more: bool,
    account_logged_in: bool,
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    let next_page = if has_more {
        next_cursor
            .as_deref()
            .filter(|cursor| !cursor.is_empty())
            .map(|cursor| {
                json!({
                    "page": page_index.saturating_add(1),
                    "next_cb": cursor
                })
                .to_string()
            })
    } else {
        None
    };
    let (mut page, cached) = build_feed_page(
        posts,
        next_page.clone().unwrap_or_default(),
        Some(folder_id),
        account_logged_in,
        "播单",
    );
    page.title = format!("播单 · {}", crate::parser::sanitize_source_text(folder_name, 256, true));
    page.next_page = next_page;
    page.breadcrumbs = vec![BreadcrumbItem {
        folder_id: None,
        label: "皮皮搞笑 · 播单".to_owned(),
    }];
    (page, cached)
}

/// Build native live-square room rows. Live rooms use a separate stream
/// authorization request at playback time and never expose post actions.
pub fn build_live_square_page(
    rooms: Vec<crate::parser::ParsedLiveRoom>,
    next_cursor: Option<String>,
    has_more: bool,
    account_logged_in: bool,
) -> (SourcePage, Vec<(String, FeedMedia)>) {
    let (mut page, _) = build_feed_page(
        Vec::new(),
        String::new(),
        None,
        account_logged_in,
        "直播",
    );
    page.title = "皮皮搞笑 · 直播".to_owned();
    page.authenticated = false;
    page.auth_hint = Some("开始播放时会重新获取直播流地址，避免使用过期地址。".to_owned());
    page.next_page = if has_more {
        next_cursor.filter(|cursor| !cursor.is_empty())
    } else {
        None
    };

    let mut cached = Vec::new();
    let mut seen = BTreeSet::new();
    for room in rooms {
        let entry_id = format!("live:{}:{}", room.id, room.mid);
        if !seen.insert(entry_id.clone()) {
            continue;
        }
        let title = crate::parser::sanitize_source_text(&room.title, 512, true);
        let author = room
            .author
            .as_deref()
            .map(|name| crate::parser::sanitize_source_text(name, 256, true))
            .filter(|name| !name.is_empty());
        let subtitle = match (author.as_deref(), room.heat) {
            (Some(name), heat) if heat > 0 => Some(format!("{name} · 热度 {heat}")),
            (Some(name), _) => Some(name.to_owned()),
            (None, heat) if heat > 0 => Some(format!("热度 {heat}")),
            _ => None,
        };
        let referer = "https://h5.ippzone.com/".to_owned();
        let cover = room.cover.clone();
        page.entries.push(SourceEntry {
            playback_id: None,
            details: Some(MediaDetails {
                creator: author.clone(),
                collection: None,
                cover: None,
                cover_revision: None,
                unavailable_reason: None,
            }),
            id: entry_id.clone(),
            name: if title.is_empty() { format!("直播间 {}", room.id) } else { title.clone() },
            kind: SourceEntryKind::Video,
            size: None,
            modified_secs: None,
            duration: None,
            subtitle,
            variants: Vec::new(),
            thumbnail: cover.as_ref().map(|url| RemoteResource {
                url: url.clone(),
                headers: vec![("Referer".into(), referer.clone())],
                origin_grant: None,
            }),
            badge: Some("直播".to_owned()),
            description: Some("点击播放后自动刷新直播地址".to_owned()),
            watched_ratio: None,
            actions: Vec::new(),
            playable_folder: false,
        });
        cached.push((
            entry_id,
            FeedMedia {
                post_id: format!("live-room:{}", room.id),
                media_id: format!("live-mid:{}", room.mid),
                index: 0,
                url: room.initial_stream_url.unwrap_or_default(),
                cover,
                title,
                description: "皮皮搞笑直播".to_owned(),
                author,
                kind: MediaKind::Video,
                referer,
            },
        ));
    }
    (page, cached)
}

pub fn build_playlist_catalog_page(
    folders: Vec<crate::parser::ParsedPlaylistFolder>,
    next_offset: u64,
    has_more: bool,
    account_logged_in: bool,
) -> SourcePage {
    let (mut page, _) = build_feed_page(
        Vec::new(),
        String::new(),
        None,
        account_logged_in,
        "播单",
    );
    page.title = "皮皮搞笑 · 播单".to_owned();
    page.entries = folders
        .into_iter()
        .map(|folder| {
            let thumbnail = folder.cover.as_ref().map(|url| RemoteResource {
                url: url.clone(),
                headers: vec![("Referer".into(), "https://h5.ippzone.com/".into())],
                origin_grant: None,
            });
            SourceEntry {
                playback_id: None,
                details: None,
                id: playlist_folder_id(&folder),
                name: folder.name,
                kind: SourceEntryKind::Folder,
                size: None,
                modified_secs: None,
                duration: None,
                subtitle: Some(format!("{} 个内容", folder.item_count)),
                variants: Vec::new(),
                thumbnail,
                badge: Some("播单".to_owned()),
                description: (!folder.description.is_empty()).then_some(folder.description),
                watched_ratio: None,
                actions: Vec::new(),
                playable_folder: false,
            }
        })
        .collect();
    page.next_page = if has_more && next_offset > 0 {
        Some(next_offset.to_string())
    } else {
        None
    };
    page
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
        title: "点赞".to_owned(),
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
        "推荐",
    );
    page.entries.retain(|entry| entry.id != REFRESH_FOLDER_ID);
    page.title = title.to_owned();
    page.next_page = next_cursor;
    (page, cached)
}

#[cfg(test)]
mod tests {
    use super::{
        ACCOUNT_ACTION_ID, COMMENTS_ACTION_ID, FAVORITE_ACTION_ID, FAVORITES_FOLDER_ID,
        GuestIdentity, PendingIdentity, REFRESH_ACTION_ID, REFRESH_FOLDER_ID, SHARE_POST_ACTION_ID,
        build_feed_page,
        build_playlist_catalog_page, build_playlist_folder_page, guest_request_body,
        parse_guest_response, recommend_page_request, recommend_request_body,
        playlist_folder_id, playlist_folder_request_fields, parse_playlist_folder_id,
    };
    use crate::parser::{MediaItem, MediaKind, ParsedPost};
    use base64::Engine as _;
    use iris_plugin_sdk::{
        api::SourceEntryKind,
        serde_json::{self, json, Value},
    };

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
            "推荐",
            1_798_448_396_791,
        ))
        .unwrap();
        assert_eq!(feed_body["direction"], "up");
        assert_eq!(
            feed_body["c_types"],
            json!([
                211, 213, 1, 2, 111, 101, 103, 104, 105, 215, 401, 501, 220, 27
            ])
        );
        assert_eq!(feed_body["filter"], "all");
        assert_eq!(feed_body["tab"], "recommend");
        assert_eq!(feed_body["session_id"], "feed-session");
        assert_eq!(feed_body["h_m"], 123456);
        assert_eq!(feed_body["token"], "guest-token");
        assert_eq!(feed_body["h_did"], guest.did);
    }

    #[test]
    fn waterfall_navigator_tag_matches_android_serialized_fields() {
        let tag = super::NavigatorTag::from_value(&json!({
            "ename": "creator_channel",
            "f18654id": 991,
            "name": "皮友拍",
            "type": "waterfall"
        })).unwrap();
        assert_eq!(tag.tab_id, 991);
        assert_eq!(tag.ename, "creator_channel");
        assert_eq!(tag.title, "皮友拍");
        assert!(tag.is_waterfall());
        assert!(!super::NavigatorTag::from_value(&json!({
            "filter": "all",
            "tab_id": 2,
            "title": "推荐",
            "type": "recommend"
        })).unwrap().is_waterfall());
    }

    #[test]
    fn waterfall_tags_are_extracted_from_native_hot_config_paths() {
        let raw = json!({
            "data": {
                "config": {
                    "homeTab": {
                        "items": [
                            {"ename":"creator_channel","f18654id":991,"name":"皮友拍","type":"waterfall"},
                            {"ename":"campus_channel","f18654id":992,"name":"校园","type":"waterfall"},
                            {"ename":"video","f18654id":3,"name":"视频","type":"recommend"},
                            {"ename":"creator_channel","f18654id":991,"name":"皮友拍","type":"waterfall"}
                        ]
                    }
                }
            }
        });
        let tags = super::parse_waterfall_tags(&raw);
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].ename, "creator_channel");
        assert_eq!(tags[0].tab_id, 991);
        assert_eq!(tags[0].title, "皮友拍");
        assert_eq!(tags[1].title, "校园");

        let alternate = json!({
            "config": {
                "tabbar": {
                    "items": [
                        {"ename":"creator_channel","f18654id":"991","name":"皮友拍","type":"waterfall"}
                    ]
                }
            }
        });
        assert_eq!(super::parse_waterfall_tags(&alternate).len(), 1);
        let wrapped = json!({
            "ret": 1,
            "hot_config": "{\\"config\\":{\\"homeTab\\":{\\"items\\":[{\\"ename\\":\\"creator_channel\\",\\"tab_id\\":991,\\"name\\":\\"皮友拍\\",\\"type\\":\\"waterfall\\"}]}}}"
        });
        assert_eq!(super::parse_waterfall_tags(&wrapped).len(), 1);
        assert!(super::parse_waterfall_tags(&json!({"data":{}})).is_empty());
    }

    #[test]
    fn waterfall_navigator_tag_selection_roundtrips_and_drives_filter_options() {
        let tag = super::NavigatorTag {
            tab_id: 991,
            ename: "creator_channel".into(),
            title: "皮友拍".into(),
            kind: "waterfall".into(),
        };
        let selection = tag.selection_value();
        assert_eq!(
            super::NavigatorTag::from_selection_value(&selection),
            Some(tag.clone())
        );
        assert_eq!(super::normalize_feed_selection(Some(&selection)), selection);
        assert_eq!(super::display_feed_tab(&selection), "皮友拍");
        let (page, _) = super::build_feed_page_with_tags(
            Vec::new(),
            "waterfall:up:1".into(),
            None,
            false,
            &selection,
            std::slice::from_ref(&tag),
        );
        assert_eq!(page.title, "皮皮搞笑 · 皮友拍");
        assert_eq!(page.filters[0].selected.as_deref(), Some(selection.as_str()));
        assert!(page.filters[0].options.iter().any(|option|
            option.value == selection && option.label == "皮友拍"));
        assert!(!page.filters[0].options.iter().any(|option|
            option.value == "皮友拍"));
        assert_eq!(
            super::feed_page_request(&selection, None).unwrap(),
            ("down", "waterfall:up:1".to_owned())
        );
        assert_eq!(
            super::feed_page_request("皮友拍", None).unwrap(),
            ("down", "waterfall:up:1".to_owned())
        );
    }

    #[test]
    fn waterfall_filter_options_include_all_server_tags_and_exclude_static_placeholder() {
        let tags = vec![
            super::NavigatorTag {
                tab_id: 991,
                ename: "creator_channel".into(),
                title: "皮友拍".into(),
                kind: "waterfall".into(),
            },
            super::NavigatorTag {
                tab_id: 992,
                ename: "campus_channel".into(),
                title: "校园".into(),
                kind: "waterfall".into(),
            },
            super::NavigatorTag {
                tab_id: 993,
                ename: "video".into(),
                title: "视频配置".into(),
                kind: "recommend".into(),
            },
        ];
        let (page, _) = super::build_feed_page_with_tags(
            Vec::new(),
            "down:1".into(),
            None,
            false,
            "推荐",
            &tags,
        );
        let options = &page.filters[0].options;
        assert!(options.iter().any(|option|
            option.value == tags[0].selection_value() && option.label == "皮友拍"));
        assert!(options.iter().any(|option|
            option.value == tags[1].selection_value() && option.label == "校园"));
        assert!(!options.iter().any(|option| option.value == "皮友拍"));
        assert!(!options.iter().any(|option| option.value == tags[2].selection_value()));
        assert_eq!(
            options.iter().filter(|option| option.value == tags[0].selection_value()).count(),
            1
        );
    }

    #[test]
    fn waterfall_request_uses_dynamic_filter_and_native_scene_fields() {
        let guest = super::GuestIdentity {
            uuid: "u".into(),
            did: "d".into(),
            mid: 123,
            token: "guest-token".into(),
            pw: String::new(),
        };
        let tag = super::NavigatorTag {
            tab_id: 991,
            ename: "creator_channel".into(),
            title: "皮友拍".into(),
            kind: "waterfall".into(),
        };
        let body: serde_json::Value = serde_json::from_str(
            &super::waterfall_request_body(&guest, &tag, "down", 0, 1234).unwrap()
        ).unwrap();
        assert_eq!(body["filter"], "creator_channel");
        assert_eq!(body["tab"], "皮友拍");
        assert_eq!(body["auto"], 0);
        assert_eq!(body["direction"], "down");
        assert_eq!(body["scenes_type"], 10);
        assert_eq!(body["c_types"], json!([1, 101, 103, 104, 211, 213, 111]));
        assert_eq!(body["h_m"], 123);
        assert_eq!(body["token"], "guest-token");
        assert!(body.get("tab_id").is_none(), "Android does not put tab_id in the body");
        assert!(super::waterfall_request_body(&guest, &tag, "sideways", 0, 1234).is_err());
        let not_waterfall = super::NavigatorTag {
            kind: "recommend".into(),
            ..tag
        };
        assert!(super::waterfall_request_body(&guest, &not_waterfall, "down", 0, 1234).is_err());
    }

    #[test]
    fn waterfall_pagination_starts_down_then_uses_up_direction() {
        let (first_direction, first_cursor) = super::waterfall_page_request(None).unwrap();
        assert_eq!(first_direction, "down");
        assert_eq!(first_cursor, "waterfall:up:1");
        let (next_direction, next_cursor) =
            super::waterfall_page_request(Some(&first_cursor)).unwrap();
        assert_eq!(next_direction, "up");
        assert_eq!(next_cursor, "waterfall:up:2");
        assert_ne!(first_cursor, next_cursor);
        assert!(super::waterfall_page_request(Some("down")).is_err());
    }

    #[test]
    fn visible_feed_categories_map_to_native_feed_type_constants() {
        let guest = super::GuestIdentity {
            uuid: "u".into(),
            did: "d".into(),
            mid: 1,
            token: "t".into(),
            pw: String::new(),
        };
        for (label, expected_filter, expected_tab) in [
            ("推荐", "all", "recommend"),
            ("图文", "imgtxt", "recommend"),
            ("视频", "video", "recommend"),
            ("直播", "live", "living"),
            ("播单", "bodan", "bodan"),
        ] {
            let body: serde_json::Value =
                serde_json::from_str(&super::recommend_request_body(&guest, "s", "up", label, 1))
                    .unwrap();
            assert_eq!(body["filter"], expected_filter, "{label}");
            assert_eq!(body["tab"], expected_tab, "{label}");
        }
        let live: serde_json::Value =
            serde_json::from_str(&super::recommend_request_body(&guest, "s", "up", "直播", 1))
                .unwrap();
        assert_eq!(live["filter"], "live");
        assert_eq!(live["tab"], "living");
        let playlist: serde_json::Value =
            serde_json::from_str(&super::recommend_request_body(&guest, "s", "up", "播单", 1))
                .unwrap();
        assert_eq!(playlist["filter"], "bodan");
        assert_eq!(playlist["tab"], "bodan");
    }

    #[test]
    fn favorites_request_matches_android_collection_model_exact_body() {
        let body: serde_json::Value =
            serde_json::from_str(&super::favorites_request_body(8281720543066, "")).unwrap();
        assert_eq!(body["next_cb"], "");
        assert_eq!(body["mid"], 8281720543066u64);
        assert_eq!(
            body["c_types"],
            json!([1, 2, 111, 101, 103, 104, 107, 108])
        );
        assert_eq!(body["scenes_type"], 4);
        assert_eq!(body.as_object().unwrap().len(), 4);
    }

    #[test]
    fn following_request_fields_match_android_follow_post_model() {
        let fields = super::following_request_fields("");
        assert_eq!(fields["offset"], "");
        assert_eq!(fields["c_types"], json!([1, 2, 111, 101, 103, 104, 107, 108]));
        assert_eq!(fields["scenes_type"], 4);
        assert_eq!(fields.as_object().unwrap().len(), 3);
    }

    #[test]
    fn playlist_request_fields_match_android_playlist_model() {
        let fields = super::playlist_request_fields(0, 0);
        assert_eq!(fields["part_id"], 0);
        assert_eq!(fields["offset"], 0);
        assert_eq!(fields.as_object().unwrap().len(), 2);
    }

    #[test]
    fn live_stream_request_matches_native_auth_uri_refresh() {
        assert_eq!(super::live_stream_request_fields(828172), json!({"mid": 828172, "type": 2}));
    }

    #[test]
    fn live_square_builder_creates_room_rows_without_post_actions() {
        let (page, cached) = super::build_live_square_page(
            vec![crate::parser::ParsedLiveRoom {
                id: "80001".into(),
                mid: "828172".into(),
                title: "周末闲聊".into(),
                author: Some("主播甲".into()),
                cover: Some("https://file.ippzone.com/live/cover.jpg".into()),
                heat: 12345,
                initial_stream_url: Some("https://liveplay.ippzone.com/live/room.flv".into()),
            }],
            Some("live-next-2".into()),
            true,
            false,
        );
        assert_eq!(page.title, "皮皮搞笑 · 直播");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Video);
        assert_eq!(page.entries[0].name, "周末闲聊");
        assert_eq!(page.entries[0].badge.as_deref(), Some("直播"));
        assert!(page.entries[0].actions.is_empty());
        assert_eq!(page.next_page.as_deref(), Some("live-next-2"));
        assert_eq!(cached[0].1.media_id, "live-mid:828172");
        assert_eq!(cached[0].1.post_id, "live-room:80001");
        assert_eq!(cached[0].1.url, "https://liveplay.ippzone.com/live/room.flv");
    }

    #[test]
    fn live_square_request_matches_native_tab_and_cursor_fields() {
        let next_cb = r#"{"more":1,"page":"next"}"#;
        assert_eq!(super::live_square_request_fields(0, None), json!({"type": 0}));
        assert_eq!(
            super::live_square_request_fields(7, Some(next_cb)),
            json!({"type": 7, "next_cb": next_cb})
        );
        assert_eq!(super::LIVE_API_BASE, "https://liveapi.ippzone.com");
    }

    #[test]
    fn playlist_folder_request_and_ids_match_native_folder_model() {
        let fields = playlist_folder_request_fields(456, 123, "next-page");
        assert_eq!(fields["mid"], 456);
        assert_eq!(fields["fid"], 123);
        assert_eq!(fields["next_cb"], "next-page");
        assert_eq!(fields.as_object().unwrap().len(), 3);

        let folder = crate::parser::ParsedPlaylistFolder {
            id: "123".into(),
            mid: "456".into(),
            name: "精选:周末".into(),
            item_count: 18,
            description: "描述".into(),
            cover: None,
        };
        let id = playlist_folder_id(&folder);
        assert_eq!(
            parse_playlist_folder_id(&id),
            Some((123, 456, "精选:周末".to_owned()))
        );
        assert!(parse_playlist_folder_id("not-a-playlist-folder").is_none());
    }

    #[test]
    fn playlist_catalog_builder_creates_native_folder_rows_and_offset_cursor() {
        let page = build_playlist_catalog_page(
            vec![crate::parser::ParsedPlaylistFolder {
                id: "123".into(),
                mid: "456".into(),
                name: "周末精选".into(),
                item_count: 18,
                description: "好看的视频".into(),
                cover: Some("https://file.ippzone.com/cover.jpg".into()),
            }],
            20,
            true,
            false,
        );
        assert_eq!(page.title, "皮皮搞笑 · 播单");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Folder);
        assert_eq!(page.entries[0].name, "周末精选");
        assert_eq!(page.entries[0].subtitle.as_deref(), Some("18 个内容"));
        assert_eq!(page.entries[0].badge.as_deref(), Some("播单"));
        assert_eq!(page.entries[0].thumbnail.as_ref().unwrap().url, "https://file.ippzone.com/cover.jpg");
        assert_eq!(page.next_page.as_deref(), Some("20"));
        assert_eq!(page.filters[0].selected.as_deref(), Some("播单"));
        assert_eq!(page.filters[0].label, "分类");
        assert_eq!(page.filters[1].label, "我的");
    }

    #[test]
    fn playlist_folder_builder_preserves_original_post_actions_and_next_cursor() {
        let post = ParsedPost {
            id: "905987639842".into(),
            title: "原帖".into(),
            author: Some("播主".into()),
            text: "播单中的视频".into(),
            media: vec![MediaItem {
                kind: MediaKind::Video,
                id: "2540185755".into(),
                url: "https://video03.szsttkj.com/playlist/native.mp4".into(),
                cover: None,
            }],
        };
        let (page, cached) = build_playlist_folder_page(
            vec![post],
            "playlist-folder".into(),
            "周末精选",
            2,
            Some("cb-next".into()),
            true,
            true,
        );
        assert_eq!(page.title, "播单 · 周末精选");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].actions[1].id, SHARE_POST_ACTION_ID);
        assert_eq!(page.entries[0].actions[2].id, COMMENTS_ACTION_ID);
        assert_eq!(page.entries[0].actions[3].id, FAVORITE_ACTION_ID);
        assert_eq!(page.breadcrumbs[0].label, "皮皮搞笑 · 播单");
        let cursor: Value = iris_plugin_sdk::serde_json::from_str(page.next_page.as_deref().unwrap()).unwrap();
        assert_eq!(cursor["page"], 3);
        assert_eq!(cursor["next_cb"], "cb-next");
        assert_eq!(cached[0].1.post_id, "905987639842");
    }

    #[test]
    fn favorite_write_fields_match_android_post_operation_model() {
        let add = super::favorite_add_request_fields(12345);
        assert_eq!(add["pid"], 12345);
        assert_eq!(add["page"], "other");
        assert_eq!(add["from_page"], "other");
        assert_eq!(add["cur_page"], "other");
        assert_eq!(add.as_object().unwrap().len(), 4);

        let remove = super::favorite_remove_request_fields(12345);
        assert_eq!(remove, json!({"pid": 12345}));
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
        let (page, media) = build_feed_page(vec![post], "down:1".to_owned(), None, false, "推荐");
        assert_eq!(page.source_id, "recommend");
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Video);
        assert_eq!(page.entries[1].kind, SourceEntryKind::Photo);
        assert_eq!(page.entries[0].actions.len(), 4);
        assert_eq!(page.entries[0].actions[3].id, super::FAVORITE_ACTION_ID);
        assert_eq!(page.next_page.as_deref(), Some("down:1"));
        assert_eq!(page.filters.len(), 2);
        assert_eq!(page.filters[0].id, super::FEED_TAB_FILTER_ID);
        assert_eq!(
            page.filters[0]
                .options
                .iter()
                .map(|option| option.label.as_str())
                .collect::<Vec<_>>(),
            ["推荐", "图文", "视频", "直播", "播单", "刷新列表"]
        );
        assert_eq!(page.filters[0].selected.as_deref(), Some("推荐"));
        assert!(page.filters[0].required);
        assert_eq!(page.filters[1].id, super::PERSONAL_FILTER_ID);
        assert_eq!(page.filters[1].label, "我的");
        assert_eq!(
            page.filters[1]
                .options
                .iter()
                .map(|option| option.label.as_str())
                .collect::<Vec<_>>(),
            ["点赞", "收藏", "浏览历史", "插眼", "关注", "登录 / 切换账号"]
        );
        assert!(page.filters[1].required);
        assert_eq!(page.filters[1].selected, None);
        assert_eq!(
            page.filters[0]
                .options
                .last()
                .map(|option| option.value.as_str()),
            Some(REFRESH_ACTION_ID)
        );
        assert_eq!(
            page.filters[0]
                .options
                .last()
                .map(|option| option.label.as_str()),
            Some("刷新列表")
        );
        assert_eq!(
            page.filters[1]
                .options
                .last()
                .map(|option| option.value.as_str()),
            Some(ACCOUNT_ACTION_ID)
        );
        assert_eq!(
            page.filters[1]
                .options
                .last()
                .map(|option| option.label.as_str()),
            Some("登录 / 切换账号")
        );
        assert!(page.filters.iter().all(|filter| filter.required));
        assert_eq!(page.entries[0].actions.len(), 4);
        assert_eq!(page.entries[0].actions[0].id, super::SHARE_VIDEO_ACTION_ID);
        assert_eq!(page.entries[0].actions[0].label, "复制视频直链");
        assert_eq!(page.entries[0].actions[1].id, super::SHARE_POST_ACTION_ID);
        assert_eq!(page.entries[0].actions[1].label, "复制原帖链接");
        assert_eq!(page.entries[0].actions[2].id, super::COMMENTS_ACTION_ID);
        assert_eq!(page.entries[0].actions[2].label, "_O");
        assert_eq!(page.entries[0].actions[3].id, super::FAVORITE_ACTION_ID);
        assert_eq!(page.entries[0].actions[3].label, "收藏");
        assert_eq!(
            page.entries[0].actions[2].icon.as_deref(),
            None
        );
        assert_eq!(page.entries[1].actions.len(), 4);
        assert_eq!(page.entries[1].actions[0].id, super::COPY_IMAGE_ACTION_ID);
        assert_eq!(page.entries[1].actions[0].label, "复制图片");
        assert_eq!(page.entries[1].actions[1].id, super::SHARE_POST_ACTION_ID);
        assert_eq!(page.entries[1].actions[2].id, super::COMMENTS_ACTION_ID);
        assert_eq!(page.entries[1].actions[2].label, "_O");
        assert!(page.entries[1].actions[2].icon.is_none());
        assert_eq!(page.entries[1].actions[3].id, super::FAVORITE_ACTION_ID);
        assert_eq!(media[0].0, "feed:123:9001:0");
        assert_eq!(media[0].1.url, "http://video03.szsttkj.com/video/test.mp4");
    }

    #[test]
    fn image_only_posts_have_inline_copy_and_comment_actions() {
        let post = ParsedPost {
            id: "456".to_owned(),
            title: "图集帖子".to_owned(),
            author: Some("皮友".to_owned()),
            text: "只有图片".to_owned(),
            media: vec![MediaItem {
                kind: MediaKind::Image,
                id: "9002".to_owned(),
                url: "https://file.ippzone.com/img/view/id/9002".to_owned(),
                cover: None,
            }],
        };
        let (page, _) = build_feed_page(vec![post], "down:1".to_owned(), None, false, "推荐");
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].kind, SourceEntryKind::Photo);
        assert_eq!(page.entries[0].actions.len(), 4);
        assert_eq!(page.entries[0].actions[0].id, super::COPY_IMAGE_ACTION_ID);
        assert_eq!(page.entries[0].actions[0].label, "复制图片");
        assert_eq!(page.entries[0].actions[1].id, super::SHARE_POST_ACTION_ID);
        assert_eq!(page.entries[0].actions[2].id, super::COMMENTS_ACTION_ID);
        assert_eq!(page.entries[0].actions[3].id, super::FAVORITE_ACTION_ID);
        assert_eq!(page.entries[0].actions[3].label, "收藏");
    }

    #[test]
    fn favorites_page_rows_use_the_native_unfavorite_action() {
        let post = ParsedPost {
            id: "123456".to_owned(),
            title: "收藏帖子".to_owned(),
            author: None,
            text: "收藏内容".to_owned(),
            media: vec![MediaItem {
                kind: MediaKind::Video,
                id: "9001".to_owned(),
                url: "https://video03.szsttkj.com/a.mp4".to_owned(),
                cover: None,
            }],
        };
        let (page, _) = build_feed_page(
            vec![post],
            "down:1".to_owned(),
            Some(FAVORITES_FOLDER_ID.to_owned()),
            true,
            "推荐",
        );
        let actions = &page.entries[0].actions;
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[3].id, super::UNFAVORITE_ACTION_ID);
        assert_eq!(actions[3].label, "取消收藏");
    }

    #[test]
    fn refresh_folder_page_keeps_a_home_breadcrumb_and_an_action_icon() {
        let (page, _) = build_feed_page(
            Vec::new(),
            "down:3".to_owned(),
            Some(REFRESH_FOLDER_ID.to_owned()),
            false,
            "推荐",
        );

        assert_eq!(page.folder_id.as_deref(), Some(REFRESH_FOLDER_ID));
        assert!(page.entries.is_empty());
        assert_eq!(page.filters.len(), 2);
        assert_eq!(page.filters[0].label, "分类");
        assert_eq!(page.filters[1].label, "我的");
        assert!(page.filters.iter().all(|filter| filter.label != "操作"));
        assert_eq!(page.breadcrumbs.len(), 1);
        assert_eq!(page.breadcrumbs[0].folder_id, None);
    }

    #[test]
    fn feed_tab_normalization_defaults_to_recommend_and_rejects_unknown_values() {
        assert_eq!(super::normalize_feed_tab(None), "推荐");
        for tab in ["推荐", "图文", "视频", "直播", "皮友拍", "播单"] {
            assert_eq!(super::normalize_feed_tab(Some(tab)), tab);
        }
        assert_eq!(super::normalize_feed_tab(Some("关注")), "推荐");
        assert_eq!(super::normalize_feed_tab(Some("unknown")), "推荐");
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
        let (page, cached) = build_feed_page(vec![post], "down:1".to_owned(), None, false, "推荐");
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
        let (page, cached) = build_feed_page(vec![post], "down:1".to_owned(), None, false, "推荐");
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
    #[test]
    fn long_image_post_keeps_inline_comment_action_and_bounded_description() {
        let post = ParsedPost {
            id: "123456".to_owned(),
            title: "长文本帖子".to_owned(),
            author: Some("皮友".to_owned()),
            text: "长".repeat(256),
            media: vec![MediaItem {
                kind: MediaKind::Image,
                id: "9001".to_owned(),
                url: "https://file.ippzone.com/img/view/id/9001.jpg".to_owned(),
                cover: None,
            }],
        };
        let (page, _) = build_feed_page(vec![post], "down:1".to_owned(), None, false, "推荐");
        assert_eq!(page.entries.len(), 1);
        let image = &page.entries[0];
        assert_eq!(image.kind, SourceEntryKind::Photo);
        assert!(
            image
                .actions
                .iter()
                .any(|action| action.id == super::COMMENTS_ACTION_ID)
        );
        let description = image.description.as_deref().expect("image description");
        assert!(
            description.len() <= 512,
            "description={} bytes",
            description.len()
        );
        assert!(
            page.entries
                .iter()
                .filter_map(|entry| entry.description.as_ref())
                .all(|value| value.len() <= 512)
        );
    }
}
