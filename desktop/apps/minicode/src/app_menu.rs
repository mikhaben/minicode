use gpui::{Action, App, Entity, Global, Menu, MenuItem, OsAction, actions};
use minicode_app_client::rules::settings::AppSettingChange;
use minicode_launch::Quit;
use minicode_ui::field;
use serde::Deserialize;

use crate::machine::Machine;
use minicode_app_core::machine_settings::Data;
use crate::shortcuts::Invoke;

actions!(
    minicode_menu,
    [
        About,
        HideApp,
        HideOthers,
        ShowAll,
        ToggleAutosave,
        Minimize,
        ZoomWindow
    ]
);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Action)]
#[action(namespace = minicode_menu, no_json)]
pub struct MenuCommand {
    pub command: String,
}

pub const INBOX: &str = "View: Inbox";
pub const NOTES: &str = "View: Notes";
pub const SIDEBAR_APPEARANCE: &str = "View: Sidebar Appearance";

struct AppMenu {
    settings: Option<Entity<Data>>,
    built_autosave: Option<Option<bool>>,
}

impl Global for AppMenu {}

fn invoke(name: &str, command: &str) -> MenuItem {
    MenuItem::action(
        name.to_owned(),
        Invoke {
            command: command.into(),
        },
    )
}

fn unbound(name: &str, command: &str) -> MenuItem {
    MenuItem::action(
        name.to_owned(),
        MenuCommand {
            command: command.into(),
        },
    )
}

pub fn menus(autosave: Option<bool>) -> Vec<Menu> {
    let autosave_item = MenuItem::action("Autosave", ToggleAutosave)
        .checked(autosave == Some(true))
        .disabled(autosave.is_none());
    vec![
        Menu::new("Minicode").items([
            MenuItem::action("About Minicode", About),
            MenuItem::separator(),
            invoke("Settings…", "App: Settings"),
            MenuItem::separator(),
            MenuItem::action("Hide Minicode", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Minicode", Quit),
        ]),
        Menu::new("File").items([
            invoke("New Window", "App: New Window"),
            invoke("Open Project…", "App: Open Project"),
            invoke("Search…", "App: Search"),
            invoke("Go to File…", "App: Go to File"),
            invoke("Command Palette…", "App: Command Palette"),
            invoke("Find in Files…", "App: Find in Files"),
            MenuItem::separator(),
            autosave_item,
            MenuItem::separator(),
            invoke("New Session", "Session: New"),
            invoke("New Terminal", "Terminal: New"),
            invoke("New Terminal Tab", "Terminal: New Tab"),
            invoke("Close Tab", "Tab: Close"),
            invoke("Close Other Tabs", "Tab: Close Others"),
            invoke("Close All Tabs", "Tab: Close All"),
            MenuItem::separator(),
            invoke("Previous Tab", "Tab: Previous"),
            invoke("Next Tab", "Tab: Next"),
            invoke("Go Back", "Tab: Back"),
            invoke("Go Forward", "Tab: Forward"),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", field::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", field::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", field::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", field::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", field::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            invoke("Find", "Editor: Find"),
        ]),
        Menu::new("View").items([
            invoke("Toggle Sidebar", "App: Toggle Sidebar"),
            invoke("Toggle Session Sidebar", "App: Toggle Session Sidebar"),
            unbound("Inbox", INBOX),
            unbound("Notes", NOTES),
            invoke("Toggle Terminal", "Terminal: Toggle Dock"),
            invoke("Switch Recent Model…", "App: Switch Recent Model"),
            invoke("Choose Model…", "App: Choose Model"),
            MenuItem::separator(),
            unbound("Zoom In", "View: Zoom In"),
            unbound("Zoom Out", "View: Zoom Out"),
            unbound("Reset Zoom", "View: Reset Zoom"),
            invoke("Reload", "View: Reload"),
            MenuItem::separator(),
            unbound("Sidebar Appearance…", SIDEBAR_APPEARANCE),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", ZoomWindow),
        ]),
    ]
}

pub fn install(machine: Option<Machine>, cx: &mut App) {
    let settings = machine.map(|machine| {
        let settings = Data::shared(machine, cx);
        cx.observe(&settings, |settings, cx| {
            let error = settings.read_with(cx, |settings, _| {
                (settings.error_key == Some("editor.autosave"))
                    .then(|| settings.error.clone())
                    .flatten()
            });
            if let Some(problem) = error {
                settings.update(cx, |settings, _| settings.error = None);
                if let Some(workspace) = crate::window::workspaces(cx).first() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.report(format!("Autosave was not saved: {problem}"));
                        cx.notify();
                    });
                }
            }
            refresh_when_autosave_changed(cx);
        })
        .detach();
        settings
    });
    cx.set_global(AppMenu {
        settings,
        built_autosave: None,
    });
    cx.on_action(|_: &About, _| minicode_platform::show_about_panel());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &ToggleAutosave, cx| toggle_autosave(cx));
    cx.on_action(|_: &Minimize, cx| {
        cx.defer(|cx| {
            if let Some(window) = cx.active_window() {
                window
                    .update(cx, |_, window, _| window.minimize_window())
                    .ok();
            }
        })
    });
    cx.on_action(|_: &ZoomWindow, cx| {
        cx.defer(|cx| {
            if let Some(window) = cx.active_window() {
                window.update(cx, |_, window, _| window.zoom_window()).ok();
            }
        })
    });
    refresh(cx);
}

impl crate::workspace::Workspace {
    pub(crate) fn menu_command(
        &mut self,
        action: &MenuCommand,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let invoke = Invoke {
            command: action.command.clone(),
        };
        self.invoke(&invoke, window, cx);
    }
}

pub fn autosave(cx: &App) -> Option<bool> {
    let settings = cx.try_global::<AppMenu>()?.settings.as_ref()?.read(cx);
    settings
        .app_loaded
        .then(|| settings.values().app.editor_autosave)
}

pub fn toggle_autosave(cx: &mut App) {
    let Some(settings) = cx
        .try_global::<AppMenu>()
        .and_then(|menu| menu.settings.clone())
    else {
        return;
    };
    settings.update(cx, |settings, cx| {
        let next = !settings.values().app.editor_autosave;
        settings.set_app(AppSettingChange::EditorAutosave(next), cx);
    });
}

pub fn refresh(cx: &mut App) {
    if cfg!(target_os = "macos") && cx.has_global::<AppMenu>() {
        let autosave = autosave(cx);
        cx.global_mut::<AppMenu>().built_autosave = Some(autosave);
        cx.set_menus(menus(autosave));
    }
}

fn refresh_when_autosave_changed(cx: &mut App) {
    let built = cx
        .try_global::<AppMenu>()
        .and_then(|menu| menu.built_autosave);
    if built != Some(autosave(cx)) {
        refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{OwnedMenuItem, TestAppContext};

    use super::*;
    use crate::shortcuts::{Shortcuts, default_bindings};

    const TAURI_ACCELERATORS: [&str; 31] = [
        "Settings…",
        "Quit Minicode",
        "New Window",
        "Open Project…",
        "Search…",
        "Go to File…",
        "Command Palette…",
        "Find in Files…",
        "New Session",
        "New Terminal",
        "New Terminal Tab",
        "Close Tab",
        "Close Other Tabs",
        "Close All Tabs",
        "Previous Tab",
        "Next Tab",
        "Go Back",
        "Go Forward",
        "Toggle Sidebar",
        "Toggle Session Sidebar",
        "Toggle Terminal",
        "Switch Recent Model…",
        "Choose Model…",
        "Reload",
        "Find",
        "Undo",
        "Redo",
        "Cut",
        "Copy",
        "Paste",
        "Select All",
    ];

    fn listed(cx: &App) -> Vec<(String, Vec<String>)> {
        cx.get_menus()
            .expect("the menu bar")
            .into_iter()
            .map(|menu| {
                let items = menu
                    .items
                    .iter()
                    .map(|item| match item {
                        OwnedMenuItem::Action { name, checked, .. } if *checked => {
                            format!("{name} ✓")
                        }
                        OwnedMenuItem::Action { name, .. } => name.clone(),
                        _ => "—".into(),
                    })
                    .collect();
                (menu.name.to_string(), items)
            })
            .collect()
    }

    #[gpui::test]
    fn the_menu_bar_lists_tauris_menus_in_order_with_autosave_checked(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_menus(menus(Some(true))));
        let expected = [
            (
                "Minicode",
                "About Minicode,—,Settings…,—,Hide Minicode,Hide Others,Show All,—,Quit Minicode",
            ),
            (
                "File",
                "New Window,Open Project…,Search…,Go to File…,Command Palette…,Find in Files…,—,Autosave ✓,—,New Session,New Terminal,New Terminal Tab,Close Tab,Close Other Tabs,Close All Tabs,—,Previous Tab,Next Tab,Go Back,Go Forward",
            ),
            (
                "Edit",
                "Undo,Redo,—,Cut,Copy,Paste,Select All,—,Find",
            ),
            (
                "View",
                "Toggle Sidebar,Toggle Session Sidebar,Inbox,Notes,Toggle Terminal,Switch Recent Model…,Choose Model…,—,Zoom In,Zoom Out,Reset Zoom,Reload,—,Sidebar Appearance…",
            ),
            ("Window", "Minimize,Zoom"),
        ]
        .map(|(menu, items)| {
            (
                menu.to_owned(),
                items.split(',').map(str::to_owned).collect::<Vec<_>>(),
            )
        });
        assert_eq!(cx.update(|cx| listed(cx)), expected);
    }

    #[gpui::test]
    fn only_the_items_tauri_gives_an_accelerator_show_a_shortcut(cx: &mut TestAppContext) {
        cx.update(|cx| {
            field::bind_keys(cx);
            cx.bind_keys([gpui::KeyBinding::new("cmd-q", Quit, None)]);
            Shortcuts::from_defaults(default_bindings()).install(&Shortcuts::default(), cx);
            for menu in menus(None) {
                for item in menu.items {
                    let MenuItem::Action { name, action, .. } = item else {
                        continue;
                    };
                    let bound = !cx
                        .key_bindings()
                        .borrow()
                        .bindings_for_action(&*action)
                        .collect::<Vec<_>>()
                        .is_empty();
                    assert_eq!(bound, TAURI_ACCELERATORS.contains(&name.as_ref()), "{name}");
                }
            }
        });
    }

    fn sentinel() -> Menu {
        Menu {
            name: "Sentinel".into(),
            items: Vec::new(),
            disabled: false,
        }
    }

    #[gpui::test]
    async fn a_settings_change_rebuilds_the_menu_bar_only_when_the_autosave_check_changes(
        cx: &mut TestAppContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        cx.update(|cx| install(Some(fixture.machine.clone()), cx));
        let settings = cx.update(|cx| {
            cx.global::<AppMenu>()
                .settings
                .clone()
                .expect("machine settings")
        });
        cx.condition(&settings, |settings, _| settings.app_loaded)
            .await;
        cx.run_until_parked();
        let before = cx.update(|cx| autosave(cx)).expect("loaded autosave");
        cx.update(|cx| {
            cx.set_menus([sentinel()]);
            let settings = cx
                .global::<AppMenu>()
                .settings
                .clone()
                .expect("machine settings");
            settings.update(cx, |_, cx| cx.notify());
        });
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| listed(cx)),
            [("Sentinel".to_owned(), Vec::new())],
            "an unchanged autosave keeps the built menu bar"
        );
        cx.update(toggle_autosave);
        cx.condition(&settings, |settings, _| {
            settings.pending.is_empty() && settings.values().app.editor_autosave != before
        })
        .await;
        cx.run_until_parked();
        assert!(cx.update(|cx| listed(cx)).iter().any(|(_, items)| {
            items.contains(&if before { "Autosave" } else { "Autosave ✓" }.to_owned())
        }));
    }
}
