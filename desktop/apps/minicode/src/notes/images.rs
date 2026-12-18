use super::*;
use minicode_ui::field::Highlight;

impl Notes {
    pub(super) fn highlight(&mut self, cx: &mut Context<Self>) {
        let look = *minicode_ui::theme(cx);
        let body = self.body.read(cx).text().to_owned();
        let highlights = minicode_app_client::rules::markdown_source::heading_ranges(&body)
            .into_iter()
            .map(|range| Highlight {
                range,
                color: look.heading,
            })
            .collect();
        let height = (minicode_app_client::rules::markdown_source::line_count(&body) as f32 * 20.)
            .max(448. - 24.);
        self.body.update(cx, |field, cx| {
            field.set_highlights(highlights, cx);
            field.set_height_range(gpui::px(height), gpui::px(height), cx);
        });
    }

    pub(super) fn add_images(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.image_busy {
            return;
        }
        let Some(id) = self.selected.clone() else {
            return;
        };
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ["png", "jpg", "jpeg", "gif", "webp", "svg"]
                            .contains(&ext.to_lowercase().as_str())
                    })
            })
            .collect();
        if paths.is_empty() {
            if let Some(draft) = self.drafts.get_mut(&id) {
                draft.error = Some("Drop a PNG, JPG, GIF, WebP, or SVG image.".into());
            }
            cx.notify();
            return;
        }
        let range = self.body.read(cx).selection().range.clone();
        self.image_busy = true;
        self.image_drag = false;
        let target = id.clone();
        cx.spawn(async move |notes, cx| {
            let mut images = Vec::new();
            let mut error = None;
            for path in paths {
                let request = notes.update(cx, |notes, cx| {
                    notes.machine.request::<NotesSaveImage>(
                        NotesSaveImageParams {
                            note_id: id.clone(),
                            path: Some(path.to_string_lossy().into_owned()),
                            blob_id: None,
                            app: None,
                        },
                        cx,
                    )
                });
                let Ok(request) = request else {
                    return;
                };
                match request.await {
                    Ok(image) => images.push(image),
                    Err(failure) => {
                        error.get_or_insert_with(|| failure.to_string());
                    }
                }
            }
            let _ = notes.update(cx, |notes, cx| {
                notes.image_busy = false;
                let Some(draft) = notes.drafts.get_mut(&target) else {
                    cx.notify();
                    return;
                };
                if draft.deletion.is_some() {
                    cx.notify();
                    return;
                }
                if images.is_empty() {
                    draft.error = error;
                    cx.notify();
                    return;
                }
                let (body, cursor) = insert_images(&draft.note.body, range, &images);
                draft.note.body = body.clone();
                draft.revision += 1;
                draft.dirty = true;
                if notes.selected.as_ref() == Some(&target) {
                    notes.body.update(cx, |field, cx| {
                        field.set_text(body, cx);
                        field.select_range(cursor..cursor, cx);
                    });
                    notes.highlight(cx);
                    notes.focus_body = true;
                }
                notes.queue.push_back(Operation::Save {
                    id: target,
                    finalize: false,
                });
                notes.pump(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn insert_images(
    body: &str,
    range: std::ops::Range<usize>,
    images: &[NoteImage],
) -> (String, usize) {
    let mut text = minicode_ui::field::FieldText::default();
    text.set_text(body.to_owned());
    let from = text.byte_offset(range.start);
    let to = text.byte_offset(range.end.max(range.start));
    let before = &body[..from];
    let after = &body[to..];
    let padding_before = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let padding_after = if after.is_empty() || after.starts_with("\n\n") {
        ""
    } else if after.starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let block = images
        .iter()
        .map(|image| {
            let name = image
                .name
                .replace(['\r', '\n'], " ")
                .replace('\\', "\\\\")
                .replace('[', "\\[")
                .replace(']', "\\]");
            format!("![{name}]({})", image.reference)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let inserted = format!("{before}{padding_before}{block}");
    let cursor = inserted.encode_utf16().count();
    (format!("{inserted}{padding_after}{after}"), cursor)
}
