use gpui::Role;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::app_commands::{
    consume_session_folder_command, opens_session_folder_on_space,
};
use minicode_connection::minicode_protocol::history::SessionFolder;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;

use super::view::{list_height, surface};
use super::{ComposerMenus, MenusEvent};
use crate::workspace::folders::{FolderTarget, folder_targets};
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TextStep, TypeScaled};

pub const FOLDER_PICKER: &str = "session-folder-picker";
pub const FOLDER_PLACEHOLDER: &str = "Choose or name a session folder…";
const FOLDER_LABEL: &str = "Session folder";
const FOLDERS_EMPTY: &str = "Type a name to create the first folder";
const CANCEL: &str = "Cancel";
const ROW_TEXT: TextStep = PX_13;
const COUNT_TEXT: TextStep = PX_11;
const EMPTY_TEXT: TextStep = PX_12;
const ICON: f32 = 14.;
const CANCEL_SIDE: f32 = 24.;
const SKILL_FILL: f32 = 0.15;

pub(super) struct FolderPicker {
    query: Entity<Field>,
    active: usize,
    _changes: Subscription,
}

impl ComposerMenus {
    pub fn set_folders(&mut self, folders: Option<Vec<SessionFolder>>, cx: &mut Context<Self>) {
        if self.folders != folders {
            self.folders = folders;
            cx.notify();
        }
    }

    pub fn folders_open(&self) -> bool {
        self.folder_picker.is_some()
    }

    pub fn folder_placed(&self) -> bool {
        self.folder_placed
    }

    pub fn restore_folder_placed(&mut self, placed: bool) {
        self.folder_placed = placed;
    }

    pub(super) fn can_place(&self) -> bool {
        self.folders.is_some()
    }

    pub fn take_focus(&mut self) -> Option<FocusHandle> {
        self.focus_request.take()
    }

    pub(super) fn follow_folder_command(&mut self) {
        if consume_session_folder_command(&self.text).is_none() {
            self.folder_placed = false;
        }
    }

    pub(super) fn folder_command_waits(&self) -> bool {
        self.can_place()
            && !self.folder_placed
            && consume_session_folder_command(&self.text).is_some()
    }

    pub fn open_on_space(&mut self, caret_at_end: bool, cx: &mut Context<Self>) -> bool {
        if self.folders_open()
            || !self.can_place()
            || !opens_session_folder_on_space(&self.text, caret_at_end)
        {
            return false;
        }
        self.open_folders(cx);
        true
    }

    pub(super) fn open_folders(&mut self, cx: &mut Context<Self>) {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(FOLDER_PLACEHOLDER, cx);
            field.set_label(FOLDER_LABEL);
            field
        });
        let changes = cx.subscribe(&query, |menus: &mut Self, _, event, cx| {
            if matches!(event, FieldEvent::Changed)
                && let Some(picker) = &mut menus.folder_picker
            {
                picker.active = 0;
                cx.notify();
            }
        });
        self.focus_request = Some(query.focus_handle(cx));
        self.folder_picker = Some(FolderPicker {
            query,
            active: 0,
            _changes: changes,
        });
        cx.notify();
    }

    pub(super) fn close_folders(&mut self, cx: &mut Context<Self>) {
        if self.folder_picker.take().is_some() {
            self.focus_request = Some(self.return_focus.clone());
            cx.notify();
        }
    }

    pub fn folder_rows(&self, cx: &App) -> Vec<FolderTarget> {
        match (&self.folder_picker, &self.folders) {
            (Some(picker), Some(folders)) => folder_targets(folders, picker.query.read(cx).text()),
            _ => Vec::new(),
        }
    }

    pub(super) fn step_folders(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.folder_rows(cx).len();
        if let Some(picker) = &mut self.folder_picker
            && count > 0
        {
            picker.active = if forward {
                (picker.active + 1) % count
            } else {
                (picker.active + count - 1) % count
            };
            cx.notify();
        }
    }

    pub(super) fn pick_active_folder(&mut self, cx: &mut Context<Self>) {
        let active = self
            .folder_picker
            .as_ref()
            .map_or(0, |picker| picker.active);
        if let Some(target) = self.folder_rows(cx).get(active).cloned() {
            self.pick_folder(target, cx);
        }
    }

    fn pick_folder(&mut self, target: FolderTarget, cx: &mut Context<Self>) {
        self.close_folders(cx);
        self.folder_placed = true;
        cx.emit(MenusEvent::PlaceInFolder(target));
        if opens_session_folder_on_space(&self.text, true) {
            let text = format!("{} ", self.text);
            let caret = text.encode_utf16().count();
            cx.emit(MenusEvent::Insert { text, caret });
        }
    }

    pub(super) fn render_folders(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.folder_picker else {
            return div().into_any_element();
        };
        let look = *theme(cx);
        let query = picker.query.clone();
        let active = picker.active;
        let folders = self.folders.clone().unwrap_or_default();
        let rows = self.folder_rows(cx);
        let header = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(look.stroke_separator)
            .px(px(10.))
            .py(px(8.))
            .child(Icon::new(HugeIcon::Folder, px(ICON), look.text_tertiary))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_step(ROW_TEXT)
                    .text_color(look.text)
                    .child(query),
            )
            .child(
                div()
                    .id("session-folder-cancel")
                    .debug_selector(|| "session-folder-cancel".to_owned())
                    .named(Role::Button, CANCEL)
                    .reachable(minicode_outline(&look))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(CANCEL_SIDE))
                    .rounded(RADIUS_DESKTOP.sm)
                    .cursor_pointer()
                    .tooltip(minicode_ui::tooltip::tooltip(CANCEL))
                    .hover(move |style| style.bg(look.fill_control))
                    .on_click(cx.listener(|menus, _, window, cx| {
                        menus.close_folders(cx);
                        if let Some(focus) = menus.take_focus() {
                            window.focus(&focus, cx);
                        }
                    }))
                    .child(Icon::new(HugeIcon::X, px(ICON), look.text_tertiary)),
            );
        let body = if rows.is_empty() {
            div()
                .px(px(8.))
                .py(px(8.))
                .text_step(EMPTY_TEXT)
                .text_color(look.text_tertiary)
                .child(FOLDERS_EMPTY)
                .into_any_element()
        } else {
            div()
                .children(rows.into_iter().enumerate().map(|(index, row)| {
                    let highlighted = index == active;
                    let folder = match &row {
                        FolderTarget::Existing(id) => {
                            folders.iter().find(|folder| &folder.id == id)
                        }
                        FolderTarget::New(_) => None,
                    };
                    let label = match (&row, folder) {
                        (_, Some(folder)) => folder.name.clone(),
                        (FolderTarget::New(name), None) => format!("Create “{name}”"),
                        (FolderTarget::Existing(_), None) => String::new(),
                    };
                    let count = folder.map(|folder| folder.session_ids.len());
                    let icon = if folder.is_some() {
                        Icon::new(HugeIcon::Folder, px(ICON), look.text_tertiary)
                    } else {
                        Icon::new(HugeIcon::Plus, px(ICON), look.skill)
                    };
                    let picked = row.clone();
                    div()
                        .id(("session-folder-row", index))
                        .debug_selector(move || format!("session-folder-row-{index}"))
                        .named(Role::ListBoxOption, label.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .w_full()
                        .px(px(8.))
                        .py(px(8.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .text_step(ROW_TEXT)
                        .cursor_pointer()
                        .when(highlighted, |row| {
                            row.bg(look.skill.opacity(SKILL_FILL)).text_color(look.text)
                        })
                        .when(!highlighted, |row| {
                            row.text_color(look.text_secondary).hover(move |style| {
                                style.bg(look.fill_subtle).text_color(look.text)
                            })
                        })
                        .on_hover(cx.listener(move |menus, hovered: &bool, _, cx| {
                            if let Some(picker) = &mut menus.folder_picker
                                && *hovered
                                && picker.active != index
                            {
                                picker.active = index;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |menus, _, window, cx| {
                            menus.pick_folder(picked.clone(), cx);
                            if let Some(focus) = menus.take_focus() {
                                window.focus(&focus, cx);
                            }
                        }))
                        .child(div().flex_none().child(icon))
                        .child(div().min_w_0().flex_1().truncate().child(label))
                        .children(count.map(|count| {
                            div()
                                .flex_none()
                                .text_step(COUNT_TEXT)
                                .text_color(look.text_faint)
                                .child(count.to_string())
                        }))
                        .into_any_element()
                }))
                .into_any_element()
        };
        surface(FOLDER_PICKER, cx)
            .child(header)
            .child(
                div()
                    .id("session-folder-list")
                    .named(Role::ListBox, FOLDER_LABEL)
                    .relative()
                    .max_h(list_height(window))
                    .overflow_y_scroll()
                    .p(px(4.))
                    .child(body),
            )
            .into_any_element()
    }
}
