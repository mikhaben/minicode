use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt;

pub mod clipboard;

use gpui::{
    AnyElement, App, AsyncApp, Context, Hsla, IntoElement, MouseButton, ParentElement, Role,
    SharedString, Styled, Window, div, prelude::*, px,
};
use minicode_connection::link::CommandError;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::auth::DeviceKind;
use minicode_connection::minicode_protocol::blobs::BlobsUpload;
use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};
use minicode_connection::minicode_protocol::workspace::{FilesReadBytes, ReadPurpose};
use minicode_platform::SeparateItem;
use minicode_theme::{RADIUS_DESKTOP, SHADOW_FLOAT, Theme};
use minicode_ui::draft_files::{self, Bytes, DraftFile, PrepareError, UPLOAD_FAILED};
use minicode_ui::file_icon::{file_type_icon, folder_type_icon};
use minicode_ui::focus::{Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::picker::{PickerOption, picker_header, picker_option, picker_panel};
use minicode_ui::tooltip::tooltip;

use crate::composer::FOLDER_NEEDS_LOCAL;
use minicode_files::row_drag::DraggedFile;
use crate::machine::Machine;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};

pub const ADD_FILES: &str = "Add files or choose a mode";
pub const ADD_TO_MESSAGE: &str = "Add to message";
pub const UPLOAD_FILE: &str = "Upload file";
pub const FROM_A_PHONE: &str = "From a phone";
const ORIGIN_ICON: f32 = 12.;
pub const UPLOAD_FILE_DETAIL: &str = "Attach files or images";
pub const DROP_FILES: &str = "Drop files to attach";
pub const PLUS_WIDTH: f32 = 250.;
pub const PLUS_VIEWPORT_MARGIN: f32 = 6.;
const CHIPS_GAP: f32 = 6.;
const CHIPS_PAD_X: f32 = 12.;
const CHIPS_PAD_TOP: f32 = 8.;
const CHIP_GAP: f32 = 6.;
const CHIP_PAD_Y: f32 = 2.;
const CHIP_PAD_X: f32 = 4.;
const CHIP_ICON_BOX: f32 = 20.;
const CHIP_ICON: f32 = 16.;
const CHIP_TEXT: TextStep = PX_11;
const CHIP_NAME_MAX: f32 = 140.;
const THUMB: f32 = 36.;
const REMOVE: f32 = 16.;
const REMOVE_ON_THUMB: f32 = 20.;
const REMOVE_OFFSET: f32 = -4.;
const REMOVE_ICON: f32 = 12.;
const TOOL_SIZE: f32 = 32.;
const TOOL_ICON: f32 = 17.;
const NOTICE_TEXT: TextStep = PX_12;
const DROP_TEXT: TextStep = PX_12;
const DROP_LINE_ALPHA: f32 = 0.6;
const DROP_FILL_ALPHA: f32 = 0.08;

pub type FileAction = Rc<dyn Fn(&DraftFile, &mut Window, &mut App)>;

pub fn remote_folder(machine: &Machine, files: &[DraftFile]) -> Option<String> {
    if machine.id == MachineId::local() {
        return None;
    }
    files
        .iter()
        .find(|file| file.is_folder() && file.backend_attachment().is_none())
        .map(|folder| {
            format!(
                "{FOLDER_NEEDS_LOCAL}: {}. Attach individual files instead.",
                folder.name
            )
        })
}

pub fn add_files<T: 'static>(
    files: &mut Vec<DraftFile>,
    incoming: Vec<DraftFile>,
    local: bool,
    cx: &mut Context<T>,
    held: impl Fn(&mut T) -> &mut Vec<DraftFile> + Clone + 'static,
    failed: fn(&mut T, String),
) -> Option<String> {
    let receiving: Vec<_> = incoming
        .iter()
        .filter_map(|file| match &file.bytes {
            Bytes::Deferred { read, .. } => Some((file.id.clone(), read.clone())),
            _ => None,
        })
        .collect();
    let decoding: Vec<_> = incoming
        .iter()
        .filter(|file| file.photo.is_none())
        .filter_map(|file| Some((file.id.clone(), draft_files::decode_photo(file, cx)?)))
        .collect();
    let (next, warning) = draft_files::add(files, incoming, local);
    *files = next;
    for (id, read) in receiving {
        let held = held.clone();
        cx.spawn(async move |owner, cx| {
            let result = read.await;
            let _ = owner.update(cx, |owner, cx| {
                let files = held(owner);
                let Some(index) = files.iter().position(|file| file.id == id) else {
                    return;
                };
                match result {
                    Ok(bytes) => {
                        files[index].size = bytes.len() as u64;
                    }
                    Err(error) => {
                        let removed = files.remove(index);
                        if let Some(photo) = removed.photo {
                            photo.release_from_atlas(cx);
                        }
                        failed(owner, error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    for (id, decoding) in decoding {
        let held = held.clone();
        cx.spawn(async move |owner, cx| {
            if let Some(photo) = decoding.await {
                let _ = owner.update(cx, |owner, cx| {
                    if let Some(file) = held(owner).iter_mut().find(|file| file.id == id) {
                        if let Some(previous) = file.photo.replace(photo) {
                            previous.release_from_atlas(cx);
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
    warning
}

pub fn explorer_file(file: &DraggedFile, cx: &mut App) -> Option<DraftFile> {
    if let Some(paths) = file.local_paths() {
        return paths
            .paths()
            .first()
            .and_then(|path| DraftFile::from_entry(path));
    }
    let source = file.machine.clone();
    let path = file.path.clone();
    let key = crate::scope::Scope {
        env: Some(source.id.0.clone()),
    }
    .path(&path);
    let name = file.name.clone();
    let read = cx
        .spawn(async move |cx| {
            let bytes = minicode_app_client::rules::file_bytes::read_file_bytes(
                &path,
                ReadPurpose::Attach,
                None,
                |params| Some(cx.update(|cx| source.request::<FilesReadBytes>(params, cx))),
            )
            .await
            .expect("a remote attachment request")
            .map_err(|error| format!("Could not attach {name}: {error}"))?;
            if let Some(error) = minicode_app_client::rules::attachments::attachment_size_error([(
                name.as_str(),
                bytes.len() as u64,
            )]) {
                return Err(error);
            }
            Ok(Arc::new(bytes))
        })
        .shared();
    Some(DraftFile::new(
        Bytes::Deferred { path: key, read },
        &file.name,
        None,
        0,
    ))
}

pub fn pasted(cx: &App) -> (Vec<DraftFile>, Option<String>) {
    let separate = clipboard::separate_items(cx);
    if !separate.is_empty() {
        let (mut files, mut texts) = (Vec::new(), Vec::new());
        for item in separate {
            match item {
                SeparateItem::File(path) => files.extend(pasted_path(&path, cx)),
                SeparateItem::Text(text) => texts.push(text),
                SeparateItem::EncodedImage(format, bytes) => {
                    files.push(DraftFile::from_encoded_image(format, bytes));
                }
            }
        }
        return (files, (!texts.is_empty()).then(|| texts.join("\n")));
    }
    let Some(item) = cx.read_from_clipboard() else {
        return (Vec::new(), None);
    };
    if let Some((text, files)) = draft_files::clipboard::pasted_message(&item) {
        return (files, Some(text));
    }
    let files: Vec<_> = item
        .entries()
        .iter()
        .flat_map(|entry| match entry {
            gpui::ClipboardEntry::ExternalPaths(paths) => paths
                .paths()
                .iter()
                .filter_map(|path| pasted_path(path, cx))
                .collect(),
            gpui::ClipboardEntry::Image(image) => vec![DraftFile::from_image(image)],
            gpui::ClipboardEntry::String(_) => Vec::new(),
        })
        .collect();
    let text = files.is_empty().then(|| item.text()).flatten();
    (files, text)
}

fn pasted_path(path: &Path, cx: &App) -> Option<DraftFile> {
    const SHARED_PASTEBOARD_ITEMS: &str =
        "group.com.apple.coreservices.useractivityd/shared-pasteboard/items";
    let existing = DraftFile::from_entry(path);
    if !path
        .ancestors()
        .any(|parent| parent.ends_with(SHARED_PASTEBOARD_ITEMS))
    {
        return existing;
    }
    let mut file = match existing {
        Some(file) => file,
        None => {
            let name = path.file_name()?.to_string_lossy();
            let file = DraftFile::new(Bytes::Path(path.to_owned()), &name, None, 0);
            (file.kind == AttachmentKind::Image).then_some(file)?
        }
    };
    if file.kind == AttachmentKind::Image {
        draft_files::snapshot_pasted_image(&mut file, path.to_owned(), cx);
    }
    Some(file)
}

pub fn dropped_files(paths: &gpui::ExternalPaths) -> Vec<DraftFile> {
    paths
        .paths()
        .iter()
        .filter_map(|path| DraftFile::from_entry(path))
        .collect()
}

pub fn pick_files<T: 'static>(
    cx: &mut Context<T>,
    picked: fn(&mut T, Vec<DraftFile>, &mut Context<T>),
) {
    let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: true,
        multiple: true,
        prompt: None,
    });
    cx.spawn(async move |owner, cx| {
        let Ok(Ok(Some(paths))) = paths.await else {
            return;
        };
        let _ = owner.update(cx, |owner, cx| {
            let files = paths
                .iter()
                .filter_map(|path| DraftFile::from_entry(path))
                .collect();
            picked(owner, files, cx)
        });
    })
    .detach();
}

pub async fn send_files(
    machine: Machine,
    files: Vec<DraftFile>,
    cx: &mut AsyncApp,
) -> Result<Vec<Attachment>, String> {
    let local = machine.id == MachineId::local();
    let mut attachments = Vec::with_capacity(files.len());
    for file in files {
        let sent = draft_files::prepare(file, local, cx, |params, cx| {
            machine.request::<BlobsUpload>(params, cx)
        })
        .await;
        attachments.push(sent.map_err(|error| format!("{UPLOAD_FAILED}: {error}"))?);
    }
    Ok(attachments)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendNotice {
    pub key: String,
    pub title: &'static str,
    pub name: String,
    pub reason: String,
    pub details: String,
}

impl SendNotice {
    pub fn is_definite(error: &CommandError) -> bool {
        match error {
            CommandError::Server(error) => !error.uncertain,
            CommandError::Failed { .. } | CommandError::UnknownMachine(_) => true,
            _ => false,
        }
    }

    pub fn command(key: String, title: &'static str, name: String, error: &CommandError) -> Self {
        let (reason, details) = match error {
            CommandError::Server(wire) => {
                let fallback = match wire.code {
                    ErrorCode::Forbidden => "The machine denied access.",
                    ErrorCode::NotFound => "The machine could not find a required resource.",
                    ErrorCode::Busy => "The machine is busy.",
                    ErrorCode::LimitExceeded => "The request exceeded a machine limit.",
                    ErrorCode::InteractionRequired => "The machine needs your input.",
                    ErrorCode::Unavailable => "The requested service is unavailable.",
                    _ => "The machine could not accept this request.",
                };
                let mut details = format!("{}\nCode: {}", wire.message, wire.code.as_str());
                if let Some(reason) = &wire.reason {
                    details.push_str(&format!("\nReason: {reason}"));
                }
                if let Some(limit) = &wire.limit {
                    details.push_str(&format!("\nLimit: {limit}"));
                }
                details.push_str(&format!(
                    "\nRetryable: {}\nUncertain: {}",
                    wire.retryable, wire.uncertain
                ));
                (notice_reason(&wire.message, fallback), details)
            }
            CommandError::Failed { message, .. } => (
                notice_reason(message, "The machine is disconnected."),
                error.to_string(),
            ),
            CommandError::UnknownMachine(_) => (
                "The machine is no longer available.".into(),
                error.to_string(),
            ),
            _ => {
                let details = error.to_string();
                (
                    notice_reason(&details, "The request could not be completed."),
                    details,
                )
            }
        };
        Self {
            key,
            title,
            name,
            reason,
            details,
        }
    }

    pub fn files(name: String, reason: String, details: String) -> Self {
        Self {
            key: "send-files".into(),
            title: "Message not sent",
            name,
            reason,
            details,
        }
    }
}

fn notice_reason(message: &str, fallback: &str) -> String {
    let first_line = message.trim().lines().next().unwrap_or_default();
    let first_sentence = first_line
        .split_inclusive(". ")
        .next()
        .unwrap_or_default()
        .trim();
    let contains_path = first_sentence
        .split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '(' | '[' | ':'))
        .any(|token| Path::new(token).is_absolute());
    if first_sentence.is_empty() || contains_path {
        fallback.to_owned()
    } else {
        first_sentence.to_owned()
    }
}

pub struct PreparedMessageFiles {
    pub attachments: Vec<(String, Attachment)>,
    unavailable: Vec<(String, String)>,
}

impl PreparedMessageFiles {
    pub fn image_notice(&self, blocked: bool) -> Option<SendNotice> {
        let [(first_name, _), rest @ ..] = self.unavailable.as_slice() else {
            return None;
        };
        let recovery = if blocked {
            "Replace or remove the unreadable images before trying again."
        } else {
            "Reattach the images to include them in a message."
        };
        let (name, reason) = if rest.is_empty() {
            let reason = if blocked {
                "The image has no readable content. Replace or remove it before trying again."
            } else {
                "The image has no readable content. Reattach it to include it in a message."
            };
            (first_name.clone(), reason.to_owned())
        } else {
            let names = self
                .unavailable
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            (
                format!("{} unreadable images", self.unavailable.len()),
                format!("{names}\n{recovery}"),
            )
        };
        Some(SendNotice {
            key: "send-images".into(),
            title: if blocked {
                "Message not sent"
            } else if rest.is_empty() {
                "Couldn’t attach image"
            } else {
                "Couldn’t attach images"
            },
            name,
            reason,
            details: self
                .unavailable
                .iter()
                .map(|(_, detail)| detail.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }
}

pub async fn prepare_message_files(
    machine: Machine,
    files: Vec<DraftFile>,
    allow_omissions: bool,
    cx: &mut AsyncApp,
) -> Result<PreparedMessageFiles, SendNotice> {
    let local = machine.id == MachineId::local();
    let mut prepared = PreparedMessageFiles {
        attachments: Vec::with_capacity(files.len()),
        unavailable: Vec::new(),
    };
    for file in files {
        let image = file.kind == AttachmentKind::Image;
        let local_image = (local && image)
            .then(|| {
                file.local_path().or_else(|| {
                    if !allow_omissions {
                        return None;
                    }
                    let attachment = file.backend_attachment()?;
                    if attachment.blob_id.is_some() {
                        return None;
                    }
                    attachment
                        .path
                        .as_deref()
                        .map(Path::new)
                        .filter(|path| path.is_absolute())
                })
            })
            .flatten()
            .map(Path::to_owned);
        let path = match &file.bytes {
            Bytes::Path(path) | Bytes::PastedImage { path, .. } => Some(path.clone()),
            _ => local_image.clone(),
        };
        let skippable = image
            && (local_image.is_some()
                || matches!(
                    &file.bytes,
                    Bytes::Path(_) | Bytes::PastedImage { .. } | Bytes::Held(_)
                ));
        let name = file.name.clone();
        let id = file.id.clone();
        let result = async {
            if let Some(path) = local_image {
                cx.background_spawn(async move {
                    let metadata = std::fs::metadata(&path)?;
                    if !metadata.is_file() {
                        return Err(std::io::Error::other("The source is no longer a file"));
                    }
                    if metadata.len() == 0 {
                        return Err(std::io::Error::other("The image is empty"));
                    }
                    std::fs::File::open(&path).map(drop)
                })
                .await
                .map_err(|error| {
                    PrepareError::Read(format!("{name} could not be read: {error}"))
                })?;
            }
            draft_files::prepare_with_read_error(file, local, cx, |params, cx| {
                machine.request::<BlobsUpload>(params, cx)
            })
            .await
        }
        .await;
        let with_path = |error: String| match &path {
            Some(path) => format!("{error}\n{}", path.display()),
            None => error,
        };
        match result {
            Ok(attachment) => prepared.attachments.push((id, attachment)),
            Err(PrepareError::Read(error)) if skippable => {
                prepared.unavailable.push((name, with_path(error)));
            }
            Err(PrepareError::Upload(error)) => {
                let mut notice =
                    SendNotice::command("send-files".into(), "Message not sent", name, &error);
                notice.details =
                    with_path(format!("Attachment: {}\n{}", notice.name, notice.details));
                return Err(notice);
            }
            Err(PrepareError::Read(error) | PrepareError::Other(error)) => {
                let reason = notice_reason(&error, "The attachment could not be prepared.");
                return Err(SendNotice::files(name, reason, with_path(error)));
            }
        }
    }
    Ok(prepared)
}

fn remove_button(
    file: &DraftFile,
    theme: &Theme,
    remove: &FileAction,
    enabled: bool,
) -> AnyElement {
    let on_thumb = file.photo.is_some();
    let label = SharedString::from(format!("Remove {}", file.name));
    let selector = format!("composer-remove-{}", file.name);
    let (gone, remove) = (file.clone(), remove.clone());
    let (strong, ink) = (theme.fill_strong, theme.text);
    let group = SharedString::from(format!("remove-{}", file.id));
    div()
        .id(group.clone())
        .group(group.clone())
        .debug_selector(move || selector.clone())
        .named(Role::Button, label)
        .tooltip(tooltip("Remove"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.pill)
        .when(on_thumb, |button| {
            button
                .absolute()
                .top(px(REMOVE_OFFSET))
                .right(px(REMOVE_OFFSET))
                .size(px(REMOVE_ON_THUMB))
                .bg(theme.fill_strong)
                .shadow(vec![SHADOW_FLOAT])
        })
        .when(!on_thumb, |button| button.size(px(REMOVE)))
        .when(enabled, |button| {
            button
                .hover(move |button| button.bg(strong))
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    remove(&gone, window, cx)
                })
        })
        .child(
            Icon::new(
                HugeIcon::X,
                px(REMOVE_ICON),
                if on_thumb {
                    theme.text_secondary
                } else {
                    theme.text_faint
                },
            )
            .group_hover_color(group, ink),
        )
        .into_any_element()
}

pub fn chip(
    file: &DraftFile,
    theme: &Theme,
    open: &FileAction,
    remove: Option<&FileAction>,
    enabled: bool,
) -> AnyElement {
    let title = file
        .local_path()
        .and_then(|path| path.to_str())
        .unwrap_or(&file.name)
        .to_owned();
    let selector = format!("composer-file-{}", file.name);
    let frame = div()
        .id(SharedString::from(format!("draft-file-{}", file.id)))
        .debug_selector(move || selector.clone())
        .relative()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(CHIP_GAP))
        .rounded(RADIUS_DESKTOP.sm)
        .tooltip(tooltip(title));
    if let Some(photo) = &file.photo {
        let (shown, open) = (file.clone(), open.clone());
        let label = SharedString::from(format!("Open {} full screen", file.name));
        return frame
            .child(
                div()
                    .id("open")
                    .named(Role::Button, label.clone())
                    .flex_none()
                    .size(px(THUMB))
                    .rounded(RADIUS_DESKTOP.md)
                    .overflow_hidden()
                    .when(enabled, |button| {
                        button
                            .cursor_pointer()
                            .reachable(minicode_outline(theme))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                open(&shown, window, cx)
                            })
                    })
                    .child(
                        minicode_ui::photos::decoded_img(photo.thumbnail())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    ),
            )
            .children(origin_mark(file, theme))
            .children(remove.map(|remove| remove_button(file, theme, remove, enabled)))
            .into_any_element();
    }
    let icon = if file.is_folder() {
        folder_type_icon(&file.name, px(CHIP_ICON))
    } else {
        file_type_icon(&file.name, px(CHIP_ICON))
    };
    let plays_video = file.opens_as_video();
    let (shown, open) = (file.clone(), open.clone());
    let hover_fill = theme.fill_strong;
    frame
        .bg(theme.fill_control)
        .py(px(CHIP_PAD_Y))
        .px(px(CHIP_PAD_X))
        .when(plays_video, |chip| {
            chip.named(
                Role::Button,
                SharedString::from(format!("Play {}", file.name)),
            )
            .when(enabled, move |chip| {
                chip.cursor_pointer()
                    .hover(move |chip| chip.bg(hover_fill))
                    .reachable(minicode_outline(theme))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        open(&shown, window, cx)
                    })
            })
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(CHIP_ICON_BOX))
                .child(icon),
        )
        .child(
            div()
                .min_w_0()
                .max_w(px(CHIP_NAME_MAX))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_step(CHIP_TEXT)
                .line_height(CHIP_TEXT.px())
                .text_color(theme.text_secondary)
                .child(file.name.clone()),
        )
        .children(origin_mark(file, theme))
        .children(remove.map(|remove| remove_button(file, theme, remove, enabled)))
        .into_any_element()
}

fn origin_mark(file: &DraftFile, theme: &Theme) -> Option<AnyElement> {
    file.backend_attachment()
        .and_then(|attachment| attachment.origin.as_ref())
        .filter(|origin| origin.kind == DeviceKind::Mobile)
        .map(|_| {
            div()
                .id("from-a-phone")
                .flex_none()
                .named(Role::Image, FROM_A_PHONE)
                .tooltip(tooltip(FROM_A_PHONE))
                .child(Icon::new(
                    HugeIcon::Smartphone,
                    px(ORIGIN_ICON),
                    theme.text_tertiary,
                ))
                .into_any_element()
        })
}

pub fn chips(
    files: &[DraftFile],
    theme: &Theme,
    open: &FileAction,
    remove: &FileAction,
    enabled: bool,
) -> Option<AnyElement> {
    (!files.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap(px(CHIPS_GAP))
            .px(px(CHIPS_PAD_X))
            .pt(px(CHIPS_PAD_TOP))
            .children(
                files
                    .iter()
                    .map(|file| chip(file, theme, open, Some(remove), enabled)),
            )
            .into_any_element()
    })
}

pub fn notice(text: Option<&str>, theme: &Theme) -> Option<AnyElement> {
    text.map(|text| {
        div()
            .id("composer-file-notice")
            .debug_selector(|| "composer-file-notice".to_owned())
            .role(Role::Alert)
            .px(px(CHIPS_PAD_X))
            .pt(px(CHIPS_PAD_TOP))
            .text_step(NOTICE_TEXT)
            .text_color(theme.failed)
            .child(text.to_owned())
            .into_any_element()
    })
}

pub fn plus_button(
    open: bool,
    focus: &minicode_ui::focus::ButtonFocus,
    window: &Window,
    theme: &Theme,
    cx: &App,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let ring = focus
        .is_focus_visible(window)
        .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.pill, px(0.), theme.accent));
    let ink = if open {
        theme.text
    } else {
        theme.text_tertiary
    };
    let (hover_fill, hover_ink) = (theme.fill_control, theme.text);
    div()
        .id("composer-plus")
        .debug_selector(|| "composer-plus".to_owned())
        .named(Role::Button, ADD_FILES)
        .children(minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some("composer-plus".into()),
            ADD_FILES.into(),
        ))
        .tooltip(tooltip(ADD_FILES))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(TOOL_SIZE))
        .rounded_full()
        .when(open, |button| button.bg(hover_fill))
        .hover(move |button| button.bg(hover_fill))
        .track_button(focus)
        .children(ring)
        .on_click(move |_, window, cx| toggle(window, cx))
        .child(
            Icon::new(HugeIcon::Plus, px(TOOL_ICON), ink)
                .group_hover_color("composer-plus", hover_ink),
        )
        .group("composer-plus")
}

pub struct PlusRow {
    pub id: &'static str,
    pub icon: HugeIcon,
    pub icon_ink: Hsla,
    pub label: &'static str,
    pub detail: &'static str,
    pub checked: bool,
}

pub fn plus_row(
    row: PlusRow,
    theme: &Theme,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let id = row.id;
    picker_option(
        id,
        Role::MenuItem,
        PickerOption {
            icon: row.icon.into(),
            icon_ink: row.icon_ink,
            label: row.label.into(),
            label_ink: theme.text,
            detail: Some(row.detail.into()),
            checked: row.checked,
            state: minicode_ui::menu::picker::PickerRowState::Idle,
        },
        theme,
    )
    .debug_selector(move || id.to_owned())
    .reachable(minicode_outline(theme))
    .on_click(move |_, window, cx| run(window, cx))
    .into_any_element()
}

pub fn plus_menu(
    theme: &Theme,
    upload: impl Fn(&mut Window, &mut App) + 'static,
    modes: Vec<AnyElement>,
) -> AnyElement {
    let file = PlusRow {
        id: "composer-upload-file",
        icon: HugeIcon::FilePlus,
        icon_ink: theme.text,
        label: UPLOAD_FILE,
        detail: UPLOAD_FILE_DETAIL,
        checked: false,
    };
    picker_panel()
        .debug_selector(|| "composer-plus-menu".to_owned())
        .child(picker_header(ADD_TO_MESSAGE, theme))
        .child(plus_row(file, theme, upload))
        .children(modes)
        .into_any_element()
}

pub fn drop_zone(
    theme: &Theme,
    radius: gpui::Pixels,
    outset: gpui::Pixels,
    dropped: impl Fn(&gpui::ExternalPaths, &mut Window, &mut App) + 'static,
    dropped_row: impl Fn(&DraggedFile, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (line, fill) = (
        theme.accent.opacity(DROP_LINE_ALPHA),
        theme.accent.opacity(DROP_FILL_ALPHA),
    );
    div()
        .id("composer-drop")
        .debug_selector(|| "composer-drop".to_owned())
        .absolute()
        .top(-outset)
        .left(-outset)
        .right(-outset)
        .bottom(-outset)
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius)
        .border_1()
        .border_color(gpui::transparent_black())
        .opacity(0.)
        .text_step(DROP_TEXT)
        .text_color(theme.text_secondary)
        .drag_over::<gpui::ExternalPaths>(move |zone, _, _, _| {
            zone.opacity(1.).border_color(line).bg(fill)
        })
        .drag_over::<DraggedFile>(move |zone, _, _, _| zone.opacity(1.).border_color(line).bg(fill))
        .on_drop(move |paths: &gpui::ExternalPaths, window, cx| dropped(paths, window, cx))
        .on_drop(move |file: &DraggedFile, window, cx| dropped_row(file, window, cx))
        .child(DROP_FILES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_connection::minicode_protocol::WireError;

    #[test]
    fn sending_errors_show_a_short_explanation_and_copy_the_full_diagnostic() {
        let short = "The session cannot take this turn.";
        let error = CommandError::Server(WireError::new(ErrorCode::Conflict, short));
        let notice = SendNotice::command("send".into(), "Message not sent", "Chat".into(), &error);
        assert_eq!(notice.reason, short);

        let path = "/synthetic/shared-pasteboard/items/a-long-path/image.png";
        let message = format!("{path}: No such file or directory");
        let error = CommandError::Server(
            WireError::new(ErrorCode::NotFound, message).with_reason("attachment_not_found"),
        );
        let notice = SendNotice::command("send".into(), "Message not sent", "Chat".into(), &error);
        assert_eq!(
            notice.reason,
            "The machine could not find a required resource."
        );
        assert!(notice.details.contains(path));
        assert!(notice.details.contains("attachment_not_found"));

        let error = CommandError::Failed {
            reason: "disconnected".into(),
            message: "The connection was closed.".into(),
        };
        let notice = SendNotice::command("send".into(), "Message not sent", "Chat".into(), &error);
        assert_eq!(notice.reason, "The connection was closed.");
        assert!(notice.details.contains("disconnected"));
    }
}
