const IMAGE_EXTENSIONS: [&str; 8] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp", ".ico",
];

const VIDEO_EXTENSIONS: [(&str, &str); 4] = [
    (".mp4", "video/mp4"),
    (".m4v", "video/mp4"),
    (".mov", "video/quicktime"),
    (".webm", "video/webm"),
];

const MARKDOWN_EXTENSIONS: [&str; 3] = [".md", ".mdx", ".markdown"];
const HTML_EXTENSIONS: [&str; 2] = [".html", ".htm"];

const KNOWN_UNSUPPORTED_BINARY_EXTENSIONS: [&str; 48] = [
    ".dmg", ".pkg", ".iso", ".img", ".zip", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".7z", ".rar",
    ".app", ".exe", ".msi", ".deb", ".rpm", ".apk", ".ipa", ".pdf", ".bin", ".o", ".a", ".so",
    ".dylib", ".dll", ".wasm", ".class", ".jar", ".pyc", ".sqlite", ".db", ".ttf", ".otf", ".woff",
    ".woff2", ".mp3", ".wav", ".flac", ".aac", ".ogg", ".m4a", ".psd", ".ai", ".sketch", ".fig",
    ".docx", ".xlsx",
];

const SIGNATURES: [(&[u8], &str); 5] = [
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"GIF8", "image/gif"),
    (b"BM", "image/bmp"),
    (b"\x00\x00\x01\x00", "image/x-icon"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DocumentPreviewKind {
    Markdown,
    Svg,
    Html,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentViewMode {
    Preview,
    Source,
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn extension(path: &str) -> Option<String> {
    let name = basename(path).to_lowercase();
    let dot = name.rfind('.')?;
    Some(name[dot..].to_owned())
}

pub fn is_image_path(path: &str) -> bool {
    extension(path)
        .as_deref()
        .is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext))
}

pub fn video_mime_for_path(path: &str) -> Option<&'static str> {
    let ext = extension(path)?;
    VIDEO_EXTENSIONS
        .iter()
        .find_map(|(candidate, mime)| (*candidate == ext).then_some(*mime))
}

pub fn is_video_path(path: &str) -> bool {
    video_mime_for_path(path).is_some()
}

pub fn document_preview_kind(path: &str) -> Option<DocumentPreviewKind> {
    let ext = extension(path)?;
    if ext == ".svg" {
        return Some(DocumentPreviewKind::Svg);
    }
    if MARKDOWN_EXTENSIONS.contains(&ext.as_str()) {
        return Some(DocumentPreviewKind::Markdown);
    }
    if HTML_EXTENSIONS.contains(&ext.as_str()) {
        return Some(DocumentPreviewKind::Html);
    }
    None
}

pub fn default_document_view_mode(kind: DocumentPreviewKind) -> DocumentViewMode {
    match kind {
        DocumentPreviewKind::Markdown | DocumentPreviewKind::Html => DocumentViewMode::Preview,
        DocumentPreviewKind::Svg => DocumentViewMode::Source,
    }
}

pub fn local_file_url(path: &std::path::Path) -> Result<String, String> {
    url::Url::from_file_path(path)
        .map(String::from)
        .map_err(|()| format!("{}: Path must be absolute", path.display()))
}

pub fn is_known_unsupported_binary_path(path: &str) -> bool {
    extension(path)
        .as_deref()
        .is_some_and(|ext| KNOWN_UNSUPPORTED_BINARY_EXTENSIONS.contains(&ext))
}

pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if let Some((_, mime)) = SIGNATURES
        .iter()
        .find(|(magic, _)| bytes.starts_with(magic))
    {
        return Some(mime);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..).is_some_and(|rest| rest.starts_with(b"WEBP")) {
        return Some("image/webp");
    }
    let avif =
        bytes.get(4..8) == Some(b"ftyp") && matches!(bytes.get(8..12), Some(b"avif" | b"avis"));
    avif.then_some("image/avif")
}
use super::editor_preflight::is_equal_or_inside;
use super::paths::{has_url_scheme, join_path, parent_path, path_key, percent_decoded, trim_slash};
use minicode_kernel::{js_space, js_trim};

pub fn sniff_document_image_mime(path: &str, bytes: &[u8]) -> Option<&'static str> {
    if let Some(mime) = sniff_image_mime(bytes) {
        return Some(mime);
    }
    if !basename(path).to_lowercase().ends_with(".svg") || bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).to_lowercase();
    text.match_indices("<svg")
        .any(|(at, _)| {
            text[at + 4..]
                .chars()
                .next()
                .is_some_and(|c| c == '>' || js_space(c))
        })
        .then_some("image/svg+xml")
}

fn foreign_image_reference(value: &str) -> bool {
    has_url_scheme(value)
        || value.starts_with("//")
        || value.starts_with('~')
        || value.contains(['\\', '\0'])
}

pub fn resolve_document_image(src: &str, document_path: &str, root: &str) -> Option<String> {
    let value = js_trim(src);
    if value.is_empty()
        || document_path.is_empty()
        || root.is_empty()
        || js_trim(root) == "~"
        || foreign_image_reference(value)
    {
        return None;
    }
    let value = value.split(['?', '#']).next()?;
    let value = percent_decoded(value)?;
    if value.is_empty() || foreign_image_reference(&value) {
        return None;
    }
    let base = trim_slash(root);
    let path = join_path(
        if value.starts_with('/') {
            base
        } else {
            parent_path(document_path)
        },
        &value,
    );
    if !is_equal_or_inside(&path, base) || path_key(&path) == path_key(base) {
        return None;
    }
    (is_image_path(&path) || path.to_lowercase().ends_with(".svg")).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_paths_match_supported_containers_only() {
        assert_eq!(video_mime_for_path("/a/demo.mp4"), Some("video/mp4"));
        assert_eq!(video_mime_for_path("/a/demo.M4V"), Some("video/mp4"));
        assert_eq!(video_mime_for_path("/a/demo.mov"), Some("video/quicktime"));
        assert_eq!(video_mime_for_path("/a/demo.WebM"), Some("video/webm"));
        assert_eq!(video_mime_for_path("/a/demo.png"), None);
        assert_eq!(video_mime_for_path("/a/demo.dmg"), None);
        assert!(is_video_path("/a/my clip.mp4"));
        assert!(!is_video_path("/a/notes.md"));
    }

    #[test]
    fn document_preview_kinds_and_defaults_cover_markdown_svg_and_html() {
        assert_eq!(
            document_preview_kind("/a/README.MD"),
            Some(DocumentPreviewKind::Markdown)
        );
        assert_eq!(
            document_preview_kind("/a/icon.svg"),
            Some(DocumentPreviewKind::Svg)
        );
        assert_eq!(
            document_preview_kind("/a/report.html"),
            Some(DocumentPreviewKind::Html)
        );
        assert_eq!(
            document_preview_kind("/a/index.HTM"),
            Some(DocumentPreviewKind::Html)
        );
        assert_eq!(document_preview_kind("/a/notes.txt"), None);
        assert_eq!(
            default_document_view_mode(DocumentPreviewKind::Markdown),
            DocumentViewMode::Preview
        );
        assert_eq!(
            default_document_view_mode(DocumentPreviewKind::Svg),
            DocumentViewMode::Source
        );
        assert_eq!(
            default_document_view_mode(DocumentPreviewKind::Html),
            DocumentViewMode::Preview
        );
    }

    #[test]
    fn local_file_url_encodes_reserved_and_unicode_characters_and_rejects_relative_paths() {
        let encoded = local_file_url(std::path::Path::new(
            "/Users/demo/my folder/a #1 %20 ? café.html",
        ))
        .expect("encoded file url");
        assert_eq!(
            encoded,
            "file:///Users/demo/my%20folder/a%20%231%20%2520%20%3F%20caf%C3%A9.html"
        );
        assert!(local_file_url(std::path::Path::new("relative/index.html")).is_err());
    }

    #[test]
    fn known_unsupported_binaries_exclude_text_images_videos_and_documents() {
        for binary in ["/a/installer.dmg", "/a/pkg.ZIP", "/a/doc.pdf", "/a/out.bin"] {
            assert!(is_known_unsupported_binary_path(binary), "{binary}");
        }
        for other in [
            "/a/notes.unregistered",
            "/a/LICENSE",
            "/a/.env",
            "/a/icon.svg",
            "/a/report.html",
            "/a/README.md",
            "/a/photo.png",
            "/a/clip.mp4",
        ] {
            assert!(!is_known_unsupported_binary_path(other), "{other}");
        }
    }
}
