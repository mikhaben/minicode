use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AppContext, Context, IntoElement, ParentElement, Pixels, Point, Render, SharedString,
    Window, div,
};
use minicode_platform::external_editor::ExternalEditor;
use minicode_ui::icon::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, Popover};

use crate::desktop_os::DesktopOs;
use crate::file_actions::{FileAction, run_file_action};

pub const OPEN_IN_EDITOR: &str = "Open in editor";
pub const LOOKING_FOR_EDITORS: &str = "Looking for editors…";
pub const NO_EDITORS: &str = "No supported editors found";
pub const MUTE_NOTIFICATIONS: &str = "Mute notifications";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Editors {
    Looking,
    Found(Vec<ExternalEditor>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Failed {
    pub reveal: Option<String>,
    pub editor: Option<(String, String)>,
}

pub type Pick = Rc<dyn Fn(ProjectPick, &mut Window, &mut App)>;

pub trait ProjectMuteMenu: 'static {
    fn entries(&self, path: &str, pick: Pick, cx: &App) -> Option<Vec<MenuEntry>>;
    fn open_custom(
        &mut self,
        path: &str,
        at: Point<Pixels>,
        window: Option<&mut Window>,
        cx: &mut Context<ProjectMenu>,
    );
    fn custom_popover(&self, cx: &mut Context<ProjectMenu>) -> Option<Popover>;
    fn has_custom(&self) -> bool;
    fn clear_custom(&mut self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectPick {
    Reveal,
    Editor(String),
    Muted,
    ChooseMuteDate,
}

fn local_entries(editors: &Editors, failed: &Failed, pick: &Pick) -> Vec<MenuEntry> {
    let item = |label: SharedString, choice: ProjectPick, warning: Option<&String>| {
        let pick = pick.clone();
        let item = MenuItem::new(label, move |window, cx| pick(choice.clone(), window, cx));
        match warning {
            Some(warning) => item.warning(warning.clone()),
            None => item,
        }
    };
    let editors_items: Vec<MenuItem> = match editors {
        Editors::Looking => vec![MenuItem::new(LOOKING_FOR_EDITORS, |_, _| {}).disabled(true)],
        Editors::Found(found) if found.is_empty() => {
            vec![MenuItem::new(NO_EDITORS, |_, _| {}).disabled(true)]
        }
        Editors::Found(found) => found
            .iter()
            .map(|editor| {
                let warning = failed
                    .editor
                    .as_ref()
                    .filter(|(id, _)| *id == editor.id)
                    .map(|(_, error)| error);
                item(
                    editor.name.into(),
                    ProjectPick::Editor(editor.id.to_owned()),
                    warning,
                )
            })
            .collect(),
    };
    vec![
        item(
            FileAction::Reveal.label().into(),
            ProjectPick::Reveal,
            failed.reveal.as_ref(),
        )
        .icon(HugeIcon::FolderOpen)
        .into(),
        MenuItem::submenu(OPEN_IN_EDITOR, editors_items)
            .icon(HugeIcon::AppWindow)
            .disabled(*editors == Editors::Looking)
            .into(),
    ]
}

fn is_local(path: &str) -> bool {
    minicode_app_core::scope::host_path(path).0.is_none()
}

pub struct ProjectMenu {
    target: Option<(String, Point<Pixels>)>,
    editors: Option<Editors>,
    failed: Failed,
    mute: Option<Box<dyn ProjectMuteMenu>>,
}

impl ProjectMenu {
    pub fn entries(&self, pick: Pick, cx: &App) -> Vec<MenuEntry> {
        let Some((path, _)) = self.target.as_ref() else {
            return Vec::new();
        };
        let mut entries = if is_local(path) {
            let editors = self.editors.clone().unwrap_or(Editors::Looking);
            local_entries(&editors, &self.failed, &pick)
        } else {
            Vec::new()
        };
        if let Some(mute) = self.mute_entries(pick.clone(), cx) {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            entries.push(
                MenuItem::submenu(MUTE_NOTIFICATIONS, mute)
                    .icon(HugeIcon::BellOff)
                    .into(),
            );
        }
        entries
    }

    pub fn new() -> Self {
        Self {
            target: None,
            editors: None,
            failed: Failed::default(),
            mute: None,
        }
    }

    pub fn with_mute(mute: Box<dyn ProjectMuteMenu>) -> Self {
        Self {
            mute: Some(mute),
            ..Self::new()
        }
    }

    pub fn clear_custom(&mut self, cx: &mut Context<Self>) {
        if let Some(mute) = &mut self.mute {
            mute.clear_custom();
            cx.notify();
        }
    }

    fn mute_entries(&self, pick: Pick, cx: &App) -> Option<Vec<MenuEntry>> {
        let (path, _) = self.target.as_ref()?;
        self.mute.as_ref()?.entries(path, pick, cx)
    }

    pub fn custom_popover(&self, cx: &mut Context<Self>) -> Option<Popover> {
        self.mute.as_ref()?.custom_popover(cx)
    }

    fn choose_mute_date(
        &mut self,
        path: &str,
        at: Point<Pixels>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut mute) = self.mute.take() else {
            return;
        };
        mute.open_custom(path, at, window, cx);
        self.mute = Some(mute);
        self.close(cx);
    }

    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.target.is_some() || self.mute.as_ref().is_some_and(|mute| mute.has_custom())
    }

    pub fn editors(&self) -> Option<&Editors> {
        self.editors.as_ref()
    }

    pub fn failed(&self) -> &Failed {
        &self.failed
    }

    pub fn open(&mut self, path: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.target = Some((path.to_owned(), at));
        if let Some(mute) = &mut self.mute {
            mute.clear_custom();
        }
        self.failed = Failed::default();
        if self.editors.is_none() && is_local(path) {
            self.editors = Some(Editors::Looking);
            let list = DesktopOs::of(cx).list_editors;
            let found = cx.background_spawn(async move { list() });
            cx.spawn(async move |menu, cx| {
                let found = found.await;
                let _ = menu.update(cx, |menu, cx| {
                    menu.editors = Some(Editors::Found(found));
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.target = None;
        cx.notify();
    }

    pub fn pick(
        &mut self,
        choice: ProjectPick,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some((path, at)) = self.target.clone() else {
            return;
        };
        match choice {
            ProjectPick::Muted => self.close(cx),
            ProjectPick::ChooseMuteDate => self.choose_mute_date(&path, at, window, cx),
            ProjectPick::Reveal => match run_file_action(FileAction::Reveal, &path, None, cx) {
                Ok(()) => self.close(cx),
                Err(failure) => {
                    self.failed.reveal = Some(failure.reason);
                    cx.notify();
                }
            },
            ProjectPick::Editor(id) => {
                let launch = DesktopOs::of(cx).open_editor;
                let folder = PathBuf::from(&path);
                let launched = cx.background_spawn({
                    let id = id.clone();
                    async move { launch(&id, &folder) }
                });
                cx.spawn(async move |menu, cx| {
                    let launched = launched.await;
                    let _ = menu.update(cx, |menu, cx| match launched {
                        Ok(()) => menu.close(cx),
                        Err(error) => {
                            menu.failed.editor = Some((id, error));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }
}

impl Default for ProjectMenu {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for ProjectMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let custom = self.custom_popover(cx);
        let Some((_, at)) = self.target.clone() else {
            return div().children(custom).into_any_element();
        };
        let menu = cx.entity().downgrade();
        let pick: Pick = Rc::new(move |choice, window, cx| {
            let _ = menu.update(cx, |menu, cx| menu.pick(choice, Some(window), cx));
        });
        let entries = self.entries(pick, cx);
        let menu = cx.entity().downgrade();
        ActionMenu::new(
            "project-menu",
            Anchor::Point(at),
            "Project actions",
            move |_, _, cx| {
                let _ = menu.update(cx, |menu, cx| menu.close(cx));
            },
        )
        .align(Align::Start)
        .entries(entries)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use gpui::{TestAppContext, point, px};

    use super::*;

    fn no_pick() -> Pick {
        Rc::new(|_, _, _| {})
    }

    type Launches = Arc<Mutex<Vec<(String, String)>>>;

    fn fake_os(cx: &mut TestAppContext, launches: Launches, refuse: &'static str) {
        cx.update(|cx| {
            cx.set_global(DesktopOs {
                copy_file: Arc::new(|_| Ok(())),
                list_editors: Arc::new(|| {
                    vec![ExternalEditor {
                        id: "zed",
                        name: "Zed",
                    }]
                }),
                open_editor: Arc::new(move |id: &str, folder: &Path| {
                    launches
                        .lock()
                        .expect("launch log")
                        .push((id.to_owned(), folder.to_string_lossy().into_owned()));
                    if id == refuse {
                        Err(format!("{id} refused"))
                    } else {
                        Ok(())
                    }
                }),
            })
        });
    }

    #[gpui::test]
    fn the_editors_sit_in_the_open_in_editor_submenu_once_found(cx: &mut TestAppContext) {
        let launches = Launches::default();
        fake_os(cx, launches.clone(), "none");
        cx.update(|cx| {
            let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
            minicode_ui::menu::bind_keys(cx);
        });
        let (menu, cx) = cx.add_window_view(|_, _| ProjectMenu::new());
        menu.update(cx, |menu, cx| {
            menu.open("/work/p", point(px(5.), px(5.)), cx)
        });
        cx.run_until_parked();
        let editors = cx
            .debug_bounds("project-menu-item-1")
            .expect("the Open in editor row");
        cx.simulate_mouse_move(editors.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        let zed = cx
            .debug_bounds("project-menu-submenu-1-item-0")
            .expect("Zed inside the submenu");
        assert!(cx.debug_bounds("project-menu-item-2").is_none());
        cx.simulate_click(zed.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            launches.lock().expect("launch log").as_slice(),
            [("zed".to_owned(), "/work/p".to_owned())]
        );
    }

    #[gpui::test]
    fn picking_an_editor_launches_it_on_the_project_and_closes(cx: &mut TestAppContext) {
        let launches = Launches::default();
        fake_os(cx, launches.clone(), "none");
        let menu = cx.new(|_| ProjectMenu::new());
        menu.update(cx, |menu, cx| {
            menu.open("/work/p", point(px(5.), px(5.)), cx)
        });
        assert_eq!(
            menu.read_with(cx, |menu, _| menu.editors().cloned()),
            Some(Editors::Looking)
        );
        cx.run_until_parked();
        assert!(matches!(
            menu.read_with(cx, |menu, _| menu.editors().cloned()),
            Some(Editors::Found(found)) if found.len() == 1
        ));
        menu.update(cx, |menu, cx| {
            menu.pick(ProjectPick::Editor("zed".into()), None, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            launches.lock().expect("launch log").as_slice(),
            [("zed".to_owned(), "/work/p".to_owned())]
        );
        assert!(!menu.read_with(cx, |menu, _| menu.is_open()));
    }

    #[gpui::test]
    fn a_refused_launch_stays_open_and_names_the_error_on_that_editor(cx: &mut TestAppContext) {
        fake_os(cx, Launches::default(), "zed");
        let menu = cx.new(|_| ProjectMenu::new());
        menu.update(cx, |menu, cx| {
            menu.open("/work/p", point(px(5.), px(5.)), cx)
        });
        cx.run_until_parked();
        menu.update(cx, |menu, cx| {
            menu.pick(ProjectPick::Editor("zed".into()), None, cx)
        });
        cx.run_until_parked();
        menu.read_with(cx, |menu, _| {
            assert!(menu.is_open());
            assert_eq!(
                menu.failed().editor,
                Some(("zed".to_owned(), "zed refused".to_owned()))
            );
        });
    }

    #[gpui::test]
    fn revealing_a_missing_project_names_why_and_a_remote_one_offers_no_file_actions(
        cx: &mut TestAppContext,
    ) {
        fake_os(cx, Launches::default(), "none");
        let dir = tempfile::tempdir().expect("a temp dir");
        let gone = dir.path().join("gone").to_string_lossy().into_owned();
        let menu = cx.new(|_| ProjectMenu::new());
        menu.update(cx, |menu, cx| menu.open(&gone, point(px(5.), px(5.)), cx));
        menu.update(cx, |menu, cx| menu.pick(ProjectPick::Reveal, None, cx));
        menu.read_with(cx, |menu, _| {
            assert!(menu.is_open());
            assert_eq!(menu.failed().reveal.as_deref(), Some("Not found"));
        });
        let remote = cx.new(|_| ProjectMenu::new());
        remote.update(cx, |menu, cx| {
            menu.open("remote://atlas/work/p", point(px(5.), px(5.)), cx)
        });
        remote.read_with(cx, |menu, cx| {
            assert!(
                menu.is_open(),
                "a remote project still has its notification entries"
            );
            assert_eq!(menu.editors(), None, "no editor search for another machine");
            assert!(
                menu.entries(no_pick(), cx).is_empty(),
                "no reveal or editors, and no mute without a preference store"
            );
        });
    }
}
