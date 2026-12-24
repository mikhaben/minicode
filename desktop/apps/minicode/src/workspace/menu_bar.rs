use gpui::{
    AnyElement, App, Context, Entity, IntoElement, KeyDownEvent, Modifiers, ModifiersChangedEvent,
    SharedString, Window, div, prelude::*, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::Reachable;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot};
use minicode_ui::theme;

use super::Workspace;
use crate::app_menu::{INBOX, NOTES};
use crate::model_picker::ModelPicker;
use crate::rail::Sidebar;
use crate::settings::runtime::SettingsRuntime;
use crate::shortcuts::{Invoke, shortcut_label};
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const SHOW_CHANGES: &str = "View: Show Changes";
const AUTOSAVE: &str = "File: Autosave";
const BAR_HEIGHT: f32 = 28.;
const BAR_GAP: f32 = 2.;
const BAR_PADDING_X: f32 = 8.;
const BAR_TEXT: TextStep = PX_12;
const BUTTON_PADDING_X: f32 = 8.;
const BUTTON_PADDING_Y: f32 = 2.;
const MENU_WIDTH: f32 = 228.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMenu {
    File,
    View,
    Terminal,
}

const MENUS: [(BarMenu, &str); 3] = [
    (BarMenu::File, "File"),
    (BarMenu::View, "View"),
    (BarMenu::Terminal, "Terminal"),
];

#[derive(Debug, PartialEq, Eq)]
pub enum BarEntry {
    Item {
        label: &'static str,
        command: &'static str,
        shortcut: Option<&'static str>,
        disabled: bool,
        checked: Option<bool>,
    },
    Separator,
}

fn item(label: &'static str, command: &'static str) -> BarEntry {
    BarEntry::Item {
        label,
        command,
        shortcut: Some(command),
        disabled: false,
        checked: None,
    }
}

fn plain(label: &'static str, command: &'static str) -> BarEntry {
    BarEntry::Item {
        label,
        command,
        shortcut: None,
        disabled: false,
        checked: None,
    }
}

fn new_terminal(terminal: bool) -> BarEntry {
    BarEntry::Item {
        label: "New Terminal",
        command: "Terminal: New",
        shortcut: Some("Terminal: New"),
        disabled: !terminal,
        checked: None,
    }
}

pub fn entries(menu: BarMenu, autosave: bool, terminal: bool) -> Vec<BarEntry> {
    match menu {
        BarMenu::File => vec![
            BarEntry::Item {
                label: "New Tab",
                command: "Session: New",
                shortcut: Some("Session: New"),
                disabled: false,
                checked: None,
            },
            new_terminal(terminal),
            item("New Window", "App: New Window"),
            BarEntry::Separator,
            BarEntry::Item {
                label: "Autosave",
                command: AUTOSAVE,
                shortcut: None,
                disabled: false,
                checked: Some(autosave),
            },
            BarEntry::Separator,
            item("Open Project…", "App: Open Project"),
            item("Search…", "App: Search"),
            item("Go to File…", "App: Go to File"),
            item("Find in Files…", "App: Find in Files"),
            BarEntry::Separator,
            item("Close Pane", "Tab: Close"),
            item("Close Other Tabs", "Tab: Close Others"),
            item("Close All Tabs", "Tab: Close All"),
        ],
        BarMenu::View => vec![
            item("Toggle Sidebar", "App: Toggle Sidebar"),
            item("Toggle Session Sidebar", "App: Toggle Session Sidebar"),
            plain("Inbox", INBOX),
            plain("Notes", NOTES),
            item("Toggle Terminal", "Terminal: Toggle Dock"),
            item("Switch Recent Model…", "App: Switch Recent Model"),
            item("Choose Model…", "App: Choose Model"),
            plain("Show Changes", SHOW_CHANGES),
            BarEntry::Separator,
            item("Zoom In", "View: Zoom In"),
            item("Zoom Out", "View: Zoom Out"),
            item("Reset Zoom", "View: Reset Zoom"),
        ],
        BarMenu::Terminal => vec![
            new_terminal(terminal),
            item("Toggle Terminal", "Terminal: Toggle Dock"),
        ],
    }
}

pub struct MenuBar {
    pub enabled: bool,
    pub open: bool,
    pub active: Option<BarMenu>,
    alt_alone: bool,
    anchors: [AnchorSlot; 3],
}

impl Default for MenuBar {
    fn default() -> Self {
        Self {
            enabled: !cfg!(target_os = "macos"),
            open: false,
            active: None,
            alt_alone: false,
            anchors: Default::default(),
        }
    }
}

impl MenuBar {
    pub fn alt_changed(&mut self, modifiers: &Modifiers) -> bool {
        if *modifiers == Modifiers::alt() {
            self.alt_alone = true;
            return false;
        }
        let tapped = self.alt_alone && !modifiers.modified();
        self.alt_alone = false;
        if tapped {
            if self.open {
                self.open = false;
                self.active = None;
            } else {
                self.open = true;
            }
        }
        tapped
    }

    pub fn key_pressed(&mut self) {
        self.alt_alone = false;
    }

    pub fn window_blurred(&mut self) {
        self.alt_alone = false;
    }

    pub(super) fn shown(&self) -> bool {
        self.enabled && (self.open || self.active.is_some())
    }
}

impl Workspace {
    pub(super) fn menu_bar_modifiers(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_bar.enabled && self.menu_bar.alt_changed(&event.modifiers) {
            cx.notify();
        }
    }

    pub(super) fn menu_bar_key(&mut self, _: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) {
        self.menu_bar.key_pressed();
    }

    fn open_bar_menu(&mut self, menu: BarMenu, cx: &mut Context<Self>) {
        self.menu_bar.active = Some(menu);
        cx.notify();
    }

    fn close_bar_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_bar.active = None;
        cx.notify();
    }

    fn run_bar_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_bar.active = None;
        self.menu_bar.open = false;
        match command {
            AUTOSAVE => crate::app_menu::toggle_autosave(cx),
            SHOW_CHANGES => self.show_changes(window, cx),
            command => self.invoke(
                &Invoke {
                    command: command.into(),
                },
                window,
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn switch_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.composer_model_picker(cx) {
            picker.update(cx, |picker, cx| picker.toggle_recent(window, cx));
        }
    }

    pub(super) fn choose_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.composer_model_picker(cx) {
            picker.update(cx, |picker, cx| {
                picker.close(cx);
                picker.toggle_card(window, cx);
            });
        }
    }

    fn composer_model_picker(&self, cx: &App) -> Option<Entity<ModelPicker>> {
        let composer = match self.new_session_draft() {
            Some(draft) => Some(draft.read(cx).composer().clone()),
            None => self
                .open
                .as_ref()
                .map(|view| view.read(cx).composer().clone()),
        };
        composer.and_then(|composer| composer.read(cx).model_picker().cloned())
    }

    pub(super) fn show_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.deck_shown() {
            self.show_active(window, cx);
        }
        self.show_panel(Sidebar::Changes, window, cx);
    }

    pub(super) fn render_menu_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.menu_bar.shown() {
            return None;
        }
        let theme = *theme(cx);
        let buttons = MENUS
            .iter()
            .zip(&self.menu_bar.anchors)
            .map(|((menu, label), anchor)| {
                let menu = *menu;
                let active = self.menu_bar.active == Some(menu);
                let hover = theme.fill_control;
                let hover_text = theme.text;
                div()
                    .id(SharedString::from(format!("menu-bar-{label}")))
                    .debug_selector(move || format!("menu-bar-{label}"))
                    .named(gpui::Role::Button, *label)
                    .reachable(minicode_ui::focus::minicode_outline(&theme))
                    .cursor_pointer()
                    .relative()
                    .rounded(RADIUS_DESKTOP.xs)
                    .px(px(BUTTON_PADDING_X))
                    .py(px(BUTTON_PADDING_Y))
                    .when(active, |button| {
                        button.bg(theme.fill_selected).text_color(theme.text)
                    })
                    .when(!active, |button| {
                        button
                            .text_color(theme.text_secondary)
                            .hover(move |style| style.bg(hover).text_color(hover_text))
                    })
                    .on_click(cx.listener(move |workspace, _, _, cx| {
                        if workspace.menu_bar.active == Some(menu) {
                            workspace.close_bar_menu(cx);
                        } else {
                            workspace.open_bar_menu(menu, cx);
                        }
                    }))
                    .on_hover(cx.listener(move |workspace, hovered: &bool, _, cx| {
                        if *hovered && workspace.menu_bar.active.is_some_and(|open| open != menu) {
                            workspace.open_bar_menu(menu, cx);
                        }
                    }))
                    .child(*label)
                    .child(anchor.probe())
            });
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(BAR_HEIGHT))
                .gap(px(BAR_GAP))
                .px(px(BAR_PADDING_X))
                .border_b_1()
                .border_color(theme.stroke_separator)
                .bg(theme.fill_subtle)
                .text_step(BAR_TEXT)
                .children(buttons)
                .into_any_element(),
        )
    }

    pub(super) fn bar_entries(&self, menu: BarMenu, cx: &App) -> Vec<BarEntry> {
        entries(
            menu,
            crate::app_menu::autosave(cx) == Some(true),
            self.link_open(),
        )
    }

    pub(super) fn menu_bar_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let menu = self.menu_bar.active.filter(|_| self.menu_bar.shown())?;
        let index = MENUS.iter().position(|(key, _)| *key == menu)?;
        let label = MENUS[index].1;
        let shortcuts = cx
            .try_global::<SettingsRuntime>()
            .map(|runtime| runtime.shortcuts.clone());
        let workspace = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| workspace.close_bar_menu(cx));
        };
        let rows = self
            .bar_entries(menu, cx)
            .into_iter()
            .map(|entry| match entry {
                BarEntry::Separator => MenuEntry::Separator,
                BarEntry::Item {
                    label,
                    command,
                    shortcut,
                    disabled,
                    checked,
                } => {
                    let workspace = cx.entity().downgrade();
                    let mut row = MenuItem::new(label, move |window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.run_bar_command(command, window, cx)
                        });
                    })
                    .disabled(disabled);
                    if let Some(chord) = shortcut
                        .and_then(|command| shortcuts.as_ref()?.chord(command).map(shortcut_label))
                    {
                        row = row.shortcut(chord);
                    }
                    if let Some(checked) = checked {
                        row = row.selected(checked);
                    }
                    row.into()
                }
            });
        Some(
            ActionMenu::new(
                "menu-bar-menu",
                Anchor::Slot(self.menu_bar.anchors[index].clone()),
                format!("{} menu", label.to_lowercase()),
                close,
            )
            .explorer()
            .width(px(MENU_WIDTH))
            .align(Align::Start)
            .entries(rows),
        )
    }
}

#[cfg(test)]
mod tests;
