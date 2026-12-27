use std::sync::Arc;

use super::*;
use crate::photos::PREVIEW_PIXELS;
use crate::transcript::ImageFit;
use minicode_app_client::rules::blobs::Blob;
use minicode_ui::photos::{
    decoded_image_with_source, decoded_preview_with_source, decoded_thumbnail,
    decoded_thumbnail_with_source, release_unused_image,
};
use minicode_ui::viewer::Media;

pub(super) struct ViewerState {
    viewing: Option<Viewing>,
    focus: minicode_ui::modal::ModalFocus,
    opener: Option<FocusHandle>,
    leave: Option<Task<()>>,
    loads: Vec<Task<()>>,
}

impl ViewerState {
    pub(super) fn new(cx: &mut Context<SessionView>) -> Self {
        Self {
            viewing: None,
            focus: minicode_ui::modal::ModalFocus::new(cx),
            opener: None,
            leave: None,
            loads: Vec::new(),
        }
    }

    pub(super) fn viewing(&self) -> Option<&Viewing> {
        self.viewing.as_ref()
    }

    pub(super) fn focus(&self) -> &minicode_ui::modal::ModalFocus {
        &self.focus
    }

    pub(super) fn release_all(&mut self, cx: &mut App) {
        self.leave = None;
        self.loads.clear();
        if let Some(viewing) = self.viewing.take() {
            viewing.release_from_atlas(cx);
        }
    }
}

fn release_image_load(load: Option<ImageLoad>, cx: &mut App) {
    if let Some(ImageLoad::Ready(decoded)) = load {
        decoded.release_from_atlas(cx);
    }
}

pub(super) fn decoded_request(
    blob: Blob,
    fit: ImageFit,
    svg: gpui::SvgRenderer,
) -> Result<minicode_ui::photos::Decoded, String> {
    match fit {
        ImageFit::Thumbnail => decoded_thumbnail(blob, svg),
        ImageFit::Preview => decoded_preview_with_source(Arc::new(blob), svg, PREVIEW_PIXELS),
        ImageFit::Full => decoded_image_with_source(Arc::new(blob), svg),
    }
}

fn release_link_meta(meta: Option<LinkMeta>, cx: &mut App) {
    if let Some(favicon) = meta.and_then(|meta| meta.favicon) {
        release_unused_image(favicon, cx);
    }
}

fn apply_viewer_hydration(
    view: gpui::WeakEntity<SessionView>,
    opening: u64,
    index: usize,
    result: Result<minicode_ui::photos::Decoded, String>,
    cx: &mut gpui::AsyncApp,
) {
    let _ = view.update(cx, |view, cx| {
        let Some(viewing) = &mut view.viewer.viewing else {
            return;
        };
        if viewing.opening() != opening {
            return;
        }
        let previous = match result {
            Ok(full) => viewing.replace_image(index, full),
            Err(error) => viewing.fail_image(index, error),
        };
        if let Some(previous) = previous {
            previous.release_from_atlas(cx);
        }
        cx.notify();
    });
}

impl SessionView {
    pub(super) fn release_media(&mut self, view: gpui::EntityId, cx: &mut App) {
        self.viewer.release_all(cx);
        let (images, favicons) = self.transcript.take_media_for_release();
        for decoded in images {
            decoded.release_from_atlas(cx);
        }
        for favicon in favicons {
            release_unused_image(favicon, cx);
        }
        minicode_ui::photos::release_embedded_images(view, cx);
        minicode_ui::visuals::release_cached_drawings(cx);
        minicode_ui::markdown::release_cached_diagrams(cx);
    }

    pub(super) fn load_images(&mut self, cx: &mut Context<Self>) {
        for file in self.transcript.unloaded_path_images() {
            let key = format!("path:{}", file.path.as_deref().expect("a path image"));
            let previous = self.transcript.set_image(key.clone(), ImageLoad::Loading);
            release_image_load(previous, cx);
            let machine = self.machine.clone();
            cx.spawn(async move |view, cx| {
                let blob =
                    crate::composer::attachment_image::read_attachment_blob(machine, file, cx)
                        .await;
                let svg = cx.update(|cx| cx.svg_renderer());
                let decoded = match blob {
                    Ok(blob) => {
                        cx.background_spawn(async move { decoded_thumbnail_with_source(blob, svg) })
                            .await
                    }
                    Err(error) => Err(error),
                };
                let load = match decoded {
                    Ok(image) => ImageLoad::Ready(image),
                    Err(error) => ImageLoad::Failed(error),
                };
                let _ = view.update(cx, |view, cx| {
                    let previous = view.transcript.set_image(key, load);
                    release_image_load(previous, cx);
                    cx.notify();
                });
            })
            .detach();
        }
        let note_images = self.transcript.unloaded_note_images();
        let note_set: std::collections::HashSet<String> = note_images.iter().cloned().collect();
        let mut seen = std::collections::HashSet::new();
        let mut images = Vec::new();
        for (id, size, fit) in self.transcript.unloaded_image_requests() {
            if seen.insert(id.clone()) {
                let fit = if note_set.contains(&id) {
                    ImageFit::Full
                } else {
                    fit
                };
                images.push((id, Some(size), fit));
            }
        }
        for id in note_images {
            if seen.insert(id.clone()) {
                images.push((id, None, ImageFit::Full));
            }
        }
        for (blob_id, size, fit) in images {
            #[cfg(test)]
            gpui::frame_stats::count("image reads started");
            let previous = self
                .transcript
                .set_image(blob_id.clone(), ImageLoad::Loading);
            release_image_load(previous, cx);
            cx.spawn(async move |view, cx| {
                let read = read_blob(&blob_id, size, MAX_ATTACHMENT_BYTES, |params| {
                    view.update(cx, |view, cx| view.machine.request::<BlobsRead>(params, cx))
                        .ok()
                });
                let Some(read) = read.await else {
                    return;
                };
                let svg = cx.update(|cx| cx.svg_renderer());
                let decoded = match read {
                    Ok(blob) => {
                        cx.background_spawn(async move { decoded_request(blob, fit, svg) })
                            .await
                    }
                    Err(error) => Err(error),
                };
                let load = match decoded {
                    Ok(image) => ImageLoad::Ready(image),
                    Err(error) => ImageLoad::Failed(error),
                };
                let _ = view.update(cx, |view, cx| {
                    let previous = view.transcript.set_image(blob_id, load);
                    release_image_load(previous, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn load_links(&mut self, cx: &mut Context<Self>) {
        for url in self.transcript.unloaded_links() {
            if let Some(linked) = minicode_display::github::parse_github_work_item_url(&url) {
                let cwd = self
                    .live
                    .value()
                    .map(|host| host.session.cwd.clone())
                    .unwrap_or_default();
                let reads = self.transcript.status_reads();
                let github = cx.new(|cx| {
                    crate::link_preview::GithubPreview::new(
                        linked,
                        cwd,
                        self.machine.clone(),
                        reads,
                        cx,
                    )
                });
                cx.observe(&github, |_, _, cx| cx.notify()).detach();
                self.transcript.set_github_link(url, github);
                continue;
            }
            let request = self
                .machine
                .request::<LinksPreview>(LinksPreviewParams { url: url.clone() }, cx);
            cx.spawn(async move |view, cx| {
                let preview = request.await.ok();
                let _ = view.update(cx, |view, cx| {
                    let meta = preview
                        .map(|preview| LinkMeta {
                            favicon: preview
                                .favicon_data_url
                                .as_deref()
                                .and_then(|data_url| decode_favicon(data_url, cx)),
                            title: preview.title,
                            github: None,
                        })
                        .unwrap_or_default();
                    let previous = view.transcript.set_link(url, meta);
                    release_link_meta(previous, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn open_viewer(
        &mut self,
        gallery: Gallery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        enum HydrateSource {
            Encoded(Arc<Blob>),
            Blob(Attachment),
            Missing(String),
        }

        self.viewer.release_all(cx);
        self.viewer.opener = window.focused(cx);
        let mut viewing = Viewing::new(gallery, cx.background_executor().now());
        let opening = viewing.opening();
        let hydrate: Vec<(usize, HydrateSource)> = viewing
            .gallery()
            .items()
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let Media::Image(decoded) = &item.media else {
                    return None;
                };
                if !decoded.is_thumbnail_only() {
                    return None;
                }
                let source = if let Some(encoded) = decoded.encoded_source().cloned() {
                    HydrateSource::Encoded(encoded)
                } else if let Some(attachment) = item
                    .attachment
                    .as_ref()
                    .filter(|attachment| attachment.blob_id.is_some())
                {
                    HydrateSource::Blob(attachment.clone())
                } else {
                    HydrateSource::Missing(format!("{} full image is unavailable", item.name))
                };
                Some((index, source))
            })
            .collect();
        for (index, source) in hydrate {
            match source {
                HydrateSource::Encoded(encoded) => {
                    let svg = cx.svg_renderer();
                    let task = cx.spawn(async move |view, cx| {
                        let result = cx
                            .background_spawn(async move { decoded_image((*encoded).clone(), svg) })
                            .await;
                        apply_viewer_hydration(view, opening, index, result, cx);
                    });
                    self.viewer.loads.push(task);
                }
                HydrateSource::Blob(attachment) => {
                    let machine = self.machine.clone();
                    let task = cx.spawn(async move |view, cx| {
                        let result = crate::composer::attachment_image::read_attachment_image(
                            machine, attachment, cx,
                        )
                        .await;
                        apply_viewer_hydration(view, opening, index, result, cx);
                    });
                    self.viewer.loads.push(task);
                }
                HydrateSource::Missing(message) => {
                    if let Some(previous) = viewing.fail_image(index, message) {
                        previous.release_from_atlas(cx);
                    }
                }
            }
        }
        self.viewer.viewing = Some(viewing);
        self.viewer.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn play_file_for(
        view: gpui::WeakEntity<Self>,
        machine: &Machine,
        file: &minicode_ui::draft_files::DraftFile,
        cx: &mut App,
    ) {
        let failed: crate::video::Failed = Rc::new(move |reason, cx| {
            let _ = view.update(cx, |view, cx| view.problem(reason, cx));
        });
        crate::video::play_file(file, machine, failed, cx);
    }

    pub(crate) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewing) = &mut self.viewer.viewing else {
            return;
        };
        if viewing.phase == Phase::Leaving {
            return;
        }
        self.viewer.loads.clear();
        viewing.phase = Phase::Leaving;
        viewing.since = cx.background_executor().now();
        if let Some(opener) = self.viewer.opener.take() {
            window.focus(&opener, cx);
        }
        let leave = modal::transition(VIEWER_MOTION, cx);
        self.viewer.leave = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(leave).await;
            let _ = view.update(cx, |view, cx| {
                if let Some(viewing) = view.viewer.viewing.take() {
                    viewing.release_from_atlas(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
    use minicode_ui::draft_files::DraftFile;

    use super::*;

    #[gpui::test]
    fn remote_mkv_play_via_real_reply_actions_reports_unsupported_without_double_lease_panic(
        cx: &mut gpui::TestAppContext,
    ) {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId("remote-box".into()),
        };
        let (view, cx) = cx.add_window_view(|_, cx| {
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            SessionView::new(
                DraftKey {
                    environment_id: "remote-box".into(),
                    session_id: "s-remote".into(),
                },
                "s-remote".into(),
                composer,
                machine.clone(),
                Rc::new(Clock::system()),
                cx,
            )
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let data = serde_json::from_value(serde_json::json!({
                "kind": "snapshot",
                "value": {
                    "projectId": "p1",
                    "app": "minicode",
                    "revision": 1,
                    "status": "idle",
                    "createdAt": 1,
                    "updatedAt": 1,
                    "session": {
                        "id": "s-remote",
                        "harness": "claude",
                        "model": "claude:opus",
                        "modelSettings": {},
                        "runtimeMode": "supervised",
                        "title": "Remote",
                        "cwd": "/srv/p1",
                        "blocks": []
                    }
                }
            }))
            .expect("synthetic remote session");
            view.step(
                Ok(Step::Snapshot {
                    data,
                    cursor: "1".into(),
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let mkv = DraftFile::from_attachment(Attachment {
            blob_id: None,
            path: Some("/srv/demo.mkv".into()),
            name: "demo.mkv".into(),
            mime_type: "video/x-matroska".into(),
            kind: AttachmentKind::File,
            size: 40 * 1024 * 1024,
            origin: None,
        });
        assert!(mkv.opens_as_video());

        let play_file = view
            .update(cx, |view, cx| view.reply_actions(cx).play_file)
            .expect("SessionView play_file callback");
        cx.update(|window, cx| play_file(&mkv, window, cx));
        cx.run_until_parked();

        let notice = view
            .update(cx, |view, cx| view.notice(cx))
            .expect("unsupported remote .mkv raises visible SessionView notice");
        assert!(
            notice.text.contains("demo.mkv") && notice.text.contains("isn’t a supported video"),
            "unexpected notice: {}",
            notice.text
        );

        let unavailable = DraftFile::from_attachment(Attachment {
            blob_id: None,
            path: None,
            name: "missing.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size: 1024,
            origin: None,
        });
        cx.update(|window, cx| play_file(&unavailable, window, cx));
        cx.run_until_parked();
        let notice = view
            .update(cx, |view, cx| view.notice(cx))
            .expect("unavailable attachment raises visible notice");
        assert!(
            notice.text.contains("missing.mov"),
            "unexpected notice: {}",
            notice.text
        );
    }
}
