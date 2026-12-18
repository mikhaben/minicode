mod page;

use std::borrow::Cow;
use std::collections::HashMap;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, Context, Global, IntoElement, ParentElement, Pixels, Render,
    SharedString, Size, Styled, Task, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, div, prelude::*, px, size,
};
use minicode_ui::theme::theme;
use wry::http::{Request, Response};
use wry::{NewWindowResponse, WebView, WebViewBuilder};

use crate::artifact_window::webview::{channel, not_found, rect};
use crate::video::{CANT_PLAY, Video};
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};
use page::{
    PLAYBACK_FAILED, PLAYER_CSP, PLAYER_SCHEME, PLAYER_URL, Route, Served, allows_navigation,
    player_page, route, served_range,
};

const WINDOW_WIDTH: f32 = 960.;
const WINDOW_HEIGHT: f32 = 540.;
const STATE_TEXT: TextStep = PX_13;
const STATE_PAD: f32 = 24.;

#[derive(Default)]
struct VideoPlayers(HashMap<String, WindowHandle<VideoPlayer>>);

impl Global for VideoPlayers {}

pub fn focus_open(key: &str, cx: &mut App) -> bool {
    cx.default_global::<VideoPlayers>()
        .0
        .get(key.trim())
        .copied()
        .is_some_and(|handle| {
            handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
        })
}

pub fn open_player(
    url: &str,
    name: &str,
    video: Video,
    on_failed: impl Fn(&mut App) + 'static,
    cx: &mut App,
) -> Result<(), String> {
    if focus_open(url, cx) {
        return Ok(());
    }
    let key = url.trim().to_owned();
    let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(name.to_owned())),
                    ..TitlebarOptions::default()
                }),
                focus: true,
                show: true,
                ..WindowOptions::default()
            },
            move |window, cx| cx.new(|cx| VideoPlayer::new(video, on_failed, window, cx)),
        )
        .map_err(|error| error.to_string())?;
    cx.default_global::<VideoPlayers>().0.insert(key, handle);
    Ok(())
}

fn css_color(color: gpui::Rgba) -> String {
    format!(
        "rgb({} {} {})",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

fn respond(video: &Video, page: &str, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    match route(request.method().as_str(), request.uri().path()) {
        Route::Missing => not_found(),
        Route::Player => Response::builder()
            .status(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", PLAYER_CSP)
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(page.as_bytes().to_vec()))
            .unwrap_or_else(|_| not_found()),
        Route::Clip => {
            let total = video.bytes.len();
            let range = request
                .headers()
                .get("Range")
                .and_then(|value| value.to_str().ok());
            let clip = Response::builder()
                .header("Content-Type", video.mime)
                .header("Accept-Ranges", "bytes")
                .header("Cache-Control", "no-store");
            match served_range(range, total) {
                Served::Whole => clip
                    .status(200)
                    .header("Content-Length", total)
                    .body(Cow::Owned(video.bytes.to_vec())),
                Served::Part { start, end } => clip
                    .status(206)
                    .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .header("Content-Length", end - start + 1)
                    .body(Cow::Owned(video.bytes[start..=end].to_vec())),
                Served::Unsatisfiable => clip
                    .status(416)
                    .header("Content-Range", format!("bytes */{total}"))
                    .body(Cow::Borrowed(&[][..])),
            }
            .unwrap_or_else(|_| not_found())
        }
    }
}

pub struct VideoPlayer {
    view: Option<WebView>,
    problem: Option<String>,
    fitted: Option<Size<Pixels>>,
    _failures: Task<()>,
}

impl VideoPlayer {
    fn new(
        video: Video,
        on_failed: impl Fn(&mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let background = theme(cx).bg.to_rgb();
        let page = player_page(video.mime, &css_color(background));
        let (failed, mut failures) = mpsc::unbounded::<()>();
        let built = WebViewBuilder::new()
            .with_custom_protocol(PLAYER_SCHEME.to_owned(), move |_, request| {
                respond(&video, &page, &request)
            })
            .with_ipc_handler(move |request| {
                if request.body() == PLAYBACK_FAILED {
                    let _closed = failed.unbounded_send(());
                }
            })
            .with_navigation_handler(|url| allows_navigation(&url))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_background_color((
                channel(background.r),
                channel(background.g),
                channel(background.b),
                255,
            ))
            .with_autoplay(true)
            .with_devtools(false)
            .with_incognito(true)
            .with_url(PLAYER_URL)
            .with_bounds(rect(window.viewport_size()))
            .build_as_child(window)
            .map_err(|error| error.to_string());
        let (view, problem) = match built {
            Ok(view) => (Some(view), None),
            Err(error) => {
                on_failed(cx);
                (None, Some(format!("{CANT_PLAY} {error}")))
            }
        };
        let watched = cx.spawn(async move |player, cx| {
            if failures.next().await.is_some() {
                let _closed = player.update(cx, |player, cx| {
                    player.problem = Some(CANT_PLAY.to_owned());
                    if let Some(view) = &player.view {
                        let _hidden = view.set_visible(false);
                    }
                    on_failed(cx);
                    cx.notify();
                });
            }
        });
        Self {
            view,
            problem,
            fitted: None,
            _failures: watched,
        }
    }
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        if self.fitted != Some(viewport)
            && let Some(view) = &self.view
        {
            let _kept = view.set_bounds(rect(viewport));
            self.fitted = Some(viewport);
        }
        let theme = *theme(cx);
        div()
            .root_type()
            .id("video-player")
            .debug_selector(|| "video-player".to_owned())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(STATE_PAD))
            .bg(theme.bg)
            .text_center()
            .text_step(STATE_TEXT)
            .text_color(theme.text_tertiary)
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("video-player-state")
                    .debug_selector(|| "video-player-state".to_owned())
                    .role(gpui::Role::Alert)
                    .child(problem)
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn video() -> Video {
        Video {
            bytes: Arc::from((0..=99u8).collect::<Vec<_>>()),
            mime: "video/mp4",
        }
    }

    fn get(path: &str, range: Option<&str>) -> Request<Vec<u8>> {
        let mut request = Request::builder().uri(format!("{PLAYER_SCHEME}://localhost{path}"));
        if let Some(range) = range {
            request = request.header("Range", range);
        }
        request.body(Vec::new()).expect("a request")
    }

    fn header(response: &Response<Cow<'static, [u8]>>, name: &str) -> String {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn a_range_request_gets_exactly_those_bytes_as_a_partial_answer() {
        let answer = respond(&video(), "<p>", &get("/clip", Some("bytes=10-19")));
        assert_eq!(answer.status(), 206);
        assert_eq!(header(&answer, "Content-Range"), "bytes 10-19/100");
        assert_eq!(header(&answer, "Content-Length"), "10");
        assert_eq!(header(&answer, "Content-Type"), "video/mp4");
        assert_eq!(answer.body().as_ref(), &(10..=19u8).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn the_clip_without_a_range_is_whole_and_says_it_can_seek() {
        let answer = respond(&video(), "<p>", &get("/clip", None));
        assert_eq!(answer.status(), 200);
        assert_eq!(header(&answer, "Accept-Ranges"), "bytes");
        assert_eq!(answer.body().len(), 100);
        let refused = respond(&video(), "<p>", &get("/clip", Some("bytes=100-")));
        assert_eq!(refused.status(), 416);
        assert_eq!(header(&refused, "Content-Range"), "bytes */100");
    }

    #[test]
    fn the_player_page_carries_its_policy_and_other_paths_are_missing() {
        let answer = respond(&video(), "<p>player</p>", &get("/player", None));
        assert_eq!(answer.status(), 200);
        assert_eq!(header(&answer, "Content-Security-Policy"), PLAYER_CSP);
        assert_eq!(answer.body().as_ref(), b"<p>player</p>");
        assert_eq!(
            respond(&video(), "<p>", &get("/elsewhere", None)).status(),
            404
        );
    }
}
