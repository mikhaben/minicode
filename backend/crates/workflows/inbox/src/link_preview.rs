use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

use super::public_ip::public_ip;
use super::urls::{REDIRECTS, names_user, within_url_bytes};
use minicode_forges::stopped;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{js_space, js_trim};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest, ResolveHost, SchemePolicy};
use minicode_protocol::inbox::LinkPreview;

mod sites;
#[cfg(test)]
mod tests;

const HOP_DEADLINE: Duration = Duration::from_secs(7);
const MAX_REDIRECTS: u64 = 5;
const MAX_PAGE_BYTES: usize = 512 * 1024;
const MAX_ICON_BYTES: usize = 256 * 1024;
const PREVIEW_SLOTS: usize = 4;
const TITLE_CHARS: usize = 240;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; Minicode-LinkPreview/1.0)";
const PAGE_ACCEPT: &str = "text/html,application/xhtml+xml;q=0.9";
const OEMBED_ACCEPT: &str = "application/json";
const ICON_ACCEPT: &str = "image/*,*/*;q=0.1";

#[derive(Clone)]
pub(crate) struct LinkPreviews {
    http: Arc<dyn HttpClient>,
    resolver: Arc<dyn ResolveHost>,
    stop: CancellationToken,
    slots: Arc<Semaphore>,
}

struct Resource {
    url: Url,
    content_type: Option<String>,
    bytes: Bytes,
}

impl LinkPreviews {
    pub(crate) fn new(
        http: Arc<dyn HttpClient>,
        resolver: Arc<dyn ResolveHost>,
        stop: CancellationToken,
    ) -> LinkPreviews {
        LinkPreviews {
            http,
            resolver,
            stop,
            slots: Arc::new(Semaphore::new(PREVIEW_SLOTS)),
        }
    }

    pub(crate) async fn preview(&self, raw: &str) -> Result<LinkPreview, BackendError> {
        let start = parse_public_url(raw)?;
        let _slot = tokio::select! {
            biased;
            () = self.stop.cancelled() => return Err(stopped()),
            slot = self.slots.acquire() => slot.map_err(|_| stopped())?,
        };
        if let Some(target) = sites::parse_oembed_target(&start) {
            return self.preview_oembed(target).await;
        }
        let html_rule = sites::parse_html_site(&start);
        let page = match self
            .resource(start, PAGE_ACCEPT, MAX_PAGE_BYTES, true)
            .await
        {
            Ok(page) => page,
            Err(error) => {
                if let Some(rule) = html_rule
                    && error.code == ErrorCode::Unavailable
                {
                    if self.stop.is_cancelled() {
                        return Err(stopped());
                    }
                    return Ok(LinkPreview {
                        title: Some(rule.fallback),
                        favicon_data_url: None,
                    });
                }
                return Err(error);
            }
        };
        let html_type = |value: &str| {
            let essence = js_trim(value.split(';').next().unwrap_or_default()).to_lowercase();
            essence == "text/html" || essence == "application/xhtml+xml"
        };
        if page
            .content_type
            .as_deref()
            .is_some_and(|value| !value.is_empty() && !html_type(value))
        {
            return Ok(LinkPreview {
                title: html_rule.map(|rule| rule.fallback),
                favicon_data_url: None,
            });
        }
        let html = String::from_utf8_lossy(&page.bytes);
        let mut favicon = None;
        if let Some(href) = document_icon(&html) {
            let declared = page
                .url
                .join(&href)
                .ok()
                .and_then(|url| parse_public_url(url.as_str()).ok());
            if let Some(url) = declared {
                favicon = self.icon(url).await;
            }
        }
        if favicon.is_none()
            && let Ok(url) = page.url.join("/favicon.ico")
        {
            favicon = self.icon(url).await;
        }
        if self.stop.is_cancelled() {
            return Err(stopped());
        }
        let title = match html_rule {
            Some(rule) => Some(rule.resolve_title(&html)),
            None => document_title(&html),
        };
        Ok(LinkPreview {
            title,
            favicon_data_url: favicon,
        })
    }

    async fn preview_oembed(
        &self,
        target: sites::OembedTarget,
    ) -> Result<LinkPreview, BackendError> {
        let oembed = target.oembed_url();
        let resource = match self
            .resource(oembed, OEMBED_ACCEPT, MAX_PAGE_BYTES, false)
            .await
        {
            Ok(resource) => resource,
            Err(error) => {
                if error.code == ErrorCode::Unavailable {
                    if self.stop.is_cancelled() {
                        return Err(stopped());
                    }
                    return Ok(LinkPreview {
                        title: Some(target.fallback_title()),
                        favicon_data_url: None,
                    });
                }
                return Err(error);
            }
        };
        if self.stop.is_cancelled() {
            return Err(stopped());
        }
        let title = target.title_from_response(resource.content_type.as_deref(), &resource.bytes);
        Ok(LinkPreview {
            title: Some(title),
            favicon_data_url: None,
        })
    }

    async fn icon(&self, url: Url) -> Option<String> {
        let icon = self
            .resource(url, ICON_ACCEPT, MAX_ICON_BYTES, false)
            .await
            .ok()?;
        let mime = image_mime(icon.content_type.as_deref(), &icon.bytes)?;
        Some(format!(
            "data:{mime};base64,{}",
            STANDARD.encode(&icon.bytes)
        ))
    }

    async fn resource(
        &self,
        mut url: Url,
        accept: &str,
        max_bytes: usize,
        truncate: bool,
    ) -> Result<Resource, BackendError> {
        for _ in 0..=MAX_REDIRECTS {
            url = parse_public_url(url.as_str())?;
            let deadline = Instant::now() + HOP_DEADLINE;
            let address = self.address(&url, deadline).await?;
            let request = HttpRequest {
                method: hyper::http::Method::GET,
                url: url.as_str().to_owned(),
                headers: vec![
                    ("Accept".to_owned(), accept.to_owned()),
                    ("User-Agent".to_owned(), USER_AGENT.to_owned()),
                ],
                body: None,
                timeout: deadline.saturating_duration_since(Instant::now()),
                max_bytes: Some(max_bytes),
                truncate,
                connect_to: Some(address),
                scheme: SchemePolicy::HttpOrHttps,
                accept_head: None,
            };
            let outcome = tokio::select! {
                biased;
                () = self.stop.cancelled() => return Err(stopped()),
                outcome = self.http.send(request) => outcome,
            };
            let (status, body, headers) = match outcome {
                Ok(HttpOutcome::Response {
                    status,
                    body,
                    headers,
                }) => (status, body, headers),
                Ok(HttpOutcome::Declined(_) | HttpOutcome::Ambiguous(_)) => {
                    return Err(unavailable("Could not load link preview"));
                }
                Err(read) => {
                    return Err(BackendError::limit(
                        LimitExceeded {
                            name: "max_link_preview_bytes",
                            limit: read.max as u64,
                            actual: read.actual as u64,
                        },
                        "The linked page is too long:",
                    ));
                }
            };
            if REDIRECTS.contains(&status) {
                let Some(location) = header(&headers, "location") else {
                    return Err(unavailable("Link preview redirect has no destination"));
                };
                url = parse_public_url(url.join(&location).map_err(|_| invalid())?.as_str())?;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(unavailable(&format!(
                    "Link preview request failed ({status})"
                )));
            }
            return Ok(Resource {
                url,
                content_type: header(&headers, "content-type"),
                bytes: body,
            });
        }
        Err(BackendError::limit(
            LimitExceeded {
                name: "max_link_preview_redirects",
                limit: MAX_REDIRECTS,
                actual: MAX_REDIRECTS + 1,
            },
            "The link redirects too often:",
        ))
    }

    async fn address(&self, url: &Url, deadline: Instant) -> Result<IpAddr, BackendError> {
        let name = match url.host() {
            Some(Host::Ipv4(ip)) => return Ok(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => return Ok(IpAddr::V6(ip)),
            Some(Host::Domain(name)) => name.strip_suffix('.').unwrap_or(name),
            None => return Err(invalid()),
        };
        let lookup = tokio::select! {
            biased;
            () = self.stop.cancelled() => return Err(stopped()),
            lookup = tokio::time::timeout_at(deadline, self.resolver.resolve(name)) => lookup,
        };
        let Ok(Ok(addresses)) = lookup else {
            return Err(unavailable("Could not resolve link preview host"));
        };
        match addresses.first() {
            Some(first) if addresses.iter().all(|ip| public_ip(*ip)) => Ok(*first),
            _ => Err(private()),
        }
    }
}

pub(crate) fn parse_public_url(raw: &str) -> Result<Url, BackendError> {
    let raw = js_trim(raw);
    within_url_bytes(raw)?;
    if raw.is_empty() || names_user(raw) {
        return Err(invalid());
    }
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let ip = match url.host() {
        None => return Err(invalid()),
        Some(Host::Domain(name)) => {
            let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
            if name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local") {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "Local addresses cannot be previewed",
                ));
            }
            None
        }
        Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
    };
    if ip.is_some_and(|ip| !public_ip(ip)) {
        return Err(private());
    }
    Ok(url)
}

fn invalid() -> BackendError {
    BackendError::new(ErrorCode::BadRequest, "Link preview URL is invalid")
}

fn private() -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        "Private addresses cannot be previewed",
    )
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    let values: Vec<&str> = headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
        .collect();
    (!values.is_empty()).then(|| values.join(", "))
}

fn image_mime(content_type: Option<&str>, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()) {
        return Some("image/webp");
    }
    let declared = content_type
        .map(|value| js_trim(value.split(';').next().unwrap_or_default()).to_lowercase());
    if bytes.starts_with(&[0, 0, 1, 0])
        || matches!(
            declared.as_deref(),
            Some("image/vnd.microsoft.icon" | "image/x-icon")
        )
    {
        return Some("image/x-icon");
    }
    None
}

pub(crate) fn document_title(html: &str) -> Option<String> {
    for key in ["og:title", "twitter:title"] {
        for tag in tags(html, "meta") {
            let marker = attr(tag, "property").or_else(|| attr(tag, "name"));
            if marker.is_some_and(|marker| marker.to_lowercase() == key)
                && let Some(title) = attr(tag, "content").and_then(|value| clean(&value))
            {
                return Some(title);
            }
        }
    }
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find("<title") {
        let start = from + found;
        from = start + "<title".len();
        let Some(end) = tag_end(html, start) else {
            continue;
        };
        let Some(close) = lower[end + 1..].find("</title>") else {
            continue;
        };
        return clean(&html[end + 1..end + 1 + close]);
    }
    None
}

pub(crate) fn document_icon(html: &str) -> Option<String> {
    tags(html, "link").into_iter().find_map(|tag| {
        let rel = attr(tag, "rel")?;
        if !rel
            .split(js_space)
            .any(|part| part.to_lowercase() == "icon")
        {
            return None;
        }
        attr(tag, "href").filter(|href| !js_trim(href).is_empty())
    })
}

fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let lower = html.to_ascii_lowercase();
    let needle = format!("<{name}");
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = lower[from..].find(&needle) {
        let start = from + offset;
        let after = start + needle.len();
        from = after;
        let bounded = html[after..]
            .chars()
            .next()
            .is_some_and(|c| js_space(c) || c == '/' || c == '>');
        if !bounded {
            continue;
        }
        if let Some(end) = tag_end(html, start) {
            found.push(&html[start..=end]);
            from = end + 1;
        }
    }
    found
}

fn tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, byte) in html.as_bytes()[start..].iter().copied().enumerate() {
        match (quote, byte) {
            (Some(open), _) if byte == open => quote = None,
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'>') => return Some(start + offset),
            _ => {}
        }
    }
    None
}

fn attr(tag: &str, wanted: &str) -> Option<String> {
    let mut from = 0;
    while from < tag.len() {
        match attribute_at(tag, from) {
            Some((name, value, end)) => {
                if name.eq_ignore_ascii_case(wanted) {
                    return Some(decode_entities(value));
                }
                from = end;
            }
            None => from += tag[from..].chars().next().map_or(1, char::len_utf8),
        }
    }
    None
}

fn attribute_at(tag: &str, at: usize) -> Option<(&str, &str, usize)> {
    let name_end = at
        + tag[at..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-')))
            .unwrap_or(tag.len() - at);
    if name_end == at {
        return None;
    }
    let skip = |from: usize| {
        from + tag[from..]
            .find(|c: char| !js_space(c))
            .unwrap_or(tag.len() - from)
    };
    let equals = skip(name_end);
    if tag.as_bytes().get(equals) != Some(&b'=') {
        return None;
    }
    let value = skip(equals + 1);
    let rest = &tag[value..];
    for quote in ['"', '\''] {
        if let Some(inner) = rest.strip_prefix(quote)
            && let Some(close) = inner.find(quote)
        {
            return Some((&tag[at..name_end], &inner[..close], value + close + 2));
        }
    }
    let length = rest
        .find(|c: char| js_space(c) || c == '>')
        .unwrap_or(rest.len());
    if length == 0 {
        return None;
    }
    Some((&tag[at..name_end], &rest[..length], value + length))
}

fn clean(value: &str) -> Option<String> {
    let mut text = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        text.push_str(&rest[..open]);
        rest = &rest[open + close + 1..];
    }
    text.push_str(rest);
    let decoded = decode_entities(&text);
    let collapsed = decoded
        .split(js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(TITLE_CHARS).collect())
}

fn decode_entities(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        result.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let entity = after
            .find(';')
            .map(|end| &after[..end])
            .filter(|entity| (1..=12).contains(&entity.encode_utf16().count()));
        let Some(entity) = entity else {
            result.push('&');
            rest = after;
            continue;
        };
        match entity_char(entity) {
            Some(decoded) => result.push(decoded),
            None => {
                result.push('&');
                result.push_str(entity);
                result.push(';');
            }
        }
        rest = &after[entity.len() + 1..];
    }
    result.push_str(rest);
    result
}

fn entity_char(entity: &str) -> Option<char> {
    let named = match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        "rsquo" => Some('’'),
        "lsquo" => Some('‘'),
        "rdquo" => Some('”'),
        "ldquo" => Some('“'),
        "bull" => Some('•'),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let number = entity.strip_prefix('#')?;
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            u64::from_str_radix(hex, 16).ok()?
        }
        _ if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
            number.parse::<u64>().ok()?
        }
        _ => return None,
    };
    char::from_u32(u32::try_from(code).ok()?)
}

#[cfg(test)]
mod limit_tests {
    use std::sync::Mutex;

    use futures::future::BoxFuture;
    use minicode_platform::http::HttpReadLimit;

    use super::*;

    const PAGE: &str = "https://93.184.216.34/start";

    struct Always {
        outcome: Result<HttpOutcome, HttpReadLimit>,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl HttpClient for Always {
        async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
            self.asked.lock().unwrap().push(req.url);
            self.outcome.clone()
        }
    }

    struct NoLookups;

    impl ResolveHost for NoLookups {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
        ) -> BoxFuture<'a, Result<Vec<IpAddr>, BackendError>> {
            panic!("an IP literal was looked up: {host}")
        }
    }

    fn previews(outcome: Result<HttpOutcome, HttpReadLimit>) -> (LinkPreviews, Arc<Always>) {
        let http = Arc::new(Always {
            outcome,
            asked: Mutex::new(Vec::new()),
        });
        let previews =
            LinkPreviews::new(http.clone(), Arc::new(NoLookups), CancellationToken::new());
        (previews, http)
    }

    struct Answers(Vec<IpAddr>);

    impl ResolveHost for Answers {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
        ) -> BoxFuture<'a, Result<Vec<IpAddr>, BackendError>> {
            Box::pin(async move { Ok(self.0.clone()) })
        }
    }

    #[tokio::test]
    async fn a_host_resolving_to_a_local_address_is_refused_before_any_request() {
        for answers in [
            vec!["127.0.0.1".parse().unwrap()],
            vec![
                "93.184.216.34".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
            ],
        ] {
            let http = Arc::new(Always {
                outcome: Ok(HttpOutcome::Response {
                    status: 200,
                    body: Bytes::new(),
                    headers: Vec::new(),
                }),
                asked: Mutex::new(Vec::new()),
            });
            let previews = LinkPreviews::new(
                http.clone(),
                Arc::new(Answers(answers)),
                CancellationToken::new(),
            );
            let error = previews
                .preview("https://rebind.example/")
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest);
            assert_eq!(error.message, "Private addresses cannot be previewed");
            assert!(http.asked.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_url_past_its_bytes_is_refused_naming_the_limit() {
        let base = "https://93.184.216.34/";
        let at_limit = format!("{base}{}", "a".repeat(8192 - base.len()));
        assert!(parse_public_url(&at_limit).is_ok());
        let error = parse_public_url(&format!("{at_limit}a")).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(
            error.message,
            "The URL is too long: max_url_bytes=8192, asked for 8193"
        );
    }

    #[tokio::test]
    async fn a_redirect_loop_stops_after_five_redirects_naming_the_limit() {
        let (previews, http) = previews(Ok(HttpOutcome::Response {
            status: 302,
            body: Bytes::new(),
            headers: vec![("location".to_owned(), "/again".to_owned())],
        }));
        let error = previews.preview(PAGE).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(
            error.message,
            "The link redirects too often: max_link_preview_redirects=5, asked for 6"
        );
        assert_eq!(http.asked.lock().unwrap().len(), 6);
    }

    #[tokio::test]
    async fn a_page_past_its_bytes_is_refused_naming_the_limit() {
        let (previews, _) = previews(Err(HttpReadLimit {
            max: 524_288,
            actual: 524_289,
        }));
        let error = previews.preview(PAGE).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(
            error.message,
            "The linked page is too long: max_link_preview_bytes=524288, asked for 524289"
        );
    }
}
