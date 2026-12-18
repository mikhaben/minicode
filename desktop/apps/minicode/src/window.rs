pub mod state;

use std::rc::Rc;

use gpui::{AnyWindowHandle, App, Entity, Global, PromptLevel, WeakEntity, Window};
use minicode_launch::{Quit, Reopen};

use crate::offline::Shell;
use crate::workspace::Workspace;

type Opener = Rc<dyn Fn(String, &mut App) -> gpui::Result<()>>;
type Fresh = Rc<dyn Fn(&mut App) -> Entity<Workspace>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlebarGesture {
    Move,
    DoubleClick,
}

pub type TitlebarGestureSink = Rc<dyn Fn(TitlebarGesture, &mut Window)>;

pub struct TitlebarGestures(pub TitlebarGestureSink);

impl Global for TitlebarGestures {}

pub fn titlebar_mouse_down(event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App) {
    let native = cfg!(target_os = "macos")
        || (cfg!(target_os = "linux")
            && matches!(
                window.window_decorations(),
                gpui::Decorations::Client { .. }
            ));
    let gesture = match event.click_count {
        1 => TitlebarGesture::Move,
        2 => TitlebarGesture::DoubleClick,
        _ => return,
    };
    if !native {
        return;
    }
    cx.stop_propagation();
    if let Some(gestures) = cx.try_global::<TitlebarGestures>() {
        let gestures = gestures.0.clone();
        gestures(gesture, window);
        return;
    }
    match gesture {
        TitlebarGesture::Move => window.start_window_move(),
        TitlebarGesture::DoubleClick => window.titlebar_double_click(),
    }
}

pub trait TitlebarDrag: gpui::InteractiveElement + Sized {
    fn titlebar_drag(self) -> Self {
        self.on_mouse_down(gpui::MouseButton::Left, titlebar_mouse_down)
    }

    fn outside_titlebar_drag(self) -> Self {
        self.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}

impl<E: gpui::InteractiveElement> TitlebarDrag for E {}

pub const RELOAD_QUESTION: &str = "Reload Minicode and discard unsaved changes?";
pub const RELOAD: &str = "Reload";

#[derive(Clone)]
struct Tracked {
    label: String,
    window: AnyWindowHandle,
    workspace: WeakEntity<Workspace>,
}

#[derive(Default)]
struct Windows {
    open: Option<Opener>,
    fresh: Option<Fresh>,
    tracked: Vec<Tracked>,
    last_active: Option<AnyWindowHandle>,
    opened: u32,
}

impl Global for Windows {}

pub fn install(
    open: impl Fn(String, &mut App) -> gpui::Result<()> + 'static,
    fresh: impl Fn(&mut App) -> Entity<Workspace> + 'static,
    cx: &mut App,
) {
    let windows = cx.default_global::<Windows>();
    windows.open = Some(Rc::new(open));
    windows.fresh = Some(Rc::new(fresh));
    cx.on_action(|_: &Quit, cx| {
        cx.stop_propagation();
        cx.defer(|cx| {
            if persist_every_window(cx) {
                cx.quit();
            }
        });
    });
    cx.on_action(|_: &Reopen, cx| reopen(cx));
}

pub fn watch(workspace: &Entity<Workspace>, label: &str, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let windows = cx.default_global::<Windows>();
    windows.tracked.retain(|tracked| tracked.window != handle);
    windows.tracked.push(Tracked {
        label: label.to_owned(),
        window: handle,
        workspace: workspace.downgrade(),
    });
    workspace.update(cx, |workspace, cx| workspace.attach_window(window, cx));
    crate::notifications::host::attach(workspace, window, cx);
    window.on_window_should_close(cx, move |window, cx| {
        if let Some(tracked) = tracked(window.window_handle(), cx)
            && let Some(workspace) = tracked.workspace.upgrade()
        {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.persist_window(&tracked.label, window, cx)
                })
                .ok();
        }
        true
    });
}

fn tracked(window: AnyWindowHandle, cx: &App) -> Option<Tracked> {
    cx.try_global::<Windows>()?
        .tracked
        .iter()
        .find(|tracked| tracked.window == window)
        .cloned()
}

pub fn workspace_in(window: AnyWindowHandle, cx: &App) -> Option<Entity<Workspace>> {
    tracked(window, cx)?.workspace.upgrade()
}

pub fn activated(window: AnyWindowHandle, cx: &mut App) {
    if cx.has_global::<Windows>() {
        cx.global_mut::<Windows>().last_active = Some(window);
    }
}

pub fn current(cx: &App) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    let windows = cx.try_global::<Windows>()?;
    let live = |handle: Option<AnyWindowHandle>| {
        let tracked = windows
            .tracked
            .iter()
            .find(|tracked| Some(tracked.window) == handle)?;
        Some((tracked.window, tracked.workspace.upgrade()?))
    };
    live(cx.active_window())
        .or_else(|| live(windows.last_active))
        .or_else(|| {
            windows
                .tracked
                .iter()
                .find_map(|tracked| Some((tracked.window, tracked.workspace.upgrade()?)))
        })
}

pub fn window_of(workspace: &Entity<Workspace>, cx: &mut App) -> Option<AnyWindowHandle> {
    let tracked = cx.try_global::<Windows>().and_then(|windows| {
        windows
            .tracked
            .iter()
            .find(|tracked| tracked.workspace.entity_id() == workspace.entity_id())
            .map(|tracked| tracked.window)
    });
    tracked.or_else(|| {
        cx.windows().into_iter().find(|window| {
            window
                .downcast::<Workspace>()
                .and_then(|root| root.entity(cx).ok())
                .is_some_and(|root| root == *workspace)
        })
    })
}

pub fn in_current(
    fallback: Option<&WeakEntity<Workspace>>,
    cx: &mut App,
    run: impl FnOnce(&mut Workspace, &mut Window, &mut gpui::Context<Workspace>),
) {
    let target = current(cx)
        .or_else(|| {
            let workspace = fallback?.upgrade()?;
            Some((window_of(&workspace, cx)?, workspace))
        })
        .or_else(|| {
            open_new_window(cx);
            current(cx)
        });
    if let Some((handle, workspace)) = target {
        let _closed = handle.update(cx, |_, window, cx| {
            window.activate_window();
            workspace.update(cx, |workspace, cx| run(workspace, window, cx));
        });
    }
}

pub fn workspaces(cx: &App) -> Vec<Entity<Workspace>> {
    cx.try_global::<Windows>()
        .map(|windows| {
            windows
                .tracked
                .iter()
                .filter_map(|tracked| tracked.workspace.upgrade())
                .collect()
        })
        .unwrap_or_default()
}

fn report(workspace: &Entity<Workspace>, problem: String, cx: &mut App) {
    workspace.update(cx, |workspace, cx| {
        workspace.report(problem);
        cx.notify();
    });
}

pub fn open_new_window(cx: &mut App) {
    if !cx.has_global::<Windows>() {
        return;
    }
    let windows = cx.global_mut::<Windows>();
    let Some(open) = windows.open.clone() else {
        return;
    };
    windows.opened += 1;
    let label = format!("window-{}", windows.opened);
    if let Err(error) = open(label, cx) {
        let problem = format!("Cannot open a new window: {error:#}");
        match workspaces(cx).first() {
            Some(workspace) => report(workspace, problem, cx),
            None => eprintln!("{problem}"),
        }
    }
}

fn reopen(cx: &mut App) {
    let shells = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Shell>())
        .collect::<Vec<_>>();
    match shells.first() {
        Some(shell) => {
            shell
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
        None => open_new_window(cx),
    }
}

pub fn persist_every_window(cx: &mut App) -> bool {
    let all = cx
        .try_global::<Windows>()
        .map(|windows| windows.tracked.clone())
        .unwrap_or_default();
    for tracked in all {
        let Some(workspace) = tracked.workspace.upgrade() else {
            continue;
        };
        let saved = tracked.window.update(cx, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.persist_window(&tracked.label, window, cx)
            })
        });
        if let Ok(Err(problem)) = saved {
            report(&workspace, format!("Quit stopped: {problem}"), cx);
            return false;
        }
    }
    true
}

pub fn ask_to_reload(dirty: bool, window: &mut Window, cx: &mut App) {
    if !dirty {
        reload(window, cx);
        return;
    }
    let answer = window.prompt(
        PromptLevel::Warning,
        RELOAD_QUESTION,
        None,
        &[RELOAD, crate::confirm::CANCEL],
        cx,
    );
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        if answer.await == Ok(0) {
            handle.update(cx, |_, window, cx| reload(window, cx)).ok();
        }
    })
    .detach();
}

pub fn reload(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let Some(tracked) = tracked(handle, cx) else {
        return;
    };
    let Some(old) = tracked.workspace.upgrade() else {
        return;
    };
    let saved = old.update(cx, |workspace, cx| {
        workspace.persist_window(&tracked.label, window, cx)
    });
    if let Err(problem) = saved {
        report(&old, format!("Reload stopped: {problem}"), cx);
        return;
    }
    let Some(fresh) = cx
        .try_global::<Windows>()
        .and_then(|windows| windows.fresh.clone())
    else {
        return;
    };
    let Some(Some(shell)) = window.root::<Shell>() else {
        return;
    };
    let workspace = fresh(cx);
    shell.update(cx, |shell, cx| {
        shell.workspace = workspace.clone();
        cx.notify();
    });
    watch(&workspace, &tracked.label, window, cx);
}
