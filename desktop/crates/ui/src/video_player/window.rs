use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Global, IntoElement, ParentElement, Pixels,
    Render, Role, SharedString, Size, Styled, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowOptions, div, prelude::*, px, size,
};
use minicode_app_client::rules::attachments::format_file_size;
use minicode_theme::RADIUS_DESKTOP;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::http::{Request, Response};
use wry::{NewWindowResponse, Rect, WebView, WebViewBuilder};

use super::page::{
    MAX_RANGE_CHUNK, PLAYBACK_FAILED, PLAYER_CSP, PLAYER_SCHEME, PLAYER_URL, Route, Served,
    VideoMeta, allows_navigation, format_duration, parse_meta, player_page, route, served_range,
};
use super::{CANT_PLAY, Video, VideoSource};
use crate::a11y::Named;
use crate::file_reveal::{REVEAL_LABEL, reveal_local_path};
use crate::focus::{Reachable, minicode_outline};
use crate::icon::{HugeIcon, Icon};
use crate::theme::theme;
use crate::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

const WINDOW_WIDTH: f32 = 960.;
const WINDOW_HEIGHT: f32 = 540.;
const FOOTER_HEIGHT: f32 = 32.;
const STATE_PAD: f32 = 24.;
const CARD_ICON: f32 = 20.;
const BUTTON_ICON: f32 = 12.;

#[derive(Default)]
struct VideoPlayers(HashMap<String, WindowHandle<VideoPlayer>>);

impl Global for VideoPlayers {}

fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * 255.).round() as u8
}

fn css_color(color: gpui::Rgba) -> String {
    format!(
        "rgb({} {} {})",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

fn webview_rect(viewport: Size<Pixels>) -> Rect {
    let height = (f32::from(viewport.height) - FOOTER_HEIGHT).max(0.);
    Rect {
        position: LogicalPosition::new(0., 0.).into(),
        size: LogicalSize::new(f64::from(f32::from(viewport.width)), f64::from(height)).into(),
    }
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(404)
        .body(Cow::Borrowed(&[][..]))
        .unwrap_or_default()
}

fn unsatisfiable(total: u64) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(416)
        .header("Content-Range", format!("bytes */{total}"))
        .header("Accept-Ranges", "bytes")
        .header("Cache-Control", "no-store")
        .body(Cow::Borrowed(&[][..]))
        .unwrap_or_else(|_| not_found())
}

fn read_local_slice(path: &Path, pinned_len: u64, start: u64, end: u64) -> Result<Vec<u8>, u16> {
    let meta = std::fs::metadata(path).map_err(|_| 404u16)?;
    if !meta.is_file() {
        return Err(404);
    }
    let current = meta.len();
    if end >= current || start >= current || current < pinned_len && end >= current {
        return Err(416);
    }
    let wanted = (end - start + 1).min(MAX_RANGE_CHUNK) as usize;
    let mut file = File::open(path).map_err(|_| 404u16)?;
    file.seek(SeekFrom::Start(start)).map_err(|_| 416u16)?;
    let mut buf = vec![0u8; wanted];
    file.read_exact(&mut buf).map_err(|_| 416u16)?;
    Ok(buf)
}

pub fn respond_video(
    video: &Video,
    page: &str,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    match route(request.method().as_str(), request.uri().path()) {
        Route::Missing => not_found(),
        Route::Player => Response::builder()
            .status(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", PLAYER_CSP)
            .header("X-Content-Type-Options", "nosniff")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(page.as_bytes().to_vec()))
            .unwrap_or_else(|_| not_found()),
        Route::ClipHead => {
            let total = video.len();
            Response::builder()
                .status(200)
                .header("Content-Type", video.mime)
                .header("Accept-Ranges", "bytes")
                .header("Content-Length", total)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store")
                .body(Cow::Borrowed(&[][..]))
                .unwrap_or_else(|_| not_found())
        }
        Route::Clip => {
            let total = video.len();
            let range = request
                .headers()
                .get("Range")
                .and_then(|value| value.to_str().ok());
            let cap = match &video.source {
                VideoSource::LocalFile { .. } => Some(MAX_RANGE_CHUNK),
                VideoSource::Memory(bytes) if bytes.len() as u64 > MAX_RANGE_CHUNK => {
                    Some(MAX_RANGE_CHUNK)
                }
                VideoSource::Memory(_) => None,
            };
            let clip = Response::builder()
                .header("Content-Type", video.mime)
                .header("Accept-Ranges", "bytes")
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store");
            match served_range(range, total, cap) {
                Served::Unsatisfiable => unsatisfiable(total),
                Served::Whole => match &video.source {
                    VideoSource::Memory(bytes) => clip
                        .status(200)
                        .header("Content-Length", bytes.len())
                        .body(Cow::Owned(bytes.to_vec()))
                        .unwrap_or_else(|_| not_found()),
                    VideoSource::LocalFile { path, len } => {
                        if *len == 0 {
                            return unsatisfiable(0);
                        }
                        match read_local_slice(path, *len, 0, len - 1) {
                            Ok(bytes) => clip
                                .status(200)
                                .header("Content-Length", bytes.len())
                                .body(Cow::Owned(bytes))
                                .unwrap_or_else(|_| not_found()),
                            Err(416) => unsatisfiable(*len),
                            Err(_) => not_found(),
                        }
                    }
                },
                Served::Part { start, end } => match &video.source {
                    VideoSource::Memory(bytes) => {
                        let (s, e) = (start as usize, end as usize);
                        let Some(slice) = bytes.get(s..=e) else {
                            return unsatisfiable(total);
                        };
                        clip.status(206)
                            .header("Content-Range", format!("bytes {start}-{end}/{total}"))
                            .header("Content-Length", slice.len())
                            .body(Cow::Owned(slice.to_vec()))
                            .unwrap_or_else(|_| not_found())
                    }
                    VideoSource::LocalFile { path, len } => {
                        match read_local_slice(path, *len, start, end) {
                            Ok(bytes) => clip
                                .status(206)
                                .header("Content-Range", format!("bytes {start}-{end}/{len}"))
                                .header("Content-Length", bytes.len())
                                .body(Cow::Owned(bytes))
                                .unwrap_or_else(|_| not_found()),
                            Err(416) => unsatisfiable(*len),
                            Err(_) => not_found(),
                        }
                    }
                },
            }
        }
    }
}

pub fn focus_open(key: &str, cx: &mut App) -> bool {
    let trimmed = key.trim();
    let handle = cx.default_global::<VideoPlayers>().0.get(trimmed).copied();
    let Some(handle) = handle else {
        return false;
    };
    if handle
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
    {
        true
    } else {
        cx.default_global::<VideoPlayers>().0.remove(trimmed);
        false
    }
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
    let cleanup_key = key.clone();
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
            move |window, cx| {
                cx.new(|cx| VideoPlayer::new(cleanup_key, video, on_failed, window, cx))
            },
        )
        .map_err(|error| error.to_string())?;
    cx.default_global::<VideoPlayers>().0.insert(key, handle);
    Ok(())
}

enum PlayerEvent {
    Failed,
    Meta(VideoMeta),
}

pub struct VideoPlayer {
    key: String,
    video: Video,
    view: Option<WebView>,
    meta: Option<VideoMeta>,
    problem: Option<String>,
    reveal_error: Option<String>,
    fitted: Option<Size<Pixels>>,
    _events: Task<()>,
    _activation: Subscription,
    _release: Subscription,
}

impl VideoPlayer {
    fn build_webview(
        video: Video,
        background: gpui::Rgba,
        sender: mpsc::UnboundedSender<PlayerEvent>,
        window: &Window,
    ) -> Result<WebView, String> {
        let page = player_page(video.mime, &css_color(background));
        WebViewBuilder::new()
            .with_custom_protocol(PLAYER_SCHEME.to_owned(), move |_, request| {
                respond_video(&video, &page, &request)
            })
            .with_ipc_handler(move |request| {
                let body = request.body();
                if body == PLAYBACK_FAILED {
                    let _closed = sender.unbounded_send(PlayerEvent::Failed);
                } else if let Some(meta) = parse_meta(body) {
                    let _closed = sender.unbounded_send(PlayerEvent::Meta(meta));
                }
            })
            .with_navigation_handler(|url| allows_navigation(&url))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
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
            .with_bounds(webview_rect(window.viewport_size()))
            .build_as_child(window)
            .map_err(|error| error.to_string())
    }

    fn new(
        key: String,
        video: Video,
        on_failed: impl Fn(&mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let background = theme(cx).bg.to_rgb();
        let (sender, mut receiver) = mpsc::unbounded::<PlayerEvent>();
        let built = Self::build_webview(video.clone(), background, sender, window);
        let (view, problem) = match built {
            Ok(view) => (Some(view), None),
            Err(error) => {
                on_failed(cx);
                (None, Some(format!("{CANT_PLAY} {error}")))
            }
        };
        let events = cx.spawn(async move |player, cx| {
            while let Some(event) = receiver.next().await {
                let updated = player.update(cx, |player, cx| {
                    match event {
                        PlayerEvent::Failed => {
                            player.problem = Some(
                                "This video’s format or codec is unsupported, or the file is damaged."
                                    .to_owned(),
                            );
                            if let Some(view) = &player.view {
                                let _hidden = view.set_visible(false);
                            }
                            on_failed(cx);
                        }
                        PlayerEvent::Meta(meta) => {
                            player.meta = Some(meta);
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let activation = cx.observe_window_activation(window, |player, window, _| {
            if !window.is_window_active()
                && let Some(view) = &player.view
            {
                let _paused =
                    view.evaluate_script("var v=document.querySelector('video');if(v)v.pause();");
            }
        });
        let release_key = key.clone();
        let release = cx.on_release(move |player: &mut VideoPlayer, cx| {
            if let Some(view) = player.view.take() {
                let _cleared = view.evaluate_script(
                    "var v=document.querySelector('video');if(v){v.pause();v.removeAttribute('src');v.load();}",
                );
                let _hidden = view.set_visible(false);
            }
            if cx.has_global::<VideoPlayers>() {
                cx.global_mut::<VideoPlayers>().0.remove(&release_key);
            }
        });
        Self {
            key,
            video,
            view,
            meta: None,
            problem,
            reveal_error: None,
            fitted: None,
            _events: events,
            _activation: activation,
            _release: release,
        }
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        self.reveal_error = None;
        if let Some(view) = &self.view {
            let _shown = view.set_visible(true);
            let _reloaded = view.load_url(PLAYER_URL);
        } else {
            let background = theme(cx).bg.to_rgb();
            let (sender, mut receiver) = mpsc::unbounded::<PlayerEvent>();
            match Self::build_webview(self.video.clone(), background, sender, window) {
                Ok(view) => {
                    self.view = Some(view);
                    self.fitted = None;
                    self._events = cx.spawn(async move |player, cx| {
                        while let Some(event) = receiver.next().await {
                            let updated = player.update(cx, |player, cx| {
                                match event {
                                    PlayerEvent::Failed => {
                                        player.problem = Some(
                                            "This video’s format or codec is unsupported, or the file is damaged."
                                                .to_owned(),
                                        );
                                        if let Some(view) = &player.view {
                                            let _hidden = view.set_visible(false);
                                        }
                                    }
                                    PlayerEvent::Meta(meta) => player.meta = Some(meta),
                                }
                                cx.notify();
                            });
                            if updated.is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(error) => {
                    self.problem = Some(format!("{CANT_PLAY} {error}"));
                }
            }
        }
        cx.notify();
    }

    fn format_label(&self) -> &'static str {
        match self.video.mime {
            "video/quicktime" => "MOV",
            "video/webm" => "WEBM",
            _ => "MP4",
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        if let Some(view) = self.view.take() {
            let _cleared = view.evaluate_script(
                "var v=document.querySelector('video');if(v){v.pause();v.removeAttribute('src');v.load();}",
            );
            let _hidden = view.set_visible(false);
        }
        let _ = &self.key;
    }
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        if self.fitted != Some(viewport)
            && let Some(view) = &self.view
        {
            let _kept = view.set_bounds(webview_rect(viewport));
            self.fitted = Some(viewport);
        }
        let theme = *theme(cx);
        let button = |id: &'static str, glyph: Option<HugeIcon>, label: &'static str| {
            div()
                .id(id)
                .named(Role::Button, label)
                .reachable(minicode_outline(&theme))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(10.))
                .rounded(RADIUS_DESKTOP.sm)
                .bg(theme.fill_control)
                .hover(|button| button.bg(theme.fill_strong))
                .text_step(PX_12)
                .text_color(theme.text)
                .children(glyph.map(|glyph| Icon::new(glyph, px(BUTTON_ICON), theme.text)))
                .child(label)
        };
        let local_path = self.video.local_path.clone();
        let display_path = self.video.display_path.clone();
        let dimensions = self
            .meta
            .filter(|meta| meta.width > 0 && meta.height > 0)
            .map(|meta| format!("{} × {}", meta.width, meta.height));
        let duration = self.meta.and_then(|meta| format_duration(meta.duration));
        let body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(STATE_PAD))
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("video-player-state")
                    .debug_selector(|| "video-player-state".to_owned())
                    .role(Role::Alert)
                    .flex()
                    .flex_col()
                    .items_center()
                    .max_w(px(448.))
                    .text_center()
                    .child(div().mb(px(12.)).child(Icon::new(
                        HugeIcon::AlertCircle,
                        px(CARD_ICON),
                        theme.failed,
                    )))
                    .child(
                        div()
                            .text_step(PX_13)
                            .text_color(theme.text)
                            .child("Couldn’t play this video"),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_step(PX_12)
                            .line_height(px(20.))
                            .text_color(theme.text_tertiary)
                            .child(problem),
                    )
                    .children(self.reveal_error.clone().map(|error| {
                        div()
                            .mt(px(4.))
                            .text_step(PX_11)
                            .text_color(theme.failed)
                            .child(error)
                    }))
                    .child(
                        div()
                            .mt(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                button("video-retry", Some(HugeIcon::RotateCcw), "Retry").on_click(
                                    cx.listener(|player, _, window, cx| player.retry(window, cx)),
                                ),
                            )
                            .when_some(local_path, |row, path| {
                                row.child(
                                    button("video-reveal", Some(HugeIcon::Folder), REVEAL_LABEL)
                                        .on_click(cx.listener(move |player, _, _, cx| {
                                            player.reveal_error =
                                                reveal_local_path(&path, cx).err();
                                            cx.notify();
                                        })),
                                )
                            })
                            .when_some(display_path.clone(), |row, path| {
                                row.child(button("video-copy-path", None, "Copy path").on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            path.clone(),
                                        ))
                                    },
                                ))
                            }),
                    )
            }));
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(FOOTER_HEIGHT))
            .px(px(12.))
            .border_t_1()
            .border_color(theme.stroke_separator)
            .text_step(PX_11)
            .text_color(theme.text_tertiary)
            .children(dimensions)
            .children(duration)
            .child(format_file_size(self.video.len()))
            .child(self.format_label())
            .child(div().flex_1())
            .children(display_path.map(|path| {
                div()
                    .max_w(px(360.))
                    .truncate()
                    .font_family(crate::font::mono_family(cx))
                    .text_color(theme.text_faint)
                    .child(path)
            }));
        div()
            .root_type()
            .id("video-player")
            .debug_selector(|| "video-player".to_owned())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn memory_video() -> Video {
        Video {
            source: VideoSource::Memory(Arc::from((0..=99u8).collect::<Vec<_>>())),
            mime: "video/mp4",
            display_path: None,
            local_path: None,
        }
    }

    fn request(method: &str, path: &str, range: Option<&str>) -> Request<Vec<u8>> {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("{PLAYER_SCHEME}://localhost{path}"));
        if let Some(range) = range {
            req = req.header("Range", range);
        }
        req.body(Vec::new()).expect("request")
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
    fn memory_range_and_head_requests_work() {
        let answer = respond_video(
            &memory_video(),
            "<p>",
            &request("GET", "/clip", Some("bytes=10-19")),
        );
        assert_eq!(answer.status(), 206);
        assert_eq!(header(&answer, "Content-Range"), "bytes 10-19/100");
        assert_eq!(header(&answer, "Content-Length"), "10");
        assert_eq!(header(&answer, "Content-Type"), "video/mp4");
        assert_eq!(answer.body().as_ref(), &(10..=19u8).collect::<Vec<_>>()[..]);

        let head = respond_video(&memory_video(), "<p>", &request("HEAD", "/clip", None));
        assert_eq!(head.status(), 200);
        assert_eq!(header(&head, "Content-Length"), "100");
        assert!(head.body().is_empty());
    }

    #[test]
    fn local_file_range_reader_bounds_responses_handles_seek_and_rejects_shrink() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("big clip.mp4");
        let size = (MAX_RANGE_CHUNK as usize) + 4096;
        let mut data = vec![0xABu8; size];
        data[0..12].copy_from_slice(b"\0\0\0\x18ftypisom");
        data[size - 4..].copy_from_slice(b"TAIL");
        std::fs::write(&path, &data).expect("write clip");

        let video = Video {
            source: VideoSource::LocalFile {
                path: path.clone(),
                len: size as u64,
            },
            mime: "video/mp4",
            display_path: Some(path.to_string_lossy().into_owned()),
            local_path: Some(path.clone()),
        };

        let missing_range = respond_video(&video, "<p>", &request("GET", "/clip", None));
        assert_eq!(missing_range.status(), 206);
        assert_eq!(missing_range.body().len() as u64, MAX_RANGE_CHUNK);
        assert_eq!(
            header(&missing_range, "Content-Range"),
            format!("bytes 0-{}/{size}", MAX_RANGE_CHUNK - 1)
        );

        let malformed_range = respond_video(
            &video,
            "<p>",
            &request("GET", "/clip", Some("bytes=0-1,5-6")),
        );
        assert_eq!(malformed_range.status(), 206);
        assert_eq!(malformed_range.body().len() as u64, MAX_RANGE_CHUNK);

        let tail = respond_video(
            &video,
            "<p>",
            &request("GET", "/clip", Some(&format!("bytes={}-", size - 4))),
        );
        assert_eq!(tail.status(), 206);
        assert_eq!(tail.body().as_ref(), b"TAIL");

        std::fs::write(&path, b"\0\0\0\x18ftypisom").expect("shrink");
        let shrunk = respond_video(
            &video,
            "<p>",
            &request("GET", "/clip", Some(&format!("bytes={}-", size - 4))),
        );
        assert_eq!(shrunk.status(), 416);
    }

    #[test]
    fn player_page_never_interpolates_file_path_and_blocks_other_routes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let secret_path = dir.path().join("secret_<script>.mp4");
        let page = player_page("video/mp4", "rgb(0 0 0)");
        assert!(!page.contains("secret_"));
        assert!(!page.contains(&secret_path.to_string_lossy().into_owned()));
        let answer = respond_video(&memory_video(), &page, &request("GET", "/player", None));
        assert_eq!(answer.status(), 200);
        assert_eq!(header(&answer, "Content-Security-Policy"), PLAYER_CSP);
        assert_eq!(
            respond_video(&memory_video(), &page, &request("GET", "/elsewhere", None)).status(),
            404
        );
    }
}
