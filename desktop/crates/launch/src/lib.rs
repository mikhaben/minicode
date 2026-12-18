#[cfg(any(test, feature = "testing"))]
pub mod accessibility;
mod args;
#[cfg(all(target_os = "macos", feature = "testing"))]
pub mod headless;
pub mod marks;
mod panic_log;
pub mod parity;
mod replay;
mod settle;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

pub use args::{
    AppIdentity, DEBUG_REFUSAL, Environment, Launch, MockEndpoint, REAL_DATA_ENV, Screenshot,
    launch_or_exit, parse,
};
use gpui::{
    App, AppContext, AssetSource, Context, Entity, Global, KeyBinding, Menu, MenuItem, Pixels,
    Render, Size, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div, prelude::*,
    px, size,
};

use minicode_platform::screenshot::{self, ScreenshotStage};
pub use parity::{Action, ParityState, parity_state};
pub use replay::{ReplayFailure, replay_then};

pub fn capture_replay_failure(
    window: &mut Window,
    cx: &mut App,
    out: &std::path::Path,
    failure: ReplayFailure,
) -> ! {
    minicode_ui::locator::start_locating(cx);
    window.refresh();
    window.draw(cx).clear(cx);
    let directory = out.parent().unwrap_or_else(|| std::path::Path::new("."));
    let frame = minicode_ui::locator::fresh_frame(window, cx);
    let snapshot: Vec<_> = frame.iter().map(|located| serde_json::json!({
        "id": located.id.as_deref(), "label": located.label.as_ref(),
        "target": format!("{:?}", located.target), "bounds": format!("{:?}", located.bounds),
    })).collect();
    let written = std::fs::write(
        directory.join("failure-locators.json"),
        serde_json::to_vec_pretty(&snapshot).expect("locator JSON"),
    );
    let image = minicode_ui::screenshot::save_png(window, &directory.join("failure.png"));
    eprintln!("replay: {failure:?}; final snapshot: {written:?}; final image: {image:?}");
    std::process::exit(1);
}
use settle::{Next, Settling};

actions!(native, [Quit, Reopen]);

pub const WINDOW_WIDTH: f32 = 1440.;
pub const WINDOW_HEIGHT: f32 = 900.;
pub const SCREENSHOT_SIZE: Size<Pixels> = Size {
    width: px(WINDOW_WIDTH),
    height: px(WINDOW_HEIGHT),
};
pub const SCREENSHOT_SCALE: f32 = 2.;
const SCREENSHOT_SETTLE_FRAMES: u32 = 30;
const SCREENSHOT_DEADLINE: Duration = Duration::from_secs(10);
pub const SCREENSHOT_COMPOSITE_DELAY: Duration = screenshot::COMPOSITE_DELAY;

pub const SCREENSHOT_BACKDROP: &[u8] = include_bytes!("../../../parity/harness/backdrop.png");

struct Staged {
    stage: ScreenshotStage,
    drawn: Rc<Cell<u64>>,
}

impl Global for Staged {}

struct Counted<V> {
    root: Entity<V>,
    drawn: Rc<Cell<u64>>,
}

impl<V: Render> Render for Counted<V> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        minicode_ui::locator::begin_frame(cx);
        self.root.clone()
    }
}

type Capture = Box<dyn FnOnce(&mut Window, &mut App)>;

struct Waiting {
    settling: Settling,
    frames: Arc<AtomicU32>,
    capture: Capture,
}

pub fn capture_when_sized(
    window: &mut Window,
    capture: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let captured = Arc::new(AtomicBool::new(false));
    let frames = Arc::new(AtomicU32::new(0));
    let done = captured.clone();
    let counted = frames.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SCREENSHOT_DEADLINE);
        if !captured.load(Ordering::SeqCst) {
            eprintln!(
                "screenshot: {}",
                deadline_message(counted.load(Ordering::SeqCst))
            );
            std::process::exit(1);
        }
    });
    wait_for_settled_frame(
        window,
        Waiting {
            settling: Settling::default(),
            frames,
            capture: Box::new(move |window, cx| {
                done.store(true, Ordering::SeqCst);
                capture(window, cx);
            }),
        },
    );
}

fn deadline_message(frames: u32) -> String {
    let limit = SCREENSHOT_DEADLINE.as_secs();
    if frames == 0 {
        format!(
            "no capture within the {limit}s limit; the window drew no frames (covered by another window, on a sleeping display, or the app was not frontmost)"
        )
    } else {
        format!(
            "no capture within the {limit}s limit after waiting {frames} frames; the window kept redrawing, so something animates or notifies without end, and endless motion must hold its first frame while minicode_ui::screenshot::capturing is set"
        )
    }
}

fn drawn(cx: &App) -> u64 {
    match cx.try_global::<Staged>() {
        Some(staged) => staged.drawn.get(),
        None => {
            eprintln!(
                "screenshot: the window was not opened for a screenshot; capture_when_sized needs --screenshot"
            );
            std::process::exit(1);
        }
    }
}

fn exit_unless_placed(window: &Window, cx: &App) {
    let scale = window.scale_factor();
    if scale != SCREENSHOT_SCALE {
        eprintln!(
            "screenshot: the window's scale changed to {scale}x before the capture; --screenshot needs {SCREENSHOT_SCALE}x"
        );
        std::process::exit(1);
    }
    if let Some(staged) = cx.try_global::<Staged>()
        && let Err(error) = staged.stage.check_placed(window)
    {
        eprintln!("screenshot: {error}");
        std::process::exit(1);
    }
}

fn wait_for_settled_frame(window: &mut Window, mut waiting: Waiting) {
    window.on_next_frame(move |window, cx| {
        let size = window.viewport_size();
        let scale = window.scale_factor();
        let sized = size == SCREENSHOT_SIZE && scale == SCREENSHOT_SCALE;
        let next = waiting
            .settling
            .observe(sized, drawn(cx), SCREENSHOT_SETTLE_FRAMES);
        waiting
            .frames
            .store(waiting.settling.waited(), Ordering::SeqCst);
        match next {
            Next::Wait => wait_for_settled_frame(window, waiting),
            Next::Unsized { waited } => {
                eprintln!(
                    "screenshot: the window's content is {}x{} pt at {scale}x after {waited} frames; --screenshot needs exactly {WINDOW_WIDTH}x{WINDOW_HEIGHT} pt at {SCREENSHOT_SCALE}x",
                    size.width.as_f32(),
                    size.height.as_f32(),
                );
                std::process::exit(1);
            }
            Next::Capture { drawn: settled } => {
                exit_unless_placed(window, cx);
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor()
                            .timer(SCREENSHOT_COMPOSITE_DELAY)
                            .await;
                        cx.update(move |window, cx| {
                            if drawn(cx) == settled {
                                exit_unless_placed(window, cx);
                                (waiting.capture)(window, cx);
                            } else {
                                waiting.settling.redrawn_during_composite();
                                wait_for_settled_frame(window, waiting);
                            }
                        })
                        .ok();
                    })
                    .detach();
            }
        }
    });
}

struct EmptyView;

impl Render for EmptyView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

pub fn open_main_window(title: &'static str, cx: &mut App) -> gpui::Result<()> {
    open_root_window(title, cx, |_, cx| cx.new(|_| EmptyView))
}

pub fn open_root_window<V: Render + 'static>(
    title: &'static str,
    cx: &mut App,
    root: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V>,
) -> gpui::Result<()> {
    open_window(title, false, true, false, None, cx, root)
}

pub fn shown_bounds(restored: Option<WindowBounds>, cx: &App) -> WindowBounds {
    let default = size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT));
    match restored {
        Some(bounds)
            if cx
                .displays()
                .iter()
                .any(|display| display.bounds().intersects(&bounds.get_bounds())) =>
        {
            bounds
        }
        Some(bounds) => WindowBounds::centered(bounds.get_bounds().size, cx),
        None => WindowBounds::centered(default, cx),
    }
}

pub fn window_options(
    title: &'static str,
    resizable: bool,
    app_owns_titlebar_drag: bool,
    restored: Option<WindowBounds>,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        app_owns_titlebar_drag,
        window_bounds: Some(shown_bounds(restored, cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        is_resizable: resizable,
        ..Default::default()
    }
}

fn open_window<V: Render + 'static>(
    title: &'static str,
    screenshot: bool,
    last_window_quits: bool,
    app_owns_titlebar_drag: bool,
    restored: Option<WindowBounds>,
    cx: &mut App,
    root: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V>,
) -> gpui::Result<()> {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("secondary-q", Quit, None)]);
    cx.on_window_closed(move |cx, _| {
        if last_window_quits && cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    let restored = restored.filter(|_| !screenshot);
    let options = window_options(title, !screenshot, app_owns_titlebar_drag, restored, cx);
    if !screenshot {
        cx.open_window(options, root)?;
        quit_menu_unless_the_app_built_one(title, cx);
        cx.activate(true);
        return Ok(());
    }
    let drawn = Rc::new(Cell::new(0));
    let counter = drawn.clone();
    let window = cx.open_window(options, move |window, cx| {
        let root = root(window, cx);
        cx.new(|_| Counted {
            root,
            drawn: counter,
        })
    })?;
    let staged = window.update(cx, |_, window, _| {
        screenshot::stage(
            window,
            SCREENSHOT_SIZE,
            SCREENSHOT_SCALE,
            SCREENSHOT_BACKDROP,
        )
    })?;
    quit_menu_unless_the_app_built_one(title, cx);
    match staged {
        Ok(stage) => cx.set_global(Staged { stage, drawn }),
        Err(error) => {
            eprintln!("screenshot: {error}");
            std::process::exit(1);
        }
    }
    Ok(())
}

fn quit_menu_unless_the_app_built_one(title: &'static str, cx: &mut App) {
    if cx.get_menus().is_some_and(|menus| !menus.is_empty()) {
        return;
    }
    cx.set_menus([Menu {
        name: title.into(),
        items: vec![MenuItem::action(format!("Quit {title}"), Quit)],
        disabled: false,
    }]);
}

pub fn run(title: &'static str) {
    gpui_platform::application().run(move |cx| {
        if let Err(error) = open_main_window(title, cx) {
            eprintln!("cannot open the {title} window: {error:#}");
            cx.quit();
        }
    });
}

pub fn run_with<V: Render + 'static>(
    identity: AppIdentity,
    launch: Launch,
    restored: Option<WindowBounds>,
    assets: impl AssetSource,
    root: impl FnOnce(Launch, &mut Window, &mut Context<V>) -> V + 'static,
) {
    panic_log::install(&launch.data_root);
    let title = identity.title;
    let application = gpui_platform::application().with_assets(assets);
    application.on_reopen(|cx| cx.dispatch_action(&Reopen));
    application.run(move |cx| {
        marks::mark(marks::APP_READY);
        let screenshot = launch.screenshot.is_some();
        let probe = launch.launch_probe.clone();
        minicode_platform::reduce_motion::refresh_reduce_motion(cx);
        let opened = open_window(
            title,
            screenshot,
            identity.last_window_quits,
            identity.app_owns_titlebar_drag,
            restored,
            cx,
            |window, cx| {
                cx.new(|cx| {
                    cx.observe_window_activation(window, |_, _, cx| {
                        minicode_platform::reduce_motion::refresh_reduce_motion(cx);
                    })
                    .detach();
                    root(launch, window, cx)
                })
            },
        );
        if let Err(error) = opened {
            eprintln!("cannot open the {title} window: {error:#}");
            std::process::exit(1);
        }
        marks::mark(marks::WINDOW_OPENED);
        if let Some(path) = probe {
            quit_after_first_frame(path, cx);
        }
    });
}

fn quit_after_first_frame(path: PathBuf, cx: &mut App) {
    let Some(window) = cx.windows().first().copied() else {
        eprintln!("launch probe: no window opened");
        std::process::exit(1);
    };
    let scheduled = window.update(cx, move |_, window, _| {
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                marks::mark(marks::FIRST_FRAME_PRESENTED);
                marks::mark(marks::QUIT_REQUESTED);
                if let Err(error) = marks::write(&path) {
                    eprintln!("launch probe: cannot write {}: {error}", path.display());
                    std::process::exit(1);
                }
                window.dispatch_action(Box::new(Quit), cx);
            });
        });
    });
    if let Err(error) = scheduled {
        eprintln!("launch probe: cannot watch the first frame: {error:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod menu_tests {
    use gpui::{OwnedMenuItem, TestAppContext};

    use super::*;

    fn listed(cx: &App) -> Vec<(String, Vec<String>)> {
        cx.get_menus()
            .unwrap_or_default()
            .into_iter()
            .map(|menu| {
                let items = menu
                    .items
                    .iter()
                    .map(|item| match item {
                        OwnedMenuItem::Action { name, .. } => name.clone(),
                        _ => "—".into(),
                    })
                    .collect();
                (menu.name.to_string(), items)
            })
            .collect()
    }

    #[gpui::test]
    fn an_app_without_a_menu_gets_the_quit_menu(cx: &mut TestAppContext) {
        cx.update(|cx| open_root_window("Mini", cx, |_, cx| cx.new(|_| EmptyView)))
            .expect("window");
        assert_eq!(
            cx.update(|cx| listed(cx)),
            [("Mini".to_owned(), vec!["Quit Mini".to_owned()])]
        );
    }

    #[gpui::test]
    fn an_app_that_builds_its_menu_while_opening_keeps_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            open_root_window("Minicode", cx, |_, cx| {
                cx.set_menus([Menu {
                    name: "Minicode".into(),
                    items: vec![MenuItem::action("About Minicode", Reopen)],
                    disabled: false,
                }]);
                cx.new(|_| EmptyView)
            })
        })
        .expect("window");
        assert_eq!(
            cx.update(|cx| listed(cx)),
            [("Minicode".to_owned(), vec!["About Minicode".to_owned()])]
        );
    }
}
