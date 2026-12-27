use minicode_protocol::sessions::AttachmentKind;

pub const MAX_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;

const OCTET_STREAM: &str = "application/octet-stream";

const MIME_BY_EXT: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("bmp", "image/bmp"),
    ("ico", "image/x-icon"),
    ("svg", "image/svg+xml"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("avif", "image/avif"),
    ("mp3", "audio/mpeg"),
    ("wav", "audio/wav"),
    ("m4a", "audio/mp4"),
    ("aac", "audio/aac"),
    ("ogg", "audio/ogg"),
    ("flac", "audio/flac"),
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("markdown", "text/markdown"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("xml", "application/xml"),
    ("json", "application/json"),
    ("yaml", "text/yaml"),
    ("yml", "text/yaml"),
    ("toml", "application/toml"),
    ("rtf", "application/rtf"),
    ("doc", "application/msword"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("xls", "application/vnd.ms-excel"),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("ppt", "application/vnd.ms-powerpoint"),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("zip", "application/zip"),
    ("gz", "application/gzip"),
    ("tar", "application/x-tar"),
    ("ts", "text/plain"),
    ("tsx", "text/plain"),
    ("js", "text/javascript"),
    ("jsx", "text/plain"),
    ("mjs", "text/javascript"),
    ("cjs", "text/javascript"),
    ("css", "text/css"),
    ("rs", "text/plain"),
    ("py", "text/x-python"),
    ("go", "text/plain"),
    ("java", "text/plain"),
    ("kt", "text/plain"),
    ("swift", "text/plain"),
    ("c", "text/plain"),
    ("h", "text/plain"),
    ("cc", "text/plain"),
    ("cpp", "text/plain"),
    ("hpp", "text/plain"),
    ("cs", "text/plain"),
    ("rb", "text/plain"),
    ("php", "text/plain"),
    ("sh", "text/plain"),
    ("zsh", "text/plain"),
    ("bash", "text/plain"),
    ("sql", "application/sql"),
    ("graphql", "application/graphql"),
];

const TEXT_EXTS: &[&str] = &[
    "txt", "md", "rst", "log", "cfg", "ini", "env", "lock", "gradle", "cmake", "mk", "vue",
    "svelte", "astro", "scss", "sass", "less", "lua", "r", "jl", "ex", "exs", "erl", "hs", "ml",
    "clj", "scala", "groovy", "dart", "nim", "zig", "proto", "graphqls",
];

const ARCHIVE_EXTS: &[&str] = &["zip", "tar", "gz", "tgz", "rar", "7z"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentCategory {
    Image,
    Video,
    Audio,
    Archive,
    File,
}

impl AttachmentCategory {
    pub fn name(self) -> &'static str {
        match self {
            AttachmentCategory::Image => "image",
            AttachmentCategory::Video => "video",
            AttachmentCategory::Audio => "audio",
            AttachmentCategory::Archive => "archive",
            AttachmentCategory::File => "file",
        }
    }
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    trimmed
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed)
}

pub fn attachment_extension(name: &str) -> String {
    let base = basename(name).to_lowercase();
    match base.rfind('.') {
        Some(dot) if dot > 0 && dot < base.len() - 1 => base[dot + 1..].to_string(),
        _ => String::new(),
    }
}

pub fn mime_from_name(name: &str) -> &'static str {
    let ext = attachment_extension(name);
    MIME_BY_EXT
        .iter()
        .find(|(known, _)| *known == ext)
        .map(|(_, mime)| *mime)
        .unwrap_or(if TEXT_EXTS.contains(&ext.as_str()) {
            "text/plain"
        } else {
            OCTET_STREAM
        })
}

pub fn attachment_mime(name: &str, reported: Option<&str>) -> String {
    let from_name = mime_from_name(name);
    match reported {
        Some(reported)
            if !reported.is_empty() && reported != OCTET_STREAM && from_name == OCTET_STREAM =>
        {
            reported.to_string()
        }
        _ => from_name.to_string(),
    }
}

pub fn attachment_category(name: &str, mime_type: &str) -> AttachmentCategory {
    let mime = attachment_mime(name, Some(mime_type));
    if mime.starts_with("image/") {
        return AttachmentCategory::Image;
    }
    if mime.starts_with("audio/") {
        return AttachmentCategory::Audio;
    }
    if mime.starts_with("video/") {
        return AttachmentCategory::Video;
    }
    let lower = name.to_lowercase();
    let archive = lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ARCHIVE_EXTS.contains(&ext));
    if archive {
        AttachmentCategory::Archive
    } else {
        AttachmentCategory::File
    }
}

fn to_fixed_one(value: f64) -> String {
    let tenths = (value * 10.).floor() + f64::from(u8::from((value * 10.).fract() >= 0.5));
    format!("{:.1}", tenths / 10.)
}

pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KB", "MB", "GB"];
    let mut size = bytes as f64 / 1024.;
    let mut unit = 0;
    while size >= 1024. && unit < units.len() - 1 {
        size /= 1024.;
        unit += 1;
    }
    let shown = if size < 10. {
        to_fixed_one(size)
    } else {
        format!("{}", size.round())
    };
    format!("{shown} {}", units[unit])
}

pub fn attachment_meta(name: &str, size: u64) -> String {
    let ext: String = attachment_extension(name)
        .to_uppercase()
        .chars()
        .take(5)
        .collect();
    let ext = if ext.is_empty() { "FILE".into() } else { ext };
    format!("{ext} · {}", format_file_size(size))
}

pub const MAX_ATTACHMENTS: usize = 20;

const SKIP_NAMES: &[&str] = &[".ds_store", "thumbs.db", "desktop.ini"];

pub fn is_skipped_attachment_name(name: &str) -> bool {
    SKIP_NAMES.contains(&basename(name).to_lowercase().as_str())
}

pub fn kind_from_mime(mime_type: &str) -> AttachmentKind {
    if mime_type.starts_with("image/") {
        AttachmentKind::Image
    } else if mime_type.starts_with("audio/") {
        AttachmentKind::Audio
    } else {
        AttachmentKind::File
    }
}

pub fn fallback_attachment_name(mime_type: &str) -> &'static str {
    match mime_type {
        "image/png" => "image.png",
        "image/jpeg" | "image/jpg" => "image.jpg",
        "image/gif" => "image.gif",
        "image/webp" => "image.webp",
        _ if mime_type.starts_with("image/") => "image",
        _ if mime_type.starts_with("audio/") => "audio",
        _ => "attachment",
    }
}

pub trait Attachable {
    fn id(&self) -> &str;
    fn path(&self) -> Option<&str>;
}

fn unique_attachments<T: Attachable + Clone>(existing: &[T], incoming: &[T]) -> Vec<T> {
    let mut next = existing.to_vec();
    for file in incoming {
        let duplicate = next.iter().any(|item| {
            matches!((item.path(), file.path()), (Some(a), Some(b)) if a == b)
                || item.id() == file.id()
        });
        if !duplicate {
            next.push(file.clone());
        }
    }
    next
}

pub fn merge_attachments<T: Attachable + Clone>(existing: &[T], incoming: &[T]) -> Vec<T> {
    let mut merged = unique_attachments(existing, incoming);
    merged.truncate(MAX_ATTACHMENTS);
    merged
}

pub fn attachment_limit_warning<T: Attachable + Clone>(
    existing: &[T],
    incoming: &[T],
    accepted: &[T],
) -> Option<String> {
    let actual = unique_attachments(existing, incoming).len();
    (actual > MAX_ATTACHMENTS).then(|| {
        format!(
            "Attached {} of {} new files ({} total); attachments={MAX_ATTACHMENTS}, asked for {actual}.",
            accepted.len() - existing.len(),
            actual - existing.len(),
            accepted.len()
        )
    })
}

pub fn attachment_size_error<'a>(
    files: impl IntoIterator<Item = (&'a str, u64)>,
) -> Option<String> {
    let files: Vec<(&str, u64)> = files.into_iter().collect();
    let count = files.len();
    files
        .iter()
        .find(|(_, size)| *size > MAX_ATTACHMENT_BYTES)
        .map(|(name, size)| {
            format!(
                "Attached 0 of {count} files; blob_upload_bytes={MAX_ATTACHMENT_BYTES}, asked for {size} ({name})."
            )
        })
}

#[cfg(test)]
mod draft_tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Draft {
        id: String,
        path: Option<String>,
    }

    impl Attachable for Draft {
        fn id(&self) -> &str {
            &self.id
        }

        fn path(&self) -> Option<&str> {
            self.path.as_deref()
        }
    }

    fn at(id: usize, path: &str) -> Draft {
        Draft {
            id: id.to_string(),
            path: Some(path.into()),
        }
    }

    #[test]
    fn the_same_file_attached_twice_stays_once() {
        let merged = merge_attachments(&[at(1, "/a.png")], &[at(2, "/a.png"), at(3, "/b.png")]);
        assert_eq!(merged, [at(1, "/a.png"), at(3, "/b.png")]);
    }

    #[test]
    fn files_past_the_limit_are_left_out_and_named() {
        let existing: Vec<Draft> = (0..19).map(|id| at(id, &format!("/{id}"))).collect();
        let incoming = [at(19, "/19"), at(20, "/20"), at(21, "/21")];
        let accepted = merge_attachments(&existing, &incoming);
        assert_eq!(accepted.len(), MAX_ATTACHMENTS);
        assert_eq!(
            attachment_limit_warning(&existing, &incoming, &accepted).as_deref(),
            Some("Attached 1 of 3 new files (20 total); attachments=20, asked for 22.")
        );
        assert_eq!(attachment_limit_warning(&[], &incoming, &incoming), None);
    }

    #[test]
    fn one_file_over_the_upload_size_refuses_the_whole_batch() {
        assert_eq!(
            attachment_size_error([("small.txt", 3), ("huge.mov", MAX_ATTACHMENT_BYTES + 1)])
                .as_deref(),
            Some(
                "Attached 0 of 2 files; blob_upload_bytes=20971520, asked for 20971521 (huge.mov)."
            )
        );
        assert_eq!(
            attachment_size_error([("ok.txt", MAX_ATTACHMENT_BYTES)]),
            None
        );
    }

    #[test]
    fn system_clutter_is_skipped_and_nameless_files_get_a_name() {
        assert!(is_skipped_attachment_name("/Users/x/.DS_Store"));
        assert!(!is_skipped_attachment_name("notes.txt"));
        assert_eq!(fallback_attachment_name("image/png"), "image.png");
        assert_eq!(fallback_attachment_name("image/heic"), "image");
        assert_eq!(kind_from_mime("audio/mpeg"), AttachmentKind::Audio);
    }
}
