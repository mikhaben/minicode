const IMAGE_EXTENSIONS: [&str; 8] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp", ".ico",
];

const SIGNATURES: [(&[u8], &str); 5] = [
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"GIF8", "image/gif"),
    (b"BM", "image/bmp"),
    (b"\x00\x00\x01\x00", "image/x-icon"),
];

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

pub fn is_image_path(path: &str) -> bool {
    let name = basename(path).to_lowercase();
    name.rfind('.')
        .is_some_and(|dot| IMAGE_EXTENSIONS.contains(&&name[dot..]))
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
