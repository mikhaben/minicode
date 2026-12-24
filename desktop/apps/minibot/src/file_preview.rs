use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ObjectFit,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, StyledImage,
    Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_app_client::rules::blobs::{Blob, read_blob};
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_app_client::rules::file_preview::{
    DocumentPreviewKind, DocumentViewMode, document_preview_kind, is_image_path, is_video_path,
    sniff_image_mime,
};
use minicode_app_client::rules::line_endings::normalize_line_breaks;
use minicode_connection::link::CommandError;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::blobs::BlobsRead;
use minicode_connection::minicode_protocol::workspace::{
    FileParams, FilesInspect, FilesReadBytes, FilesReadText, InspectParams, ReadPurpose,
};
use minicode_markdown::Document;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::code_block::CodePath;
use minicode_ui::file_reveal::{
    LocalBinaryProbe, REVEAL_LABEL, probe_local_unsupported_binary, reveal_local_path,
};
use minicode_ui::html_preview::HtmlPreview;
use minicode_ui::photos::{Decoded, FileRef, decoded_image};
use minicode_ui::preview_mode::{remember_view_mode, remembered_view_mode, view_mode_label};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, PX_14, TypeScaled};
use minicode_ui::video_player::{self, Failed};
use minicode_ui::viewer::{Gallery, ViewerItem};
use minicode_ui::{Icon, LucideIcon, Markdown, MarkdownLook, minibot_tokens};

use minibot_native::pressable::Pressable;
use minibot_native::settings::RevealUnsupportedFiles;

const MODAL_WIDTH: f32 = 860.;
const MODAL_HEIGHT: f32 = 640.;
const HEADER_HEIGHT: f32 = 48.;
const SOURCE_LINE_CAP: usize = 4000;

pub type PhotoOpened = Rc<dyn Fn(Gallery, &mut Window, &mut App)>;
pub type NoticeFn = Rc<dyn Fn(String, &mut App)>;

pub type OpenPathFn = Rc<dyn Fn(&CodePath, &mut Window, &mut App)>;
pub type CloseModalFn = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct PreviewHost {
    pub machines: Entity<Machines>,
    pub machine: MachineId,
    pub on_photo: PhotoOpened,
    pub on_notice: NoticeFn,
}

pub struct OpenTarget {
    pub machines: Entity<Machines>,
    pub machine: MachineId,
    pub path: String,
    pub line: Option<u32>,
}

impl OpenTarget {
    pub fn is_local(&self) -> bool {
        self.machine == MachineId::local()
    }
}

pub fn auto_reveal_enabled(cx: &App) -> bool {
    cx.try_global::<RevealUnsupportedFiles>()
        .is_some_and(|flag| flag.0)
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
}

pub fn open_attachment_file(
    host: PreviewHost,
    file: &FileRef,
    preview_host: impl Fn(OpenTarget, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let PreviewHost {
        machines,
        machine,
        on_photo,
        on_notice,
    } = host;
    let local = machine == MachineId::local();
    if let Some(blob_id) = file.blob_id.clone() {
        if is_video_path(&file.name) || file.mime_type.starts_with("video/") {
            let key = format!("minibot-blob:{}:{blob_id}", machine.0);
            let name = file.name.clone();
            let size = file.size;
            let failed: Failed = on_notice.clone();
            cx.spawn(async move |cx| {
                let read =
                    read_blob(&blob_id, Some(size), MAX_ATTACHMENT_BYTES, |params| {
                        Some(cx.update(|cx| {
                            machines.read(cx).request::<BlobsRead>(&machine, params, cx)
                        }))
                    })
                    .await;
                let Some(read) = read else {
                    return;
                };
                let video = match read {
                    Ok(blob) => {
                        let shown = name.clone();
                        cx.background_spawn(async move {
                            video_player::video_from_bytes(&shown, &blob.bytes, None)
                        })
                        .await
                    }
                    Err(error) => Err(format!("{} {error}", video_player::CANT_PLAY)),
                };
                cx.update(|cx| match video {
                    Ok(video) => video_player::play(&key, &name, video, None, failed, cx),
                    Err(reason) => failed(reason, cx),
                });
            })
            .detach();
            return;
        }
        on_notice(
            format!("Previewing uploaded {} is not supported here.", file.name),
            cx,
        );
        return;
    }
    if file.detail.is_none() {
        return;
    }
    let path = file.key.clone();
    if is_video_path(&path) || file.mime_type.starts_with("video/") {
        if local {
            video_player::play_local_path(PathBuf::from(path), None, on_notice, cx);
        } else {
            video_player::play_remote_path(machines, machine, path, None, on_notice, cx);
        }
        return;
    }
    if is_image_path(&path) {
        open_image_path(machines, machine, path, on_photo, on_notice, window, cx);
        return;
    }
    preview_host(
        OpenTarget {
            machines,
            machine,
            path,
            line: None,
        },
        window,
        cx,
    );
}

pub fn open_image_path(
    machines: Entity<Machines>,
    machine: MachineId,
    path: String,
    on_photo: PhotoOpened,
    on_notice: NoticeFn,
    window: &mut Window,
    cx: &mut App,
) {
    let name = file_name(&path);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let read = read_file_bytes(&path, ReadPurpose::Preview, None, |params| {
            Some(cx.update(|cx| {
                machines
                    .read(cx)
                    .request::<FilesReadBytes>(&machine, params, cx)
            }))
        })
        .await;
        let Some(read) = read else {
            return;
        };
        let decoded = match read {
            Err(error) => Err(format!("Couldn’t open {name}: {error}")),
            Ok(bytes) => match sniff_image_mime(&bytes) {
                None => Err(format!("{name} is not a readable image.")),
                Some(mime) => {
                    let svg = cx.update(|cx| cx.svg_renderer());
                    let blob = Blob {
                        name: name.clone(),
                        mime_type: mime.to_owned(),
                        size: bytes.len() as u64,
                        bytes,
                    };
                    cx.background_spawn(async move { decoded_image(blob, svg) })
                        .await
                }
            },
        };
        cx.update(|cx| match decoded {
            Ok(image) => {
                if let Some(gallery) = Gallery::new(Rc::from([ViewerItem::image(image, name)]), 0) {
                    let _ = handle.update(cx, |_, window, cx| on_photo(gallery, window, cx));
                }
            }
            Err(error) => on_notice(error, cx),
        });
    })
    .detach();
}

enum PreviewLoad {
    Loading,
    UnsupportedBinary {
        message: String,
    },
    Failed(String),
    Text {
        content: String,
        markdown: Option<Document>,
        svg: Option<Result<Decoded, String>>,
        html: Option<Entity<HtmlPreview>>,
    },
}

pub struct FilePreviewModal {
    target: OpenTarget,
    kind: Option<DocumentPreviewKind>,
    mode: DocumentViewMode,
    load: PreviewLoad,
    reveal_error: Option<String>,
    focus: FocusHandle,
    opener: Option<FocusHandle>,
    on_close: CloseModalFn,
    _loading: Option<Task<()>>,
    _decoding: Option<Task<()>>,
    _release: Subscription,
}

impl Focusable for FilePreviewModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FilePreviewModal {
    pub fn new(
        target: OpenTarget,
        opener: Option<FocusHandle>,
        on_close: CloseModalFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = document_preview_kind(&target.path);
        let mode = match (kind, target.line) {
            (Some(_), Some(_)) => DocumentViewMode::Source,
            (Some(kind), None) => remembered_view_mode(&target.path, kind, false, cx),
            (None, _) => DocumentViewMode::Source,
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let release = cx.on_release(|modal: &mut FilePreviewModal, cx| {
            if let PreviewLoad::Text {
                svg: Some(Ok(image)),
                html,
                ..
            } = std::mem::replace(&mut modal.load, PreviewLoad::Loading)
            {
                image.release_from_atlas(cx);
                if let Some(html) = html {
                    html.update(cx, |html, cx| html.set_visible(false, cx));
                }
            } else if let PreviewLoad::Text {
                html: Some(html), ..
            } = &modal.load
            {
                html.update(cx, |html, cx| html.set_visible(false, cx));
            }
        });
        let mut modal = Self {
            target,
            kind,
            mode,
            load: PreviewLoad::Loading,
            reveal_error: None,
            focus,
            opener,
            on_close,
            _loading: None,
            _decoding: None,
            _release: release,
        };
        modal.reload(window, cx);
        modal
    }

    #[cfg(test)]
    pub fn mode(&self) -> DocumentViewMode {
        self.mode
    }

    #[cfg(test)]
    pub fn kind(&self) -> Option<DocumentPreviewKind> {
        self.kind
    }

    #[cfg(test)]
    pub fn is_unsupported_binary(&self) -> bool {
        matches!(self.load, PreviewLoad::UnsupportedBinary { .. })
    }

    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(self.load, PreviewLoad::Text { .. })
    }

    pub fn set_mode(&mut self, mode: DocumentViewMode, cx: &mut Context<Self>) {
        let Some(kind) = self.kind else {
            return;
        };
        remember_view_mode(&self.target.path, kind, false, mode, cx);
        self.mode = mode;
        self.sync_html_visibility(cx);
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let PreviewLoad::Text {
            html: Some(html), ..
        } = &self.load
        {
            html.update(cx, |html, cx| html.set_visible(false, cx));
        }
        if let Some(opener) = self.opener.take() {
            window.focus(&opener, cx);
        }
        (self.on_close)(window, cx);
    }

    fn sync_html_visibility(&self, cx: &mut Context<Self>) {
        if let PreviewLoad::Text {
            html: Some(html), ..
        } = &self.load
        {
            let show = self.mode == DocumentViewMode::Preview;
            html.update(cx, |html, cx| html.set_visible(show, cx));
        }
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load = PreviewLoad::Loading;
        self.reveal_error = None;
        let local = self.target.is_local();
        let should_probe = local && self.kind.is_none();
        let path = self.target.path.clone();
        let machines = self.target.machines.clone();
        let machine = self.target.machine.clone();
        let read = machines.read(cx).request::<FilesReadText>(
            &machine,
            FileParams { path: path.clone() },
            cx,
        );
        self._loading = Some(cx.spawn_in(window, async move |modal, cx| {
            if should_probe {
                let probe_path = path.clone();
                let probed = cx
                    .background_spawn(async move {
                        probe_local_unsupported_binary(Path::new(&probe_path))
                    })
                    .await;
                if let LocalBinaryProbe::UnsupportedBinary { size } = probed {
                    let _ = modal.update(cx, |modal, cx| {
                        modal.load = PreviewLoad::UnsupportedBinary {
                            message: format!("Binary file, {size} bytes"),
                        };
                        cx.notify();
                    });
                    return;
                }
            }
            match read.await {
                Ok(file) => {
                    let content = normalize_line_breaks(&file.content);
                    let _ = modal.update(cx, |modal, cx| {
                        modal.finish_text(content, cx);
                    });
                }
                Err(error) => {
                    let (label, binary) = match &error {
                        CommandError::Server(wire) => match wire.reason.as_deref() {
                            Some("binary_file") => (Some("Binary file"), true),
                            Some("not_utf8") => (Some("Non-UTF-8 file"), false),
                            _ => (None, false),
                        },
                        _ => (None, false),
                    };
                    let mut message = error.to_string();
                    if let Some(label) = label
                        && let Ok(inspect) = cx.update(|_, cx| {
                            machines.read(cx).request::<FilesInspect>(
                                &machine,
                                InspectParams {
                                    paths: vec![path.clone()],
                                },
                                cx,
                            )
                        })
                        && let Ok(info) = inspect.await
                        && let Some(entry) = info.files.first()
                    {
                        message = format!("{label}, {} bytes", entry.size);
                    }
                    let _ = modal.update(cx, |modal, cx| {
                        modal.load = if binary {
                            PreviewLoad::UnsupportedBinary { message }
                        } else {
                            PreviewLoad::Failed(message)
                        };
                        cx.notify();
                    });
                }
            }
        }));
        cx.notify();
    }

    fn finish_text(&mut self, content: String, cx: &mut Context<Self>) {
        let markdown = (self.kind == Some(DocumentPreviewKind::Markdown))
            .then(|| Document::with_hard_breaks(&content));
        let html = (self.kind == Some(DocumentPreviewKind::Html)).then(|| {
            let show = self.mode == DocumentViewMode::Preview;
            let raw = content.clone();
            cx.new(|cx| {
                let mut preview = HtmlPreview::new(raw, cx);
                preview.set_visible(show, cx);
                preview
            })
        });
        let decode_svg = self.kind == Some(DocumentPreviewKind::Svg);
        let svg_bytes = decode_svg.then(|| content.as_bytes().to_vec());
        self.load = PreviewLoad::Text {
            content,
            markdown,
            svg: None,
            html,
        };
        if let Some(bytes) = svg_bytes {
            let svg_renderer = cx.svg_renderer();
            let blob = Blob {
                name: file_name(&self.target.path),
                mime_type: "image/svg+xml".to_owned(),
                size: bytes.len() as u64,
                bytes,
            };
            let decode = cx.background_spawn(async move { decoded_image(blob, svg_renderer) });
            self._decoding = Some(cx.spawn(async move |modal, cx| {
                let decoded = decode.await;
                let _ = modal.update(cx, |modal, cx| {
                    if let PreviewLoad::Text { svg, .. } = &mut modal.load
                        && let Some(Ok(previous)) = svg.replace(decoded)
                    {
                        previous.release_from_atlas(cx);
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn render_header(&self, t: &MiniTokens, cx: &mut Context<Self>) -> AnyElement {
        let tab = |id: &'static str, label: &'static str, mode: DocumentViewMode| {
            let selected = self.mode == mode;
            div()
                .id(id)
                .named(Role::Tab, label)
                .aria_selected(selected)
                .pressable(t)
                .px(px(10.))
                .py(px(4.))
                .rounded(t.r_xs)
                .text_step(PX_12)
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(selected, |tab| tab.bg(t.raised).text_color(t.ink))
                .when(!selected, |tab| {
                    tab.text_color(t.ink3).hover(|tab| tab.text_color(t.ink2))
                })
                .on_click(cx.listener(move |modal, _, _, cx| modal.set_mode(mode, cx)))
                .child(label)
        };
        let switcher = self.kind.map(|kind| {
            div()
                .id("minibot-preview-mode")
                .debug_selector(|| "minibot-preview-mode".to_owned())
                .named(Role::TabList, view_mode_label(kind))
                .flex()
                .flex_none()
                .gap(px(2.))
                .p(px(2.))
                .rounded(t.r_sm)
                .bg(t.sunk)
                .child(tab(
                    "minibot-mode-preview",
                    "Preview",
                    DocumentViewMode::Preview,
                ))
                .child(tab(
                    "minibot-mode-source",
                    "Source",
                    DocumentViewMode::Source,
                ))
        });
        div()
            .id("minibot-file-preview-header")
            .debug_selector(|| "minibot-file-preview-header".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(HEADER_HEIGHT))
            .px(px(16.))
            .border_b_1()
            .border_color(t.line2)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_step(PX_14)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(file_name(&self.target.path)),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(t.font_mono)
                            .text_step(PX_11)
                            .text_color(t.ink3)
                            .child(self.target.path.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .children(switcher)
                    .child(
                        div()
                            .id("minibot-file-preview-close")
                            .debug_selector(|| "minibot-file-preview-close".to_owned())
                            .named(Role::Button, "Close preview")
                            .pressable(t)
                            .size(px(32.))
                            .rounded_full()
                            .bg(t.sunk)
                            .hover(|btn| btn.bg(t.sunk2))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|modal, _, window, cx| modal.close(window, cx)))
                            .child(Icon::new(LucideIcon::X, px(16.), t.ink)),
                    ),
            )
            .into_any_element()
    }

    fn render_source(&self, content: &str, t: &MiniTokens) -> AnyElement {
        let highlight = self.target.line.map(|line| line as usize);
        let lines: Vec<&str> = content.lines().take(SOURCE_LINE_CAP).collect();
        let truncated = content.lines().count() > SOURCE_LINE_CAP;
        div()
            .id("minibot-file-source")
            .debug_selector(|| "minibot-file-source".to_owned())
            .size_full()
            .overflow_y_scroll()
            .p(px(16.))
            .font_family(t.font_mono)
            .text_step(PX_12)
            .line_height(px(20.))
            .children(lines.into_iter().enumerate().map(|(index, line)| {
                let number = index + 1;
                let active = highlight == Some(number);
                div()
                    .flex()
                    .gap(px(12.))
                    .px(px(6.))
                    .rounded(t.r_xs)
                    .when(active, |row| row.bg(t.accent.opacity(0.18)))
                    .child(
                        div()
                            .w(px(40.))
                            .flex_none()
                            .text_right()
                            .text_color(t.ink3)
                            .child(number.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.ink)
                            .child(line.to_owned()),
                    )
            }))
            .when(truncated, |body| {
                body.child(
                    div()
                        .mt(px(8.))
                        .text_color(t.ink3)
                        .child(format!("Showing first {SOURCE_LINE_CAP} lines.")),
                )
            })
            .into_any_element()
    }

    fn render_card(
        &self,
        title: String,
        detail: String,
        show_reveal: bool,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .named(Role::Button, label)
                .pressable(t)
                .flex()
                .items_center()
                .h(px(32.))
                .px(px(12.))
                .rounded_full()
                .bg(t.sunk)
                .hover(|btn| btn.bg(t.sunk2))
                .text_step(PX_12)
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.ink)
                .cursor_pointer()
                .child(label)
        };
        let path = self.target.path.clone();
        let reveal_path = self.target.path.clone();
        div()
            .id("minibot-file-preview-card")
            .debug_selector(|| "minibot-file-preview-card".to_owned())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                div()
                    .text_step(PX_14)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink)
                    .child(title),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_step(PX_13)
                    .text_color(t.ink2)
                    .child(detail),
            )
            .children(self.reveal_error.clone().map(|error| {
                div()
                    .mt(px(6.))
                    .text_step(PX_12)
                    .text_color(t.attn)
                    .child(error)
            }))
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(show_reveal && self.target.is_local(), |row| {
                        row.child(button("minibot-file-reveal", REVEAL_LABEL).on_click(
                            cx.listener(move |modal, _, _, cx| {
                                modal.reveal_error =
                                    reveal_local_path(Path::new(&reveal_path), cx).err();
                                cx.notify();
                            }),
                        ))
                    })
                    .child(
                        button("minibot-file-retry", "Retry")
                            .on_click(cx.listener(|modal, _, window, cx| modal.reload(window, cx))),
                    )
                    .child(button("minibot-file-copy-path", "Copy path").on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                        },
                    )),
            )
            .into_any_element()
    }
}

impl Render for FilePreviewModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minibot_tokens(cx).clone();
        let body = match &self.load {
            PreviewLoad::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_step(PX_13)
                .text_color(t.ink3)
                .child(format!("Opening {}…", file_name(&self.target.path)))
                .into_any_element(),
            PreviewLoad::UnsupportedBinary { message, .. } => self.render_card(
                format!("Couldn’t preview {}", file_name(&self.target.path)),
                message.clone(),
                true,
                &t,
                cx,
            ),
            PreviewLoad::Failed(message) => self.render_card(
                format!("Couldn’t open {}", file_name(&self.target.path)),
                message.clone(),
                false,
                &t,
                cx,
            ),
            PreviewLoad::Text {
                content,
                markdown,
                svg,
                html,
            } => {
                if self.mode == DocumentViewMode::Preview {
                    match self.kind {
                        Some(DocumentPreviewKind::Markdown) => {
                            let blocks = markdown
                                .as_ref()
                                .map(|doc| doc.blocks().to_vec())
                                .unwrap_or_default();
                            div()
                                .id("minibot-markdown-preview")
                                .debug_selector(|| "minibot-markdown-preview".to_owned())
                                .size_full()
                                .overflow_y_scroll()
                                .p(px(24.))
                                .child(
                                    Markdown::new(
                                        SharedString::from("minibot-file-markdown"),
                                        blocks,
                                        Rc::new(MarkdownLook::minibot(&t)),
                                    )
                                    .on_copy(|code, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code.to_owned(),
                                        ))
                                    }),
                                )
                                .into_any_element()
                        }
                        Some(DocumentPreviewKind::Svg) => {
                            let picture = match svg {
                                Some(Ok(image)) => Some(
                                    minicode_ui::photos::decoded_img(image.image.clone())
                                        .object_fit(ObjectFit::Contain)
                                        .max_w_full()
                                        .max_h_full()
                                        .into_any_element(),
                                ),
                                Some(Err(error)) => Some(
                                    div()
                                        .text_step(PX_12)
                                        .text_color(t.ink3)
                                        .child(error.clone())
                                        .into_any_element(),
                                ),
                                None => None,
                            };
                            div()
                                .id("minibot-svg-preview")
                                .debug_selector(|| "minibot-svg-preview".to_owned())
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .p(px(24.))
                                .children(picture)
                                .into_any_element()
                        }
                        Some(DocumentPreviewKind::Html) => match html {
                            Some(html) => div()
                                .id("minibot-html-preview")
                                .debug_selector(|| "minibot-html-preview".to_owned())
                                .size_full()
                                .child(html.clone())
                                .into_any_element(),
                            None => self.render_source(content, &t),
                        },
                        None => self.render_source(content, &t),
                    }
                } else {
                    self.render_source(content, &t)
                }
            }
        };
        div()
            .id("minibot-file-preview-backdrop")
            .debug_selector(|| "minibot-file-preview-backdrop".to_owned())
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.dialog_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .p(px(32.))
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|modal, _, window, cx| modal.close(window, cx)),
            )
            .on_key_down(cx.listener(|modal, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    modal.close(window, cx);
                }
            }))
            .child(
                div()
                    .id("minibot-file-preview-dialog")
                    .debug_selector(|| "minibot-file-preview-dialog".to_owned())
                    .w(px(MODAL_WIDTH))
                    .max_w_full()
                    .h(px(MODAL_HEIGHT))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .rounded(t.r_xl)
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .shadow(t.shadow_lg.clone())
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.render_header(&t, cx))
                    .child(div().flex_1().min_h_0().w_full().child(body)),
            )
    }
}

pub fn route_file_path(
    host: PreviewHost,
    code_path: &CodePath,
    open_modal: impl Fn(OpenTarget, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let PreviewHost {
        machines,
        machine,
        on_photo,
        on_notice,
    } = host;
    let local = machine == MachineId::local();
    let path = code_path.path.clone();
    if is_video_path(&path) {
        if local {
            video_player::play_local_path(PathBuf::from(path), None, on_notice, cx);
        } else {
            video_player::play_remote_path(machines, machine, path, None, on_notice, cx);
        }
        return;
    }
    if is_image_path(&path) {
        open_image_path(machines, machine, path, on_photo, on_notice, window, cx);
        return;
    }
    if local
        && code_path.line.is_none()
        && document_preview_kind(&path).is_none()
        && auto_reveal_enabled(cx)
    {
        let probe_path = PathBuf::from(&path);
        let handle = window.window_handle();
        let line = code_path.line;
        cx.spawn(async move |cx| {
            let probed = cx
                .background_spawn(async move { probe_local_unsupported_binary(&probe_path) })
                .await;
            cx.update(|cx| {
                if matches!(probed, LocalBinaryProbe::UnsupportedBinary { .. }) {
                    if let Err(error) = reveal_local_path(Path::new(&path), cx) {
                        on_notice(format!("Couldn’t reveal {}: {error}", file_name(&path)), cx);
                    }
                    return;
                }
                let _ = handle.update(cx, |_, window, cx| {
                    open_modal(
                        OpenTarget {
                            machines,
                            machine,
                            path,
                            line,
                        },
                        window,
                        cx,
                    );
                });
            });
        })
        .detach();
        return;
    }
    open_modal(
        OpenTarget {
            machines,
            machine,
            path,
            line: code_path.line,
        },
        window,
        cx,
    );
}

pub fn play_draft_video(
    file: &minicode_ui::draft_files::DraftFile,
    on_notice: NoticeFn,
    cx: &mut App,
) -> bool {
    if !is_video_path(&file.name) && !file.mime_type.starts_with("video/") {
        return false;
    }
    if let minicode_ui::draft_files::Bytes::Path(path) = &file.bytes {
        video_player::play_local_path(path.clone(), None, on_notice, cx);
        return true;
    }
    let key = format!("minibot-draft:{}", file.id);
    let name = file.name.clone();
    let file = file.clone();
    cx.spawn(async move |cx| {
        let shown = name.clone();
        let video = cx
            .background_spawn(async move {
                video_player::video_from_bytes(&shown, &file.ready_bytes().await?, None)
            })
            .await;
        cx.update(|cx| match video {
            Ok(video) => video_player::play(&key, &name, video, None, on_notice, cx),
            Err(reason) => on_notice(reason, cx),
        });
    })
    .detach();
    true
}
