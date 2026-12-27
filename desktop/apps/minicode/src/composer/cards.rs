use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, IntoElement, MouseButton, ParentElement, Role, SharedString, Styled,
    Window, div, prelude::*, px,
};
use minicode_app_client::rules::attachments::attachment_meta;
use minicode_connection::minicode_protocol::auth::DeviceKind;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::file_icon::{file_type_icon, folder_type_icon};
use minicode_ui::focus::TracksButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{INTER_NORMAL_LEADING, PX_10_5, PX_12, TypeScaled};

use super::Composer;
use crate::composer_files::{FROM_A_PHONE, FileAction};

const CARDS_GAP: f32 = 8.;
const CARDS_PAD_X: f32 = 8.;
const CARDS_PAD_TOP: f32 = 8.;
const CARDS_PAD_BOTTOM: f32 = 4.;
const CARD_HEIGHT: f32 = 48.;
const CARD_MAX: f32 = 210.;
const CARD_PAD_LEFT: f32 = 6.;
const CARD_PAD_RIGHT: f32 = 12.;
const CARD_GAP: f32 = 9.;
const FACE: f32 = 36.;
const FACE_ICON: f32 = 18.;
const TEXT_GAP: f32 = 2.;
const META_GAP: f32 = 3.;
const META_ICON: f32 = 10.;
const REMOVE: f32 = 18.;
const REMOVE_ICON: f32 = 10.;
const REMOVE_OFFSET: f32 = -6.;
const NAME_CHARS: usize = 24;

pub(super) type FolderCounts = HashMap<String, usize>;

pub fn middle_truncated(name: &str, limit: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= limit {
        return name.to_owned();
    }
    let tail_start = name
        .rfind('.')
        .filter(|dot| *dot > 0)
        .map_or(chars.len(), |dot| name[..dot].chars().count());
    let tail: String = chars[tail_start..].iter().collect();
    let head_len = limit.saturating_sub(tail.chars().count() + 1).max(1);
    let head: String = chars[..head_len.min(tail_start)].iter().collect();
    format!("{head}\u{2026}{tail}")
}

pub fn card_meta(file: &DraftFile, folder_items: Option<usize>) -> String {
    let kind = if file.is_folder() {
        match folder_items {
            Some(1) => "Folder \u{b7} 1 item".to_owned(),
            Some(items) => format!("Folder \u{b7} {items} items"),
            None => "Folder".to_owned(),
        }
    } else {
        attachment_meta(&file.name, file.size)
    };
    if from_a_phone(file) {
        format!("From phone \u{b7} {kind}")
    } else {
        kind
    }
}

fn from_a_phone(file: &DraftFile) -> bool {
    file.backend_attachment()
        .and_then(|attachment| attachment.origin.as_ref())
        .is_some_and(|origin| origin.kind == DeviceKind::Mobile)
}

pub(crate) struct CardActions<'a> {
    pub open: &'a FileAction,
    pub remove: Option<&'a FileAction>,
    pub enabled: bool,
    pub plays: bool,
}

pub(super) fn cards(
    files: &[DraftFile],
    counts: &FolderCounts,
    theme: &Theme,
    actions: &CardActions,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    (!files.is_empty()).then(|| {
        div()
            .id("composer-cards")
            .debug_selector(|| "composer-cards".to_owned())
            .flex()
            .flex_wrap()
            .gap(px(CARDS_GAP))
            .px(px(CARDS_PAD_X))
            .pt(px(CARDS_PAD_TOP))
            .pb(px(CARDS_PAD_BOTTOM))
            .children(files.iter().map(|file| {
                card(
                    file,
                    counts.get(&file.id).copied(),
                    theme,
                    actions,
                    window,
                    cx,
                )
            }))
            .into_any_element()
    })
}

pub(crate) fn card(
    file: &DraftFile,
    folder_items: Option<usize>,
    theme: &Theme,
    actions: &CardActions,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let title = file
        .local_path()
        .and_then(|path| path.to_str())
        .unwrap_or(&file.name)
        .to_owned();
    let group = SharedString::from(format!("attachment-card-{}", file.id));
    let selector = format!("composer-file-{}", file.name);
    let meta = card_meta(file, folder_items);
    let plays_video = file.photo.is_none() && actions.plays && file.opens_as_video();
    let button_label = if file.photo.is_some() {
        Some(SharedString::from(format!(
            "Open {} full screen",
            file.name
        )))
    } else if plays_video {
        Some(SharedString::from(format!("Play {}", file.name)))
    } else {
        None
    };
    let label = format!("{}, {meta}", file.name);
    let remove = actions
        .remove
        .map(|remove| remove_button(file, &group, theme, remove, actions.enabled, window, cx));
    let (shown, open) = (file.clone(), actions.open.clone());
    let (hover_fill, hover_stroke) = (theme.fill_strong, theme.stroke_strong);
    div()
        .id(SharedString::from(format!("draft-file-{}", file.id)))
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .map(|card| match button_label {
            Some(action_label) => {
                card.named(Role::Button, action_label)
                    .when(actions.enabled, move |card| {
                        card.cursor_pointer()
                            .hover(move |card| card.bg(hover_fill).border_color(hover_stroke))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                open(&shown, window, cx)
                            })
                    })
            }
            None => card.named(Role::Group, label),
        })
        .tooltip(tooltip(title))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(CARD_GAP))
        .max_w(px(CARD_MAX))
        .h(px(CARD_HEIGHT))
        .pl(px(CARD_PAD_LEFT))
        .pr(px(CARD_PAD_RIGHT))
        .rounded(RADIUS_DESKTOP.md)
        .bg(theme.fill_control)
        .border_1()
        .border_color(theme.stroke_control)
        .child(face(file, &group, plays_video, theme))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(TEXT_GAP))
                .child(
                    div()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_step(PX_12)
                        .line_height(PX_12.line_height(INTER_NORMAL_LEADING))
                        .text_color(theme.text)
                        .child(middle_truncated(&file.name, NAME_CHARS)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(META_GAP))
                        .whitespace_nowrap()
                        .text_step(PX_10_5)
                        .line_height(PX_10_5.line_height(INTER_NORMAL_LEADING))
                        .text_color(theme.text_faint)
                        .when(from_a_phone(file), |meta| {
                            meta.child(
                                div()
                                    .id("from-a-phone")
                                    .flex_none()
                                    .named(Role::Image, FROM_A_PHONE)
                                    .tooltip(tooltip(FROM_A_PHONE))
                                    .child(Icon::new(
                                        HugeIcon::Smartphone,
                                        px(META_ICON),
                                        theme.text_faint,
                                    )),
                            )
                        })
                        .child(meta),
                ),
        )
        .children(remove)
        .into_any_element()
}

fn face(file: &DraftFile, group: &SharedString, plays_video: bool, theme: &Theme) -> AnyElement {
    let selector = format!("composer-file-face-{}", file.name);
    let frame = div()
        .id("face")
        .debug_selector(move || selector.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(FACE))
        .rounded(RADIUS_DESKTOP.sm)
        .overflow_hidden()
        .bg(theme.fill_control);
    let Some(photo) = &file.photo else {
        let icon = if file.is_folder() {
            folder_type_icon(&file.name, px(FACE_ICON))
        } else {
            file_type_icon(&file.name, px(FACE_ICON))
        };
        return frame
            .child(icon)
            .when(plays_video, |frame| {
                frame.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme.scrim)
                        .opacity(0.)
                        .group_hover(group.clone(), |overlay| overlay.opacity(1.))
                        .child(Icon::new(HugeIcon::Play, px(14.), theme.on_state)),
                )
            })
            .into_any_element();
    };
    frame
        .child(
            minicode_ui::photos::decoded_img(photo.thumbnail())
                .size_full()
                .rounded(RADIUS_DESKTOP.sm)
                .object_fit(gpui::ObjectFit::Cover),
        )
        .into_any_element()
}

fn remove_button(
    file: &DraftFile,
    card: &SharedString,
    theme: &Theme,
    remove: &FileAction,
    enabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = SharedString::from(format!("remove-{}", file.id));
    let focus = minicode_ui::focus::tab_stop(id.clone(), window, cx);
    let shown = enabled && focus.is_focus_visible(window);
    let ring = shown.then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.pill, px(0.), theme.accent));
    let selector = format!("composer-remove-{}", file.name);
    let (gone, remove) = (file.clone(), remove.clone());
    let (hover_fill, ink, hover_ink) = (theme.fill_strong, theme.text_secondary, theme.text);
    div()
        .id(id.clone())
        .group(id.clone())
        .debug_selector(move || selector.clone())
        .named(Role::Button, format!("Remove {}", file.name))
        .tooltip(tooltip("Remove"))
        .absolute()
        .top(px(REMOVE_OFFSET))
        .right(px(REMOVE_OFFSET))
        .flex()
        .items_center()
        .justify_center()
        .size(px(REMOVE))
        .rounded(RADIUS_DESKTOP.pill)
        .bg(theme.surface_raise)
        .border_1()
        .border_color(theme.stroke_separator)
        .when(!shown, |button| button.opacity(0.))
        .group_hover(card.clone(), |button| button.opacity(1.))
        .children(ring)
        .when(enabled, |button| {
            button
                .track_button(&focus)
                .cursor_pointer()
                .hover(move |button| button.bg(hover_fill))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    remove(&gone, window, cx)
                })
        })
        .child(Icon::new(HugeIcon::X, px(REMOVE_ICON), ink).group_hover_color(id, hover_ink))
        .into_any_element()
}

impl Composer {
    pub(super) fn count_folder_items(&mut self, cx: &mut Context<Self>) {
        for file in &self.files {
            if !file.is_folder() || self.folder_counts.contains_key(&file.id) {
                continue;
            }
            let Some(path) = file.local_path().map(ToOwned::to_owned) else {
                continue;
            };
            let id = file.id.clone();
            let counted = cx
                .background_executor()
                .spawn(async move { std::fs::read_dir(path).map(Iterator::count).ok() });
            cx.spawn(async move |composer, cx| {
                let Some(items) = counted.await else {
                    return;
                };
                let _ = composer.update(cx, |composer, cx| {
                    composer.folder_counts.insert(id, items);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn render_cards(
        &self,
        removable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = *minicode_ui::theme(cx);
        let (open, remove) = self.file_actions(cx);
        cards(
            &self.files,
            &self.folder_counts,
            &theme,
            &CardActions {
                open: &open,
                remove: removable.then_some(&remove),
                enabled: true,
                plays: true,
            },
            window,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_keeps_its_start_and_extension_around_one_ellipsis() {
        assert_eq!(middle_truncated("tiers.csv", 24), "tiers.csv");
        let cut = middle_truncated("quarterly-pricing-specification-final.png", 24);
        assert!(cut.ends_with(".png"), "{cut}");
        assert!(cut.starts_with("quarterly-"), "{cut}");
        assert_eq!(cut.matches('\u{2026}').count(), 1);
        assert!(cut.chars().count() <= 24, "{cut}");
        let bare = middle_truncated("a-folder-name-that-runs-on-and-on-forever", 24);
        assert_eq!(bare.chars().count(), 24, "{bare}");
    }
}
