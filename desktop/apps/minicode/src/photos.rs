use std::collections::HashMap;

use gpui::{AnyElement, IntoElement, div, prelude::*, px, size};
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_connection::minicode_protocol::sessions::ImageRef;
use minicode_theme::{MOTION, RADIUS_DESKTOP, SHADOW_DIALOG, SHADOW_FLOAT, Theme};
use minicode_ui::Backdrop;
use minicode_ui::modal::Motion;
use minicode_ui::photos::{
    Caption, File, FileRef, FilesLook, Frame, ImageLoad, OpenPhoto, Photo, PhotoTexts, Variant,
    files,
};
use minicode_ui::type_scale::{PX_11, PX_12, TextStep};
use minicode_ui::viewer::{NEXT_LABEL, PREVIOUS_LABEL, ViewerLook};

pub const LOADING_IMAGE: &str = "Loading generated image…";
pub const IMAGE_FAILED: &str = "Could not open generated image.";
pub const VIEWER_MOTION: Motion = Motion::None;
const PAD_X: f32 = 16.;
const PAD_Y: f32 = 12.;
const PREVIEW_WIDTH: f32 = 360.;
const PREVIEW_HEIGHT: f32 = 240.;
const PREVIEW_BACKING_SCALE: f32 = 2.;
pub const PREVIEW_PIXELS: (u32, u32) = (
    (PREVIEW_WIDTH * PREVIEW_BACKING_SCALE) as u32,
    (PREVIEW_HEIGHT * PREVIEW_BACKING_SCALE) as u32,
);
const TEXT_SIZE: TextStep = PX_12;
const CAPTION_TOP: f32 = 4.;
const CAPTION_GAP: f32 = 8.;
const CAPTION_SIZE: TextStep = PX_11;
const CHIP_WIDTH: f32 = 230.;
const CHIP_HEIGHT: f32 = 48.;
const CHIP_TILE: f32 = 36.;
const CHIP_GAP: f32 = 6.;
const CHIP_PAD_RIGHT: f32 = 12.;
const CHIP_LINE: f32 = 1.3;
const ICON: f32 = 16.;
const SMALL_ICON: f32 = 12.;
const GAP: f32 = 6.;
const MARK_GAP: f32 = 4.;
const NAME_SIZE: TextStep = PX_12;
const SENT_WIDTH: f32 = 120.;
const SENT_HEIGHT: f32 = 90.;
const SENT_SHARE: f32 = 0.7;
const VIEWER_PADDING: f32 = 24.;
const CLOSE: f32 = 36.;
const CLOSE_INSET: f32 = 16.;
const CLOSE_ICON: f32 = 16.;
const SCRIM_BLUR: f32 = 4.;
const CLOSE_BLUR: f32 = 12.;
pub const VIEWER_LABEL_PREFIX: &str = "Image preview: ";
pub const CLOSE_VIEWER_LABEL: &str = "Close image preview";
const CLOSE_TOOLTIP: &str = "Close";

pub fn files_look(theme: &Theme) -> FilesLook {
    FilesLook {
        radius: RADIUS_DESKTOP.lg,
        tile_radius: RADIUS_DESKTOP.sm,
        frame: Frame::Border {
            line: theme.stroke_control,
            fill: theme.fill_subtle,
        },
        texts: Some(PhotoTexts {
            loading: LOADING_IMAGE.into(),
            failed: IMAGE_FAILED.into(),
            size: TEXT_SIZE,
            ink: theme.text_tertiary,
        }),
        caption: Some(Caption {
            top: px(CAPTION_TOP),
            gap: px(CAPTION_GAP),
            size: CAPTION_SIZE,
            ink: theme.text_tertiary,
        }),
        fill: theme.fill_subtle,
        tile_fill: theme.fill_control,
        ink: theme.text,
        ink2: theme.text_secondary,
        ink3: theme.text_tertiary,
        reply: size(px(PREVIEW_WIDTH), px(PREVIEW_HEIGHT)),
        sent: size(px(SENT_WIDTH), px(SENT_HEIGHT)),
        sent_share: SENT_SHARE,
        gap: px(GAP),
        mark_gap: px(MARK_GAP),
        icon: px(ICON),
        small_icon: px(SMALL_ICON),
        chip: size(px(CHIP_WIDTH), px(CHIP_HEIGHT)),
        chip_tile: px(CHIP_TILE),
        chip_gap: px(CHIP_GAP),
        chip_pad_right: px(CHIP_PAD_RIGHT),
        name_size: NAME_SIZE,
        meta_size: CAPTION_SIZE,
        chip_line: CHIP_LINE,
    }
}

pub fn viewer_look(theme: &Theme) -> ViewerLook {
    ViewerLook {
        canvas: gpui::transparent_black(),
        checker: [theme.text, theme.bg.opacity(0.14)],
        scrim: theme.scrim,
        ease: MOTION.ease,
        motion: VIEWER_MOTION,
        radius: px(0.),
        shadow: vec![SHADOW_DIALOG],
        close_fill: theme.scrim,
        close_hover: theme.fill_strong,
        close_ink: theme.text_secondary,
        close_hover_ink: theme.text,
        close_border: Some(theme.stroke_control),
        close_shadow: vec![SHADOW_FLOAT],
        padding: px(VIEWER_PADDING),
        close: px(CLOSE),
        close_inset: px(CLOSE_INSET),
        close_icon: px(CLOSE_ICON),
        video_fill: theme.bg,
        blur: Some(Backdrop {
            blur: px(SCRIM_BLUR),
            saturation: 1.,
        }),
        close_blur: Some(Backdrop {
            blur: px(CLOSE_BLUR),
            saturation: 1.,
        }),
        close_ring: Some(theme.accent),
        label_prefix: VIEWER_LABEL_PREFIX.into(),
        close_label: CLOSE_VIEWER_LABEL.into(),
        close_tooltip: Some(CLOSE_TOOLTIP.into()),
        previous_tooltip: Some(PREVIOUS_LABEL.into()),
        next_tooltip: Some(NEXT_LABEL.into()),
    }
}

fn generated_file(image: &ImageRef, images: &HashMap<String, ImageLoad>) -> File {
    let file = FileRef::of_image(image);
    if file.photo_blob().is_some() {
        return File::new(file, images);
    }
    let refused = format!(
        "{} is not an image of at most {MAX_ATTACHMENT_BYTES} bytes",
        image.name
    );
    File {
        file,
        photo: Photo::Failed(refused),
    }
}

pub fn generated_images(
    shown: &[&ImageRef],
    images: &HashMap<String, ImageLoad>,
    look: &FilesLook,
    open: &OpenPhoto,
) -> AnyElement {
    let shown: Vec<File> = shown
        .iter()
        .map(|image| generated_file(image, images))
        .collect();
    div()
        .min_w_0()
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .child(files(look, &shown, Variant::Reply, open))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_file_keeps_nonempty_alt_without_changing_the_filename() {
        for (alt, expected) in [
            (None, "diagram.png"),
            (Some(""), "diagram.png"),
            (
                Some("A diagram of the checkout"),
                "A diagram of the checkout",
            ),
            (Some(" "), " "),
        ] {
            let image = ImageRef {
                blob_id: "generated".into(),
                name: "diagram.png".into(),
                mime_type: "image/png".into(),
                size: 1,
                alt: alt.map(str::to_owned),
            };
            let shown = generated_file(&image, &HashMap::new());
            assert_eq!(shown.file.name, "diagram.png");
            assert_eq!(shown.file.alt, expected);
        }
    }
}
