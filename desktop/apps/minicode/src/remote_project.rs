use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, Pixels, Render, SharedString, Subscription, Task, Window, div, point, prelude::*,
    px, relative,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::backend::{BackendDescribe, NoParams};
use minicode_connection::minicode_protocol::sessions::{
    HostProject, ProjectsAdd, ProjectsOpenParams,
};
use minicode_connection::minicode_protocol::workspace::{DirEntry, FileParams, FilesListDir};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::button::{Button, ButtonKind};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, PopoverOptions, Side};
use minicode_ui::{Field, FieldEvent, FieldKind, theme};

use crate::machine::Machine;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};
use minicode_ui::{InputLook, TextInput};

pub const TITLE: &str = "Open folder on a machine";
pub const NOT_CONNECTED: &str = "This project’s machine isn’t connected on this computer.";
const DESCRIPTION: &str = "Sessions in this project run on that machine, using its checkout and its Codex or Claude Code sign-in. They keep running when you close Minicode here.";
const NO_MACHINES: &str =
    "No machines are connected yet. Add one in Settings, then open a folder on it here.";
const PATH_LABEL: &str = "Folder path on the machine";
const PATH_PLACEHOLDER: &str = "/home/me/code/my-app";
const WIDTH: f32 = 480.;
const VIEWPORT_MARGIN: f32 = 24.;
const TOP_FRACTION: f32 = 0.16;
const MAX_HEIGHT_FRACTION: f32 = 0.7;
const PAD: f32 = 16.;
const GAP: f32 = 12.;
const TITLE_TEXT: TextStep = PX_13;
const BODY_TEXT: TextStep = PX_12;
const SNUG: f32 = 1.375;
const FIELD_HEIGHT: f32 = 32.;
const FIELD_PAD_X: f32 = 10.;
const FOLDERS_MIN_HEIGHT: f32 = 96.;
const ROW_PAD_X: f32 = 8.;
const ROW_PAD_Y: f32 = 6.;
const ROW_GAP: f32 = 8.;
const FOLDER_ICON: f32 = 14.;
const CHEVRON_ICON: f32 = 12.;
const MACHINE_MENU_WIDTH: Pixels = px(260.);

pub struct Target {
    pub name: String,
    pub env: String,
    pub machine: Option<Machine>,
}

pub enum Picked {
    Added {
        env: String,
        project: Box<HostProject>,
    },
    Cancel,
    Connections,
}

pub struct Directory {
    pub parent: Option<String>,
    pub folders: Vec<DirEntry>,
}

pub fn parent_of(path: &str) -> Option<String> {
    if path == "/" {
        return None;
    }
    let cut = path.rfind('/').unwrap_or(0);
    Some(if cut == 0 {
        "/".to_owned()
    } else {
        path[..cut].to_owned()
    })
}

pub fn list_error(path: &str, error: &CommandError) -> String {
    match error {
        CommandError::Server(wire) if wire.code == ErrorCode::NotFound => {
            format!("There is no folder at {path}.")
        }
        CommandError::Server(wire) if wire.code == ErrorCode::Forbidden => {
            format!("Minicode isn’t allowed to open {path}.")
        }
        other => other.to_string(),
    }
}

pub struct RemoteProjectDialog {
    targets: Vec<Target>,
    picked: usize,
    pub path: Entity<Field>,
    pub directory: Option<Directory>,
    loading: bool,
    opening: bool,
    error: Option<String>,
    machine_menu: bool,
    machine_anchor: AnchorSlot,
    _events: Subscription,
    _work: Option<Task<()>>,
}

impl EventEmitter<Picked> for RemoteProjectDialog {}

impl Focusable for RemoteProjectDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.path.focus_handle(cx)
    }
}

impl RemoteProjectDialog {
    pub fn new(targets: Vec<Target>, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label(PATH_LABEL);
            field.set_placeholder(PATH_PLACEHOLDER, cx);
            field
        });
        let events = cx.subscribe(&path, |dialog, _, event, cx| match event {
            FieldEvent::Submit => dialog.open(cx),
            _ => cx.notify(),
        });
        let mut dialog = Self {
            targets,
            picked: 0,
            path,
            directory: None,
            loading: false,
            opening: false,
            error: None,
            machine_menu: false,
            machine_anchor: AnchorSlot::default(),
            _events: events,
            _work: None,
        };
        dialog.browse(None, cx);
        dialog
    }

    fn target(&self) -> Option<&Target> {
        self.targets.get(self.picked)
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.machine_menu = false;
        if index == self.picked {
            cx.notify();
            return;
        }
        self.picked = index;
        self.directory = None;
        self.path.update(cx, |field, cx| field.set_text("", cx));
        self.browse(None, cx);
    }

    pub fn browse(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        let Some(target) = self.target() else {
            return;
        };
        let machine = target.machine.clone();
        self.loading = true;
        self.opening = false;
        self.error = None;
        let Some(machine) = machine else {
            self.loading = false;
            self.error = Some(NOT_CONNECTED.to_owned());
            self._work = None;
            cx.notify();
            return;
        };
        let home = next
            .is_none()
            .then(|| machine.request::<BackendDescribe>(NoParams::default(), cx));
        self._work = Some(cx.spawn(async move |dialog, cx| {
            let path = match (next, home) {
                (Some(path), _) => path,
                (None, Some(home)) => match home.await {
                    Ok(described) => described.home_dir,
                    Err(error) => {
                        let _ =
                            dialog.update(cx, |dialog, cx| dialog.failed(error.to_string(), cx));
                        return;
                    }
                },
                (None, None) => return,
            };
            let Ok(listed) = dialog.update(cx, |_, cx| {
                machine.request::<FilesListDir>(FileParams { path: path.clone() }, cx)
            }) else {
                return;
            };
            let listed = listed.await;
            let _ = dialog.update(cx, |dialog, cx| match listed {
                Ok(listing) => {
                    dialog.loading = false;
                    dialog
                        .path
                        .update(cx, |field, cx| field.set_text(path.clone(), cx));
                    dialog.directory = Some(Directory {
                        parent: parent_of(&path),
                        folders: listing
                            .entries
                            .into_iter()
                            .filter(|entry| entry.is_dir)
                            .collect(),
                    });
                    cx.notify();
                }
                Err(error) => dialog.failed(list_error(&path, &error), cx),
            });
        }));
        cx.notify();
    }

    fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.loading = false;
        self.opening = false;
        self.error = Some(error);
        cx.notify();
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        let chosen = self.path.read(cx).text().trim().to_owned();
        if self.opening || chosen.is_empty() {
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        let Some(machine) = target.machine.clone() else {
            self.failed(NOT_CONNECTED.to_owned(), cx);
            return;
        };
        self.opening = true;
        self.loading = false;
        self.error = None;
        let added = machine.request::<ProjectsAdd>(
            ProjectsOpenParams {
                cwd: chosen,
                app: None,
            },
            cx,
        );
        self._work = Some(cx.spawn(async move |dialog, cx| {
            let added = added.await;
            let _ = dialog.update(cx, |dialog, cx| match added {
                Ok(project) => {
                    dialog.opening = false;
                    let env = dialog
                        .target()
                        .map(|target| target.env.clone())
                        .unwrap_or_default();
                    cx.emit(Picked::Added {
                        env,
                        project: Box::new(project),
                    });
                }
                Err(error) => dialog.failed(error.to_string(), cx),
            });
        }));
        cx.notify();
    }

    fn folder_row(
        &self,
        index: usize,
        name: String,
        path: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(("remote-folder", index))
            .flex()
            .w_full()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD_X))
            .py(px(ROW_PAD_Y))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(BODY_TEXT)
            .text_color(theme.text_secondary)
            .hover(|style| style.bg(theme.fill_hover).text_color(theme.text))
            .child(Icon::new(
                HugeIcon::Folder,
                px(FOLDER_ICON),
                theme.text_tertiary,
            ))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(Icon::new(
                HugeIcon::ChevronRight,
                px(CHEVRON_ICON),
                theme.text_faint,
            ))
            .cursor_pointer()
            .on_click(cx.listener(move |dialog, _, _, cx| dialog.browse(Some(path.clone()), cx)))
            .into_any_element()
    }

    fn machine_choice(&self, target: &Target, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.targets.len() < 2 {
            return div()
                .text_step(BODY_TEXT)
                .text_color(theme.text_tertiary)
                .child("On ")
                .child(
                    div()
                        .text_color(theme.text_secondary)
                        .child(target.name.clone()),
                )
                .flex()
                .into_any_element();
        }
        div()
            .flex()
            .child(
                Button::new(
                    "remote-project-machine",
                    ButtonKind::Secondary,
                    target.name.clone(),
                )
                .icon(HugeIcon::ChevronDown)
                .on_click(cx.listener(|dialog, _, _, cx| {
                    dialog.machine_menu = !dialog.machine_menu;
                    cx.notify();
                })),
            )
            .child(self.machine_anchor.probe())
            .into_any_element()
    }

    fn machine_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        if !self.machine_menu {
            return None;
        }
        let dialog = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut App| {
            let _ = dialog.update(cx, |dialog, cx| {
                dialog.machine_menu = false;
                cx.notify();
            });
        };
        let entries = self.targets.iter().enumerate().map(|(index, target)| {
            let dialog = cx.entity().downgrade();
            MenuEntry::Item(
                MenuItem::new(target.name.clone(), move |_, cx| {
                    let _ = dialog.update(cx, |dialog, cx| dialog.pick(index, cx));
                })
                .icon(HugeIcon::Server),
            )
        });
        Some(
            ActionMenu::new(
                "remote-project-machines",
                Anchor::Slot(self.machine_anchor.clone()),
                "Machine",
                close,
            )
            .width(MACHINE_MENU_WIDTH)
            .align(Align::Start)
            .entries(entries.collect::<Vec<_>>()),
        )
    }
}

fn body(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .text_step(BODY_TEXT)
        .line_height(relative(SNUG))
        .text_color(theme.text_tertiary)
        .child(text.into())
}

impl Render for RemoteProjectDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let viewport = window.viewport_size();
        let width = px(WIDTH).min(viewport.width - px(VIEWPORT_MARGIN));
        let anchor = Anchor::Point(point(
            (viewport.width - width) / 2.,
            viewport.height * TOP_FRACTION,
        ));
        let cancel = cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(Picked::Cancel));
        let dialog = cx.entity().downgrade();
        let mut content = minicode_ui::menu::picker::picker_card()
            .gap(px(GAP))
            .min_h_0()
            .text_color(theme.text)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_step(TITLE_TEXT)
                            .line_height(relative(1.25))
                            .font_weight(FontWeight::MEDIUM)
                            .child(TITLE),
                    )
                    .child(body(DESCRIPTION, &theme)),
            );
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(Button::ghost("cancel-remote-project", "Cancel").on_click(cancel));
        let Some(target) = self.target() else {
            let connections =
                cx.listener(|_, _: &gpui::ClickEvent, _, cx| cx.emit(Picked::Connections));
            content = content
                .child(body(NO_MACHINES, &theme))
                .child(buttons.child(
                    Button::secondary("add-project-machine", "Add a machine").on_click(connections),
                ));
            return dialog_frame(content, anchor, width, viewport.height, dialog, &theme);
        };
        content = content
            .child(self.machine_choice(target, &theme, cx))
            .child(TextInput::new(
                "remote-project-path",
                self.path.clone(),
                InputLook {
                    font: Some(mono_family(cx)),
                    ..InputLook::minicode(&theme)
                        .height(px(FIELD_HEIGHT))
                        .padding_x(px(FIELD_PAD_X))
                        .fill(theme.fill_subtle)
                        .text(BODY_TEXT)
                },
            ));
        let mut folders = div().flex().flex_col().p(px(4.));
        match &self.directory {
            Some(directory) => {
                if let Some(parent) = &directory.parent {
                    folders =
                        folders.child(self.folder_row(0, "..".into(), parent.clone(), &theme, cx));
                }
                for (index, entry) in directory.folders.iter().enumerate() {
                    folders = folders.child(self.folder_row(
                        index + 1,
                        entry.name.clone(),
                        entry.path.clone(),
                        &theme,
                        cx,
                    ));
                }
                if directory.folders.is_empty() {
                    folders = folders.child(
                        body("No subfolders", &theme)
                            .px(px(ROW_PAD_X))
                            .py(px(ROW_PAD_Y)),
                    );
                }
            }
            None if self.loading => {
                folders = folders.child(
                    body("Loading folders…", &theme)
                        .px(px(ROW_PAD_X))
                        .py(px(ROW_PAD_Y)),
                );
            }
            None => {}
        }
        content = content.child(
            div()
                .id("remote-project-folders")
                .flex_1()
                .min_h(px(FOLDERS_MIN_HEIGHT))
                .overflow_y_scroll()
                .rounded(RADIUS_DESKTOP.sm)
                .border_1()
                .border_color(theme.stroke_control)
                .child(folders),
        );
        if let Some(error) = &self.error {
            content = content.child(
                div()
                    .text_step(BODY_TEXT)
                    .line_height(relative(SNUG))
                    .text_color(theme.failed)
                    .child(error.clone()),
            );
        }
        let empty = self.path.read(cx).text().trim().is_empty();
        content = content.child(
            buttons.child(
                Button::secondary(
                    "open-remote-project",
                    if self.opening { "Opening…" } else { "Open" },
                )
                .disabled(self.opening || empty)
                .on_click(cx.listener(|dialog, _, _, cx| dialog.open(cx))),
            ),
        );
        let menu = self.machine_menu(cx);
        dialog_frame(
            content.children(menu),
            anchor,
            width,
            viewport.height,
            dialog,
            &theme,
        )
    }
}

fn dialog_frame(
    content: gpui::Div,
    anchor: Anchor,
    width: Pixels,
    viewport_height: Pixels,
    dialog: gpui::WeakEntity<RemoteProjectDialog>,
    theme: &Theme,
) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .child(div().absolute().inset_0().bg(theme.scrim))
        .child(
            minicode_ui::menu::picker::picker_popover("remote-project-dialog", anchor)
                .options(PopoverOptions {
                    side: Side::Bottom,
                    align: Align::Start,
                    gap: px(0.),
                    viewport_margin: px(PAD),
                    width: Some(width),
                    min_height: None,
                    max_height: Some(viewport_height * MAX_HEIGHT_FRACTION),
                })
                .on_dismiss(move |_, _, cx| {
                    let _ = dialog.update(cx, |_, cx| cx.emit(Picked::Cancel));
                })
                .child(content),
        )
}

#[cfg(test)]
mod tests {
    use minicode_connection::minicode_protocol::WireError;

    use super::*;

    #[test]
    fn a_folders_parent_is_its_path_up_to_the_last_slash_and_the_root_has_none() {
        assert_eq!(parent_of("/"), None);
        assert_eq!(parent_of("/home").as_deref(), Some("/"));
        assert_eq!(parent_of("/home/demo/src").as_deref(), Some("/home/demo"));
    }

    #[test]
    fn a_missing_or_forbidden_folder_fails_in_words_and_others_keep_their_message() {
        let error = |code| CommandError::Server(WireError::new(code, "os error"));
        assert_eq!(
            list_error("/nope", &error(ErrorCode::NotFound)),
            "There is no folder at /nope."
        );
        assert_eq!(
            list_error("/root", &error(ErrorCode::Forbidden)),
            "Minicode isn’t allowed to open /root."
        );
        assert_eq!(list_error("/x", &error(ErrorCode::Busy)), "os error");
    }
}
