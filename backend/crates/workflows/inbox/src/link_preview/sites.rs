use minicode_kernel::{js_space, js_trim};
use serde_json::Value;
use url::{Host, Url};

use super::{attr, decode_entities, document_title, tag_end, tags};

const TITLE_CHARS: usize = 72;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OembedTarget {
    X {
        id: String,
        url_handle: Option<String>,
    },
    YouTube {
        id: String,
    },
    Reddit {
        subreddit: String,
        id: String,
        slug: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HtmlSite {
    pub(super) fallback: String,
    combine_description: bool,
    generic_titles: &'static [&'static str],
}

impl OembedTarget {
    pub(super) fn oembed_url(&self) -> Url {
        let (endpoint, canonical, extra) = match self {
            OembedTarget::X { id, .. } => (
                "https://publish.x.com/oembed",
                format!("https://x.com/i/status/{id}"),
                Some(("omit_script", "true")),
            ),
            OembedTarget::YouTube { id } => (
                "https://www.youtube.com/oembed",
                format!("https://www.youtube.com/watch?v={id}"),
                Some(("format", "json")),
            ),
            OembedTarget::Reddit { subreddit, id, .. } => (
                "https://www.reddit.com/oembed",
                format!("https://www.reddit.com/r/{subreddit}/comments/{id}/"),
                None,
            ),
        };
        let mut url = Url::parse(endpoint).expect("static oEmbed endpoint");
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("url", &canonical);
            if let Some((key, value)) = extra {
                query.append_pair(key, value);
            }
        }
        url
    }

    pub(super) fn fallback_title(&self) -> String {
        match self {
            OembedTarget::X { url_handle, .. } => match url_handle.as_deref() {
                Some(handle) => truncate_ellipsis(&format!("@{handle} · Post"), TITLE_CHARS),
                None => "Post".to_owned(),
            },
            OembedTarget::YouTube { .. } => "Video".to_owned(),
            OembedTarget::Reddit {
                subreddit, slug, ..
            } => {
                let community = format!("r/{subreddit}");
                match slug.as_deref() {
                    Some(readable) => format_combined(&community, readable),
                    None => truncate_ellipsis(&community, TITLE_CHARS),
                }
            }
        }
    }

    pub(super) fn title_from_response(&self, content_type: Option<&str>, bytes: &[u8]) -> String {
        if !is_json_content_type(content_type) {
            return self.fallback_title();
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return self.fallback_title();
        };
        match self {
            OembedTarget::X { url_handle, .. } => {
                let handle = value
                    .get("author_url")
                    .and_then(Value::as_str)
                    .and_then(x_author_handle)
                    .or_else(|| {
                        value
                            .get("url")
                            .and_then(Value::as_str)
                            .and_then(x_post_handle)
                    })
                    .or_else(|| url_handle.clone());
                let excerpt = value
                    .get("html")
                    .and_then(Value::as_str)
                    .and_then(extract_x_excerpt);
                match (handle.as_deref(), excerpt.as_deref()) {
                    (Some(handle), Some(text)) => format_combined(&format!("@{handle}"), text),
                    (None, Some(text)) => truncate_ellipsis(text, TITLE_CHARS),
                    (Some(handle), None) => {
                        truncate_ellipsis(&format!("@{handle} · Post"), TITLE_CHARS)
                    }
                    (None, None) => "Post".to_owned(),
                }
            }
            OembedTarget::YouTube { .. } => value
                .get("title")
                .and_then(Value::as_str)
                .and_then(normalize_plain_text)
                .map(|title| truncate_ellipsis(&title, TITLE_CHARS))
                .unwrap_or_else(|| self.fallback_title()),
            OembedTarget::Reddit { .. } => value
                .get("title")
                .and_then(Value::as_str)
                .and_then(normalize_plain_text)
                .filter(|title| !title.eq_ignore_ascii_case("reddit"))
                .map(|title| truncate_ellipsis(&title, TITLE_CHARS))
                .unwrap_or_else(|| self.fallback_title()),
        }
    }
}

impl HtmlSite {
    pub(super) fn resolve_title(&self, html: &str) -> String {
        let is_generic = |value: &str| {
            let lower = value.to_lowercase();
            self.generic_titles.contains(&lower.as_str())
        };
        if self.combine_description
            && let Some(author) = meta_plain(html, &["og:title"]).filter(|title| !is_generic(title))
        {
            if let Some(desc) =
                meta_plain(html, &["og:description", "twitter:description"]).filter(|desc| {
                    !is_generic(desc) && !author.to_lowercase().contains(&desc.to_lowercase())
                })
            {
                return format_combined(&author, &desc);
            }
            return truncate_ellipsis(&author, TITLE_CHARS);
        }
        document_title(html)
            .filter(|title| !is_generic(title))
            .map(|title| truncate_ellipsis(&title, TITLE_CHARS))
            .unwrap_or_else(|| self.fallback.clone())
    }
}

pub(super) fn parse_oembed_target(url: &Url) -> Option<OembedTarget> {
    let host = standard_domain_host(url)?;
    let segments = path_segments(url);
    match host.as_str() {
        host if is_x_host(host) => parse_x_segments(&segments),
        "youtu.be" | "www.youtu.be" => match segments.as_slice() {
            [id] if is_token(id) => Some(OembedTarget::YouTube {
                id: (*id).to_owned(),
            }),
            _ => None,
        },
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            match segments.as_slice() {
                [watch] if watch.eq_ignore_ascii_case("watch") => url
                    .query_pairs()
                    .find(|(key, _)| key == "v")
                    .map(|(_, value)| value.into_owned())
                    .filter(|id| is_token(id))
                    .map(|id| OembedTarget::YouTube { id }),
                [shorts, id] if shorts.eq_ignore_ascii_case("shorts") && is_token(id) => {
                    Some(OembedTarget::YouTube {
                        id: (*id).to_owned(),
                    })
                }
                _ => None,
            }
        }
        "reddit.com" | "www.reddit.com" | "old.reddit.com" | "new.reddit.com" | "m.reddit.com"
        | "np.reddit.com" => match segments.as_slice() {
            [r, sub, comments, id, rest @ ..]
                if r.eq_ignore_ascii_case("r")
                    && is_word(sub)
                    && comments.eq_ignore_ascii_case("comments")
                    && is_alnum(id)
                    && rest.len() <= 2 =>
            {
                let slug = rest
                    .first()
                    .copied()
                    .filter(|seg| !seg.eq_ignore_ascii_case("comment"))
                    .and_then(readable_slug);
                Some(OembedTarget::Reddit {
                    subreddit: (*sub).to_owned(),
                    id: (*id).to_owned(),
                    slug,
                })
            }
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn parse_html_site(url: &Url) -> Option<HtmlSite> {
    let host = standard_domain_host(url)?;
    let segments = path_segments(url);
    let mut site = match host.as_str() {
        host if is_x_host(host) => match segments.as_slice() {
            [name] if is_word(name) => Some(HtmlSite {
                fallback: format!("{host}/{name}"),
                combine_description: false,
                generic_titles: &["x", "twitter"],
            }),
            _ => None,
        },
        "bsky.app" | "www.bsky.app" => match segments.as_slice() {
            [profile, actor, post, id]
                if profile.eq_ignore_ascii_case("profile")
                    && !actor.is_empty()
                    && post.eq_ignore_ascii_case("post")
                    && is_token(id) =>
            {
                let fallback = if !actor.starts_with("did:") && is_dotted_handle(actor) {
                    format!("@{actor} · Post")
                } else {
                    "Post".to_owned()
                };
                Some(HtmlSite {
                    fallback,
                    combine_description: true,
                    generic_titles: &["bluesky", "bluesky social"],
                })
            }
            _ => None,
        },
        "facebook.com"
        | "www.facebook.com"
        | "m.facebook.com"
        | "mbasic.facebook.com"
        | "web.facebook.com" => match segments.as_slice() {
            [user, posts, id]
                if is_dotted_handle(user)
                    && !user.to_ascii_lowercase().ends_with(".php")
                    && posts.eq_ignore_ascii_case("posts")
                    && is_token(id) =>
            {
                Some(HtmlSite {
                    fallback: format!("@{user} · Post"),
                    combine_description: true,
                    generic_titles: &[
                        "facebook",
                        "log in or sign up to view",
                        "log into facebook",
                        "log in to facebook",
                    ],
                })
            }
            _ => None,
        },
        "instagram.com" | "www.instagram.com" | "m.instagram.com" => {
            let (handle, kind) = match segments.as_slice() {
                [kind, code] if is_token(code) => (None, instagram_kind(kind)?),
                [handle, kind, code] if is_dotted_handle(handle) && is_token(code) => {
                    (Some(*handle), instagram_kind(kind)?)
                }
                _ => return None,
            };
            let fallback = match handle {
                Some(handle) => format!("@{handle} · {kind}"),
                None => kind.to_owned(),
            };
            Some(HtmlSite {
                fallback,
                combine_description: false,
                generic_titles: &["instagram", "login • instagram", "log in • instagram"],
            })
        }
        "threads.net" | "www.threads.net" | "threads.com" | "www.threads.com" => {
            match segments.as_slice() {
                [at_handle, post, code] if post.eq_ignore_ascii_case("post") && is_token(code) => {
                    let handle = at_handle
                        .strip_prefix('@')
                        .filter(|h| is_dotted_handle(h))?;
                    Some(HtmlSite {
                        fallback: format!("@{handle} · Post"),
                        combine_description: false,
                        generic_titles: &["threads", "threads • log in", "threads · log in"],
                    })
                }
                _ => None,
            }
        }
        "tiktok.com" | "www.tiktok.com" | "m.tiktok.com" => match segments.as_slice() {
            [at_handle, video, id] if video.eq_ignore_ascii_case("video") && is_digits(id) => {
                let handle = at_handle
                    .strip_prefix('@')
                    .filter(|h| is_dotted_handle(h))?;
                Some(HtmlSite {
                    fallback: format!("@{handle} · Video"),
                    combine_description: false,
                    generic_titles: &["tiktok", "tiktok - make your day", "tiktok – make your day"],
                })
            }
            _ => None,
        },
        "twitch.tv" | "www.twitch.tv" | "m.twitch.tv" => match segments.as_slice() {
            [videos, id] if videos.eq_ignore_ascii_case("videos") && is_digits(id) => {
                Some(HtmlSite {
                    fallback: "Video".to_owned(),
                    combine_description: false,
                    generic_titles: &["twitch"],
                })
            }
            _ => None,
        },
        _ => None,
    }?;
    if site.fallback.chars().count() > TITLE_CHARS {
        site.fallback = truncate_ellipsis(&site.fallback, TITLE_CHARS);
    }
    Some(site)
}

fn standard_domain_host(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    match url.host()? {
        Host::Domain(name) => Some(name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase()),
        Host::Ipv4(_) | Host::Ipv6(_) => None,
    }
}

fn path_segments(url: &Url) -> Vec<&str> {
    let mut segments: Vec<&str> = url
        .path_segments()
        .map(Iterator::collect)
        .unwrap_or_default();
    if segments.last() == Some(&"") {
        segments.pop();
    }
    segments
}

fn parse_x_segments(segments: &[&str]) -> Option<OembedTarget> {
    let is_status =
        |s: &str| s.eq_ignore_ascii_case("status") || s.eq_ignore_ascii_case("statuses");
    let is_tail = |tail: &[&str]| {
        matches!(tail, [])
            || matches!(
                tail,
                [kind, n] if (kind.eq_ignore_ascii_case("photo") || kind.eq_ignore_ascii_case("video")) && is_digits(n)
            )
    };
    match segments {
        [i, status, id, tail @ ..]
            if i.eq_ignore_ascii_case("i")
                && is_status(status)
                && is_digits(id)
                && is_tail(tail) =>
        {
            Some(OembedTarget::X {
                id: (*id).to_owned(),
                url_handle: None,
            })
        }
        [i, web, status, id, tail @ ..]
            if i.eq_ignore_ascii_case("i")
                && web.eq_ignore_ascii_case("web")
                && is_status(status)
                && is_digits(id)
                && is_tail(tail) =>
        {
            Some(OembedTarget::X {
                id: (*id).to_owned(),
                url_handle: None,
            })
        }
        [handle, status, id, tail @ ..]
            if is_word(handle)
                && !handle.eq_ignore_ascii_case("i")
                && is_status(status)
                && is_digits(id)
                && is_tail(tail) =>
        {
            Some(OembedTarget::X {
                id: (*id).to_owned(),
                url_handle: Some((*handle).to_owned()),
            })
        }
        _ => None,
    }
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_alnum(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_dotted_handle(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && !s.ends_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn instagram_kind(s: &str) -> Option<&'static str> {
    if s.eq_ignore_ascii_case("p") {
        Some("Post")
    } else if s.eq_ignore_ascii_case("reel") || s.eq_ignore_ascii_case("reels") {
        Some("Reel")
    } else {
        None
    }
}

fn is_json_content_type(content_type: Option<&str>) -> bool {
    let Some(value) = content_type else {
        return true;
    };
    let essence = js_trim(value.split(';').next().unwrap_or_default()).to_ascii_lowercase();
    essence.is_empty() || essence == "application/json" || essence.ends_with("+json")
}

fn is_x_host(host: &str) -> bool {
    matches!(
        host,
        "x.com"
            | "www.x.com"
            | "mobile.x.com"
            | "m.x.com"
            | "twitter.com"
            | "www.twitter.com"
            | "mobile.twitter.com"
            | "m.twitter.com"
    )
}

fn x_author_handle(raw: &str) -> Option<String> {
    let url = Url::parse(js_trim(raw)).ok()?;
    if !is_x_host(&standard_domain_host(&url)?) {
        return None;
    }
    match path_segments(&url).as_slice() {
        [handle] if is_word(handle) && !handle.eq_ignore_ascii_case("i") => {
            Some((*handle).to_owned())
        }
        _ => None,
    }
}

fn x_post_handle(raw: &str) -> Option<String> {
    match parse_oembed_target(&Url::parse(js_trim(raw)).ok()?)? {
        OembedTarget::X { url_handle, .. } => url_handle,
        OembedTarget::YouTube { .. } | OembedTarget::Reddit { .. } => None,
    }
}

fn readable_slug(raw: &str) -> Option<String> {
    if raw.contains('%') {
        return None;
    }
    let spaced: String = raw
        .chars()
        .map(|c| if matches!(c, '_' | '-') { ' ' } else { c })
        .collect();
    normalize_plain_text(&spaced)
}

fn format_combined(head: &str, body: &str) -> String {
    let prefix = format!("{head} · ");
    let budget = TITLE_CHARS.saturating_sub(prefix.chars().count());
    if budget == 0 {
        return truncate_ellipsis(head, TITLE_CHARS);
    }
    format!("{prefix}{}", truncate_ellipsis(body, budget))
}

fn truncate_ellipsis(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 1 {
        return if max_chars == 1 {
            "…".to_owned()
        } else {
            String::new()
        };
    }
    let keep = max_chars - 1;
    let cut = text
        .char_indices()
        .nth(keep)
        .map_or(text.len(), |(index, _)| index);
    let mut slice = &text[..cut];
    if text[cut..].chars().next().is_some_and(|next| {
        !next.is_whitespace() && !matches!(next, '.' | '!' | '?' | ',' | '。' | '！' | '？')
    }) && let Some(space) = slice.rfind(' ')
        && space >= slice.len() / 2
    {
        slice = &slice[..space];
    }
    let trimmed =
        slice.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '…' | '.' | ','));
    if trimmed.is_empty() {
        format!("{}…", text.chars().take(keep).collect::<String>())
    } else {
        format!("{trimmed}…")
    }
}

fn normalize_plain_text(raw: &str) -> Option<String> {
    let collapsed = raw
        .split(|c: char| c.is_control() || js_space(c))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn extract_x_excerpt(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut parts = Vec::new();
    let mut from = 0;
    while let Some(offset) = lower[from..].find("<p") {
        let start = from + offset;
        let after = start + 2;
        from = after;
        if !html[after..]
            .chars()
            .next()
            .is_some_and(|c| js_space(c) || c == '>')
        {
            continue;
        }
        let Some(open_end) = tag_end(html, start) else {
            break;
        };
        let Some(close_rel) = lower[open_end + 1..].find("</p>") else {
            break;
        };
        let inner = &html[open_end + 1..open_end + 1 + close_rel];
        from = open_end + 1 + close_rel + 4;
        if let Some(cleaned) = clean_x_paragraph(inner) {
            parts.push(cleaned);
        }
    }
    (!parts.is_empty())
        .then(|| normalize_plain_text(&parts.join(" ")))
        .flatten()
}

fn clean_x_paragraph(inner: &str) -> Option<String> {
    let lower = inner.to_ascii_lowercase();
    let mut plain = String::with_capacity(inner.len());
    let mut cursor = 0;
    while let Some(offset) = inner[cursor..].find('<') {
        let start = cursor + offset;
        plain.push_str(&inner[cursor..start]);
        let Some(end) = tag_end(inner, start) else {
            cursor = inner.len();
            break;
        };
        let tag = &lower[start..=end];
        if tag.starts_with("<br")
            && tag[3..]
                .chars()
                .next()
                .is_some_and(|c| js_space(c) || c == '/' || c == '>')
        {
            plain.push(' ');
            cursor = end + 1;
            continue;
        }
        if tag.starts_with("<a")
            && tag[2..]
                .chars()
                .next()
                .is_some_and(|c| js_space(c) || c == '>')
            && let Some(close_rel) = lower[end + 1..].find('<')
            && lower[end + 1 + close_rel..].starts_with("</a>")
        {
            let body = &inner[end + 1..end + 1 + close_rel];
            let text = decode_entities(body);
            if normalize_plain_text(&text).is_some_and(|s| is_x_media_stub(&s)) {
                plain.push(' ');
                cursor = end + 1 + close_rel + 4;
                continue;
            }
        }
        cursor = end + 1;
    }
    if cursor < inner.len() {
        plain.push_str(&inner[cursor..]);
    }
    normalize_plain_text(&decode_entities(&plain))
}

fn is_x_media_stub(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bare = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or(&lower);
    !bare.chars().any(char::is_whitespace)
        && (bare.starts_with("pic.twitter.com/") || bare.starts_with("pic.x.com/"))
}

fn meta_plain(html: &str, keys: &[&str]) -> Option<String> {
    for key in keys {
        for tag in tags(html, "meta") {
            let marker = attr(tag, "property").or_else(|| attr(tag, "name"));
            if marker.is_some_and(|marker| marker.to_ascii_lowercase() == *key)
                && let Some(content) = attr(tag, "content").and_then(|v| normalize_plain_text(&v))
            {
                return Some(content);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_oembed_urls_match_expected_forms_and_ignore_profiles() {
        for (raw, expected) in [
            (
                "https://mobile.twitter.com/jack/statuses/20/photo/1?s=20&t=secret",
                "https://publish.x.com/oembed?url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20&omit_script=true",
            ),
            (
                "https://x.com/i/web/status/20?s=20",
                "https://publish.x.com/oembed?url=https%3A%2F%2Fx.com%2Fi%2Fstatus%2F20&omit_script=true",
            ),
            (
                "https://www.youtube.com/watch?list=PL1&v=jNQXAC9IVRw&si=secret",
                "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DjNQXAC9IVRw&format=json",
            ),
            (
                "https://youtu.be/jNQXAC9IVRw?si=secret",
                "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DjNQXAC9IVRw&format=json",
            ),
            (
                "https://www.youtube.com/shorts/jNQXAC9IVRw",
                "https://www.youtube.com/oembed?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3DjNQXAC9IVRw&format=json",
            ),
            (
                "https://old.reddit.com/r/rust/comments/135shj5/my_post/?utm_source=x",
                "https://www.reddit.com/oembed?url=https%3A%2F%2Fwww.reddit.com%2Fr%2Frust%2Fcomments%2F135shj5%2F",
            ),
        ] {
            let target = parse_oembed_target(&Url::parse(raw).unwrap()).unwrap();
            assert_eq!(target.oembed_url().as_str(), expected, "{raw}");
        }
        for ignored in [
            "https://x.com/jack",
            "https://x.com:8443/jack/status/20",
            "https://x.com.evil.example/jack/status/20",
            "https://www.youtube.com/@mkbhd",
            "https://www.reddit.com/r/rust",
        ] {
            assert_eq!(parse_oembed_target(&Url::parse(ignored).unwrap()), None);
        }
    }

    #[test]
    fn x_oembed_formats_authoritative_handle_plain_text_and_ellipsis() {
        let target = OembedTarget::X {
            id: "20".to_owned(),
            url_handle: Some("spoofed".to_owned()),
        };
        let payload = br#"{"author_url":"https://x.com/jack","html":"<blockquote class=\"twitter-tweet\"><p lang=\"en\">Line one &amp; &lt;b&gt;<br><br>Line two <a href=\"https://twitter.com/alice\">@alice</a> <a href=\"https://t.co/x\">pic.twitter.com/x</a></p>&mdash; jack (@jack)</blockquote>"}"#;
        assert_eq!(
            target.title_from_response(Some("application/json"), payload),
            "@jack · Line one & <b> Line two @alice"
        );

        let long_json = serde_json::json!({
            "author_url": "https://x.com/jack",
            "html": format!("<blockquote><p>{}</p></blockquote>", vec!["rustacean"; 40].join(" ")),
        });
        let title =
            target.title_from_response(Some("application/json"), long_json.to_string().as_bytes());
        assert!(title.starts_with("@jack · rustacean"));
        assert!(title.ends_with('…'));
        assert!(title.chars().count() <= TITLE_CHARS);
    }

    #[test]
    fn a_short_opener_does_not_hide_the_claim_or_expand_into_a_paragraph() {
        let target = OembedTarget::X {
            id: "20".to_owned(),
            url_handle: Some("example_user".to_owned()),
        };
        let payload = br#"{"html":"<blockquote><p>It's official. KV-cache is O(1) at 27 MB on a 35B model. Now everyone can run advanced AI locally, forever.</p></blockquote>"}"#;
        assert_eq!(
            target.title_from_response(Some("application/json"), payload),
            "@example_user · It's official. KV-cache is O(1) at 27 MB on a 35B model…"
        );
    }

    #[test]
    fn social_titles_count_characters_and_reserve_space_for_the_ellipsis() {
        let video =
            parse_oembed_target(&Url::parse("https://youtu.be/dQw4w9WgXcQ").unwrap()).unwrap();
        let post = parse_html_site(&Url::parse("https://www.instagram.com/nasa/p/C123/").unwrap())
            .unwrap();
        for (text, expected) in [
            ("界".repeat(72), "界".repeat(72)),
            ("界".repeat(73), format!("{}…", "界".repeat(71))),
        ] {
            let payload = serde_json::json!({ "title": text }).to_string();
            assert_eq!(
                video.title_from_response(Some("application/json"), payload.as_bytes()),
                expected
            );
            assert_eq!(
                post.resolve_title(&format!("<title>{text}</title>")),
                expected
            );
        }
    }

    #[test]
    fn html_sites_combine_or_fallback_while_preserving_profiles_and_real_titles() {
        let bsky =
            parse_html_site(&Url::parse("https://bsky.app/profile/jay.bsky.team/post/3k").unwrap())
                .unwrap();
        assert_eq!(
            bsky.resolve_title(
                r#"<html><head><meta property="og:title" content="Jay"><meta property="og:description" content="Vec&lt;T&gt; &amp; slices"></head></html>"#,
            ),
            "Jay · Vec<T> & slices"
        );

        let fb = parse_html_site(&Url::parse("https://www.facebook.com/meta/posts/12345").unwrap())
            .unwrap();
        assert_eq!(
            fb.resolve_title(
                r#"<html><head><meta property="og:title" content="Facebook"><meta property="og:description" content="Log into Facebook"></head></html>"#,
            ),
            "@meta · Post"
        );

        let ig = parse_html_site(&Url::parse("https://www.instagram.com/nasa/p/C123/").unwrap())
            .unwrap();
        assert_eq!(
            ig.resolve_title("<html><head><title>Instagram</title></head></html>"),
            "@nasa · Post"
        );
        assert_eq!(
            ig.resolve_title("<html><head><title>Mars rover</title></head></html>"),
            "Mars rover"
        );

        for profile in [
            "https://bsky.app/profile/jay.bsky.team",
            "https://www.facebook.com/meta",
            "https://www.instagram.com/nasa/",
            "https://www.threads.net/@zuck",
            "https://www.tiktok.com/@chef",
            "https://www.twitch.tv/nasa",
        ] {
            assert_eq!(parse_html_site(&Url::parse(profile).unwrap()), None);
        }
    }
}
