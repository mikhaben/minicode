pub const PLAYER_SCHEME: &str = "minicodevideo";
pub const PLAYER_URL: &str = "minicodevideo://localhost/player";
pub const CLIP_PATH: &str = "/clip";
pub const PLAYBACK_FAILED: &str = "minicode:video-error";

pub const PLAYER_CSP: &str = "default-src 'none'; media-src minicodevideo:; \
    style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Player,
    Clip,
    Missing,
}

pub fn route(method: &str, path: &str) -> Route {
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
    Part { start: usize, end: usize },
    Unsatisfiable,
}

pub fn served_range(range: Option<&str>, total: usize) -> Served {
    let Some(spec) = range.and_then(|range| range.trim().strip_prefix("bytes=")) else {
        return Served::Whole;
    };
    if spec.contains(',') {
        return Served::Whole;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return Served::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    let parsed = |text: &str| text.parse::<usize>().ok();
    let (start, end) = match (first.is_empty(), last.is_empty()) {
        (true, true) => return Served::Whole,
        (true, false) => match parsed(last) {
            Some(0) => return Served::Unsatisfiable,
            Some(suffix) => (total.saturating_sub(suffix), total.saturating_sub(1)),
            None => return Served::Whole,
        },
        (false, open) => {
            let Some(start) = parsed(first) else {
                return Served::Whole;
            };
            let end = if open {
                Some(total.saturating_sub(1))
            } else {
                parsed(last).map(|end| end.min(total.saturating_sub(1)))
            };
            match end {
                Some(end) if end >= start => (start, end),
                Some(_) if start < total => return Served::Whole,
                Some(_) => return Served::Unsatisfiable,
                None => return Served::Whole,
            }
        }
    };
    if total == 0 || start >= total {
        return Served::Unsatisfiable;
    }
    Served::Part { start, end }
}

pub fn player_page(mime: &str, background: &str) -> String {
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>html,body{{margin:0;height:100%;background:{background};overflow:hidden}}video{{display:block;width:100%;height:100%;object-fit:contain;background:{background}}}</style></head><body><video controls autoplay playsinline preload="auto"><source src="{PLAYER_SCHEME}://localhost{CLIP_PATH}" type="{mime}"></video><script>(function(){{var v=document.querySelector("video"),s=v.querySelector("source"),f=function(){{if(window.ipc)window.ipc.postMessage("{PLAYBACK_FAILED}");}};v.addEventListener("error",f);s.addEventListener("error",f);}})();</script></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_request_serves_the_inclusive_bytes_it_names() {
        assert_eq!(
            served_range(Some("bytes=0-1"), 100),
            Served::Part { start: 0, end: 1 }
        );
        assert_eq!(
            served_range(Some("bytes=10-"), 100),
            Served::Part { start: 10, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=-10"), 100),
            Served::Part { start: 90, end: 99 }
        );
        assert_eq!(
            served_range(Some("bytes=50-500"), 100),
            Served::Part { start: 50, end: 99 },
            "an end past the clip clamps to its last byte"
        );
        assert_eq!(
            served_range(Some("bytes=-500"), 100),
            Served::Part { start: 0, end: 99 }
        );
    }

    #[test]
    fn a_range_past_the_clip_is_refused_and_an_unreadable_one_serves_it_whole() {
        assert_eq!(served_range(Some("bytes=100-"), 100), Served::Unsatisfiable);
        assert_eq!(
            served_range(Some("bytes=100-120"), 100),
            Served::Unsatisfiable
        );
        assert_eq!(served_range(Some("bytes=-0"), 100), Served::Unsatisfiable);
        assert_eq!(served_range(Some("bytes=0-0"), 0), Served::Unsatisfiable);
        assert_eq!(served_range(None, 100), Served::Whole);
        assert_eq!(served_range(Some("items=0-1"), 100), Served::Whole);
        assert_eq!(served_range(Some("bytes=0-1,5-6"), 100), Served::Whole);
        assert_eq!(served_range(Some("bytes=x-1"), 100), Served::Whole);
        assert_eq!(served_range(Some("bytes=9-3"), 100), Served::Whole);
    }

    #[test]
    fn the_player_serves_only_its_page_and_clip_and_loads_nothing_else() {
        assert_eq!(route("GET", "/player"), Route::Player);
        assert_eq!(route("GET", CLIP_PATH), Route::Clip);
        assert_eq!(route("POST", CLIP_PATH), Route::Missing);
        assert_eq!(route("GET", "/other"), Route::Missing);
        assert!(allows_navigation(PLAYER_URL));
        assert!(!allows_navigation(
            "https://github.com/user-attachments/assets/1"
        ));
        assert!(!allows_navigation("minicodevideo://localhost/clip"));
        assert!(PLAYER_CSP.contains("media-src minicodevideo:;"));
        assert!(!PLAYER_CSP.contains("http"));
        assert!(!PLAYER_CSP.contains("connect-src"));
    }

    #[test]
    fn the_page_plays_the_served_clip_as_its_kind_and_reports_a_failure() {
        let page = player_page("video/quicktime", "rgb(1 2 3 / 1)");
        assert!(
            page.contains("<video controls autoplay playsinline"),
            "{page}"
        );
        assert!(
            page.contains(
                r#"<source src="minicodevideo://localhost/clip" type="video/quicktime">"#
            ),
            "{page}"
        );
        assert!(page.contains(&format!("postMessage(\"{PLAYBACK_FAILED}\")")));
        assert!(page.contains("background:rgb(1 2 3 / 1)"));
    }
}
