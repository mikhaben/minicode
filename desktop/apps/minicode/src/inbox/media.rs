use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, Role, SharedString, SharedUri, StatefulInteractiveElement, Styled,
    StyledImage, WeakEntity, div, px,
};
use minicode_app_client::rules::attachments::format_file_size;
use minicode_app_client::rules::blobs::{Blob, read_blob};
use minicode_app_client::rules::inbox_media::{
    MAX_MEDIA_BYTES, MediaKind, initial, is_inbox_media_url, media_key, sniff_media,
};
use minicode_connection::minicode_protocol::blobs::BlobsRead;
use minicode_connection::minicode_protocol::inbox::{
    InboxMediaFetch, InboxMediaFetchParams, InboxMediaRelease, InboxMediaReleaseParams,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::photos::{Decoded, decoded_image, decoded_img, resource_img};

use crate::inbox::state::InboxState;
use crate::video::Video;
use minicode_ui::type_scale::{PX_11, PX_13, TypeScaled};

const MEDIA_MAX_WIDTH: f32 = 576.;
const MEDIA_MAX_HEIGHT: f32 = 448.;
const MEDIA_LOADING_HEIGHT: f32 = 128.;
const VIDEO_ASPECT: f32 = 16. / 9.;
const PLAY_SIZE: f32 = 44.;
const PLAY_ICON: f32 = 20.;

pub const UNSUPPORTED_MEDIA: &str = "This attachment isn’t an image or video the app can show.";

#[derive(Clone, Debug)]
pub enum MediaLoad {
    Loading,
    Image(Decoded),
    Video(Video),
    Fallback,
    Failed(String),
}

fn load_failed(reason: &str) -> MediaLoad {
    MediaLoad::Failed(format!("Couldn’t load this attachment: {reason}"))
}

pub fn sorted(blob: Blob) -> Result<Blob, MediaLoad> {
    match sniff_media(&blob.bytes) {
        Some(MediaKind::Image(mime)) => Ok(Blob {
            mime_type: mime.to_owned(),
            ..blob
        }),
        Some(MediaKind::Video(mime)) => Err(MediaLoad::Video(Video {
            bytes: Arc::from(blob.bytes),
            mime,
        })),
        None => Err(MediaLoad::Failed(UNSUPPORTED_MEDIA.to_owned())),
    }
}

pub fn video_name(alt: &str) -> String {
    Some(alt.trim())
        .filter(|alt| !alt.is_empty())
        .unwrap_or("Video")
        .to_owned()
}

const MEDIA_READS: usize = 8;
const MEDIA_CACHE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub struct MediaCache {
    entries: HashMap<String, MediaLoad>,
    order: VecDeque<String>,
    sizes: HashMap<String, u64>,
    bytes: u64,
    active: usize,
    waiting: VecDeque<String>,
}

impl MediaCache {
    pub fn get(&self, url: &str) -> Option<&MediaLoad> {
        self.entries.get(media_key(url))
    }

    fn admit(&mut self, key: String) -> bool {
        if self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(key.clone(), MediaLoad::Loading);
        if self.active < MEDIA_READS {
            self.active += 1;
            true
        } else {
            self.waiting.push_back(key);
            false
        }
    }

    fn completed(&mut self) -> Option<String> {
        self.active -= 1;
        let key = self.waiting.pop_front()?;
        self.active += 1;
        Some(key)
    }

    fn recall(&mut self, key: &str) -> Option<MediaLoad> {
        let load = self.entries.get(key)?.clone();
        if self.sizes.contains_key(key) {
            self.order.retain(|old| old != key);
            self.order.push_back(key.to_owned());
        }
        Some(load)
    }

    fn forget(&mut self, key: &str) -> Option<MediaLoad> {
        self.bytes -= self.sizes.remove(key).unwrap_or(0);
        self.order.retain(|old| old != key);
        self.entries.remove(key)
    }

    pub(crate) fn drain_all(&mut self) -> Vec<MediaLoad> {
        self.bytes = 0;
        self.sizes.clear();
        self.order.clear();
        self.waiting.clear();
        self.entries.drain().map(|(_, load)| load).collect()
    }

    fn remember(&mut self, key: String, load: MediaLoad, raw_bytes: u64) -> Vec<MediaLoad> {
        let mut evicted = Vec::new();
        if let Some(previous) = self.forget(&key) {
            evicted.push(previous);
        }
        let size = if matches!(load, MediaLoad::Image(_) | MediaLoad::Video(_)) {
            raw_bytes
        } else {
            0
        };
        let actual = self.bytes + size;
        let budget_response = || {
            MediaLoad::Failed(format!(
                "Attachment cache limit: {MEDIA_CACHE_BYTES} raw bytes; {actual} bytes requested. Open the attachment link or load it again."
            ))
        };
        if size > MEDIA_CACHE_BYTES {
            evicted.push(load);
            if let Some(previous) = self.entries.insert(key, budget_response()) {
                evicted.push(previous);
            }
            return evicted;
        }
        while self.bytes + size > MEDIA_CACHE_BYTES {
            let old = self
                .order
                .pop_front()
                .expect("retained bytes have a cache entry");
            self.bytes -= self.sizes.remove(&old).expect("retained response size");
            if let Some(previous) = self.entries.insert(old, budget_response()) {
                evicted.push(previous);
            }
        }
        if size > 0 {
            self.bytes += size;
            self.sizes.insert(key.clone(), size);
            self.order.push_back(key.clone());
        }
        if let Some(previous) = self.entries.insert(key, load) {
            evicted.push(previous);
        }
        evicted
    }
}

pub(crate) fn release_media_loads(loads: impl IntoIterator<Item = MediaLoad>, cx: &mut App) {
    for load in loads {
        if let MediaLoad::Image(decoded) = load {
            decoded.release_from_atlas(cx);
        }
    }
}

impl InboxState {
    pub fn media(&mut self, url: &str, cx: &mut Context<Self>) -> MediaLoad {
        let key = media_key(url).to_owned();
        if let Some(load) = self.media_cache_mut().recall(&key) {
            return load;
        }
        if !is_inbox_media_url(&key) {
            return MediaLoad::Fallback;
        }
        if !self.media_cache_mut().admit(key.clone()) {
            return MediaLoad::Loading;
        }
        self.fetch_media(key, cx);
        MediaLoad::Loading
    }

    fn fetch_media(&mut self, key: String, cx: &mut Context<Self>) {
        let machine = self.machine().clone();
        let fetched = self
            .machine()
            .request::<InboxMediaFetch>(InboxMediaFetchParams { url: key.clone() }, cx);
        cx.spawn(async move |state, cx| {
            let mut raw_bytes = 0;
            let load = match fetched.await {
                Ok(media) => {
                    raw_bytes = media.size;
                    let read = read_blob(
                        &media.blob_id,
                        Some(media.size),
                        MAX_MEDIA_BYTES,
                        |params| Some(cx.update(|cx| machine.request::<BlobsRead>(params, cx))),
                    )
                    .await;
                    let release = cx.update(|cx| {
                        machine.request::<InboxMediaRelease>(
                            InboxMediaReleaseParams {
                                blob_id: media.blob_id.clone(),
                            },
                            cx,
                        )
                    });
                    let release = release.await;
                    if let Err(error) = release {
                        let _ = state.update(cx, |state, cx| {
                            state.finish_media(
                                key,
                                load_failed(&format!("Couldn’t release the attachment: {error}")),
                                0,
                                cx,
                            );
                        });
                        return;
                    }
                    match read.map(|read| read.map(sorted)) {
                        Some(Ok(Ok(blob))) => {
                            let svg = cx.update(|cx| cx.svg_renderer());
                            cx.background_spawn(async move { decoded_image(blob, svg) })
                                .await
                                .map_or_else(|error| load_failed(&error), MediaLoad::Image)
                        }
                        Some(Ok(Err(load))) => load,
                        Some(Err(error)) => load_failed(&error),
                        None => return,
                    }
                }
                Err(error) => load_failed(&error.to_string()),
            };
            let _ = state.update(cx, |state, cx| {
                state.finish_media(key, load, raw_bytes, cx);
            });
        })
        .detach();
    }

    fn finish_media(
        &mut self,
        key: String,
        load: MediaLoad,
        raw_bytes: u64,
        cx: &mut Context<Self>,
    ) {
        let evicted = self.media_cache_mut().remember(key, load, raw_bytes);
        release_media_loads(evicted, cx);
        if let Some(next) = self.media_cache_mut().completed() {
            self.fetch_media(next, cx);
        }
        cx.notify();
    }

    fn retry_media(&mut self, url: &str, cx: &mut Context<Self>) {
        let key = media_key(url);
        if matches!(self.media_cache().get(key), Some(MediaLoad::Failed(_))) {
            let removed = self.media_cache_mut().forget(key);
            release_media_loads(removed, cx);
            self.media(key, cx);
            cx.notify();
        }
    }

    pub fn media_failed(&mut self, url: &str, reason: &str, cx: &mut Context<Self>) {
        let evicted = self.media_cache_mut().remember(
            media_key(url).to_owned(),
            MediaLoad::Failed(reason.to_owned()),
            0,
        );
        release_media_loads(evicted, cx);
        cx.notify();
    }
}

pub fn media_load(state: &Entity<InboxState>, url: &str, cx: &mut App) -> MediaLoad {
    let url = url.to_owned();
    state.update(cx, |state, cx| state.media(&url, cx))
}

fn link(id: SharedString, url: &str, alt: &str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let open = url.to_owned();
    let label = if alt.trim().is_empty() {
        url.to_owned()
    } else {
        alt.trim().to_owned()
    };
    div()
        .id(id)
        .debug_selector(|| "inbox-media-link".to_owned())
        .text_color(theme.link)
        .cursor_pointer()
        .hover(|text| text.underline())
        .on_click(move |_, _, cx| cx.open_url(&open))
        .child(label)
}

fn play(url: &str, alt: &str, video: &Video, state: &WeakEntity<InboxState>, cx: &mut App) {
    let (failed_url, state) = (url.to_owned(), state.clone());
    let failed: crate::video::Failed = Rc::new(move |reason, cx| {
        let _closed = state.update(cx, |state, cx| state.media_failed(&failed_url, &reason, cx));
    });
    crate::video::play(url, &video_name(alt), video.clone(), failed, cx);
}

fn video_card(
    id: SharedString,
    url: &str,
    alt: &str,
    video: Video,
    state: WeakEntity<InboxState>,
    theme: &Theme,
) -> AnyElement {
    let name = video_name(alt);
    let size = format_file_size(video.bytes.len() as u64);
    let (url, alt) = (url.to_owned(), alt.to_owned());
    div()
        .id(id)
        .debug_selector(|| "inbox-video-card".to_owned())
        .named(Role::Button, format!("Play {name}"))
        .my(px(8.))
        .w_full()
        .max_w(px(MEDIA_MAX_WIDTH))
        .max_h(px(MEDIA_MAX_HEIGHT))
        .aspect_ratio(VIDEO_ASPECT)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(16.))
        .rounded(RADIUS_DESKTOP.md)
        .border_1()
        .border_color(theme.stroke_control)
        .bg(theme.fill_hover)
        .overflow_hidden()
        .cursor_pointer()
        .hover(|card| card.bg(theme.fill_selected))
        .on_click(move |_, _, cx| play(&url, &alt, &video, &state, cx))
        .child(
            div()
                .flex()
                .flex_none()
                .size(px(PLAY_SIZE))
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.fill_control)
                .child(Icon::new(HugeIcon::Play, px(PLAY_ICON), theme.text)),
        )
        .child(
            div()
                .max_w_full()
                .truncate()
                .text_step(PX_13)
                .text_color(theme.text)
                .child(name),
        )
        .child(
            div()
                .text_step(PX_11)
                .text_color(theme.text_tertiary)
                .child(size),
        )
        .into_any_element()
}

pub fn media_block(
    id: impl Into<SharedString>,
    url: &str,
    alt: &str,
    load: MediaLoad,
    state: WeakEntity<InboxState>,
    theme: &Theme,
) -> AnyElement {
    let id = id.into();
    let open = url.to_owned();
    match load {
        MediaLoad::Loading => div()
            .my(px(8.))
            .h(px(MEDIA_LOADING_HEIGHT))
            .w_full()
            .max_w(px(MEDIA_MAX_WIDTH))
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_control)
            .bg(theme.fill_hover)
            .into_any_element(),
        MediaLoad::Image(image) => {
            let label = if alt.trim().is_empty() {
                "Image".to_owned()
            } else {
                alt.trim().to_owned()
            };
            div()
                .id(id)
                .named(Role::Button, format!("Open {label}"))
                .my(px(8.))
                .w_full()
                .max_w(px(MEDIA_MAX_WIDTH))
                .rounded(RADIUS_DESKTOP.md)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.fill_hover)
                .overflow_hidden()
                .cursor_pointer()
                .tooltip(minicode_ui::tooltip::tooltip(label))
                .on_click(move |_, _, cx| cx.open_url(&open))
                .child(
                    decoded_img(image.image.clone())
                        .w_full()
                        .max_h(px(MEDIA_MAX_HEIGHT))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        }
        MediaLoad::Video(video) => video_card(id, url, alt, video, state, theme),
        MediaLoad::Fallback => link(id, url, alt, theme).into_any_element(),
        MediaLoad::Failed(reason) => {
            let retry_url = url.to_owned();
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(link(id.clone(), url, alt, theme))
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-error")))
                        .debug_selector(|| "inbox-media-error".to_owned())
                        .role(Role::Alert)
                        .text_step(PX_11)
                        .text_color(theme.failed)
                        .child(reason),
                )
                .child(
                    minicode_ui::Button::ghost(
                        SharedString::from(format!("{id}-reload")),
                        "Load attachment",
                    )
                    .on_click(move |_, _, cx| {
                        let _ = state.update(cx, |state, cx| state.retry_media(&retry_url, cx));
                    }),
                )
                .into_any_element()
        }
    }
}

pub fn avatar(name: &str, url: &str, size: f32, font: f32, theme: &Theme) -> AnyElement {
    avatar_or_text(initial(name), url, size, font, theme)
}

pub fn avatar_or_text(
    initial: String,
    url: &str,
    size: f32,
    font: f32,
    theme: &Theme,
) -> AnyElement {
    let fallback = {
        let theme = *theme;
        move || {
            div()
                .debug_selector(|| "inbox-avatar-initial".into())
                .flex()
                .flex_none()
                .size(px(size))
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.fill_selected)
                .text_size(px(font))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_tertiary)
                .child(initial.clone())
                .into_any_element()
        }
    };
    let url = media_key(url);
    if url.is_empty() {
        return fallback();
    }
    resource_img(gpui::Resource::Uri(SharedUri::from(url.to_owned())))
        .debug_selector(|| "inbox-avatar-image".into())
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(theme.fill_control)
        .object_fit(ObjectFit::Cover)
        .with_fallback(fallback)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use futures::future::BoxFuture;
    use gpui::http_client::http::{HeaderValue, Request, Response};
    use gpui::http_client::{AsyncBody, HttpClient, Result, Url, anyhow};
    use gpui::{Render, TestAppContext, Window};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;
    use crate::video::CANT_PLAY;

    #[test]
    fn the_ninth_media_read_waits_instead_of_exceeding_the_backends_eight_blob_slots() {
        let mut cache = MediaCache::default();
        let started = (0..9)
            .filter(|index| cache.admit(format!("https://raw.githubusercontent.com/{index}.png")))
            .count();
        assert_eq!(
            started, 8,
            "the ninth attachment waits for a completed transaction"
        );
        assert_eq!(
            cache.completed().as_deref(),
            Some("https://raw.githubusercontent.com/8.png")
        );
        assert_eq!(
            cache.active, 8,
            "the queued read takes only the released slot"
        );
        assert_eq!(cache.completed(), None);
        assert_eq!(cache.active, 7);
    }

    #[test]
    fn a_media_budget_eviction_is_visible_instead_of_retaining_unbounded_raw_responses() {
        let mut cache = MediaCache::default();
        for index in 0..3 {
            let bytes = vec![0; 12 * 1024 * 1024];
            let size = bytes.len() as u64;
            cache.remember(
                format!("https://raw.githubusercontent.com/{index}.mp4"),
                MediaLoad::Video(Video {
                    bytes: Arc::from(bytes),
                    mime: "video/mp4",
                }),
                size,
            );
        }
        let Some(MediaLoad::Failed(reason)) = cache.get("https://raw.githubusercontent.com/0.mp4")
        else {
            panic!("an evicted attachment must show its cache-budget response");
        };
        assert!(
            reason.contains("33554432"),
            "the response names the 32-MiB policy: {reason}"
        );
        assert!(
            reason.contains("37748736"),
            "the response names the actual bytes that crossed it: {reason}"
        );
        assert!(
            matches!(
                cache.get("https://raw.githubusercontent.com/2.mp4"),
                Some(MediaLoad::Video(_))
            ),
            "the new attachment remains available"
        );
    }

    struct Offline(Arc<Mutex<Vec<String>>>);

    impl HttpClient for Offline {
        fn user_agent(&self) -> Option<&HeaderValue> {
            None
        }

        fn proxy(&self) -> Option<&Url> {
            None
        }

        fn send(
            &self,
            request: Request<AsyncBody>,
        ) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
            self.0
                .lock()
                .expect("the request log")
                .push(request.uri().to_string());
            Box::pin(async { Err(anyhow!("offline")) })
        }
    }

    struct Person(&'static str);

    struct SvgResponse(Vec<u8>);

    impl HttpClient for SvgResponse {
        fn user_agent(&self) -> Option<&HeaderValue> {
            None
        }
        fn proxy(&self) -> Option<&Url> {
            None
        }
        fn send(&self, _: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
            let bytes = self.0.clone();
            Box::pin(async move { Ok(Response::builder().status(200).body(bytes.into())?) })
        }
    }

    #[cfg(unix)]
    async fn avatar_does_not_read_marker(embedded: bool, cx: &mut TestAppContext) {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().expect("owned avatar root");
        let marker = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="green"/></svg>"#;
        let (mut reads, mut writer) = std::io::pipe().expect("owned marker pipe");
        writer.write_all(marker).expect("seed the marker");
        drop(writer);
        let path = root.path().join("marker.svg");
        symlink(format!("/dev/fd/{}", reads.as_raw_fd()), &path).expect("marker path");
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="red"/><image href="{}" width="20" height="20"/></svg>"#,
            path.display()
        );
        cx.update(|cx| cx.set_http_client(Arc::new(SvgResponse(svg.as_bytes().to_vec()))));
        let url = if embedded {
            format!(
                "data:image/svg+xml,{}",
                svg.bytes().map(|b| format!("%{b:02X}")).collect::<String>()
            )
        } else {
            "https://avatars.example.test/person.svg".to_owned()
        };
        let source = gpui::Resource::Uri(SharedUri::from(url.clone()));
        let (person, cx) = cx.add_window_view(|_, _| Person(url.leak()));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(
                cx.has_asset::<minicode_ui::photos::ImageResource>(&source),
                "the avatar starts its restricted asset load"
            );
        });
        cx.condition(&person, |_, cx| {
            cx.fetch_asset::<minicode_ui::photos::ImageResource>(&source)
                .is_some()
        })
        .await;
        let image = cx.update(|_, cx| {
            cx.fetch_asset::<minicode_ui::photos::ImageResource>(&source)
                .expect("avatar decoding completed")
                .expect("the avatar SVG decoded successfully")
        });
        let pixels = image.as_bytes(0).expect("decoded avatar pixels");
        assert!(!pixels.is_empty());
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel == &[0, 0, 255, 255]),
            "the avatar renders only its own red shape"
        );
        assert!(cx.debug_bounds("inbox-avatar-image").is_some());
        assert!(
            cx.debug_bounds("inbox-avatar-initial").is_none(),
            "the SVG's own shapes still render"
        );
        let mut unread = Vec::new();
        reads
            .read_to_end(&mut unread)
            .expect("remaining marker bytes");
        assert_eq!(unread, marker, "an avatar must never read its SVG href");
    }

    #[cfg(unix)]
    #[gpui::test]
    async fn an_embedded_avatar_never_reads_an_svg_href(cx: &mut TestAppContext) {
        avatar_does_not_read_marker(true, cx).await;
    }

    #[cfg(unix)]
    #[gpui::test]
    async fn a_fetched_avatar_never_reads_an_svg_href(cx: &mut TestAppContext) {
        avatar_does_not_read_marker(false, cx).await;
    }

    impl Render for Person {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(avatar(
                "octocat",
                self.0,
                20.,
                10.,
                &derive_theme(&DEFAULT_APPEARANCE),
            ))
        }
    }

    fn drawn(url: &'static str, cx: &mut TestAppContext) -> (Vec<String>, bool, bool) {
        let requested = Arc::new(Mutex::new(Vec::new()));
        cx.update(|cx| cx.set_http_client(Arc::new(Offline(requested.clone()))));
        let (_, cx) = cx.add_window_view(|_, _| Person(url));
        for _ in 0..50 {
            cx.run_until_parked();
            if cx.debug_bounds("inbox-avatar-initial").is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let requested = requested.lock().expect("the request log").clone();
        (
            requested,
            cx.debug_bounds("inbox-avatar-image").is_some(),
            cx.debug_bounds("inbox-avatar-initial").is_some(),
        )
    }

    #[gpui::test]
    fn an_embedded_svg_avatar_decodes_without_an_http_request(cx: &mut TestAppContext) {
        let (requested, image, initial) = drawn(
            "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='20'%20height='20'%3E%3Crect%20width='20'%20height='20'%20fill='red'/%3E%3C/svg%3E",
            cx,
        );
        assert!(
            requested.is_empty(),
            "embedded avatar must not use HTTP: {requested:?}"
        );
        assert!(
            image && !initial,
            "the embedded image must draw instead of its fallback"
        );
    }

    #[gpui::test]
    fn an_avatar_from_any_host_loads_from_its_url_and_falls_back_to_the_initial(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (requested, image, initial) = drawn("https://gitlab.example.com/uploads/octo.png", cx);
        assert_eq!(
            requested,
            vec!["https://gitlab.example.com/uploads/octo.png"]
        );
        assert!(image);
        assert!(initial, "a failed avatar shows the initial");
    }

    fn blob(bytes: &[u8]) -> Blob {
        Blob {
            name: String::new(),
            mime_type: "application/octet-stream".to_owned(),
            size: bytes.len() as u64,
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn a_video_attachment_keeps_its_bytes_and_kind_and_other_bytes_say_why_they_fail() {
        let mp4 = b"\0\0\0\x18ftypisom\0\0\x02\0";
        let Err(MediaLoad::Video(video)) = sorted(blob(mp4)) else {
            panic!("an mp4 is a video");
        };
        assert_eq!(video.mime, "video/mp4");
        assert_eq!(&video.bytes[..], &mp4[..]);
        let Err(MediaLoad::Video(video)) = sorted(blob(b"\0\0\0\x14ftypqt  \0\0")) else {
            panic!("a QuickTime movie is a video");
        };
        assert_eq!(video.mime, "video/quicktime");
        let Err(MediaLoad::Video(video)) = sorted(blob(&[0x1a, 0x45, 0xdf, 0xa3, 0x01])) else {
            panic!("a WebM is a video");
        };
        assert_eq!(video.mime, "video/webm");
        let Ok(image) = sorted(blob(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")) else {
            panic!("a PNG decodes as an image");
        };
        assert_eq!(image.mime_type, "image/png");
        let Err(MediaLoad::Failed(reason)) = sorted(blob(b"plain text")) else {
            panic!("unknown bytes fail");
        };
        assert_eq!(reason, UNSUPPORTED_MEDIA);
    }

    struct Block(MediaLoad);

    impl Render for Block {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(media_block(
                "media",
                "https://github.com/user-attachments/assets/1",
                "demo.mp4",
                self.0.clone(),
                WeakEntity::new_invalid(),
                &derive_theme(&DEFAULT_APPEARANCE),
            ))
        }
    }

    fn block_drawn(load: MediaLoad, cx: &mut TestAppContext) -> [bool; 3] {
        cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
        let (_, cx) = cx.add_window_view(|_, _| Block(load));
        cx.run_until_parked();
        ["inbox-video-card", "inbox-media-link", "inbox-media-error"]
            .map(|selector| cx.debug_bounds(selector).is_some())
    }

    #[gpui::test]
    fn a_video_shows_a_card_to_play_and_a_failure_keeps_the_link_with_its_reason(
        cx: &mut TestAppContext,
    ) {
        let video = MediaLoad::Video(Video {
            bytes: Arc::from(vec![0; 2048]),
            mime: "video/mp4",
        });
        assert_eq!(block_drawn(video, cx), [true, false, false]);
        assert_eq!(
            block_drawn(MediaLoad::Failed(CANT_PLAY.to_owned()), cx),
            [false, true, true]
        );
        assert_eq!(block_drawn(MediaLoad::Fallback, cx), [false, true, false]);
    }

    #[gpui::test]
    fn an_avatar_without_a_url_shows_the_initial_without_a_request(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (requested, image, initial) = drawn("  ", cx);
        assert!(requested.is_empty());
        assert!(initial);
        assert!(!image);
    }
}
