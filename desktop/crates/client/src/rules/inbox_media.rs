use super::file_preview::sniff_image_mime;

pub const MAX_MEDIA_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image(&'static str),
    Video(&'static str),
}

fn dot_dot(path: &str) -> bool {
    path.split('/').any(|segment| {
        matches!(
            segment.to_lowercase().as_str(),
            ".." | "%2e%2e" | "%2e." | ".%2e"
        )
    })
}

pub fn media_key(value: &str) -> &str {
    minicode_kernel::js_trim(value)
}

pub fn is_inbox_media_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(media_key(value)) else {
        return false;
    };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    let host = host.strip_suffix('.').unwrap_or(host).to_lowercase();
    let path = url.path();
    if host.is_empty() || dot_dot(path) {
        return false;
    }
    if host == "githubusercontent.com" || host.ends_with(".githubusercontent.com") {
        return true;
    }
    if host != "github.com" && host != "www.github.com" {
        return false;
    }
    let path = path.to_lowercase();
    if path.starts_with("/user-attachments/") {
        return true;
    }
    let parts = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.len() >= 4
        && parts[2] == "assets"
        && !parts[3].is_empty()
        && parts[3].bytes().all(|byte| byte.is_ascii_digit())
}

pub fn sniff_media(bytes: &[u8]) -> Option<MediaKind> {
    if let Some(mime) = sniff_image_mime(bytes) {
        return Some(MediaKind::Image(mime));
    }
    if bytes.get(4..8) == Some(b"ftyp") {
        return match bytes.get(8..12) {
            Some(b"avif" | b"avis") | None => None,
            Some(b"qt  ") => Some(MediaKind::Video("video/quicktime")),
            Some(_) => Some(MediaKind::Video("video/mp4")),
        };
    }
    bytes
        .starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
        .then_some(MediaKind::Video("video/webm"))
}

pub fn avatar_url(provider: &str, login: &str, explicit: &str) -> String {
    let explicit = explicit.trim();
    if !explicit.is_empty() {
        return explicit.to_owned();
    }
    let name = login.trim();
    if provider != "github" || name.is_empty() {
        return String::new();
    }
    let encoded = name
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect::<String>();
    format!("https://avatars.githubusercontent.com/{encoded}?s=64")
}

pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map_or_else(|| "?".to_owned(), |first| first.to_uppercase().collect())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyPart {
    Markdown(String),
    Media { url: String, alt: String },
}

fn image_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("![")?;
    let (alt, rest) = rest.split_once("](")?;
    let target = rest
        .strip_suffix(')')
        .filter(|target| !target.contains(')'))?;
    let url = target.split_whitespace().next()?;
    Some((url.trim_matches(['<', '>']).to_owned(), alt.to_owned()))
}

fn link_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('[')?;
    let (label, rest) = rest.split_once("](")?;
    let target = rest.strip_suffix(')')?;
    let url = target.split_whitespace().next()?;
    Some((url.trim_matches(['<', '>']).to_owned(), label.to_owned()))
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let value = &tag[at..];
    let quote = value
        .chars()
        .next()
        .filter(|quote| *quote == '"' || *quote == '\'')?;
    value[1..].split(quote).next().map(str::to_owned)
}

fn img_tag(line: &str) -> Option<(String, String)> {
    let lower = line.to_lowercase();
    if !lower.starts_with("<img") || !line.ends_with('>') {
        return None;
    }
    Some((
        attribute(line, "src")?,
        attribute(line, "alt").unwrap_or_default(),
    ))
}

fn bare_url(line: &str) -> Option<(String, String)> {
    let url = line.trim_matches(['<', '>']);
    (!url.contains(char::is_whitespace) && url.starts_with("https://"))
        .then(|| (url.to_owned(), String::new()))
}

enum Line {
    Image(String, String),
    Link(String, String),
    Text,
}

fn classify(line: &str) -> Line {
    let line = line.trim();
    if let Some((url, alt)) = image_line(line).or_else(|| img_tag(line)) {
        return Line::Image(url, alt);
    }
    if let Some((url, label)) = link_line(line).or_else(|| bare_url(line)) {
        return Line::Link(url, label);
    }
    Line::Text
}

fn inline_image(line: &str) -> Option<(usize, usize, String, String)> {
    let lower = line.to_ascii_lowercase();
    let mut from = 0;
    while from < line.len() {
        let bang = line[from..].find("![").map(|at| at + from);
        let tag = lower[from..].find("<img").map(|at| at + from);
        let start = match (bang, tag) {
            (Some(bang), Some(tag)) => bang.min(tag),
            (one, other) => one.or(other)?,
        };
        from = start + 2;
        if line[..start].matches('`').count() % 2 == 1 {
            continue;
        }
        let found = if line[start..].starts_with("![") {
            line[start + 2..].find("](").and_then(|close| {
                let alt = &line[start + 2..start + 2 + close];
                let target = start + 2 + close + 2;
                let end = line[target..].find(')')?;
                let url = line[target..target + end]
                    .split_whitespace()
                    .next()?
                    .trim_matches(['<', '>']);
                Some((target + end + 1, url.to_owned(), alt.to_owned()))
            })
        } else {
            line[start..].find('>').and_then(|end| {
                let tag = &line[start..=start + end];
                Some((
                    start + end + 1,
                    attribute(tag, "src")?,
                    attribute(tag, "alt").unwrap_or_default(),
                ))
            })
        };
        if let Some((end, url, alt)) = found
            && is_inbox_media_url(&url)
        {
            return Some((start, end, url, alt));
        }
    }
    None
}

pub fn body_parts(body: &str) -> Vec<BodyPart> {
    let mut parts = Vec::new();
    let mut text = Vec::<&str>::new();
    let mut fence: Option<&str> = None;
    let flush = |text: &mut Vec<&str>, parts: &mut Vec<BodyPart>| {
        let joined = text.join("\n");
        if !joined.trim().is_empty() {
            parts.push(BodyPart::Markdown(joined));
        }
        text.clear();
    };
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            text.push(line);
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            text.push(line);
            continue;
        }
        match classify(line) {
            Line::Image(url, alt) => {
                flush(&mut text, &mut parts);
                if is_inbox_media_url(&url) {
                    parts.push(BodyPart::Media { url, alt });
                }
            }
            Line::Link(url, alt) if is_inbox_media_url(&url) => {
                flush(&mut text, &mut parts);
                parts.push(BodyPart::Media { url, alt });
            }
            Line::Link(..) | Line::Text => {
                let mut rest = line;
                let mut split = false;
                while let Some((start, end, url, alt)) = inline_image(rest) {
                    split = true;
                    if !rest[..start].trim().is_empty() {
                        text.push(&rest[..start]);
                    }
                    flush(&mut text, &mut parts);
                    parts.push(BodyPart::Media { url, alt });
                    rest = &rest[end..];
                }
                if !split || !rest.trim().is_empty() {
                    text.push(rest);
                }
            }
        }
    }
    flush(&mut text, &mut parts);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATTACHMENT: &str = "https://github.com/user-attachments/assets/inbox-demo.png";

    #[test]
    fn only_github_attachment_and_content_hosts_count_as_media() {
        assert!(is_inbox_media_url(ATTACHMENT));
        assert!(is_inbox_media_url(
            "https://private-user-images.githubusercontent.com/1/a.png?jwt=x"
        ));
        assert!(is_inbox_media_url(
            "https://github.com/acme/web/assets/12345/abc"
        ));
        assert!(!is_inbox_media_url(
            "https://github.com/acme/web/assets/abc/def"
        ));
        assert!(!is_inbox_media_url(
            "http://github.com/user-attachments/assets/a"
        ));
        assert!(!is_inbox_media_url(
            "https://evil.example/user-attachments/a"
        ));
        assert!(!is_inbox_media_url(
            "https://me@github.com/user-attachments/a"
        ));
        assert!(!is_inbox_media_url(
            "https://me@raw.githubusercontent.com/a/b.png"
        ));
        assert!(is_inbox_media_url(
            "https://raw.githubusercontent.com/a/%2E%2E/b"
        ));
        assert!(!is_inbox_media_url(
            "https://githubusercontent.com.evil.example/a"
        ));
    }

    #[test]
    fn media_sniffing_tells_images_from_videos_and_refuses_the_rest() {
        assert_eq!(
            sniff_media(b"\x89PNG\r\n\x1a\n...."),
            Some(MediaKind::Image("image/png"))
        );
        assert_eq!(
            sniff_media(b"\0\0\0\x18ftypisom"),
            Some(MediaKind::Video("video/mp4"))
        );
        assert_eq!(
            sniff_media(b"\0\0\0\x18ftypqt  "),
            Some(MediaKind::Video("video/quicktime"))
        );
        assert_eq!(
            sniff_media(b"\x1a\x45\xdf\xa3rest"),
            Some(MediaKind::Video("video/webm"))
        );
        assert_eq!(
            sniff_media(b"\0\0\0\x18ftypavif"),
            Some(MediaKind::Image("image/avif"))
        );
        assert_eq!(sniff_media(b"plain text"), None);
    }

    #[test]
    fn bodies_split_media_lines_from_markdown_and_drop_images_from_other_hosts() {
        let body = format!(
            "## Review\n\nKeep focus.\n\n![Sidebar]({ATTACHMENT})\n<img width=\"40\" src=\"{ATTACHMENT}\" alt=\"Shot\">\n{ATTACHMENT}\n![tracker](https://evil.example/p.png)\n[docs](https://example.com)\n```\n![in code]({ATTACHMENT})\n```\ntail"
        );
        assert_eq!(
            body_parts(&body),
            [
                BodyPart::Markdown("## Review\n\nKeep focus.\n".into()),
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "Sidebar".into()
                },
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "Shot".into()
                },
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: String::new()
                },
                BodyPart::Markdown(format!(
                    "[docs](https://example.com)\n```\n![in code]({ATTACHMENT})\n```\ntail"
                )),
            ]
        );
    }

    #[test]
    fn an_image_mid_paragraph_breaks_the_text_around_it() {
        let body = format!(
            "Before ![shot]({ATTACHMENT}) after <img src=\"{ATTACHMENT}\" alt=\"two\"> end\nnot `![code]({ATTACHMENT})` here ![x](https://evil.example/p.png) done"
        );
        assert_eq!(
            body_parts(&body),
            [
                BodyPart::Markdown("Before ".into()),
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "shot".into()
                },
                BodyPart::Markdown(" after ".into()),
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "two".into()
                },
                BodyPart::Markdown(format!(
                    " end\nnot `![code]({ATTACHMENT})` here ![x](https://evil.example/p.png) done"
                )),
            ]
        );
    }

    #[test]
    fn two_images_on_one_line_both_show() {
        let body = format!("![a]({ATTACHMENT}) ![b]({ATTACHMENT})");
        assert_eq!(
            body_parts(&body),
            [
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "a".into()
                },
                BodyPart::Media {
                    url: ATTACHMENT.into(),
                    alt: "b".into()
                },
            ]
        );
    }

    #[test]
    fn avatars_prefer_the_given_url_then_github_by_login() {
        assert_eq!(avatar_url("github", "x", " https://a/b "), "https://a/b");
        assert_eq!(
            avatar_url("github", "dependabot[bot]", ""),
            "https://avatars.githubusercontent.com/dependabot%5Bbot%5D?s=64"
        );
        assert_eq!(avatar_url("gitlab", "x", ""), "");
        assert_eq!(avatar_url("github", " ", ""), "");
        assert_eq!(initial(" ada"), "A");
        assert_eq!(initial(""), "?");
    }
}
