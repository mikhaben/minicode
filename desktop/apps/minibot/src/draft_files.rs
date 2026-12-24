use minibot_native::pressable::Pressable;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Entity, IntoElement, ParentElement, Role, SharedString, Styled,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::attachments::{
    AttachmentCategory, attachment_category, attachment_meta,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::blobs::BlobsUpload;
use minicode_connection::minicode_protocol::sessions::Attachment;
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::locator::{Target, locator};
use minicode_ui::{Icon, LucideIcon};

pub use minicode_ui::draft_files::{
    DraftFile, UPLOAD_FAILED, add, decode_photo, dropped, from_paths, pasted,
};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

const TILE: f32 = 56.;
const GLYPH_TILE: f32 = 36.;
const CHIP_MAX: f32 = 230.;
const REMOVE: f32 = 22.;
const REMOVE_ICON: f32 = 13.;
const REMOVE_OFFSET: f32 = -6.;
const GLYPH: f32 = 18.;

pub async fn upload(
    machines: Entity<Machines>,
    machine: MachineId,
    file: DraftFile,
    cx: &mut AsyncApp,
) -> Result<Attachment, String> {
    minicode_ui::draft_files::prepare(file, machine == MachineId::local(), cx, |params, cx| {
        machines
            .read(cx)
            .request::<BlobsUpload>(&machine, params, cx)
    })
    .await
}

pub type FileAction = Rc<dyn Fn(&DraftFile, &mut Window, &mut App)>;

fn glyph(file: &DraftFile) -> LucideIcon {
    match attachment_category(&file.name, &file.mime_type) {
        AttachmentCategory::Image => LucideIcon::FileImage,
        AttachmentCategory::Video => LucideIcon::FileVideo,
        AttachmentCategory::Audio => LucideIcon::FileAudio,
        AttachmentCategory::Archive => LucideIcon::FileArchive,
        AttachmentCategory::File => LucideIcon::FileText,
    }
}

fn remove_button(
    file: &DraftFile,
    t: &MiniTokens,
    remove: &FileAction,
    group: SharedString,
    cx: &App,
) -> impl IntoElement {
    let id = SharedString::from(format!("remove-{}", file.id));
    let label = SharedString::from(format!("Remove {}", file.name));
    let (gone, remove) = (file.clone(), remove.clone());
    div()
        .id(id.clone())
        .debug_selector(move || format!("remove-file-{}", gone.name))
        .pressable(t)
        .named(Role::Button, label.clone())
        .children(locator(cx, Target::Press, Some(id), label))
        .absolute()
        .top(px(REMOVE_OFFSET))
        .right(px(REMOVE_OFFSET))
        .size(px(REMOVE))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(t.ink)
        .opacity(0.)
        .group_hover(group, |button| button.opacity(1.))
        .cursor_pointer()
        .on_click({
            let file = file.clone();
            move |_, window, cx| {
                cx.stop_propagation();
                remove(&file, window, cx)
            }
        })
        .child(Icon::new(LucideIcon::X, px(REMOVE_ICON), t.bg))
}

pub fn chip(
    file: &DraftFile,
    t: &MiniTokens,
    open: &FileAction,
    remove: Option<&FileAction>,
    cx: &App,
) -> AnyElement {
    let group = SharedString::from(format!("draft-file-{}", file.id));
    let selector = format!("draft-file-{}", file.name);
    let remove = remove.map(|remove| remove_button(file, t, remove, group.clone(), cx));
    if let Some(photo) = &file.photo {
        let (shown, open) = (file.clone(), open.clone());
        return div()
            .id(group.clone())
            .group(group)
            .debug_selector(move || selector.clone())
            .relative()
            .flex_none()
            .child(
                div()
                    .id("open")
                    .pressable(t)
                    .named(
                        Role::Button,
                        SharedString::from(format!("Open {}", file.name)),
                    )
                    .size(px(TILE))
                    .rounded(t.r_sm)
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.line2)
                    .cursor_pointer()
                    .on_click(move |_, window, cx| open(&shown, window, cx))
                    .child(
                        minicode_ui::photos::decoded_img(photo.thumbnail())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    ),
            )
            .children(remove)
            .into_any_element();
    }
    let clickable = minicode_app_client::rules::file_preview::is_video_path(&file.name)
        || file.mime_type.starts_with("video/");
    let (shown, open) = (file.clone(), open.clone());
    div()
        .id(group.clone())
        .group(group)
        .debug_selector(move || selector.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(TILE))
        .max_w(px(CHIP_MAX))
        .pl(px((TILE - GLYPH_TILE) / 2.))
        .pr(px(12.))
        .rounded(t.r_sm)
        .bg(t.sunk)
        .when(clickable, |chip| {
            chip.pressable(t)
                .named(
                    Role::Button,
                    SharedString::from(format!("Play {}", file.name)),
                )
                .cursor_pointer()
                .on_click(move |_, window, cx| open(&shown, window, cx))
        })
        .child(
            div()
                .flex_none()
                .size(px(GLYPH_TILE))
                .flex()
                .items_center()
                .justify_center()
                .rounded(t.r_xs)
                .bg(t.sunk2)
                .child(Icon::new(glyph(file), px(GLYPH), t.ink2)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .line_height(gpui::relative(1.3))
                .child(
                    div()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_step(PX_13)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(t.ink)
                        .child(file.name.clone()),
                )
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(t.ink3)
                        .child(attachment_meta(&file.name, file.size)),
                ),
        )
        .children(remove)
        .into_any_element()
}

#[cfg(test)]
mod local_attachment_tests {
    use super::*;

    #[gpui::test]
    async fn a_large_local_file_sends_by_path_without_a_connection(cx: &mut gpui::TestAppContext) {
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::live::options(None)));
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("recording.mov");
        std::fs::File::create(&path)
            .expect("file")
            .set_len(35_688_973)
            .expect("size");
        let file = DraftFile::from_path(&path).expect("file metadata");
        let (files, warning) = add(&[], vec![file.clone()], true);
        assert_eq!(warning, None);
        assert_eq!(files.len(), 1);
        let (_, warning) = add(&[], vec![file.clone()], false);
        assert_eq!(
            warning.as_deref(),
            Some(
                "Attached 0 of 1 files; blob_upload_bytes=20971520, asked for 35688973 (recording.mov)."
            )
        );
        let refusal = upload(
            machines.clone(),
            MachineId("remote".into()),
            file.clone(),
            &mut cx.to_async(),
        )
        .await
        .expect_err("remote upload limit");
        assert_eq!(
            refusal,
            "Attached 0 of 1 files; blob_upload_bytes=20971520, asked for 35688973 (recording.mov)."
        );
        let sent = upload(machines, MachineId::local(), file, &mut cx.to_async())
            .await
            .expect("a local path needs no upload service");
        assert_eq!(sent.path.as_deref(), path.to_str());
        assert_eq!(sent.blob_id, None);
        assert_eq!(sent.size, 35_688_973);
    }
}
