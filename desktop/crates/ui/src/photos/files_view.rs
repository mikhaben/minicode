use std::rc::Rc;

use gpui::{
    AnyElement, CursorStyle, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use minicode_app_client::rules::attachments::{
    AttachmentCategory, attachment_category, attachment_meta,
};

use super::{
    Caption, File, FileRef, FilesLook, Frame, OpenFile, OpenPhoto, Photo, PhotoTexts, Variant,
};
use crate::a11y::Named;
use crate::type_scale::TypeScaled;
use crate::viewer::{Gallery, ViewerItem};
use crate::{Icon, LucideIcon};

fn glyph(category: AttachmentCategory) -> LucideIcon {
    match category {
        AttachmentCategory::Image => LucideIcon::FileImage,
        AttachmentCategory::Video => LucideIcon::FileVideo,
        AttachmentCategory::Audio => LucideIcon::FileAudio,
        AttachmentCategory::Archive => LucideIcon::FileArchive,
        AttachmentCategory::File => LucideIcon::FileText,
    }
}

fn framed(frame: gpui::Div, look: &FilesLook) -> gpui::Div {
    match look.frame {
        Frame::Ring(color) => frame.shadow(vec![gpui::BoxShadow {
            color,
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }]),
        Frame::Border { line, fill } => frame.border_1().border_color(line).bg(fill),
    }
}

fn text_state(texts: &PhotoTexts, key: &str, failed: bool) -> AnyElement {
    let selector = format!("photo-text-{key}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .role(if failed { Role::Alert } else { Role::Status })
        .text_step(texts.size)
        .text_color(texts.ink)
        .child(if failed {
            texts.failed.clone()
        } else {
            texts.loading.clone()
        })
        .into_any_element()
}

fn captioned(photo: AnyElement, caption: &Caption, file: &FileRef) -> AnyElement {
    let selector = format!("caption-{}", file.key);
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .max_w_full()
        .child(photo)
        .child(
            div()
                .debug_selector(move || selector.clone())
                .mt(caption.top)
                .flex()
                .min_w_0()
                .items_center()
                .gap(caption.gap)
                .text_step(caption.size)
                .text_color(caption.ink)
                .child(div().min_w_0().truncate().child(file.name.clone()))
                .child(div().flex_none().child(
                    minicode_app_client::rules::attachments::format_file_size(file.size),
                )),
        )
        .into_any_element()
}

pub fn files_with_open(
    look: &FilesLook,
    files: &[File],
    variant: Variant,
    open: &OpenPhoto,
    open_file: Option<&OpenFile>,
) -> gpui::Div {
    let ready: Rc<[ViewerItem]> = files
        .iter()
        .filter_map(|file| match &file.photo {
            Photo::Ready(image) => Some(ViewerItem::image(image.clone(), file.file.alt.clone())),
            _ => None,
        })
        .collect();
    let mut position = 0;
    div()
        .flex()
        .flex_wrap()
        .when(variant == Variant::Reply, |row| row.items_start())
        .gap(look.gap)
        .when(variant == Variant::Sent, |row| {
            row.justify_end().max_w(relative(look.sent_share))
        })
        .children(files.iter().map(|file| {
            let gallery = matches!(file.photo, Photo::Ready(_))
                .then(|| {
                    position += 1;
                    Gallery::new(ready.clone(), position - 1)
                })
                .flatten();
            div()
                .flex()
                .min_w_0()
                .max_w_full()
                .items_center()
                .gap(look.mark_gap)
                .child(view(look, file, variant, open, open_file, gallery))
                .when(file.file.from_phone, |view| {
                    view.child(
                        div()
                            .id(SharedString::from(format!("phone-{}", file.file.key)))
                            .named(Role::Image, "From a phone")
                            .flex()
                            .flex_none()
                            .child(Icon::new(
                                LucideIcon::Smartphone,
                                look.small_icon,
                                look.ink3,
                            )),
                    )
                })
        }))
}

fn view(
    look: &FilesLook,
    file: &File,
    variant: Variant,
    open: &OpenPhoto,
    open_file: Option<&OpenFile>,
    gallery: Option<Gallery>,
) -> AnyElement {
    if let (Some(texts), Photo::Loading | Photo::Failed(_)) = (&look.texts, &file.photo) {
        let failed = matches!(file.photo, Photo::Failed(_));
        return text_state(texts, &file.file.key, failed);
    }
    let selector = format!("photo-{}", file.file.key);
    let frame = framed(
        div()
            .debug_selector(move || selector.clone())
            .flex_none()
            .max_w_full()
            .rounded(look.radius)
            .overflow_hidden(),
        look,
    );
    let frame = match variant {
        Variant::Sent => frame
            .w(look.sent.width)
            .h(look.sent.height)
            .flex()
            .items_center()
            .justify_center(),
        Variant::Reply => frame,
    };
    match &file.photo {
        Photo::Ready(decoded) => {
            let image = super::decoded_img(decoded.image.clone());
            let image = match variant {
                Variant::Sent => image.size_full().object_fit(ObjectFit::Cover),
                Variant::Reply => {
                    let (width, height) = look.reply_size(decoded.width, decoded.height);
                    image
                        .w(px(width))
                        .h(px(height))
                        .max_w_full()
                        .object_fit(ObjectFit::Contain)
                }
            };
            let image = div()
                .id(SharedString::from(format!("image-{}", file.file.key)))
                .named(Role::Image, file.file.alt.clone())
                .flex()
                .max_w_full()
                .when(variant == Variant::Sent, |image| image.size_full())
                .child(image);
            let open = open.clone();
            let photo = frame
                .id(SharedString::from(format!("open-{}", file.file.key)))
                .named(Role::Button, format!("Open {} full screen", file.file.name))
                .cursor(CursorStyle::PointingHand)
                .when_some(gallery, |photo, gallery| {
                    photo.on_click(move |_, window, cx| open(gallery.clone(), window, cx))
                })
                .child(image)
                .into_any_element();
            match &look.caption {
                Some(caption) => captioned(photo, caption, &file.file),
                None => photo,
            }
        }
        Photo::Loading => frame
            .id(SharedString::from(format!("loading-{}", file.file.key)))
            .named(Role::Image, format!("Loading {}", file.file.name))
            .bg(look.fill)
            .child(Icon::new(LucideIcon::FileImage, look.icon, look.ink3))
            .into_any_element(),
        Photo::Chip => chip(look, &file.file, None, open_file),
        Photo::Failed(error) => chip(look, &file.file, Some(error), open_file),
    }
}

fn chip(
    look: &FilesLook,
    file: &FileRef,
    failure: Option<&String>,
    open_file: Option<&OpenFile>,
) -> AnyElement {
    let selector = format!("file-{}", file.key);
    let second = failure
        .cloned()
        .or_else(|| file.detail.clone())
        .unwrap_or_else(|| attachment_meta(&file.name, file.size));
    let base = div()
        .id(SharedString::from(format!("file-chip-{}", file.key)))
        .debug_selector(move || selector.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(look.chip_gap)
        .h(look.chip.height)
        .max_w(look.chip.width)
        .pl((look.chip.height - look.chip_tile) / 2.)
        .pr(look.chip_pad_right)
        .rounded(look.radius)
        .bg(look.fill)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(look.chip_tile)
                .rounded(look.tile_radius)
                .bg(look.tile_fill)
                .child(Icon::new(
                    glyph(attachment_category(&file.name, &file.mime_type)),
                    look.icon,
                    look.ink2,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .line_height(relative(look.chip_line))
                .child(
                    div()
                        .truncate()
                        .text_step(look.name_size)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look.ink)
                        .child(file.name.clone()),
                )
                .child(
                    div()
                        .text_step(look.meta_size)
                        .text_color(look.ink3)
                        .child(second),
                ),
        );
    match open_file.filter(|_| can_open_chip(file)) {
        Some(open_file) => {
            let file_ref = file.clone();
            let open_file = open_file.clone();
            base.named(Role::Button, format!("Open {}", file.name))
                .cursor(CursorStyle::PointingHand)
                .on_click(move |_, window, cx| open_file(&file_ref, window, cx))
                .into_any_element()
        }
        None => base.into_any_element(),
    }
}

fn can_open_chip(file: &FileRef) -> bool {
    if file.blob_id.is_some() {
        minicode_app_client::rules::file_preview::is_video_path(&file.name)
            || file.mime_type.starts_with("video/")
    } else {
        file.detail.is_some()
    }
}
