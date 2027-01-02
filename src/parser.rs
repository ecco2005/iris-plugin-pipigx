//! Parser for anonymous Pipi Gaoxiao share-post responses.
use iris_plugin_sdk::serde_json::Value;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Image,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub kind: MediaKind,
    pub id: String,
    pub url: String,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPost {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub text: String,
    pub media: Vec<MediaItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedComment {
    pub id: String,
    pub author: Option<String>,
    pub text: String,
    pub parent_id: Option<String>,
    pub reply_count: usize,
    pub media: Vec<MediaItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCommentPage {
    pub comments: Vec<ParsedComment>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPlaylistFolder {
    pub id: String,
    pub mid: String,
    pub name: String,
    pub item_count: u64,
    pub description: String,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPlaylistCatalogPage {
    pub folders: Vec<ParsedPlaylistFolder>,
    pub next_offset: u64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLiveRoom {
    pub id: String,
    pub mid: String,
    pub title: String,
    pub author: Option<String>,
    pub cover: Option<String>,
    pub heat: u64,
    pub initial_stream_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedLiveSquarePage {
    pub rooms: Vec<ParsedLiveRoom>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPlaylistFolderPage {
    pub posts: Vec<ParsedPost>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// Remove characters rejected by Iris' text validators and keep a UTF-8 byte budget.
/// `single_line` is used for media titles and creator names; descriptions
/// may retain line feeds and tabs, but never carriage returns or bidi controls.
pub fn sanitize_source_text(raw: &str, max_bytes: usize, single_line: bool) -> String {
    let mut output = String::with_capacity(raw.len().min(max_bytes));
    for ch in raw.chars() {
        let bidi = matches!(
            ch,
            '\u{061C}'
                | '\u{200E}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        );
        if bidi || (ch.is_control() && (single_line || !matches!(ch, '\n' | '\t'))) {
            continue;
        }
        if output.len().saturating_add(ch.len_utf8()) > max_bytes {
            break;
        }
        output.push(ch);
    }
    output.trim().to_owned()
}

pub fn normalize_share_url(raw: &str) -> Result<String, String> {
    // Clipboard/share sheets may add invisible direction marks, whitespace,
    // Markdown wrappers, or escaped ampersands around an otherwise valid URL.
    let cleaned: String = raw
        .chars()
        .filter(|ch| {
            !matches!(
                *ch,
                '\u{200B}'
                    | '\u{200C}'
                    | '\u{200D}'
                    | '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'
                    | '\u{202B}'
                    | '\u{202C}'
                    | '\u{202D}'
                    | '\u{202E}'
                    | '\u{2066}'
                    | '\u{2067}'
                    | '\u{2068}'
                    | '\u{2069}'
                    | '\u{FEFF}'
            )
        })
        .collect();
    let cleaned = cleaned.trim();
    let start = cleaned
        .find("https://")
        .or_else(|| cleaned.find("http://"))
        .unwrap_or(0);
    let mut candidate = &cleaned[start..];
    let end = candidate
        .char_indices()
        .find(|(_, ch)| {
            ch.is_whitespace() || matches!(*ch, '"' | '\'' | '<' | '>' | '`' | '[' | ']')
        })
        .map(|(index, _)| index)
        .unwrap_or(candidate.len());
    candidate = &candidate[..end];
    candidate = candidate.trim_end_matches(|ch: char| {
        matches!(ch, ')' | '}' | '，' | '。' | ',' | ';' | '；' | '!' | '！')
    });
    let normalized = candidate.replace("\\&", "&");
    let normalized = if normalized.starts_with("h5.ippzone.com/")
        || normalized.starts_with("share.ippzone.com/")
        || normalized.starts_with("h5.pipigx.com/")
    {
        format!("https://{normalized}")
    } else {
        normalized
    };
    let mut parsed = Url::parse(&normalized).map_err(|_| "分享链接格式无效".to_owned())?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("分享链接不能包含嵌入式账号信息".to_owned());
    }
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

pub fn extract_post_identity(shared_url: &str) -> Result<(String, Option<String>), String> {
    let normalized = normalize_share_url(shared_url)?;
    let parsed = Url::parse(&normalized).map_err(|_| "分享链接格式无效".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("分享链接协议无效".to_owned());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "分享链接缺少域名".to_owned())?;
    if !(host == "ippzone.com"
        || host.ends_with(".ippzone.com")
        || host == "pipigx.com"
        || host.ends_with(".pipigx.com"))
    {
        return Err("这不是皮皮搞笑分享链接".to_owned());
    }

    let path_parts: Vec<_> = parsed
        .path_segments()
        .map(|parts| parts.collect())
        .unwrap_or_default();
    let post_pos = path_parts
        .iter()
        .position(|part| *part == "post")
        .ok_or_else(|| "这不是皮皮搞笑分享链接".to_owned())?;
    if post_pos == 0
        || !matches!(path_parts[post_pos - 1], "pp" | "spacey")
        || path_parts.len() != post_pos + 2
    {
        return Err("这不是皮皮搞笑分享链接".to_owned());
    }
    let path_pid = path_parts
        .get(post_pos + 1)
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|value| (*value).to_owned())
        .ok_or_else(|| "分享链接中找不到有效的帖子 ID".to_owned())?;
    let query_pid = parsed
        .query_pairs()
        .find_map(|(key, value)| (key == "pid").then(|| value.into_owned()));
    if let Some(query_pid) = query_pid {
        if query_pid.is_empty()
            || !query_pid.bytes().all(|byte| byte.is_ascii_digit())
            || query_pid != path_pid
        {
            return Err("分享链接中的帖子 ID 不一致".to_owned());
        }
    }
    let pid = path_pid;

    let mid = parsed.query_pairs().find_map(|(k, v)| {
        (k == "mid" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .then(|| v.into_owned())
    });
    Ok((pid, mid))
}

pub fn parse_share_response(raw: &Value, requested_pid: &str) -> Result<ParsedPost, String> {
    let parsed = parse_post_response(raw, requested_pid)?;
    if parsed.media.is_empty() {
        return Err("帖子没有找到可播放的视频或可显示的图片".to_owned());
    }
    Ok(parsed)
}

pub fn parse_post_response(raw: &Value, requested_pid: &str) -> Result<ParsedPost, String> {
    let post = raw
        .pointer("/data/post")
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "接口响应中缺少帖子内容".to_owned()))?;

    let response_id = post
        .get("id")
        .or_else(|| post.get("pid"))
        .map(value_as_id)
        .unwrap_or_default();
    if !response_id.is_empty() && response_id != requested_pid {
        return Err("接口返回的帖子 ID 与请求不一致，已拒绝播放".to_owned());
    }

    let text = post
        .get("content")
        .and_then(Value::as_str)
        .map(|value| sanitize_source_text(value, 8192, false))
        .unwrap_or_default();
    let author = post
        .pointer("/member/name")
        .or_else(|| post.pointer("/member/nickName"))
        .or_else(|| post.pointer("/user/name"))
        .or_else(|| post.pointer("/user/nickname"))
        .or_else(|| post.pointer("/author/name"))
        .and_then(Value::as_str)
        .map(|value| sanitize_source_text(value, 512, true))
        .filter(|value| !value.is_empty());
    let title = if text.is_empty() {
        format!("皮皮搞笑 · {requested_pid}")
    } else {
        sanitize_source_text(&text, 1000, true)
            .chars()
            .take(100)
            .collect()
    };

    let imgs = post
        .get("imgs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let videos = post.get("videos");
    let mut media = Vec::new();

    for img in &imgs {
        let id = img.get("id").map(value_as_id).unwrap_or_default();
        if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let is_video = img.get("video").is_some_and(|v| {
            v.as_bool() == Some(true)
                || v.as_i64() == Some(1)
                || v.as_str() == Some("1")
                || v.is_object()
        }) || img
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("video"));

        if is_video {
            let video = video_for_id(videos, &id)
                .ok_or_else(|| "帖子标记为视频，但视频数据缺失".to_owned())?;
            let url = ["url", "urlsrc", "urlext", "h5url", "urlwm"]
                .iter()
                .find_map(|key| video.get(*key).and_then(Value::as_str))
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "帖子中没有可用的视频地址".to_owned())?;
            let url = normalize_share_media_url(url)?;
            let thumb_id = video
                .get("thumb")
                .map(value_as_id)
                .filter(|value| {
                    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
                })
                .unwrap_or_else(|| id.clone());
            media.push(MediaItem {
                kind: MediaKind::Video,
                id,
                url,
                cover: cover_url(&thumb_id),
            });
        } else if let Some(raw_url) = image_url(img, &id) {
            if let Ok(url) = normalize_share_media_url(&raw_url) {
                media.push(MediaItem {
                    kind: MediaKind::Image,
                    id,
                    url,
                    cover: None,
                });
            }
        }
    }

    Ok(ParsedPost {
        id: requested_pid.to_owned(),
        title,
        author,
        text,
        media,
    })
}

fn video_for_id<'a>(videos: Option<&'a Value>, id: &str) -> Option<&'a Value> {
    let videos = videos?;
    videos.get(id).or_else(|| {
        videos.as_array()?.iter().find(|video| {
            ["id", "media_id", "video_id"]
                .iter()
                .find_map(|key| video.get(*key).map(value_as_id))
                .as_deref()
                == Some(id)
        })
    })
}

fn api_error(raw: &Value) -> Option<String> {
    ["message", "msg"]
        .iter()
        .find_map(|key| {
            raw.get(*key)
                .and_then(Value::as_str)
                .map(|value| sanitize_source_text(value, 1024, false))
                .filter(|value| !value.is_empty())
        })
        .or_else(|| {
            ["/data/message", "/data/msg"].iter().find_map(|path| {
                raw.pointer(path)
                    .and_then(Value::as_str)
                    .map(|value| sanitize_source_text(value, 1024, false))
                    .filter(|value| !value.is_empty())
            })
        })
}

fn value_as_id(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn image_url(img: &Value, id: &str) -> Option<String> {
    if let Some(urls) = img.get("urls") {
        for size in ["origin", "540", "360"] {
            if let Some(url) = urls
                .get(size)
                .and_then(|v| v.get("urls"))
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(url.to_owned());
            }
        }
    }
    for key in ["url", "urlsrc", "url_origin", "urlwm"] {
        if let Some(url) = img
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(url.to_owned());
        }
    }
    Some(format!("https://file.ippzone.com/img/view/id/{id}"))
}

fn cover_url(id: &str) -> Option<String> {
    Some(format!("https://file.ippzone.com/img/frame/id/{id}"))
}

/// Match Iris' remote URL path policy before a URL is embedded in a SourcePage.
/// Reject dot segments and percent-encoded traversal, separators or controls.
fn has_unsafe_remote_path(path: &str) -> bool {
    if path.split('/').any(|segment| matches!(segment, "." | "..")) {
        return true;
    }
    let bytes = path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return true;
        }
        let Some(high) = (bytes[index + 1] as char).to_digit(16) else {
            return true;
        };
        let Some(low) = (bytes[index + 2] as char).to_digit(16) else {
            return true;
        };
        let decoded = ((high << 4) | low) as u8;
        if matches!(decoded, b'.' | b'/' | b'\\' | 0x00..=0x1f | 0x7f) {
            return true;
        }
        index += 3;
    }
    false
}

fn normalize_share_media_url(raw: &str) -> Result<String, String> {
    let mut parsed = Url::parse(raw).map_err(|_| "媒体地址格式无效".to_owned())?;
    if parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("拒绝不安全的媒体地址".to_owned());
    }
    // Store Url's canonical representation: spaces are percent-encoded and
    // fragments are omitted before Iris validates and fetches the resource.
    if has_unsafe_remote_path(parsed.path()) {
        return Err("媒体地址路径不符合 Iris 安全规则".to_owned());
    }
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

/// Parse the recommendation endpoint's data.list into playable posts.
/// Feed items may contain text-only cards, images, videos, or mixed albums.
pub fn parse_recommend_response(raw: &Value) -> Result<Vec<ParsedPost>, String> {
    let list = raw
        .pointer("/data/list")
        .and_then(Value::as_array)
        .or_else(|| raw.pointer("/list").and_then(Value::as_array))
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "推荐接口没有返回内容列表".to_owned()))?;
    parse_post_items(list)
}

/// Personal activity endpoints wrap posts differently (for example, a liked
/// item or marked comment can contain its parent post under a nested post key).
/// Walk known container keys and collect objects that look like actual Pipi posts.
pub fn parse_activity_response(raw: &Value) -> Result<Vec<ParsedPost>, String> {
    if raw
        .pointer("/data/list")
        .and_then(Value::as_array)
        .or_else(|| raw.get("list").and_then(Value::as_array))
        .is_some_and(Vec::is_empty)
    {
        if let Some(message) = api_error(raw) {
            return Err(message);
        }
        return Ok(Vec::new());
    }
    let mut candidates = Vec::new();
    collect_activity_posts(raw, 0, &mut candidates);
    let posts = parse_post_items(&candidates.iter().map(|v| (*v).clone()).collect::<Vec<_>>())?;
    if posts.is_empty() {
        return Err(
            api_error(raw).unwrap_or_else(|| "个人列表没有返回可播放的视频或图片".to_owned())
        );
    }
    Ok(posts)
}

fn collect_activity_posts<'a>(value: &'a Value, depth: usize, out: &mut Vec<&'a Value>) {
    if depth > 8 || out.len() >= 2_000 {
        return;
    }
    if let Some(items) = value.as_array() {
        for item in items {
            collect_activity_posts(item, depth + 1, out);
            if out.len() >= 2_000 {
                break;
            }
        }
        return;
    }
    let Some(object) = value.as_object() else {
        return;
    };

    // The current Android API represents "videos" as an object keyed by media ID,
    // not necessarily as an array. Accept both shapes or video-only favorites are
    // silently discarded before the normal media parser sees them.
    let has_image_fields = ["imgs", "images", "image_list"].iter().any(|key| {
        object
            .get(*key)
            .is_some_and(|value| value.is_array() || value.is_object())
    });
    let has_media_fields = has_image_fields
        || object
            .get("videos")
            .is_some_and(|videos| videos.is_array() || videos.is_object());
    let has_identity = ["id", "_id", "pid", "post_id"]
        .iter()
        .any(|key| object.contains_key(*key));
    if has_media_fields && has_identity {
        out.push(value);
        return;
    }

    // Mark-eye records wrap a ComposeComment object and can carry the parent
    // post under different keys between app versions. Walk nested objects and
    // arrays rather than assuming one particular field name.
    for child in object.values() {
        if child.is_object() || child.is_array() {
            collect_activity_posts(child, depth + 1, out);
            if out.len() >= 2_000 {
                break;
            }
        }
    }
}

/// Parse the first page of /misc/tab_playlist_v2. The Android model reads
/// the recommended cards from data.rec_play_list.list, with an offset cursor.
pub fn parse_playlist_catalog_response(raw: &Value) -> Result<ParsedPlaylistCatalogPage, String> {
    let data = raw
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let recommendation = data
        .get("rec_play_list")
        .filter(|value| value.is_object())
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "播单首页缺少 rec_play_list".to_owned()))?;
    let list = recommendation
        .get("list")
        .or_else(|| recommendation.get("lists"))
        .and_then(Value::as_array)
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "播单首页没有返回列表".to_owned()))?;

    let mut folders = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in list {
        let folder = item.get("folder").filter(|value| value.is_object()).unwrap_or(item);
        let id = ["id", "fid"]
            .iter()
            .find_map(|key| folder.get(*key).map(value_as_id))
            .unwrap_or_default();
        let mid = folder.get("mid").map(value_as_id).unwrap_or_default();
        if id.is_empty()
            || mid.is_empty()
            || !id.bytes().all(|byte| byte.is_ascii_digit())
            || !mid.bytes().all(|byte| byte.is_ascii_digit())
            || !seen.insert(format!("{id}:{mid}"))
        {
            continue;
        }
        let name = ["name", "title"]
            .iter()
            .find_map(|key| folder.get(*key).and_then(Value::as_str))
            .map(|value| sanitize_source_text(value, 512, true))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("播单 {id}"));
        let item_count = ["item_count", "count", "total_count"]
            .iter()
            .find_map(|key| folder.get(*key).and_then(Value::as_u64))
            .or_else(|| item.get("item_count").and_then(Value::as_u64))
            .unwrap_or(0);
        let description = item
            .get("desc")
            .or_else(|| folder.get("desc"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 900, false))
            .unwrap_or_default();
        // FolderBean serializes its cover as "img_url" (ServerImageBean),
        // and the optional preview gallery as "imgs".
        let cover = folder
            .get("cover")
            .or_else(|| folder.get("img_url"))
            .and_then(|cover| {
                if let Some(url) = cover.as_str() {
                    normalize_feed_media_url(url).ok()
                } else {
                    let image_id = cover
                        .get("id")
                        .map(value_as_id)
                        .filter(|id| !id.is_empty())
                        .unwrap_or_else(|| id.clone());
                    image_url(cover, &image_id)
                        .and_then(|url| normalize_feed_media_url(&url).ok())
                }
            })
            .or_else(|| {
                folder
                    .get("imgs")
                    .and_then(Value::as_array)
                    .and_then(|images| images.first())
                    .and_then(|image| {
                        let image_id = image
                            .get("id")
                            .or_else(|| image.get("media_id"))
                            .map(value_as_id)
                            .unwrap_or_default();
                        image_url(image, &image_id)
                    })
                    .and_then(|url| normalize_feed_media_url(&url).ok())
            });
        folders.push(ParsedPlaylistFolder {
            id,
            mid,
            name,
            item_count,
            description,
            cover,
        });
    }

    let has_more = recommendation
        .get("more")
        .is_some_and(json_truthy);
    let next_offset = recommendation
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(ParsedPlaylistCatalogPage {
        folders,
        next_offset,
        has_more,
    })
}

/// Parse /misc/playlist_folder_landing_page. CloudVideoListBean stores each
/// cloud-video item separately; its origin_post is the original PostDataBean.
/// Retain the original post ID so comment/favorite/share actions stay attached
/// to the source post, not to a playlist-local media record.
pub fn parse_playlist_folder_response(raw: &Value) -> Result<ParsedPlaylistFolderPage, String> {
    let data = raw
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let list = data
        .get("lists")
        .or_else(|| data.get("list"))
        .and_then(Value::as_array)
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "播单详情没有返回 CloudVideoListBean.lists".to_owned()))?;

    let mut posts = Vec::new();
    for cloud_video in list {
        let mut post = if let Some(origin) = cloud_video
            .get("origin_post")
            .filter(|value| value.is_object())
        {
            origin.clone()
        } else {
            cloud_video.clone()
        };
        let Some(object) = post.as_object_mut() else {
            continue;
        };
        // CloudVideoBean.id identifies the item inside the folder. Its obj_id
        // is the originating post ID used by comments, favorites and share actions.
        if let Some(origin_id) = cloud_video
            .get("obj_id")
            .filter(|value| !value.is_null() && !value.as_str().is_some_and(str::is_empty))
        {
            object.insert("id".to_owned(), origin_id.clone());
        } else if !object.contains_key("id") {
            if let Some(id) = cloud_video.get("id") {
                object.insert("id".to_owned(), id.clone());
            }
        }
        if !object.contains_key("imgs") {
            if let Some(images) = cloud_video.get("imgs") {
                object.insert("imgs".to_owned(), images.clone());
            }
        }
        if !object.contains_key("videos") {
            if let Some(videos) = cloud_video.get("videos").or_else(|| cloud_video.get("video_jsons")) {
                object.insert("videos".to_owned(), videos.clone());
            }
        }
        if !object.contains_key("member") {
            if let Some(member) = cloud_video.get("origin_member") {
                object.insert("member".to_owned(), member.clone());
            }
        }
        posts.push(post);
    }

    let posts = if posts.is_empty() {
        Vec::new()
    } else {
        parse_post_items(&posts)?
    };
    if !list.is_empty() && posts.is_empty() {
        return Err(api_error(raw).unwrap_or_else(|| "播单详情没有可播放的原帖媒体".to_owned()));
    }
    let next_cursor = data
        .get("next_cb")
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned);
    let has_more = data.get("more").is_some_and(json_truthy);
    Ok(ParsedPlaylistFolderPage {
        posts,
        next_cursor,
        has_more,
    })
}

/// Parse the independent live API response. LiveSquareItem uses id/mid,
/// cover_url/cover_urls, member and play_channels; next_cb is an opaque cursor.
pub fn parse_live_square_response(raw: &Value) -> Result<ParsedLiveSquarePage, String> {
    let data = raw
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let list = data
        .get("list")
        .or_else(|| data.get("rooms"))
        .or_else(|| data.get("items"))
        .and_then(Value::as_array)
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "直播广场没有返回房间列表".to_owned()))?;

    let mut rooms = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in list {
        if !item.is_object() {
            continue;
        }
        let id = item.get("id").map(value_as_id).unwrap_or_default();
        let mid = item.get("mid").map(value_as_id).unwrap_or_default();
        if id.is_empty()
            || mid.is_empty()
            || !id.bytes().all(|byte| byte.is_ascii_digit())
            || !mid.bytes().all(|byte| byte.is_ascii_digit())
            || mid.parse::<u64>().unwrap_or(0) == 0
            || !seen.insert(format!("{id}:{mid}"))
        {
            continue;
        }
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 512, true))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("直播间 {id}"));
        let author = item
            .pointer("/member/name")
            .or_else(|| item.pointer("/member/nickname"))
            .or_else(|| item.pointer("/member/nickName"))
            .or_else(|| item.pointer("/member/mname"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 256, true))
            .filter(|value| !value.is_empty());
        let cover = item
            .get("cover_url")
            .and_then(Value::as_str)
            .and_then(|url| normalize_feed_media_url(url).ok())
            .or_else(|| live_cover_from_cover_urls(item.get("cover_urls")))
            .or_else(|| {
                item.get("cover")
                    .and_then(Value::as_u64)
                    .filter(|id| *id > 0)
                    .and_then(|id| cover_url(&id.to_string()))
            });
        let initial_stream_url = item
            .get("play_channels")
            .and_then(Value::as_array)
            .and_then(|channels| channels.first())
            .and_then(live_channel_url);
        let heat = item.get("heat").and_then(Value::as_u64).unwrap_or(0);
        rooms.push(ParsedLiveRoom {
            id,
            mid,
            title,
            author,
            cover,
            heat,
            initial_stream_url,
        });
    }

    let next_cursor = data
        .get("next_cb")
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty())
        .map(str::to_owned);
    let cursor_more = next_cursor
        .as_deref()
        .and_then(|cursor| iris_plugin_sdk::serde_json::from_str::<Value>(cursor).ok())
        .and_then(|cursor| cursor.get("more").cloned())
        .is_some_and(|value| json_truthy(&value));
    let has_more = data
        .get("more")
        .map(json_truthy)
        .unwrap_or(cursor_more && next_cursor.is_some());
    Ok(ParsedLiveSquarePage {
        rooms,
        next_cursor,
        has_more,
    })
}

/// The native AuthPlayUriItem.refreshAuthUri() requests get_stream_urls and
/// takes the first play_channels element using z.b(): rtmp, then flv, then hls.
pub fn parse_live_stream_response(raw: &Value) -> Result<String, String> {
    let data = raw
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let channels = data
        .get("play_channels")
        .or_else(|| data.pointer("/data/play_channels"))
        .and_then(Value::as_array)
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "直播授权响应缺少 play_channels".to_owned()))?;
    let channel = channels
        .first()
        .ok_or_else(|| "直播授权响应没有可用播放线路".to_owned())?;
    live_channel_url(channel).ok_or_else(|| "直播授权响应没有可用的 RTMP、FLV 或 HLS 地址".to_owned())
}

fn live_channel_url(channel: &Value) -> Option<String> {
    for key in ["rtmp_url", "flv_url", "hls_url"] {
        if let Some(url) = channel
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            if let Ok(url) = normalize_feed_media_url(url) {
                return Some(url);
            }
        }
    }
    None
}

fn live_cover_from_cover_urls(value: Option<&Value>) -> Option<String> {
    fn visit(value: &Value, depth: usize) -> Option<String> {
        if depth > 4 {
            return None;
        }
        match value {
            Value::String(url) => normalize_feed_media_url(url).ok(),
            Value::Array(items) => items.iter().find_map(|item| visit(item, depth + 1)),
            Value::Object(object) => {
                for key in ["origin", "large", "big", "540", "360", "middle", "small", "url", "urls"] {
                    if let Some(child) = object.get(key) {
                        if let Some(url) = visit(child, depth + 1) {
                            return Some(url);
                        }
                    }
                }
                object.values().find_map(|child| visit(child, depth + 1))
            }
            _ => None,
        }
    }
    value.and_then(|value| visit(value, 0))
}

fn json_truthy(value: &Value) -> bool {
    value.as_bool() == Some(true)
        || value.as_i64().is_some_and(|number| number != 0)
        || value.as_str().is_some_and(|text| text == "1" || text.eq_ignore_ascii_case("true"))
}

/// Parse /favorites/post/list exactly as the Android CollectionModel does:
/// its PostListJson.list is already a flat array of PostDataBean records, each
/// identified by c_type and carrying imgs + videos fields.
pub fn parse_favorites_response(raw: &Value) -> Result<Vec<ParsedPost>, String> {
    let list = raw
        .pointer("/data/list")
        .and_then(Value::as_array)
        .or_else(|| raw.get("list").and_then(Value::as_array))
        .ok_or_else(|| {
            api_error(raw).unwrap_or_else(|| "收藏接口没有返回 PostListJson.list".to_owned())
        })?;
    if list.is_empty() {
        if let Some(message) = api_error(raw) {
            return Err(message);
        }
        return Ok(Vec::new());
    }

    // Native PostListJsonUtil skips list objects that do not carry c_type before
    // converting each remaining object to PostDataBean. Avoid recursive discovery
    // here: a favorite list is not a marked-comment wrapper.
    let posts: Vec<Value> = list
        .iter()
        .filter(|item| item.get("c_type").is_some())
        .cloned()
        .collect();
    if posts.is_empty() {
        return Err("收藏接口返回了列表，但条目缺少原版 PostDataBean.c_type 字段".to_owned());
    }
    parse_post_items(&posts)
        .map_err(|message| api_error(raw).unwrap_or_else(|| format!("收藏列表解析失败：{message}")))
}

/// Parse the first-level comment list returned by /review/reviewsV2.
/// The Android 2.99.425 client models this response as {list, more, next_cb}.
pub fn parse_review_response(raw: &Value) -> Result<ParsedCommentPage, String> {
    parse_comment_page(raw, "next_cb")
}

/// Parse the nested comment-detail page returned by /review/sub_reviews
/// or /review/sub_reviews_v3. CommentDetailJson advances using its offset field.
pub fn parse_comment_detail_response(raw: &Value) -> Result<ParsedCommentPage, String> {
    parse_comment_page(raw, "offset")
}

/// Parse replies returned by /review/flat_sub_reviews.
/// The Android client deserializes this endpoint as PostReviewListJson, whose
/// pagination cursor is next_cb (not the offset used by CommentDetailJson).
pub fn parse_flat_sub_reviews_response(raw: &Value) -> Result<ParsedCommentPage, String> {
    parse_comment_page(raw, "next_cb")
}

fn push_video_payload(media: &mut Vec<MediaItem>, media_id: &str, video: &Value) {
    if media_id.is_empty()
        || !media_id.bytes().all(|byte| byte.is_ascii_digit())
        || media.iter().any(|item| item.id == media_id)
    {
        return;
    }

    let url = ["urlsrc", "url", "urlext", "h5url", "urlwm"]
        .iter()
        .find_map(|key| video.get(*key).and_then(Value::as_str))
        .filter(|value| !value.is_empty())
        .or_else(|| {
            video
                .pointer("/qualities/0/urls/0/url")
                .and_then(Value::as_str)
        })
        .and_then(|value| normalize_feed_media_url(value).ok());
    let Some(url) = url else { return };
    let cover = video
        .get("cover_urls")
        .and_then(Value::as_array)
        .and_then(|values| values.first())
        .and_then(Value::as_str)
        .and_then(|value| normalize_feed_media_url(value).ok())
        .or_else(|| cover_url(media_id));
    media.push(MediaItem {
        kind: MediaKind::Video,
        id: media_id.to_owned(),
        url,
        cover,
    });
}

fn append_video_payloads(videos: Option<&Value>, media: &mut Vec<MediaItem>) {
    let Some(videos) = videos else { return };
    if let Some(video_map) = videos.as_object() {
        for (media_id, video) in video_map {
            push_video_payload(media, media_id, video);
        }
    } else if let Some(video_list) = videos.as_array() {
        for video in video_list {
            let media_id = ["id", "media_id", "video_id"]
                .iter()
                .find_map(|key| video.get(*key).map(value_as_id))
                .unwrap_or_default();
            push_video_payload(media, &media_id, video);
        }
    }
}

fn append_comment_media_bucket(
    images: Option<&Value>,
    videos: Option<&Value>,
    comment_id: &str,
    media: &mut Vec<MediaItem>,
) {
    if let Some(images) = images.and_then(Value::as_array) {
        for (index, image) in images.iter().enumerate() {
            let media_id = image
                .get("id")
                .or_else(|| image.get("media_id"))
                .or_else(|| image.get("image_id"))
                .map(value_as_id)
                .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
                .unwrap_or_else(|| format!("{comment_id}{index:03}"));
            if media.iter().any(|item| item.id == media_id) {
                continue;
            }

            let is_video = image.get("video").is_some_and(|value| {
                value.as_bool() == Some(true)
                    || value.as_i64() == Some(1)
                    || value.as_str() == Some("1")
                    || value.is_object()
            }) || image
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|value| value.eq_ignore_ascii_case("video"));

            if is_video {
                if let Some(video) = video_for_id(videos, &media_id) {
                    push_video_payload(media, &media_id, video);
                }
            } else if let Some(url) =
                image_url(image, &media_id).and_then(|value| normalize_feed_media_url(&value).ok())
            {
                media.push(MediaItem {
                    kind: MediaKind::Image,
                    id: media_id,
                    url,
                    cover: None,
                });
            }
        }
    }

    // The video maps also contain standalone video records that do not have
    // a matching placeholder in the image array; retain those after the images.
    append_video_payloads(videos, media);
}

fn parse_comment_page(raw: &Value, cursor_field: &str) -> Result<ParsedCommentPage, String> {
    let list = raw
        .pointer("/data/list")
        .and_then(Value::as_array)
        .or_else(|| raw.get("list").and_then(Value::as_array))
        .ok_or_else(|| api_error(raw).unwrap_or_else(|| "评论接口没有返回 list 数组".to_owned()))?;

    if list.is_empty() {
        if let Some(message) = api_error(raw) {
            return Err(message);
        }
    }

    let mut comments = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in list {
        let id = item
            .get("id")
            .or_else(|| item.get("_id"))
            .or_else(|| item.get("rid"))
            .map(value_as_id)
            .unwrap_or_default();
        if id.is_empty()
            || !id.bytes().all(|byte| byte.is_ascii_digit())
            || !seen.insert(id.clone())
        {
            continue;
        }

        let text = item
            .get("review")
            .or_else(|| item.get("content"))
            .or_else(|| item.get("text"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 8192, false))
            .unwrap_or_default();
        let author = item
            .get("mname")
            .or_else(|| item.pointer("/member/name"))
            .or_else(|| item.pointer("/member/nickname"))
            .or_else(|| item.pointer("/user/name"))
            .or_else(|| item.pointer("/user/nickname"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 512, true))
            .filter(|value| !value.is_empty());

        let mut media = Vec::new();
        // CommentBean distinguishes media attached to this comment from media
        // attached to a quoted/source comment. Keep both buckets: videos are
        // keyed separately in the API and must not mask one another.
        append_comment_media_bucket(item.get("imgs"), item.get("videos"), &id, &mut media);
        append_comment_media_bucket(item.get("simgs"), item.get("svideos"), &id, &mut media);

        let parent_id = item
            .get("prid")
            .or_else(|| item.get("psid"))
            .or_else(|| item.get("parent_id"))
            .map(value_as_id)
            .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()));
        let reply_count = item
            .get("subreviewcnt")
            .or_else(|| item.get("reply_count"))
            .or_else(|| item.get("reply_num"))
            .and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_str().and_then(|raw| raw.parse::<u64>().ok()))
            })
            .unwrap_or_else(|| {
                item.get("reply_reviews")
                    .or_else(|| item.get("subreview"))
                    .and_then(Value::as_array)
                    .map(|items| items.len() as u64)
                    .unwrap_or(0)
            }) as usize;

        comments.push(ParsedComment {
            id,
            author,
            text,
            parent_id,
            reply_count,
            media,
        });
    }

    let root = raw
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(raw);
    let has_more = root.get("more").is_some_and(|value| {
        value.as_bool() == Some(true)
            || value.as_i64().is_some_and(|number| number > 0)
            || value
                .as_str()
                .is_some_and(|text| text == "1" || text.eq_ignore_ascii_case("true"))
    });
    let next_cursor = root
        .get(cursor_field)
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| value.as_i64().map(|number| number.to_string()))
                .or_else(|| value.as_u64().map(|number| number.to_string()))
        })
        .filter(|value| !value.is_empty() && value != "0");

    Ok(ParsedCommentPage {
        comments,
        next_cursor,
        has_more,
    })
}

fn parse_post_items(list: &[Value]) -> Result<Vec<ParsedPost>, String> {
    let mut posts = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for item in list {
        let id = item
            .get("id")
            .or_else(|| item.get("_id"))
            .or_else(|| item.get("pid"))
            .or_else(|| item.get("post_id"))
            .map(value_as_id)
            .unwrap_or_default();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) || !seen.insert(id.clone()) {
            continue;
        }

        let text = item
            .get("content")
            .or_else(|| item.get("text"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 8192, false))
            .unwrap_or_default();
        let author = item
            .pointer("/member/name")
            .or_else(|| item.pointer("/member/nickname"))
            .or_else(|| item.pointer("/user/name"))
            .or_else(|| item.pointer("/user/nickname"))
            .and_then(Value::as_str)
            .map(|value| sanitize_source_text(value, 512, true))
            .filter(|value| !value.is_empty());
        let images = item
            .get("imgs")
            .or_else(|| item.get("images"))
            .or_else(|| item.get("image_list"));
        let videos = item.get("videos");
        let mut media = Vec::new();
        let mut image_items: Vec<(Option<&str>, &Value)> = Vec::new();
        match images {
            Some(Value::Array(items)) => {
                image_items.extend(items.iter().map(|image| (None, image)));
            }
            Some(Value::Object(items)) => {
                if [
                    "id", "media_id", "image_id", "url", "urlsrc", "urls", "video", "type",
                ]
                .iter()
                .any(|key| items.contains_key(*key))
                {
                    image_items.push((None, images.unwrap()));
                } else {
                    image_items.extend(items.iter().map(|(id, image)| (Some(id.as_str()), image)));
                }
            }
            _ => {}
        }

        for (id_hint, img) in image_items {
            let media_id = img
                .get("id")
                .or_else(|| img.get("media_id"))
                .or_else(|| img.get("image_id"))
                .map(value_as_id)
                .or_else(|| id_hint.map(str::to_owned))
                .unwrap_or_default();
            if media_id.is_empty() || !media_id.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            // ServerImageBean.video is an integer status. Treat every positive
            // status as video, not only the value 1, matching native isVideo()
            // behavior across the app's image/video card variants.
            let is_video = img.get("video").is_some_and(|v| {
                v.as_bool() == Some(true)
                    || v.as_i64().is_some_and(|value| value > 0)
                    || v.as_u64().is_some_and(|value| value > 0)
                    || v.as_str()
                        .is_some_and(|value| value.parse::<i64>().is_ok_and(|n| n > 0))
                    || v.is_object()
            }) || img
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|v| v.eq_ignore_ascii_case("video"));

            if is_video {
                let Some(video) = video_for_id(videos, &media_id) else {
                    continue;
                };
                let url = ["urlsrc", "url", "urlext", "h5url", "urlwm"]
                    .iter()
                    .find_map(|key| video.get(*key).and_then(Value::as_str))
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        video
                            .pointer("/qualities/0/urls/0/url")
                            .and_then(Value::as_str)
                    });
                let Some(url) = url.and_then(|raw| normalize_feed_media_url(raw).ok()) else {
                    continue;
                };
                let cover = video
                    .get("cover_urls")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .and_then(|raw| normalize_feed_media_url(raw).ok())
                    .or_else(|| cover_url(&media_id));
                media.push(MediaItem {
                    kind: MediaKind::Video,
                    id: media_id,
                    url,
                    cover,
                });
            } else if let Some(raw_url) = image_url(img, &media_id) {
                if let Ok(url) = normalize_feed_media_url(&raw_url) {
                    media.push(MediaItem {
                        kind: MediaKind::Image,
                        id: media_id,
                        url,
                        cover: None,
                    });
                }
            }
        }

        // Favorites may mix images with videos, or encode videos as a map
        // or array. Append every video not already represented by a placeholder.
        append_video_payloads(videos, &mut media);

        if !media.is_empty() {
            let title = if text.is_empty() {
                format!("皮皮搞笑 · {id}")
            } else {
                text.chars().take(100).collect()
            };
            posts.push(ParsedPost {
                id,
                title,
                author,
                text,
                media,
            });
        }
    }
    if posts.is_empty() {
        return Err("列表中暂时没有可播放的视频或图片".to_owned());
    }
    Ok(posts)
}

pub fn normalize_feed_media_url(raw: &str) -> Result<String, String> {
    let mut parsed = Url::parse(raw).map_err(|_| "媒体地址格式无效".to_owned())?;
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let trusted = host == "ippzone.com"
        || host.ends_with(".ippzone.com")
        || host == "pipigx.com"
        || host.ends_with(".pipigx.com")
        || host == "szsttkj.com"
        || host.ends_with(".szsttkj.com");
    if !matches!(parsed.scheme(), "http" | "https")
        || !trusted
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("拒绝不可信的媒体地址".to_owned());
    }
    if has_unsafe_remote_path(parsed.path()) {
        return Err("媒体地址路径不符合 Iris 安全规则".to_owned());
    }
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::{MediaKind, extract_post_identity, parse_share_response};
    use iris_plugin_sdk::serde_json::json;

    #[test]
    fn remote_media_urls_reject_iris_forbidden_path_encodings() {
        for path in [
            "/a/../b.mp4",
            "/a/%2e%2e/b.mp4",
            "/a%2fb.mp4",
            "/a%5cb.mp4",
            "/a%00b.mp4",
            "/a/%zz/b.mp4",
        ] {
            assert!(super::has_unsafe_remote_path(path), "{path}");
        }
        assert!(!super::has_unsafe_remote_path("/video/a%20b.mp4"));
    }

    #[test]
    fn source_text_sanitization_matches_iris_validation_and_utf8_budget() {
        let raw = "标题\u{202e}\u{0001}\n内容\r\t后续";
        assert_eq!(
            super::sanitize_source_text(raw, 64, false),
            "标题\n内容\t后续"
        );
        assert_eq!(super::sanitize_source_text(raw, 64, true), "标题内容后续");
        assert_eq!(
            super::sanitize_source_text("中".repeat(20).as_str(), 10, true),
            "中中中"
        );
    }

    #[test]
    fn media_urls_are_canonicalized_before_returning_them_to_iris() {
        let normalized =
            super::normalize_feed_media_url("http://video03.szsttkj.com/video/a b.mp4#frame")
                .unwrap();
        assert_eq!(normalized, "http://video03.szsttkj.com/video/a%20b.mp4");
        assert!(super::normalize_feed_media_url("https://attacker.example/a.mp4").is_err());
    }

    #[test]
    fn parses_recommend_feed_posts_with_video_and_images() {
        let data = json!({
            "ret": 1,
            "data": { "list": [
                {
                    "id": "905987639842",
                    "content": "一张图片",
                    "member": { "name": "皮友A" },
                    "imgs": [{
                        "id": "2540171207",
                        "video": 0,
                        "urls": {
                            "origin": { "urls": ["http://file.ippzone.com/img/view/id/2540171207/sz/src"] }
                        }
                    }],
                    "c_type": 1
                },
                {
                    "id": "906054757772",
                    "content": "一个视频",
                    "member": { "name": "皮友B" },
                    "imgs": [{ "id": "2540185755", "video": 1 }],
                    "videos": {
                        "2540185755": {
                            "url": "http://video03.szsttkj.com/video/test",
                            "urlsrc": "http://video03.szsttkj.com/video/test",
                            "cover_urls": ["http://file.ippzone.com/img/frame/id/2540185755"]
                        }
                    },
                    "c_type": 1
                },
                { "id": 123, "content": "纯文字帖子", "imgs": [], "c_type": 1 }
            ]}
        });
        let posts = super::parse_recommend_response(&data).unwrap();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].media[0].kind, MediaKind::Image);
        assert_eq!(posts[1].media[0].kind, MediaKind::Video);
        assert_eq!(
            posts[1].media[0].url,
            "http://video03.szsttkj.com/video/test"
        );
        assert_eq!(posts[1].author.as_deref(), Some("皮友B"));
    }

    #[test]
    fn parses_personal_activity_posts_inside_nested_comment_records() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "compose_comment": {
                        "comment_id": 9001,
                        "origin_post": {
                            "id": "905987639842",
                            "content": "插眼关联的视频",
                            "imgs": [{ "id": "2540185755", "video": 1 }],
                            "videos": {
                                "2540185755": {
                                    "urlsrc": "https://video03.szsttkj.com/video/mark-eye-test.mp4"
                                }
                            }
                        }
                    }
                }]
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].id, "905987639842");
        assert_eq!(posts[0].media[0].kind, MediaKind::Video);
    }

    #[test]
    fn parses_official_liked_comment_list_parent_posts() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "review": {
                        "id": 9001,
                        "content": "这是我点赞过的评论"
                    },
                    "like_ct": 1780000000,
                    "post": {
                        "id": "905987639842",
                        "content": "评论关联的视频帖子",
                        "imgs": [{ "id": "2540185755", "video": 1 }],
                        "videos": {
                            "2540185755": {
                                "urlsrc": "https://video03.szsttkj.com/video/liked-review-test.mp4"
                            }
                        }
                    }
                }],
                "more": 1,
                "next_cb": "next-liked-comment-page"
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].id, "905987639842");
        assert_eq!(posts[0].media[0].kind, MediaKind::Video);
    }

    #[test]
    fn parses_video_only_activity_posts_when_videos_is_an_object() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": "905987639843",
                    "content": "只有 videos 对象的视频收藏",
                    "videos": {
                        "2540185756": {
                            "urlsrc": "https://video03.szsttkj.com/video/video-only-favorite.mp4"
                        }
                    }
                }],
                "more": 0
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].id, "905987639843");
        assert_eq!(posts[0].media.len(), 1);
        assert_eq!(posts[0].media[0].kind, MediaKind::Video);
    }

    #[test]
    fn empty_personal_activity_list_is_a_valid_empty_result() {
        let data = json!({ "ret": 1, "data": { "list": [], "more": 0 } });
        assert!(super::parse_activity_response(&data).unwrap().is_empty());
    }

    #[test]
    fn empty_personal_activity_list_surfaces_server_error_instead_of_hiding_it() {
        let data = json!({
            "ret": 0,
            "data": { "list": [], "more": 0 },
            "msg": "请先登录后查看收藏内容"
        });
        assert_eq!(
            super::parse_activity_response(&data).unwrap_err(),
            "请先登录后查看收藏内容"
        );
    }

    #[test]
    fn parses_native_post_data_bean_favorites_from_flat_post_list() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [
                    {
                        "c_type": 1,
                        "id": 905987639842u64,
                        "content": "原版 PostDataBean 图文收藏",
                        "member": { "name": "皮友甲" },
                        "imgs": [{
                            "id": 2540171207u64,
                            "video": 0,
                            "urls": {
                                "origin": {
                                    "urls": ["https://file.ippzone.com/img/view/id/2540171207/original"]
                                }
                            }
                        }],
                        "videos": {}
                    },
                    {
                        "c_type": 1,
                        "id": 905987639843u64,
                        "content": "原版 PostDataBean 视频收藏",
                        "member": { "name": "皮友乙" },
                        "imgs": [{ "id": 2540185755u64, "video": 2 }],
                        "videos": {
                            "2540185755": {
                                "url": "https://video03.szsttkj.com/video/favorite-native.mp4",
                                "urlsrc": "https://video03.szsttkj.com/video/favorite-native.mp4"
                            }
                        }
                    }
                ],
                "more": 0,
                "next_cb": ""
            }
        });
        let posts = super::parse_favorites_response(&data).unwrap();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].id, "905987639842");
        assert_eq!(posts[0].media[0].kind, MediaKind::Image);
        assert!(posts[0].media[0].url.contains("/img/view/id/2540171207/"));
        assert_eq!(posts[1].id, "905987639843");
        assert_eq!(posts[1].media[0].kind, MediaKind::Video);
        assert!(posts[1].media[0].url.ends_with("favorite-native.mp4"));
    }

    #[test]
    fn rejects_non_post_wrappers_in_native_favorites_list() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": 123,
                    "imgs": [{ "id": 456, "url": "https://file.ippzone.com/images/a.jpg" }]
                }],
                "more": 0
            }
        });
        let error = super::parse_favorites_response(&data).unwrap_err();
        assert!(error.contains("c_type"));
    }

    #[test]
    fn parses_current_favorites_post_list_response() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": "905987639842",
                    "content": "收藏的视频",
                    "imgs": [{ "id": "2540185755", "video": 1 }],
                    "videos": {
                        "2540185755": {
                            "urlsrc": "https://video03.szsttkj.com/video/favorite-test.mp4"
                        }
                    }
                }],
                "more": 0,
                "next_cb": ""
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].id, "905987639842");
        assert_eq!(posts[0].media[0].kind, MediaKind::Video);
    }

    #[test]
    fn parses_favorites_with_mixed_images_and_video_map() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": "905987639843",
                    "content": "收藏的混合图文视频",
                    "imgs": [
                        { "id": "2540185757", "url": "https://file.ippzone.com/images/favorite.jpg" }
                    ],
                    "videos": {
                        "2540185758": {
                            "urlsrc": "https://video03.szsttkj.com/video/favorite-mixed.mp4"
                        }
                    }
                }],
                "more": 0,
                "next_cb": ""
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].media.len(), 2);
        assert_eq!(posts[0].media[0].kind, MediaKind::Image);
        assert_eq!(posts[0].media[0].id, "2540185757");
        assert_eq!(posts[0].media[1].kind, MediaKind::Video);
        assert_eq!(posts[0].media[1].id, "2540185758");
    }

    #[test]
    fn parses_favorites_with_video_array_and_image_object() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": "905987639844",
                    "content": "收藏的数组视频和对象图片",
                    "imgs": {
                        "2540185759": {
                            "url": "https://file.ippzone.com/images/favorite-object.jpg"
                        }
                    },
                    "videos": [{
                        "video_id": "2540185760",
                        "urlsrc": "https://video03.szsttkj.com/video/favorite-array.mp4"
                    }]
                }],
                "more": 0,
                "next_cb": ""
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].media.len(), 2);
        assert_eq!(posts[0].media[0].kind, MediaKind::Image);
        assert_eq!(posts[0].media[0].id, "2540185759");
        assert_eq!(posts[0].media[1].kind, MediaKind::Video);
        assert_eq!(posts[0].media[1].id, "2540185760");
    }

    #[test]
    fn parses_video_only_favorites_when_videos_is_an_array() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": "905987639845",
                    "content": "只有数组视频的收藏",
                    "videos": [{
                        "media_id": "2540185761",
                        "url": "https://video03.szsttkj.com/video/favorite-array-only.mp4"
                    }]
                }],
                "more": 0
            }
        });
        let posts = super::parse_activity_response(&data).unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].media.len(), 1);
        assert_eq!(posts[0].media[0].kind, MediaKind::Video);
        assert_eq!(posts[0].media[0].id, "2540185761");
    }

    #[test]
    fn rejects_untrusted_recommendation_media_hosts() {
        let data = json!({
            "data": { "list": [{
                "id": 123,
                "imgs": [{ "id": 456, "url": "https://attacker.example/video.mp4" }]
            }]}
        });
        assert!(super::parse_recommend_response(&data).is_err());
    }

    #[test]
    fn parses_the_real_pipi_spacey_share_link_even_with_clipboard_wrappers() {
        let url = "https://h5.ippzone.com/spacey/post/905870230587?zy_to=copy_link&share_count=1&m=7b4b8f51f7611342c100eebab2e45211&app=&type=post&did=bc0131d83ec3eceb&mid=8281720543066&pid=905870230587";
        assert_eq!(
            extract_post_identity(url).unwrap(),
            ("905870230587".to_owned(), Some("8281720543066".to_owned()))
        );
        assert_eq!(
            extract_post_identity(&format!("  \u{FEFF}<{url}>\u{200B}  ")).unwrap(),
            ("905870230587".to_owned(), Some("8281720543066".to_owned()))
        );
        assert_eq!(
            extract_post_identity(&format!("[{url}]({url})")).unwrap(),
            ("905870230587".to_owned(), Some("8281720543066".to_owned()))
        );
    }

    #[test]
    fn parses_old_and_new_share_urls() {
        assert_eq!(
            extract_post_identity("https://h5.ippzone.com/pp/post/123?pid=123&type=post").unwrap(),
            ("123".to_owned(), None)
        );
        assert_eq!(
            extract_post_identity("https://h5.ippzone.com/spacey/post/456?pid=456&mid=789")
                .unwrap(),
            ("456".to_owned(), Some("789".to_owned()))
        );
        assert!(extract_post_identity("https://h5.ippzone.com/user/post/456?pid=456").is_err());
        assert!(extract_post_identity("https://h5.ippzone.com/pp/post/123?pid=456").is_err());
        assert!(extract_post_identity("https://h5.ippzone.com/not-a-post?pid=123").is_err());
        assert!(extract_post_identity("https://h5.ippzone.com/pp/post/123/extra?pid=123").is_err());
    }

    #[test]
    fn parses_video_post_and_uses_api_thumb_for_cover() {
        let data = json!({
            "data": { "post": {
                "id": 123,
                "content": "一个测试帖子",
                "user": { "name": "皮友" },
                "imgs": [{ "id": 9001, "video": 1 }],
                "videos": { "9001": {
                    "url": "https://alfile.ippzone.com/video/test.mp4",
                    "urlwm": "https://alfile.ippzone.com/video/watermark.mp4",
                    "thumb": 7001
                }}
            }}
        });
        let parsed = parse_share_response(&data, "123").unwrap();
        assert_eq!(parsed.media[0].kind, MediaKind::Video);
        assert!(parsed.media[0].url.ends_with("test.mp4"));
        assert_eq!(
            parsed.media[0].cover.as_deref(),
            Some("https://file.ippzone.com/img/frame/id/7001")
        );
        assert_eq!(parsed.author.as_deref(), Some("皮友"));
    }

    #[test]
    fn parses_video_array_response_and_direct_image_url() {
        let data = json!({
            "data": { "post": {
                "id": 123,
                "imgs": [
                    { "id": 9001, "video": true },
                    { "id": 9002, "url": "https://file.ippzone.com/images/9002.jpg" }
                ],
                "videos": [{ "id": 9001, "url": "https://cdn.ippzone.com/a.mp4" }]
            }}
        });
        let parsed = parse_share_response(&data, "123").unwrap();
        assert_eq!(parsed.media.len(), 2);
        assert_eq!(parsed.media[0].kind, MediaKind::Video);
        assert_eq!(
            parsed.media[1].url,
            "https://file.ippzone.com/images/9002.jpg"
        );
    }

    #[test]
    fn parses_single_images_and_multi_image_albums() {
        let data = json!({
            "data": { "post": {
                "id": 321,
                "content": "图片图集",
                "member": { "name": "皮友" },
                "imgs": [
                    {
                        "id": 8001,
                        "urls": {
                            "origin": { "urls": ["https://file.ippzone.com/original/8001.jpg"] }
                        }
                    },
                    { "id": 8002 }
                ]
            }}
        });
        let parsed = parse_share_response(&data, "321").unwrap();
        assert_eq!(parsed.media.len(), 2);
        assert_eq!(parsed.media[0].kind, MediaKind::Image);
        assert_eq!(
            parsed.media[0].url,
            "https://file.ippzone.com/original/8001.jpg"
        );
        assert_eq!(parsed.media[1].kind, MediaKind::Image);
        assert_eq!(
            parsed.media[1].url,
            "https://file.ippzone.com/img/view/id/8002"
        );
    }

    #[test]
    fn surfaces_api_error_message() {
        let data = json!({ "code": 1, "msg": "帖子不存在" });
        assert_eq!(
            parse_share_response(&data, "123").unwrap_err(),
            "帖子不存在"
        );
    }

    #[test]
    fn parses_post_review_list_with_author_media_and_next_cursor() {
        let data = json!({
            "ret": 1,
            "list": [{
                "id": 71001,
                "mid": 8281,
                "mname": "评论作者",
                "review": "评论里的图片和视频",
                "prid": 70000,
                "subreviewcnt": 3,
                "imgs": [
                    {
                        "id": 81001,
                        "url": "https://file.ippzone.com/comment/81001.jpg"
                    },
                    {
                        "id": 81002,
                        "video": 1
                    }
                ],
                "videos": {
                    "81002": {
                        "urlsrc": "https://video03.szsttkj.com/comment/81002.mp4",
                        "cover_urls": ["https://file.ippzone.com/comment/81002-cover.jpg"]
                    }
                }
            }],
            "more": 1,
            "next_cb": "cursor-comment-page-2",
            "pre_rid": 71001
        });

        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.next_cursor.as_deref(), Some("cursor-comment-page-2"));
        assert!(page.has_more);
        let comment = &page.comments[0];
        assert_eq!(comment.id, "71001");
        assert_eq!(comment.author.as_deref(), Some("评论作者"));
        assert_eq!(comment.text, "评论里的图片和视频");
        assert_eq!(comment.parent_id.as_deref(), Some("70000"));
        assert_eq!(comment.reply_count, 3);
        assert_eq!(comment.media.len(), 2);
        assert_eq!(comment.media[0].kind, MediaKind::Image);
        assert_eq!(
            comment.media[0].url,
            "https://file.ippzone.com/comment/81001.jpg"
        );
        assert_eq!(comment.media[1].kind, MediaKind::Video);
        assert_eq!(
            comment.media[1].url,
            "https://video03.szsttkj.com/comment/81002.mp4"
        );
    }

    #[test]
    fn keeps_video_payload_when_comment_also_contains_images() {
        let data = json!({
            "list": [{
                "id": 71010,
                "review": "图文和视频混合评论",
                "imgs": [{
                    "id": 81010,
                    "video": 0,
                    "url": "https://file.ippzone.com/comment/81010.jpg"
                }],
                "videos": {
                    "81011": {
                        "url": "https://video03.szsttkj.com/comment/81011.mp4"
                    }
                }
            }],
            "more": 0
        });

        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.comments[0].media.len(), 2);
        assert_eq!(page.comments[0].media[0].kind, MediaKind::Image);
        assert_eq!(page.comments[0].media[1].kind, MediaKind::Video);
        assert_eq!(page.comments[0].media[1].id, "81011");
        assert_eq!(
            page.comments[0].media[1].url,
            "https://video03.szsttkj.com/comment/81011.mp4"
        );
    }

    #[test]
    fn keeps_array_shaped_video_payload_with_comment_images_without_duplicates() {
        let data = json!({
            "list": [{
                "id": 71011,
                "review": "数组视频和图片",
                "imgs": [{
                    "id": 81012,
                    "url": "https://file.ippzone.com/comment/81012.jpg"
                }, {
                    "id": 81013,
                    "video": 1
                }],
                "videos": [{
                    "id": 81013,
                    "url": "https://video03.szsttkj.com/comment/81013.mp4"
                }, {
                    "id": 81014,
                    "url": "https://video03.szsttkj.com/comment/81014.mp4"
                }]
            }],
            "more": 0
        });

        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        let media = &page.comments[0].media;
        assert_eq!(media.len(), 3);
        assert_eq!(media[0].kind, MediaKind::Image);
        assert_eq!(media[1].kind, MediaKind::Video);
        assert_eq!(media[1].id, "81013");
        assert_eq!(media[2].kind, MediaKind::Video);
        assert_eq!(media[2].id, "81014");
    }

    #[test]
    fn parses_both_direct_and_quoted_comment_media_buckets() {
        let data = json!({
            "data": {
                "list": [{
                    "id": 71020,
                    "mname": "引用媒体作者",
                    "review": "评论中引用了另一条评论",
                    "imgs": [{
                        "id": 81020,
                        "url": "https://file.ippzone.com/comment/direct-image.jpg"
                    }],
                    "videos": {
                        "81021": {
                            "urlsrc": "https://video03.szsttkj.com/comment/direct-video.mp4"
                        }
                    },
                    "simgs": [{
                        "id": 81022,
                        "url": "https://file.ippzone.com/comment/quoted-image.jpg"
                    }],
                    "svideos": {
                        "81023": {
                            "urlsrc": "https://video03.szsttkj.com/comment/quoted-video.mp4"
                        }
                    },
                    "subreview": [{ "id": 71021 }, { "id": 71022 }]
                }],
                "more": 0
            }
        });

        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        let comment = &page.comments[0];
        assert_eq!(comment.media.len(), 4);
        assert_eq!(comment.media[0].id, "81020");
        assert_eq!(comment.media[0].kind, MediaKind::Image);
        assert_eq!(comment.media[1].id, "81021");
        assert_eq!(comment.media[1].kind, MediaKind::Video);
        assert_eq!(comment.media[2].id, "81022");
        assert_eq!(comment.media[2].kind, MediaKind::Image);
        assert_eq!(comment.media[3].id, "81023");
        assert_eq!(comment.media[3].kind, MediaKind::Video);
        assert_eq!(comment.reply_count, 2);
    }

    #[test]
    fn does_not_duplicate_video_ids_across_direct_and_quoted_media() {
        let data = json!({
            "list": [{
                "id": 71030,
                "imgs": [{ "id": 81030, "video": 1 }],
                "videos": {
                    "81030": {
                        "url": "https://video03.szsttkj.com/comment/duplicate.mp4"
                    }
                },
                "simgs": [{ "id": 81030, "video": 1 }],
                "svideos": {
                    "81030": {
                        "url": "https://video03.szsttkj.com/comment/duplicate.mp4"
                    }
                }
            }],
            "more": 0
        });

        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments[0].media.len(), 1);
        assert_eq!(page.comments[0].media[0].id, "81030");
    }

    #[test]
    fn parses_comment_detail_reply_page_with_offset_and_nested_reply_count() {
        let data = json!({
            "ret": 1,
            "data": {
                "list": [{
                    "id": 71002,
                    "mid": 8282,
                    "mname": "回复作者",
                    "review": "这是对评论的回复",
                    "prid": 71001,
                    "psid": 71001,
                    "subreviewcnt": 0,
                    "imgs": []
                }],
                "more": 1,
                "offset": 20,
                "child_reviews": {}
            }
        });

        let page = super::parse_comment_detail_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.comments[0].author.as_deref(), Some("回复作者"));
        assert_eq!(page.comments[0].parent_id.as_deref(), Some("71001"));
        assert_eq!(page.next_cursor.as_deref(), Some("20"));
        assert!(page.has_more);
    }

    #[test]
    fn parses_flat_sub_review_reply_page_with_next_cb_cursor() {
        let data = json!({
            "ret": 1,
            "list": [{
                "id": 71004,
                "mid": 8283,
                "mname": "楼中楼作者",
                "review": "这是第二层回复",
                "prid": 71001,
                "psid": 71001,
                "subreviewcnt": 0,
                "imgs": []
            }],
            "more": 1,
            "next_cb": "reply-cursor-2",
            "pre_rid": 71004
        });

        let page = super::parse_flat_sub_reviews_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.comments[0].author.as_deref(), Some("楼中楼作者"));
        assert_eq!(page.comments[0].parent_id.as_deref(), Some("71001"));
        assert_eq!(page.next_cursor.as_deref(), Some("reply-cursor-2"));
        assert!(page.has_more);
    }

    #[test]
    fn parses_reply_video_from_svideos_array_without_imgs() {
        let data = json!({
            "data": {
                "list": [{
                    "id": 71005,
                    "mname": "视频回复作者",
                    "review": "回复里直接带视频数组",
                    "svideos": [{
                        "id": 81015,
                        "urlsrc": "https://video03.szsttkj.com/comment/reply-81015.mp4",
                        "cover_urls": ["https://file.ippzone.com/comment/reply-81015-cover.jpg"]
                    }]
                }],
                "more": 0,
                "next_cb": ""
            }
        });

        let page = super::parse_flat_sub_reviews_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert_eq!(page.comments[0].id, "71005");
        assert_eq!(page.comments[0].media.len(), 1);
        assert_eq!(page.comments[0].media[0].kind, MediaKind::Video);
        assert_eq!(page.comments[0].media[0].id, "81015");
        assert_eq!(
            page.comments[0].media[0].url,
            "https://video03.szsttkj.com/comment/reply-81015.mp4"
        );
        assert_eq!(
            page.comments[0].media[0].cover.as_deref(),
            Some("https://file.ippzone.com/comment/reply-81015-cover.jpg")
        );
    }
    #[test]
    fn accepts_empty_comment_page_and_surfaces_comment_api_errors() {
        let empty = json!({"ret": 1, "data": {"list": [], "more": 0, "next_cb": ""}});
        let page = super::parse_review_response(&empty).unwrap();
        assert!(page.comments.is_empty());
        assert!(!page.has_more);
        assert!(page.next_cursor.is_none());

        let error = json!({"ret": 0, "msg": "帖子已删除"});
        assert_eq!(
            super::parse_review_response(&error).unwrap_err(),
            "帖子已删除"
        );
    }

    #[test]
    fn rejects_untrusted_comment_media_urls() {
        let data = json!({
            "list": [{
                "id": 71003,
                "review": "不可信媒体",
                "imgs": [{
                    "id": 81003,
                    "url": "https://attacker.example/fake.jpg"
                }]
            }],
            "more": 0
        });
        let page = super::parse_review_response(&data).unwrap();
        assert_eq!(page.comments.len(), 1);
        assert!(page.comments[0].media.is_empty());
    }

    #[test]
    fn parses_native_live_square_cards_and_opaque_cursor() {
        let raw = json!({
            "ret": 1,
            "data": {
                "list": [
                    {
                        "id": 80001,
                        "mid": 828172,
                        "title": "周末闲聊",
                        "heat": 12345,
                        "cover_url": "https://file.ippzone.com/live/cover.jpg",
                        "member": { "name": "主播甲" },
                        "play_channels": [{
                            "rtmp_url": "https://liveplay.ippzone.com/live/80001.flv",
                            "hls_url": "https://liveplay.ippzone.com/live/80001.m3u8"
                        }]
                    },
                    { "id": 80002, "mid": 0, "title": "无效房间" }
                ],
                                "next_cb": r#"{"more":1,"cursor":"next-2"}"#
            }
        });
        let page = super::parse_live_square_response(&raw).unwrap();
        assert_eq!(page.rooms.len(), 1);
        assert_eq!(page.rooms[0].id, "80001");
        assert_eq!(page.rooms[0].mid, "828172");
        assert_eq!(page.rooms[0].author.as_deref(), Some("主播甲"));
        assert_eq!(page.rooms[0].cover.as_deref(), Some("https://file.ippzone.com/live/cover.jpg"));
        assert_eq!(page.rooms[0].heat, 12345);
        assert_eq!(
            page.rooms[0].initial_stream_url.as_deref(),
            Some("https://liveplay.ippzone.com/live/80001.flv")
        );
        assert!(page.has_more);
                assert_eq!(page.next_cursor.as_deref(), Some(r#"{"more":1,"cursor":"next-2"}"#));
    }

    #[test]
    fn parses_live_stream_refresh_with_native_rtmp_flv_hls_precedence() {
        let raw = json!({
            "ret": 1,
            "data": {
                "rtmp_expired": 600,
                "play_channels": [{
                    "rtmp_url": "https://liveplay.ippzone.com/live/room",
                    "flv_url": "https://liveplay.ippzone.com/live/room.flv",
                    "hls_url": "https://liveplay.ippzone.com/live/room.m3u8"
                }]
            }
        });
        assert_eq!(
            super::parse_live_stream_response(&raw).unwrap(),
            "https://liveplay.ippzone.com/live/room"
        );
        let invalid = json!({
            "data": { "play_channels": [{ "rtmp_url": "https://attacker.example/live" }] }
        });
        assert!(super::parse_live_stream_response(&invalid).is_err());
    }

    #[test]
    fn parses_native_playlist_catalog_folder_cards_and_offset() {
        let raw = json!({
            "ret": 1,
            "data": {
                "rec_play_list": {
                    "list": [{
                        "folder": {
                            "id": 123,
                            "mid": 456,
                            "name": "周末精选",
                            "item_count": 18,
                            "imgs": [{
                                "id": 789,
                                "url": "https://file.ippzone.com/playlist/cover.jpg"
                            }]
                        },
                        "desc": "好看的视频都在这里"
                    }],
                    "offset": 20,
                    "more": 1
                },
                "part_data": []
            }
        });
        let page = super::parse_playlist_catalog_response(&raw).unwrap();
        assert_eq!(page.folders.len(), 1);
        assert_eq!(page.folders[0].id, "123");
        assert_eq!(page.folders[0].mid, "456");
        assert_eq!(page.folders[0].name, "周末精选");
        assert_eq!(page.folders[0].item_count, 18);
        assert_eq!(page.folders[0].description, "好看的视频都在这里");
        assert!(page.folders[0].cover.as_deref().unwrap().ends_with("/playlist/cover.jpg"));
        assert_eq!(page.next_offset, 20);
        assert!(page.has_more);
    }

    #[test]
    fn parses_native_playlist_folder_cloud_videos_as_original_posts() {
        let raw = json!({
            "ret": 1,
            "data": {
                "lists": [{
                    "id": 90001,
                    "obj_id": "905987639842",
                    "fid": 123,
                    "mid": 456,
                    "video_jsons": {
                        "2540185755": {
                            "urlsrc": "https://video03.szsttkj.com/playlist/native.mp4"
                        }
                    },
                    "imgs": [{ "id": "2540185755", "video": 1 }],
                    "origin_post": {
                        "id": "905987639842",
                        "content": "播单里的原帖视频",
                        "member": { "name": "播主" },
                        "imgs": [{ "id": "2540185755", "video": 1 }],
                        "videos": {
                            "2540185755": {
                                "urlsrc": "https://video03.szsttkj.com/playlist/native.mp4"
                            }
                        }
                    }
                }],
                "more": 1,
                "next_cb": "playlist-next-2",
                "folder": { "id": 123, "mid": 456, "name": "周末精选" }
            }
        });
        let page = super::parse_playlist_folder_response(&raw).unwrap();
        assert_eq!(page.posts.len(), 1);
        assert_eq!(page.posts[0].id, "905987639842");
        assert_eq!(page.posts[0].author.as_deref(), Some("播主"));
        assert_eq!(page.posts[0].media.len(), 1);
        assert_eq!(page.posts[0].media[0].kind, super::MediaKind::Video);
        assert!(page.posts[0].media[0].url.ends_with("/playlist/native.mp4"));
        assert_eq!(page.next_cursor.as_deref(), Some("playlist-next-2"));
        assert!(page.has_more);
    }

    #[test]
    fn parses_cloud_video_folder_item_without_embedded_origin_post() {
        let raw = json!({
            "ret": 1,
            "data": {
                "lists": [{
                    "id": 90002,
                    "fid": 123,
                    "mid": 456,
                    "obj_id": "905987639843",
                    "imgs": [{ "id": "2540185756", "video": 1 }],
                    "videos": {
                        "2540185756": {
                            "urlsrc": "https://video03.szsttkj.com/playlist/fallback.mp4",
                            "url": "https://video03.szsttkj.com/playlist/fallback.mp4"
                        }
                    },
                    "origin_member": { "name": "备用播主" }
                }],
                "more": 0,
                "next_cb": ""
            }
        });
        let page = super::parse_playlist_folder_response(&raw).unwrap();
        assert_eq!(page.posts.len(), 1);
        assert_eq!(page.posts[0].id, "905987639843");
        assert_eq!(page.posts[0].author.as_deref(), Some("备用播主"));
        assert_eq!(page.posts[0].media.len(), 1);
        assert_eq!(page.posts[0].media[0].kind, MediaKind::Video);
        assert_eq!(
            page.posts[0].media[0].url,
            "https://video03.szsttkj.com/playlist/fallback.mp4"
        );
    }

    #[test]
    fn rejects_mismatched_post_id() {
        let data = json!({
            "data": { "post": {
                "id": 999,
                "imgs": [{ "id": 1, "video": 1 }],
                "videos": { "1": { "url": "https://cdn.ippzone.com/a.mp4" } }
            }}
        });
        assert!(parse_share_response(&data, "123").is_err());
    }
}
