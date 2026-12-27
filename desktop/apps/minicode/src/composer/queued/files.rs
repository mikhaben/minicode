use std::rc::Rc;

use super::*;
use crate::composer::attachment_image::read_attachment_image;
use gpui::{AnyElement, IntoElement, Window, div, prelude::*, px};
use minicode_connection::minicode_protocol::{
    auth::DeviceKind,
    sessions::{Attachment, AttachmentKind},
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::type_scale::{PX_11, TypeScaled};
use minicode_ui::{
    Icon,
    draft_files::{DraftFile, attachment_key},
    file_icon::{file_type_icon, folder_type_icon},
    icon::HugeIcon,
    photos::ImageLoad,
    tooltip::tooltip,
};

pub(super) fn draft_files(
    files: &[Attachment],
    images: &HashMap<String, ImageLoad>,
) -> Vec<DraftFile> {
    files
        .iter()
        .map(|attachment| {
            let photo = attachment_key(attachment).and_then(|key| match images.get(&key) {
                Some(ImageLoad::Ready(photo)) => Some(photo.clone()),
                _ => None,
            });
            let mut file = DraftFile::from_attachment(attachment.clone());
            file.photo = photo;
            file
        })
        .collect()
}

pub(super) fn file_count(
    id: &str,
    files: &[Attachment],
    look: &minicode_theme::Theme,
) -> AnyElement {
    let selector = format!("queued-files-{id}");
    div()
        .id(selector.clone())
        .debug_selector(move || selector.clone())
        .named(gpui::Role::Group, format!("{} files", files.len()))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .pl(px(3.))
        .pr(px(6.))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(look.fill_control)
        .text_step(PX_11)
        .text_color(look.text_tertiary)
        .tooltip(tooltip(
            files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        ))
        .child(Icon::new(HugeIcon::File, px(13.), look.text_tertiary))
        .child(files.len().to_string())
        .into_any_element()
}

impl Queue {
    pub(super) fn load_files(&mut self, cx: &mut Context<Self>) {
        let waiting = self.waiting_rows();
        let files: Vec<_> = self
            .source
            .session
            .queued_messages
            .iter()
            .filter(|message| message.agent_messages.is_empty())
            .flat_map(|message| &message.attachments)
            .chain(waiting.iter().flat_map(|message| &message.attachments))
            .filter(|file| file.kind == AttachmentKind::Image)
            .cloned()
            .collect();
        let kept: HashSet<_> = files
            .iter()
            .filter_map(attachment_key)
            .chain(
                self.edit
                    .iter()
                    .flat_map(|edit| &edit.input.read(cx).files)
                    .filter_map(|file| file.backend_attachment().and_then(attachment_key)),
            )
            .collect();
        let drop_keys: Vec<String> = self
            .images
            .keys()
            .filter(|key| !kept.contains(*key))
            .cloned()
            .collect();
        for key in drop_keys {
            if let Some(ImageLoad::Ready(photo)) = self.images.remove(&key) {
                photo.release_from_atlas(cx);
            }
        }
        for file in files {
            let Some(key) = attachment_key(&file) else {
                continue;
            };
            if self.images.contains_key(&key) {
                continue;
            }
            self.images.insert(key.clone(), ImageLoad::Loading);
            let machine = self.machine.clone();
            cx.spawn(async move |queue, cx| {
                let load = match read_attachment_image(machine, file, cx).await {
                    Ok(photo) => ImageLoad::Ready(photo),
                    Err(error) => ImageLoad::Failed(error),
                };
                let _ = queue.update(cx, |queue, cx| {
                    if let Some(ImageLoad::Ready(previous)) = queue.images.insert(key, load) {
                        previous.release_from_atlas(cx);
                    }
                    let inputs = queue
                        .edit
                        .iter()
                        .map(|edit| edit.input.clone())
                        .chain(queue.composer.upgrade())
                        .collect::<Vec<_>>();
                    for input in inputs {
                        input.update(cx, |input, cx| {
                            for file in &mut input.files {
                                if let Some(ImageLoad::Ready(photo)) = file
                                    .backend_attachment()
                                    .and_then(attachment_key)
                                    .and_then(|key| queue.images.get(&key))
                                    && let Some(previous) = file.photo.replace(photo.clone())
                                {
                                    previous.release_from_atlas(cx);
                                }
                            }
                            cx.notify();
                        });
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn file_chip(
        &self,
        id: &str,
        file: &Attachment,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let look = *minicode_ui::theme(cx);
        let state = attachment_key(file).and_then(|key| self.images.get(&key));
        let title = match state {
            Some(ImageLoad::Failed(error)) => format!("{}: {error}", file.name),
            _ => file.path.as_ref().unwrap_or(&file.name).clone(),
        };
        let selector = id.to_owned();
        let mut chip = div()
            .id(id.to_owned())
            .debug_selector(move || selector.clone())
            .flex()
            .flex_none()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .rounded(RADIUS_DESKTOP.sm)
            .tooltip(tooltip(title));
        if let Some(ImageLoad::Ready(photo)) = state {
            let input = self
                .edit
                .as_ref()
                .filter(|edit| edit.in_composer)
                .map(|edit| edit.input.clone())
                .or_else(|| self.composer.upgrade());
            let photo = photo.clone();
            let mut shown = DraftFile::from_attachment(file.clone());
            shown.photo = Some(photo.clone());
            let opened =
                minicode_ui::draft_files::gallery(std::slice::from_ref(&shown), &shown.id, None);
            let focus = minicode_ui::focus::tab_stop(id.to_owned(), window, cx);
            chip = chip
                .named(
                    gpui::Role::Button,
                    format!("Open {} full screen", file.name),
                )
                .track_button(&focus)
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    if let (Some(input), Some(opened)) = (&input, &opened) {
                        input.update(cx, |input, cx| input.show_photo(opened.clone(), window, cx));
                    }
                })
                .child(
                    minicode_ui::photos::decoded_img(photo.thumbnail())
                        .size(px(20.))
                        .rounded(RADIUS_DESKTOP.xs)
                        .object_fit(gpui::ObjectFit::Cover),
                );
        } else {
            let icon = if file.mime_type == minicode_ui::draft_files::FOLDER_MIME {
                folder_type_icon(&file.name, px(13.))
            } else {
                file_type_icon(&file.name, px(13.))
            };
            let shown = DraftFile::from_attachment(file.clone());
            let plays_video = shown.opens_as_video();
            let machine = self.machine.clone();
            let composer = self.composer.clone();
            chip = chip
                .bg(look.fill_control)
                .py(px(2.))
                .pl(px(2.))
                .pr(px(6.))
                .when(plays_video, |chip| {
                    let focus = minicode_ui::focus::tab_stop(id.to_owned(), window, cx);
                    chip.named(gpui::Role::Button, format!("Play {}", file.name))
                        .track_button(&focus)
                        .cursor_pointer()
                        .hover(move |chip| chip.bg(look.fill_strong))
                        .on_click(move |_, _, cx| {
                            let composer = composer.clone();
                            let failed: crate::video::Failed = Rc::new(move |reason, cx| {
                                let _ = composer.update(cx, |composer, cx| {
                                    composer.show_notice(reason, cx);
                                });
                            });
                            crate::video::play_file(&shown, &machine, failed, cx);
                        })
                })
                .child(
                    div()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .max_w(px(110.))
                        .truncate()
                        .text_step(PX_11)
                        .text_color(look.text_secondary)
                        .child(file.name.clone()),
                );
        }
        if file
            .origin
            .as_ref()
            .is_some_and(|origin| origin.kind == DeviceKind::Mobile)
        {
            chip = chip.child(Icon::new(HugeIcon::Smartphone, px(12.), look.text_tertiary));
        }
        chip.into_any_element()
    }
}
