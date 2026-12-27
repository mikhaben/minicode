use super::controls::{PLAYER_BODY, PLAYER_CSS, PLAYER_JS};

pub const PLAYER_SCHEME: &str = "minicodevideo";
pub const PLAYER_URL: &str = "minicodevideo://localhost/player";
pub const CLIP_PATH: &str = "/clip";
pub const PLAYBACK_FAILED: &str = "minicode:video-error";
pub const MAX_RANGE_CHUNK: u64 = 2 * 1024 * 1024;

pub const PLAYER_CSP: &str = "default-src 'none'; media-src minicodevideo:; \
    style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Player,
    Clip,
    ClipHead,
    Missing,
}

pub fn route(method: &str, path: &str) -> Route {
    if method.eq_ignore_ascii_case("HEAD") {
        return if path == CLIP_PATH {
            Route::ClipHead
        } else {
            Route::Missing
        };
    }
    if !method.eq_ignore_ascii_case("GET") {
        return Route::Missing;
    }
    match path {
        "/player" => Route::Player,
        CLIP_PATH => Route::Clip,
        _ => Route::Missing,
    }
}

pub fn allows_navigation(url: &str) -> bool {
    url == PLAYER_URL
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    Whole,
    Part { start: u64, end: u64 },
    Unsatisfiable,
}

fn bounded_fallback(total: u64, max_chunk: Option<u64>) -> Served {
    match max_chunk {
        Some(_) if total == 0 => Served::Unsatisfiable,
        Some(cap) if total > cap => Served::Part {
            start: 0,
            end: cap.saturating_sub(1),
        },
        _ => Served::Whole,
    }
}

pub fn served_range(range: Option<&str>, total: u64, max_chunk: Option<u64>) -> Served {
    let Some(spec) = range.and_then(|range| range.trim().strip_prefix("bytes=")) else {
        return bounded_fallback(total, max_chunk);
    };
    if spec.contains(',') {
        return bounded_fallback(total, max_chunk);
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return bounded_fallback(total, max_chunk);
    };
    let (first, last) = (first.trim(), last.trim());
    let parsed = |text: &str| text.parse::<u64>().ok();
    let (start, mut end) = match (first.is_empty(), last.is_empty()) {
        (true, true) => return bounded_fallback(total, max_chunk),
        (true, false) => match parsed(last) {
            Some(0) => return Served::Unsatisfiable,
            Some(suffix) => (total.saturating_sub(suffix), total.saturating_sub(1)),
            None => return bounded_fallback(total, max_chunk),
        },
        (false, open) => {
            let Some(start) = parsed(first) else {
                return bounded_fallback(total, max_chunk);
            };
            let end = if open {
                Some(total.saturating_sub(1))
            } else {
                parsed(last).map(|end| end.min(total.saturating_sub(1)))
            };
            match end {
                Some(end) if end >= start => (start, end),
                Some(_) if start < total => return bounded_fallback(total, max_chunk),
                Some(_) => return Served::Unsatisfiable,
                None => return bounded_fallback(total, max_chunk),
            }
        }
    };
    if total == 0 || start >= total {
        return Served::Unsatisfiable;
    }
    if let Some(cap) = max_chunk
        && cap > 0
    {
        end = end.min(start.saturating_add(cap - 1)).min(total - 1);
    }
    Served::Part { start, end }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoMeta {
    pub width: u32,
    pub height: u32,
    pub duration: f64,
}

pub fn parse_meta(message: &str) -> Option<VideoMeta> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if value.get("type")?.as_str()? != "minicode:video-meta" {
        return None;
    }
    let width = value.get("width")?.as_u64()?.try_into().ok()?;
    let height = value.get("height")?.as_u64()?.try_into().ok()?;
    let duration = value
        .get("duration")
        .and_then(serde_json::Value::as_f64)
        .filter(|d| d.is_finite() && *d >= 0.)
        .unwrap_or(0.);
    Some(VideoMeta {
        width,
        height,
        duration,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerIpc {
    Failed(u64),
    Meta(VideoMeta),
    ToggleFullscreen,
    Close,
}

pub fn playback_error_message(code: u64) -> &'static str {
    match code {
        1 => "Playback was interrupted.",
        2 => "Could not read the video stream.",
        3 => "This video’s codec could not be decoded, or the file is damaged.",
        _ => "This video’s format or codec is unsupported, or the file is damaged.",
    }
}

pub fn parse_ipc(message: &str) -> Option<PlayerIpc> {
    if message == PLAYBACK_FAILED {
        return Some(PlayerIpc::Failed(0));
    }
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    match value.get("type")?.as_str()? {
        PLAYBACK_FAILED => Some(PlayerIpc::Failed(
            value
                .get("code")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
        )),
        "minicode:video-meta" => Some(PlayerIpc::Meta(parse_meta(message)?)),
        "minicode:video-fullscreen" => Some(PlayerIpc::ToggleFullscreen),
        "minicode:video-close" => Some(PlayerIpc::Close),
        _ => None,
    }
}

pub fn format_duration(seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds <= 0. {
        return None;
    }
    let total = seconds.round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        Some(format!("{hours}:{minutes:02}:{secs:02}"))
    } else {
        Some(format!("{minutes}:{secs:02}"))
    }
}

pub fn player_page(mime: &str, background: &str, accent: &str) -> String {
    let src = format!("{PLAYER_SCHEME}://localhost{CLIP_PATH}");
    let body = PLAYER_BODY
        .replace("__SRC__", &src)
        .replace("__MIME__", mime);
    let script = PLAYER_JS.replace("__ERR__", PLAYBACK_FAILED);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>:root{{--stage-bg:{background};--accent:{accent};}}{PLAYER_CSS}</style></head><body>{body}<script>{script}</script></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_request_serves_the_inclusive_bytes_it_names_and_caps_chunks() {
        assert_eq!(
            served_range(Some("bytes=0-1"), 100, None),
            Served::Part { start: 0, end: 1 }
        );
        assert_eq!(
            served_range(Some("bytes=10-"), 100, None),
            Served::Part { start: 10, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=-10"), 100, None),
            Served::Part { start: 90, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=50-500"), 100, None),
            Served::Part { start: 50, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=-500"), 100, None),
            Served::Part { start: 0, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=0-"), 10_000_000, Some(MAX_RANGE_CHUNK)),
            Served::Part {
                start: 0,
                end: MAX_RANGE_CHUNK - 1
            }
        );
    }

    #[test]
    fn uncapped_ranges_refuse_out_of_bounds_and_serve_whole_on_unreadable_headers() {
        assert_eq!(
            served_range(Some("bytes=100-"), 100, None),
            Served::Unsatisfiable
        );
        assert_eq!(
            served_range(Some("bytes=100-120"), 100, None),
            Served::Unsatisfiable
        );
        assert_eq!(
            served_range(Some("bytes=-0"), 100, None),
            Served::Unsatisfiable
        );
        assert_eq!(
            served_range(Some("bytes=0-0"), 0, None),
            Served::Unsatisfiable
        );
        assert_eq!(served_range(None, 100, None), Served::Whole);
        assert_eq!(served_range(Some("items=0-1"), 100, None), Served::Whole);
        assert_eq!(
            served_range(Some("bytes=0-1,5-6"), 100, None),
            Served::Whole
        );
        assert_eq!(served_range(Some("bytes=x-1"), 100, None), Served::Whole);
        assert_eq!(served_range(Some("bytes=9-3"), 100, None), Served::Whole);
    }

    #[test]
    fn a_capped_source_never_serves_whole_for_missing_or_malformed_ranges_above_the_cap() {
        let large = MAX_RANGE_CHUNK * 10;
        let expected = Served::Part {
            start: 0,
            end: MAX_RANGE_CHUNK - 1,
        };
        for header in [
            None,
            Some("items=0-1"),
            Some("bytes=0-1,5-6"),
            Some("bytes=x-1"),
            Some("bytes=9-3"),
            Some("bytes=-"),
        ] {
            assert_eq!(
                served_range(header, large, Some(MAX_RANGE_CHUNK)),
                expected,
                "{header:?}"
            );
        }
        assert_eq!(
            served_range(Some("bytes=100-"), 100, Some(MAX_RANGE_CHUNK)),
            Served::Unsatisfiable
        );
        assert_eq!(
            served_range(None, 0, Some(MAX_RANGE_CHUNK)),
            Served::Unsatisfiable
        );
    }

    #[test]
    fn the_player_routes_and_metadata_parse_cleanly() {
        assert_eq!(route("GET", "/player"), Route::Player);
        assert_eq!(route("GET", CLIP_PATH), Route::Clip);
        assert_eq!(route("HEAD", CLIP_PATH), Route::ClipHead);
        assert_eq!(route("POST", CLIP_PATH), Route::Missing);
        assert_eq!(route("GET", "/other"), Route::Missing);
        assert!(allows_navigation(PLAYER_URL));
        assert!(!allows_navigation(
            "https://github.com/user-attachments/assets/1"
        ));
        assert!(!allows_navigation("minicodevideo://localhost/clip"));
        assert!(!allows_navigation("file:///tmp/a.mp4"));
        assert!(PLAYER_CSP.contains("media-src minicodevideo:;"));
        assert!(!PLAYER_CSP.contains("http"));
        assert!(!PLAYER_CSP.contains("connect-src"));
        let page = player_page("video/quicktime", "rgb(1 2 3)", "rgb(64 140 255)");
        assert!(
            page.contains("<video id=\"video\" autoplay playsinline preload=\"metadata\">"),
            "{page}"
        );
        assert!(!page.contains("<video controls"), "{page}");
        assert!(
            page.contains(
                r#"<source id="source" src="minicodevideo://localhost/clip" type="video/quicktime">"#
            ),
            "{page}"
        );
        for required in [
            "id=\"btn-play\"",
            "id=\"btn-back\"",
            "id=\"btn-fwd\"",
            "id=\"seek\"",
            "id=\"btn-mute\"",
            "id=\"volume\"",
            "id=\"time-readout\"",
            "id=\"btn-speed\"",
            "id=\"speed-menu\"",
            "id=\"btn-fs\"",
            "--stage-bg:rgb(1 2 3)",
            "--accent:rgb(64 140 255)",
            PLAYBACK_FAILED,
        ] {
            assert!(page.contains(required), "missing {required}");
        }
        assert_eq!(parse_ipc(PLAYBACK_FAILED), Some(PlayerIpc::Failed(0)));
        assert_eq!(
            parse_ipc(r#"{"type":"minicode:video-error","code":3}"#),
            Some(PlayerIpc::Failed(3))
        );
        assert_eq!(
            parse_ipc(r#"{"type":"minicode:video-fullscreen"}"#),
            Some(PlayerIpc::ToggleFullscreen)
        );
        assert_eq!(
            parse_ipc(r#"{"type":"minicode:video-close"}"#),
            Some(PlayerIpc::Close)
        );
        assert_eq!(
            parse_meta(
                r#"{"type":"minicode:video-meta","width":1920,"height":1080,"duration":65.4}"#
            ),
            Some(VideoMeta {
                width: 1920,
                height: 1080,
                duration: 65.4
            })
        );
        assert_eq!(format_duration(65.4).as_deref(), Some("1:05"));
        assert_eq!(format_duration(3661.).as_deref(), Some("1:01:01"));
        assert_eq!(format_duration(0.), None);
        if let Ok(out) = std::env::var("MINICODE_VIDEO_PLAYER_HTML_OUT") {
            let exported = player_page("video/quicktime", "rgb(14 16 20)", "rgb(74 158 255)");
            std::fs::write(out, exported).expect("export player html");
        }
    }
}
