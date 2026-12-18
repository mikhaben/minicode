use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, CursorStyle, DragMoveEvent, Empty, Entity,
    EventEmitter, Focusable, InteractiveElement, IntoElement, MouseButton, MouseUpEvent,
    ParentElement, Pixels, Point, PromptLevel, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, canvas, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::terminal_tabs::{apply_terminal_meta, terminal_tab_label};
use minicode_app_client::rules::workspace_tabs::{
    DockSide, FilePaneTab, ProjectTerminalDock, clamp_dock_size, new_terminal_file,
    next_terminal_title_from_files, same_project_path,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::terminals::{
    TerminalList, TerminalRef, TerminalsKill, TerminalsParams, TerminalsTopic,
};
use minicode_theme::Theme;
use minicode_ui::button::IconButton;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, Dismiss};
use minicode_ui::tabs::{TabLook, TabSpec, TabStrip};
use minicode_ui::theme::theme;

use crate::machine::Machine;
use crate::shortcuts::with_shortcut;
use crate::terminal::pane::{PaneEvent, TerminalPane};
use crate::terminal::restore::{
    Live, add_terminal, close_terminal, create_dock, find_dock, restore_terminals,
};
use crate::workspace::decks::new_id;

#[cfg(test)]
#[path = "dock_tests.rs"]
mod tests;

pub const NEW_TERMINAL: &str = "New Terminal";
pub const MOVE_TERMINAL: &str = "Move Terminal";
pub const HIDE_TERMINAL: &str = "Hide Terminal";
const HEADER_HEIGHT: f32 = 36.;
pub const RESIZE_TERMINAL: &str = "Resize terminal";
const SIDES: [(DockSide, &str, HugeIcon); 4] = [
    (DockSide::Bottom, "Dock Bottom", HugeIcon::PanelBottom),
    (DockSide::Top, "Dock Top", HugeIcon::PanelTop),
    (DockSide::Left, "Dock Left", HugeIcon::PanelLeft),
    (DockSide::Right, "Dock Right", HugeIcon::PanelRight),
];
const SASH: f32 = 6.;
const ICON: f32 = 14.;
const MENU_WIDTH: Pixels = px(180.);

#[derive(Clone)]
pub struct Project {
    pub path: String,
    pub env: Option<String>,
    pub machine: Machine,
    pub connected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalsEvent {
    Focused,
    Changed,
    Problem(String),
}

impl EventEmitter<TerminalsEvent> for Terminals {}

#[derive(Clone, Copy)]
struct DockSash;

impl Render for DockSash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn running_message(process: &str, label: &str) -> String {
    format!("\"{process}\" is still running in {label}. Close this terminal anyway?")
}

pub fn running_list_message(running: &[(String, String)]) -> String {
    let lines = running
        .iter()
        .map(|(label, process)| format!("• {label} ({process})"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("These terminals are still running:\n{lines}\n\nClose them anyway?")
}

pub struct Terminals {
    docks: Vec<ProjectTerminalDock>,
    last_side: Option<DockSide>,
    panes: HashMap<String, (Entity<TerminalPane>, Subscription)>,
    project: Option<Project>,
    side_menu: Option<Point<Pixels>>,
    tab_menu: Option<(String, Point<Pixels>)>,
    resizing: Option<(Pixels, i64)>,
    follows: HashMap<Option<String>, Task<()>>,
    pane_focus: Option<(gpui::FocusHandle, Subscription)>,
}

impl Terminals {
    pub fn new(docks: Vec<ProjectTerminalDock>, last_side: Option<DockSide>) -> Self {
        Self {
            docks,
            last_side,
            panes: HashMap::new(),
            project: None,
            side_menu: None,
            tab_menu: None,
            resizing: None,
            follows: HashMap::new(),
            pane_focus: None,
        }
    }

    pub fn docks(&self) -> &[ProjectTerminalDock] {
        &self.docks
    }

    pub fn last_side(&self) -> Option<DockSide> {
        self.last_side
    }

    pub fn open_files(&self) -> Vec<FilePaneTab> {
        self.docks
            .iter()
            .flat_map(|dock| dock.pane.files.iter().cloned())
            .collect()
    }

    pub fn pane(&self, file_id: &str) -> Option<&Entity<TerminalPane>> {
        self.panes.get(file_id).map(|(pane, _)| pane)
    }

    pub fn dock(&self) -> Option<&ProjectTerminalDock> {
        find_dock(&self.docks, &self.project.as_ref()?.path)
    }

    pub fn shown(&self) -> Option<(DockSide, i64)> {
        self.dock()
            .filter(|dock| dock.open && !dock.pane.files.is_empty())
            .map(|dock| (dock.side, dock.size))
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TerminalsEvent::Changed);
        cx.notify();
    }

    fn update_dock(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&ProjectTerminalDock) -> Option<ProjectTerminalDock>,
    ) {
        let Some(path) = self.project.as_ref().map(|project| project.path.clone()) else {
            return;
        };
        self.update_project_dock(&path, cx, change);
    }

    fn update_project_dock(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&ProjectTerminalDock) -> Option<ProjectTerminalDock>,
    ) {
        let Some(index) = self
            .docks
            .iter()
            .position(|dock| same_project_path(&dock.project_path, path))
        else {
            return;
        };
        match change(&self.docks[index]) {
            Some(next) if next == self.docks[index] => return,
            Some(next) => self.docks[index] = next,
            None => {
                self.docks.remove(index);
            }
        }
        self.changed(cx);
    }

    pub fn set_project(&mut self, project: Option<Project>, cx: &mut Context<Self>) {
        if let Some(project) = &project {
            self.follow(project, cx);
        }
        let moved = self.project.as_ref().map(|project| &project.path)
            != project.as_ref().map(|project| &project.path);
        self.project = project;
        if moved {
            self.side_menu = None;
            self.tab_menu = None;
        }
        cx.notify();
    }

    fn follow(&mut self, project: &Project, cx: &mut Context<Self>) {
        if self.follows.contains_key(&project.env) {
            return;
        }
        let env = project.env.clone();
        let Ok(mut subscription) = project
            .machine
            .subscribe::<TerminalsTopic>(TerminalsParams::default(), cx)
        else {
            return;
        };
        let follow = cx.spawn(async move |terminals, cx| {
            while let Some(step) = subscription.next().await {
                let list = match step {
                    Ok(Step::Snapshot { data, .. }) | Ok(Step::Event { data, .. }) => data,
                    _ => continue,
                };
                if terminals
                    .update(cx, |terminals, cx| {
                        terminals.restore(&list, env.as_deref(), cx)
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        self.follows.insert(project.env.clone(), follow);
    }

    pub fn restore(&mut self, list: &TerminalList, env: Option<&str>, cx: &mut Context<Self>) {
        let restored = restore_terminals(&self.docks, &list.terminals, env, |file| {
            match self.panes.get(&file.id) {
                Some((pane, _)) => {
                    let pane = pane.read(cx);
                    Live {
                        env: pane.env(),
                        binding: pane.binding().cloned(),
                        pending: pane.spawning(),
                        unlisted: pane.unlisted(),
                    }
                }
                None => Live {
                    env: file
                        .backend_terminal
                        .as_ref()
                        .and_then(|binding| binding.env.clone()),
                    ..Live::default()
                },
            }
        });
        for (file_id, binding) in restored.bind {
            if let Some((pane, _)) = self.panes.get(&file_id) {
                pane.update(cx, |pane, cx| pane.bind(binding, cx));
            }
        }
        for file_id in restored.listed {
            if let Some((pane, _)) = self.panes.get(&file_id) {
                pane.update(cx, |pane, _| pane.mark_listed());
            }
        }
        for file_id in restored.forget {
            if let Some((pane, _)) = self.panes.remove(&file_id) {
                pane.update(cx, |pane, _| pane.forget());
            }
        }
        if restored.docks != self.docks {
            self.docks = restored.docks;
            self.changed(cx);
        }
    }

    pub fn open_terminal(&mut self, cwd: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone().filter(|project| project.connected) else {
            return;
        };
        let workdir = if cwd.is_empty() { &project.path } else { cwd };
        let existing = find_dock(&self.docks, &project.path).cloned();
        let title = existing
            .as_ref()
            .map(|dock| next_terminal_title_from_files(&dock.pane.files, workdir));
        let file = new_terminal_file(new_id(), workdir, title.as_deref(), Some(&project.path));
        let id = file.id.clone();
        match existing {
            Some(dock) => {
                let next = add_terminal(&dock, file);
                self.update_dock(cx, |_| Some(next));
            }
            None => {
                let side = self.last_side.unwrap_or(DockSide::Bottom);
                self.docks.push(create_dock(&project.path, file, side));
                self.changed(cx);
            }
        }
        self.focus(&id, window, cx);
    }

    fn focus(&mut self, file_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self
            .dock()
            .and_then(|dock| dock.pane.files.iter().find(|file| file.id == file_id))
            .cloned()
        else {
            return;
        };
        let pane = self.pane_for(&file, cx);
        let handle = pane.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.emit(TerminalsEvent::Focused);
    }

    pub fn toggle(&mut self, cwd: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dock) = self.dock().cloned() else {
            self.open_terminal(cwd, window, cx);
            return;
        };
        let open = !dock.open;
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            next.open = open;
            Some(next)
        });
        if open {
            let active = dock.pane.active_file_id.clone();
            self.focus(&active, window, cx);
        }
    }

    pub fn hide(&mut self, cx: &mut Context<Self>) {
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            next.open = false;
            Some(next)
        });
    }

    pub fn set_side(&mut self, side: DockSide, window: &Window, cx: &mut Context<Self>) {
        self.last_side = Some(side);
        let viewport = viewport(window);
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            if next.side != side {
                next.side = side;
                next.size = clamp_dock_size(side, next.size as f64, viewport);
            }
            Some(next)
        });
        cx.emit(TerminalsEvent::Changed);
    }

    pub fn cancel_resize(&mut self, cx: &mut Context<Self>) {
        let Some((_, size)) = self.resizing.take() else {
            return;
        };
        if let Some(index) = self.active_index() {
            self.docks[index].size = size;
        }
        cx.notify();
    }

    pub fn set_size(&mut self, size: f64, window: &Window, cx: &mut Context<Self>) {
        let viewport = viewport(window);
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            next.size = clamp_dock_size(dock.side, size, viewport);
            Some(next)
        });
    }

    pub fn select(&mut self, file_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            if dock.pane.files.iter().any(|file| file.id == file_id) {
                next.pane.active_file_id = file_id.to_owned();
            }
            Some(next)
        });
        self.focus(file_id, window, cx);
    }

    pub fn reorder(&mut self, keys: &[SharedString], cx: &mut Context<Self>) {
        self.update_dock(cx, |dock| {
            let mut next = dock.clone();
            let mut files = std::mem::take(&mut next.pane.files);
            for key in keys {
                if let Some(index) = files.iter().position(|file| file.id == key.as_ref()) {
                    next.pane.files.push(files.remove(index));
                }
            }
            next.pane.files.append(&mut files);
            Some(next)
        });
    }

    fn running(&self, files: &[FilePaneTab], cx: &App) -> Vec<(String, String)> {
        files
            .iter()
            .filter_map(|file| {
                let process = self.pane(&file.id)?.read(cx).foreground()?.to_owned();
                Some((terminal_tab_label(file).to_owned(), process))
            })
            .collect()
    }

    pub fn close(&mut self, file_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self
            .dock()
            .and_then(|dock| dock.pane.files.iter().find(|file| file.id == file_id))
            .cloned()
        else {
            return;
        };
        self.confirm_close(vec![file], None, window, cx);
    }

    pub fn close_others(&mut self, file_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dock) = self.dock() else {
            return;
        };
        if !dock.pane.files.iter().any(|file| file.id == file_id) {
            return;
        }
        let closing = dock
            .pane
            .files
            .iter()
            .filter(|file| file.id != file_id)
            .cloned()
            .collect::<Vec<_>>();
        if closing.is_empty() {
            return;
        }
        self.confirm_close(closing, Some(file_id.to_owned()), window, cx);
    }

    fn confirm_close(
        &mut self,
        files: Vec<FilePaneTab>,
        keep: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self
            .project
            .clone()
            .expect("closing a dock requires its project");
        let running = self.running(&files, cx);
        let question = match running.as_slice() {
            [] => None,
            [(label, process)] => Some(running_message(process, label)),
            many => Some(running_list_message(many)),
        };
        let answer = question.map(|question| {
            window.prompt(
                PromptLevel::Warning,
                &question,
                None,
                &["Close", "Cancel"],
                cx,
            )
        });
        cx.spawn_in(window, async move |terminals, cx| {
            if let Some(answer) = answer
                && !matches!(answer.await, Ok(0))
            {
                return;
            }
            let Ok(kills) = terminals.update(cx, |terminals, cx| {
                terminals.kill(&files, &project.machine, cx)
            }) else {
                return;
            };
            let mut failure = None;
            for kill in kills {
                if let Err(problem) = kill.await {
                    failure = Some(problem);
                }
            }
            let _ = terminals.update(cx, |terminals, cx| {
                if let Some(problem) = failure {
                    cx.emit(TerminalsEvent::Problem(problem));
                    return;
                }
                for file in &files {
                    terminals.panes.remove(&file.id);
                }
                let closing = files.iter().map(|file| file.id.clone()).collect::<Vec<_>>();
                terminals.update_project_dock(&project.path, cx, |dock| {
                    let mut next = Some(dock.clone());
                    for id in &closing {
                        next = next.and_then(|dock| close_terminal(&dock, id));
                    }
                    if let (Some(next), Some(keep)) = (next.as_mut(), keep.as_ref()) {
                        next.pane.active_file_id = keep.clone();
                    }
                    next
                });
            });
        })
        .detach();
    }

    fn kill(
        &mut self,
        files: &[FilePaneTab],
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> Vec<Task<Result<(), String>>> {
        files
            .iter()
            .filter(|file| file.terminal)
            .map(|file| match self.panes.get(&file.id) {
                Some((pane, _)) => pane.update(cx, |pane, cx| pane.kill(cx)),
                None => match &file.backend_terminal {
                    Some(binding) => {
                        let task = machine.request::<TerminalsKill>(
                            TerminalRef {
                                app: None,
                                terminal_id: binding.terminal_id.clone(),
                            },
                            cx,
                        );
                        cx.background_spawn(async move {
                            task.await.map(|_| ()).map_err(|error| error.to_string())
                        })
                    }
                    None => Task::ready(Ok(())),
                },
            })
            .collect()
    }

    fn pane_for(&mut self, file: &FilePaneTab, cx: &mut Context<Self>) -> Entity<TerminalPane> {
        if let Some((pane, _)) = self.panes.get(&file.id) {
            return pane.clone();
        }
        let machine = self
            .project
            .as_ref()
            .map(|project| project.machine.clone())
            .expect("a dock shows only for the active project");
        let pane = cx.new(|cx| TerminalPane::new(file, machine, cx));
        let file_id = file.id.clone();
        let events = cx.subscribe(&pane, move |terminals, _, event, cx| match event {
            PaneEvent::Meta(patch) => terminals.meta(&file_id, patch, cx),
        });
        self.panes.insert(file.id.clone(), (pane.clone(), events));
        pane
    }

    fn meta(
        &mut self,
        file_id: &str,
        patch: &minicode_app_client::rules::terminal_tabs::TerminalMetaPatch,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for file in self
            .docks
            .iter_mut()
            .flat_map(|dock| dock.pane.files.iter_mut())
            .filter(|file| file.id == file_id)
        {
            if let Some(next) = apply_terminal_meta(file, patch) {
                *file = next;
                changed = true;
            }
        }
        if changed {
            self.changed(cx);
        }
    }

    fn render_header(
        &mut self,
        dock: &ProjectTerminalDock,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let specs = dock
            .pane
            .files
            .iter()
            .map(|file| {
                let active = file.id == dock.pane.active_file_id;
                let label = terminal_tab_label(file).to_owned();
                TabSpec::new(file.id.clone(), label.clone())
                    .tooltip(format!("{label} — {}", file.cwd))
                    .icon(
                        Icon::new(
                            HugeIcon::Terminal,
                            px(ICON),
                            if active {
                                theme.text
                            } else {
                                theme.text_tertiary
                            },
                        )
                        .stroke(1.75),
                    )
                    .closable(true)
            })
            .collect();
        let entity = cx.entity().downgrade();
        let select = {
            let entity = entity.clone();
            move |key: &SharedString, window: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| terminals.select(key, window, cx));
            }
        };
        let close = {
            let entity = entity.clone();
            move |key: &SharedString, window: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| terminals.close(key, window, cx));
            }
        };
        let reorder = {
            let entity = entity.clone();
            move |keys: Vec<SharedString>, _: &SharedString, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| terminals.reorder(&keys, cx));
            }
        };
        let context = {
            let entity = entity.clone();
            move |key: &SharedString, at: Point<Pixels>, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| {
                    terminals.tab_menu = Some((key.to_string(), at));
                    cx.notify();
                });
            }
        };
        let connected = self
            .project
            .as_ref()
            .is_some_and(|project| project.connected);
        let side_icon = match dock.side {
            DockSide::Top => HugeIcon::PanelTop,
            DockSide::Left => HugeIcon::PanelLeft,
            DockSide::Right => HugeIcon::PanelRight,
            DockSide::Bottom => HugeIcon::PanelBottom,
        };
        let hide_icon = match dock.side {
            DockSide::Top => HugeIcon::ChevronUp,
            DockSide::Left => HugeIcon::ChevronLeft,
            DockSide::Right => HugeIcon::ChevronRight,
            DockSide::Bottom => HugeIcon::ChevronDown,
        };
        let cwd = self
            .project
            .as_ref()
            .map(|project| project.path.clone())
            .unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .items_center()
            .min_w_0()
            .h(px(HEADER_HEIGHT))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(
                div().flex_1().min_w_0().child(
                    TabStrip::new(
                        "terminal-tabs",
                        "Terminals",
                        specs,
                        Some(SharedString::from(dock.pane.active_file_id.clone())),
                        TabLook::minicode_surface(theme),
                    )
                    .on_select(select)
                    .on_close(close)
                    .on_reorder(reorder)
                    .on_context_menu(context),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .pr(px(6.))
                    .child(
                        IconButton::new(
                            "terminal-new",
                            HugeIcon::Plus,
                            px(ICON),
                            with_shortcut(NEW_TERMINAL, "Terminal: New", cx),
                        )
                        .disabled(!connected)
                        .on_click(cx.listener(
                            move |terminals, _: &ClickEvent, window, cx| {
                                terminals.open_terminal(&cwd, window, cx)
                            },
                        )),
                    )
                    .child(
                        IconButton::new("terminal-side", side_icon, px(ICON), MOVE_TERMINAL)
                            .on_click(cx.listener(|terminals, event: &ClickEvent, _, cx| {
                                terminals.side_menu = Some(event.position());
                                cx.notify();
                            })),
                    )
                    .child(
                        IconButton::new(
                            "terminal-hide",
                            hide_icon,
                            px(ICON),
                            with_shortcut(HIDE_TERMINAL, "Terminal: Toggle Dock", cx),
                        )
                        .on_click(
                            cx.listener(|terminals, _: &ClickEvent, _, cx| terminals.hide(cx)),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_side_menu(&self, side: DockSide, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let at = self.side_menu?;
        let entity = cx.entity().downgrade();
        let close = {
            let entity = entity.clone();
            move |_: Dismiss, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| {
                    terminals.side_menu = None;
                    cx.notify();
                });
            }
        };
        let entries = SIDES.iter().map(|(choice, label, glyph)| {
            let entity = entity.clone();
            let choice = *choice;
            MenuEntry::from(
                MenuItem::new(*label, move |window, cx| {
                    let _ = entity.update(cx, |terminals, cx| {
                        terminals.side_menu = None;
                        terminals.set_side(choice, window, cx);
                    });
                })
                .icon(*glyph)
                .selected(choice == side),
            )
        });
        Some(
            ActionMenu::new(
                "terminal-side-menu",
                Anchor::Point(at),
                "Move terminal",
                close,
            )
            .explorer()
            .width(MENU_WIDTH)
            .align(Align::Start)
            .entries(entries.collect::<Vec<_>>()),
        )
    }

    fn render_tab_menu(
        &self,
        dock: &ProjectTerminalDock,
        cx: &mut Context<Self>,
    ) -> Option<ActionMenu> {
        let (target, at) = self.tab_menu.clone()?;
        let entity = cx.entity().downgrade();
        let close = {
            let entity = entity.clone();
            move |_: Dismiss, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |terminals, cx| {
                    terminals.tab_menu = None;
                    cx.notify();
                });
            }
        };
        let item = |label: &'static str, others: bool, glyph: HugeIcon| {
            let entity = entity.clone();
            let target = target.clone();
            MenuItem::new(label, move |window, cx| {
                let _ = entity.update(cx, |terminals, cx| {
                    terminals.tab_menu = None;
                    if others {
                        terminals.close_others(&target, window, cx);
                    } else {
                        terminals.close(&target, window, cx);
                    }
                });
            })
            .icon(glyph)
        };
        Some(
            ActionMenu::new(
                "terminal-tab-menu",
                Anchor::Point(at),
                "Terminal actions",
                close,
            )
            .explorer()
            .width(MENU_WIDTH)
            .align(Align::Start)
            .entry(item("Close", false, HugeIcon::X))
            .entry(
                item("Close Others", true, HugeIcon::CircleX).disabled(dock.pane.files.len() < 2),
            ),
        )
    }

    fn render_sash(&self, side: DockSide, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let vertical = side.is_vertical();
        let active = self.resizing.is_some();
        let sash = div()
            .id("terminal-sash")
            .debug_selector(|| "terminal-sash".into())
            .absolute()
            .when(active, |sash| sash.bg(theme.fill_strong))
            .when(!active, |sash| {
                sash.hover(|sash| sash.bg(theme.fill_control))
            });
        let sash = match side {
            DockSide::Top => sash.left_0().right_0().bottom(px(-1.)).h(px(SASH)),
            DockSide::Bottom => sash.left_0().right_0().top(px(-1.)).h(px(SASH)),
            DockSide::Left => sash.top_0().bottom_0().right(px(-1.)).w(px(SASH)),
            DockSide::Right => sash.top_0().bottom_0().left(px(-1.)).w(px(SASH)),
        };
        sash.cursor(if vertical {
            CursorStyle::ResizeUpDown
        } else {
            CursorStyle::ResizeLeftRight
        })
        .on_drag(DockSash, |sash, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| *sash)
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |terminals, event: &gpui::MouseDownEvent, _, cx| {
                let start = if vertical {
                    event.position.y
                } else {
                    event.position.x
                };
                let size = terminals.dock().map_or(0, |dock| dock.size);
                terminals.resizing = Some((start, size));
                cx.notify();
            }),
        )
        .on_click(cx.listener(|terminals, event: &ClickEvent, window, cx| {
            if event.click_count() == 2 {
                let side = terminals.dock().map(|dock| dock.side);
                if let Some(side) = side {
                    terminals.set_size(side.default_size() as f64, window, cx);
                }
            }
        }))
        .into_any_element()
    }

    fn drag_to(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let (Some((start, size)), Some(side)) = (self.resizing, self.dock().map(|dock| dock.side))
        else {
            return;
        };
        let point = if side.is_vertical() {
            position.y
        } else {
            position.x
        };
        let delta = f32::from(point - start);
        let signed = match side {
            DockSide::Bottom | DockSide::Right => -delta,
            DockSide::Top | DockSide::Left => delta,
        };
        let next = clamp_dock_size(side, size as f64 + f64::from(signed), viewport(window));
        if self.dock().is_some_and(|dock| dock.size != next)
            && let Some(index) = self.active_index()
        {
            self.docks[index].size = next;
            cx.notify();
        }
    }

    fn active_index(&self) -> Option<usize> {
        let path = &self.project.as_ref()?.path;
        self.docks
            .iter()
            .position(|dock| same_project_path(&dock.project_path, path))
    }
}

fn viewport(window: &Window) -> (f64, f64) {
    let size = window.viewport_size();
    (
        f64::from(f32::from(size.width)),
        f64::from(f32::from(size.height)),
    )
}

impl Render for Terminals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dock) = self
            .dock()
            .filter(|dock| dock.open && !dock.pane.files.is_empty())
            .cloned()
        else {
            return div().into_any_element();
        };
        let (focus, _) = self.pane_focus.get_or_insert_with(|| {
            let focus = cx.focus_handle();
            let subscription = cx.on_focus_in(&focus, window, |_, _, cx| {
                cx.emit(TerminalsEvent::Focused);
            });
            (focus, subscription)
        });
        let focus = focus.clone();
        let theme = *theme(cx);
        let header = self.render_header(&dock, &theme, cx);
        let sash = self.render_sash(dock.side, &theme, cx);
        let side_menu = self.render_side_menu(dock.side, cx);
        let tab_menu = self.render_tab_menu(&dock, cx);
        let active = dock
            .pane
            .files
            .iter()
            .find(|file| file.id == dock.pane.active_file_id)
            .cloned();
        let body = active.map(|file| self.pane_for(&file, cx));
        let resizing = self.resizing.is_some();
        div()
            .id("terminal-dock")
            .track_focus(&focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(TerminalsEvent::Focused);
                }),
            )
            .debug_selector(|| "terminal-dock".into())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .border_color(theme.stroke_separator)
            .map(|section| match dock.side {
                DockSide::Top => section.border_b_1(),
                DockSide::Bottom => section.border_t_1(),
                DockSide::Left => section.border_r_1(),
                DockSide::Right => section.border_l_1(),
            })
            .on_drag_move::<DockSash>(cx.listener(
                |terminals, event: &DragMoveEvent<DockSash>, window, cx| {
                    terminals.drag_to(event.event.position, window, cx)
                },
            ))
            .when(resizing, |section| {
                section.child(
                    canvas(|_, _, _| {}, {
                        let entity = cx.entity().downgrade();
                        move |_, _, window, _| {
                            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                                let _ = entity.update(cx, |terminals, cx| {
                                    if terminals.resizing.take().is_some() {
                                        terminals.changed(cx);
                                    }
                                });
                            });
                        }
                    })
                    .absolute()
                    .size_0(),
                )
            })
            .child(sash)
            .child(header)
            .child(div().relative().flex_1().min_h_0().min_w_0().children(body))
            .children(side_menu)
            .children(tab_menu)
            .into_any_element()
    }
}
