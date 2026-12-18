use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, AppContext, Context, Entity, IntoElement, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Point, Render, Window,
    WindowAppearance, point, px,
};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_launch::Screenshot;
use minicode_launch::headless::Capture;
use minicode_launch::parity::parse_actions;
use minicode_ui::reorder::MAKE_ROOM;

use super::*;
use crate::app::{MainWindow, client_options, main_shell};
use crate::machine::Machine;
use crate::support;

struct Root(Entity<crate::offline::Shell>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

struct Strip {
    capture: Capture,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    out: PathBuf,
    _server: support::MockServer,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl Strip {
    fn frame(&mut self, elapsed: Duration) {
        let window = self.window;
        self.capture
            .app()
            .update_window(window, |_, window, cx| {
                minicode_ui::locator::begin_frame(cx);
                window.refresh();
            })
            .expect("the capture window is open");
        self.capture.app().run_until_parked();
        self.capture.app().advance_clock(elapsed);
        self.capture
            .app()
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("the capture window is open");
        self.capture.app().run_until_parked();
    }

    fn save(&mut self, name: &str, elapsed: Duration) {
        self.frame(elapsed);
        self.frame(Duration::ZERO);
        self.capture.save_png(&self.out.join(format!("{name}.png")));
    }

    fn input(&mut self, input: PlatformInput) {
        let window = self.window;
        self.capture
            .app()
            .update_window(window, |_, window, cx| {
                window.dispatch_event(input, cx);
            })
            .expect("the capture window is open");
        self.capture.app().run_until_parked();
    }

    fn row(&mut self, index: usize) -> gpui::Bounds<Pixels> {
        let workspace = self.workspace.clone();
        self.capture.app().update(|cx| {
            workspace
                .read(cx)
                .rail
                .state()
                .bounds_for_item(index)
                .expect("a drawn rail row")
        })
    }

    fn project_rows(&mut self) -> Vec<usize> {
        let workspace = self.workspace.clone();
        self.capture.app().update(|cx| {
            let workspace = workspace.read(cx);
            let rows = |section: &str| {
                workspace
                    .rail_items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        matches!(&item.key, RailKey::Session { section: own, .. } if own == section)
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>()
            };
            workspace
                .rail_items
                .iter()
                .filter_map(|item| match &item.key {
                    RailKey::Header(section) if workspace.is_project_section(section) => {
                        Some(rows(section))
                    }
                    _ => None,
                })
                .find(|rows| rows.len() >= 3)
                .expect("a project with at least three sessions")
        })
    }
}

fn mouse(
    button: Option<MouseButton>,
    position: Point<Pixels>,
    modifiers: Modifiers,
) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position,
        pressed_button: button,
        modifiers,
    })
}

fn open(out: &Path) -> Strip {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let data = tempfile::tempdir().expect("an isolated data root");
    let state = "minicode-rail-demo";
    let parity = minicode_launch::parity_state(state).expect("the rail capture state");
    crate::device::seed_parity_settings(data.path(), &parity.storage).expect("synthetic settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let staged = Rc::new(Cell::new(false));
    let done = staged.clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let handle = runtime.handle().clone();
    let data_root = data.path().to_owned();
    let shot = Screenshot {
        state: state.into(),
        out: out.join("stage.png"),
        actions: parse_actions(r#"[{"wait_id":"rail-new"}]"#).expect("rail readiness"),
    };
    let view = Rc::new(std::cell::RefCell::new(None));
    let opened = view.clone();
    capture.open(WindowAppearance::Dark, move |window, cx| {
        let machines = cx.new(|_| Machines::new(handle, client_options()));
        let machine = Machine::local(machines, source, cx);
        let shell = cx.new(|cx| {
            main_shell(
                MainWindow {
                    machine: Some(machine),
                    data_root,
                    screenshot: Some(shot),
                    drive: None,
                    glass: false,
                    global_hotkey: false,
                    notifications: crate::notifications::host::Effects::silent(),
                },
                window,
                cx,
            )
        });
        let workspace = shell.read(cx).workspace.clone();
        workspace.update(cx, |workspace, _| {
            workspace.when_staged(move |_, _| done.set(true));
        });
        *opened.borrow_mut() = Some(workspace);
        Root(shell)
    });
    capture.stage(&staged, state);
    capture.app().update(|cx| {
        cx.remove_global::<minicode_ui::screenshot::CaptureMode>();
        minicode_ui::locator::start_locating(cx);
    });
    let window = capture.app().update(|cx| cx.windows()[0]);
    let workspace = view.borrow().clone().expect("the staged workspace");
    Strip {
        capture,
        window,
        workspace,
        out: out.to_owned(),
        _server: server,
        _runtime: runtime,
        _data: data,
    }
}

#[test]
#[ignore = "off-screen rail drag proof; set RAIL_CAPTURE_OUT to a scratch directory"]
fn capture_rail_lift_states() {
    let out = PathBuf::from(std::env::var("RAIL_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let mut strip = open(&out);
    strip.save("rest", Duration::ZERO);
    let rows = strip.project_rows();
    let from = strip.row(rows[0]).center();
    let to = strip.row(rows[2]).center();
    let none = Modifiers::none();
    strip.input(mouse(None, from, none));
    strip.input(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        position: from,
        modifiers: none,
        click_count: 1,
        first_mouse: false,
    }));
    strip.input(mouse(
        Some(MouseButton::Left),
        from + point(px(0.), px(6.)),
        none,
    ));
    strip.save("lifted", Duration::ZERO);
    strip.input(mouse(Some(MouseButton::Left), to, none));
    strip.save("make-room-start", Duration::ZERO);
    strip.save("make-room-quarter", MAKE_ROOM.duration / 4);
    strip.save("make-room-done", MAKE_ROOM.duration);
    strip.input(PlatformInput::ModifiersChanged(
        gpui::ModifiersChangedEvent {
            modifiers: Modifiers::command(),
            capslock: Default::default(),
        },
    ));
    strip.input(mouse(Some(MouseButton::Left), to, Modifiers::command()));
    strip.save("folder-target", Duration::ZERO);
    strip.save("folder-target-closed", MAKE_ROOM.duration);
    strip.input(PlatformInput::ModifiersChanged(
        gpui::ModifiersChangedEvent {
            modifiers: none,
            capslock: Default::default(),
        },
    ));
    strip.input(mouse(Some(MouseButton::Left), to, none));
    strip.save("reorder-again", MAKE_ROOM.duration);
    strip.input(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        position: to,
        modifiers: none,
        click_count: 1,
    }));
    strip.save("drop-start", Duration::ZERO);
    strip.save("drop-quarter", MAKE_ROOM.duration / 4);
    strip.save("settled", MAKE_ROOM.duration);
    let rows = strip.project_rows();
    let from = strip.row(rows[1]).center();
    let nav = strip
        .capture
        .app()
        .update_window(strip.window, |_, window, cx| {
            minicode_ui::locator::fresh_frame(window, cx)
                .into_iter()
                .find(|entry| entry.id.as_deref() == Some("rail-new"))
                .expect("New is drawn")
                .bounds
                .center()
        })
        .expect("the capture window is open");
    strip.input(mouse(None, from, none));
    strip.input(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        position: from,
        modifiers: none,
        click_count: 1,
        first_mouse: false,
    }));
    strip.input(mouse(
        Some(MouseButton::Left),
        from + point(px(0.), px(6.)),
        none,
    ));
    strip.input(mouse(Some(MouseButton::Left), nav, none));
    strip.save("nav-clamped", MAKE_ROOM.duration);
    strip.input(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        position: nav,
        modifiers: none,
        click_count: 1,
    }));
    strip.save("nav-drop-start", Duration::ZERO);
    strip.save("nav-settled", MAKE_ROOM.duration);
    let order = strip.capture.app().update(|cx| {
        strip
            .workspace
            .read(cx)
            .rail_items
            .iter()
            .filter_map(|item| match &item.key {
                RailKey::Session { id, .. } => Some(id.clone()),
                _ => None,
            })
            .take(3)
            .collect::<Vec<_>>()
    });
    std::fs::write(out.join("order.txt"), order.join("\n")).expect("the order note");
}
