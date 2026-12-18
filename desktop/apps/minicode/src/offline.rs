use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, IntoElement, PromptLevel, Render,
    SharedString, Task, Transformation, Window, div, percentage, prelude::*, px, relative, svg,
};
use minicode_connection::link::MachineStatus;
use minicode_connection::local::{IDENTITY_CHANGED, LocalAction, LocalController};
use minicode_connection::minicode_desktop_service::{Order, ServiceStatus};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::icon::{Glyph, HugeIcon, Icon};
use minicode_ui::orb::{Orb, OrbState, orb_family};
use minicode_ui::{Button, theme};

use crate::machine::Machine;
use crate::machine_services::MachineServices;
use crate::workspace::Workspace;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11_5, PX_12, PX_13, PX_15, TypeScaled};

pub const UPDATE_TITLE: &str = "Update Minicode";
pub const UPDATE_SUMMARY: &str =
    "This app is older than its backend. Install the latest version of Minicode to connect.";
pub const UPDATE_QUESTION: &str = "The backend is a different version. Running work is unknown. Updating restarts it and interrupts any running turns or automations.";
const COPIED: Duration = Duration::from_millis(1500);
const DETAILS_GROUP: &str = "offline-details";
const COPY_GROUP: &str = "offline-copy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Failed,
    Setup,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Start,
    Install,
    Update,
    Retry,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::Start => "Start",
            Act::Install => "Install",
            Act::Update => "Update backend",
            Act::Retry => "Retry",
        }
    }

    pub fn working(self) -> &'static str {
        match self {
            Act::Start => "Starting…",
            Act::Install => "Installing…",
            Act::Update => "Updating…",
            Act::Retry => "Retrying…",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub tone: Tone,
    pub title: &'static str,
    pub act: Option<Act>,
    pub starts: bool,
}

pub fn title(reason: &str) -> &'static str {
    match reason {
        "stopped" => "Backend stopped",
        "start_failed" => "Backend failed to start",
        "not_installed" => "Backend not installed",
        "protocol_mismatch" => "Backend is a different version",
        "invalid_frame" => "Invalid backend response",
        "hello_required" => "Backend requires hello",
        "duplicate_hello" => "Duplicate hello rejected",
        "environment_mismatch" => "Host identity mismatch",
        "replaced" => "Connection replaced",
        "unpaired" => "This device was unpaired",
        _ => "Backend connection failed",
    }
}

pub fn app_outdated(reason: &str, info: Option<&ServiceStatus>) -> bool {
    reason == "app_outdated"
        || (reason == "protocol_mismatch"
            && info.is_some_and(|info| {
                info.installed_build.is_some() && info.order() == Some(Order::Older)
            }))
}

pub fn screen(reason: &str, lifecycle: bool, info: Option<&ServiceStatus>) -> Screen {
    if app_outdated(reason, info) {
        return Screen {
            tone: Tone::Neutral,
            title: UPDATE_TITLE,
            act: None,
            starts: false,
        };
    }
    let act = match reason {
        "stopped" if lifecycle => Act::Start,
        "not_installed" if lifecycle => Act::Install,
        "protocol_mismatch" if lifecycle => Act::Update,
        _ => Act::Retry,
    };
    Screen {
        tone: match reason {
            "stopped" => Tone::Neutral,
            "not_installed" => Tone::Setup,
            _ => Tone::Failed,
        },
        title: title(reason),
        act: Some(act),
        starts: matches!(act, Act::Start | Act::Install) || (reason == "start_failed" && lifecycle),
    }
}

pub struct Shell {
    pub workspace: Entity<Workspace>,
    pub offline: Option<Entity<BackendOffline>>,
    pub notify: Option<Entity<crate::notifications::host::NotifyHost>>,
}

impl Shell {
    pub fn new(
        machine: Option<Machine>,
        workspace: Entity<Workspace>,
        cx: &mut Context<Shell>,
    ) -> Shell {
        let offline = machine.map(|machine| cx.new(|cx| BackendOffline::new(machine, cx)));
        if let Some(offline) = &offline {
            cx.observe(offline, |_, _, cx| cx.notify()).detach();
        }
        Shell {
            workspace,
            offline,
            notify: None,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = match &self.offline {
            Some(offline) if offline.read(cx).failure(cx).is_some() => {
                offline.clone().into_any_element()
            }
            _ => self.workspace.clone().into_any_element(),
        };
        div()
            .root_type()
            .relative()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(screen)
            .children(self.notify.clone())
    }
}

pub struct BackendOffline {
    machine: Machine,
    local: Option<Entity<LocalController>>,
    acted: bool,
    open: bool,
    copied: Option<Task<()>>,
}

impl BackendOffline {
    pub fn new(machine: Machine, cx: &mut Context<BackendOffline>) -> BackendOffline {
        cx.observe(&machine.machines, |offline, _, cx| {
            if offline.failure(cx).is_none() {
                offline.acted = false;
            }
            cx.notify();
        })
        .detach();
        let local = cx
            .try_global::<MachineServices>()
            .filter(|services| services.machines == machine.machines)
            .map(|services| services.local.clone());
        if let Some(local) = &local {
            cx.observe(local, |_, _, cx| cx.notify()).detach();
        }
        BackendOffline {
            machine,
            local,
            acted: false,
            open: false,
            copied: None,
        }
    }

    pub fn failure(&self, cx: &gpui::App) -> Option<(String, String)> {
        match self.machine.status(cx) {
            Some(MachineStatus::Failed { reason, message }) => Some((reason, message)),
            _ => None,
        }
    }

    pub fn act(&mut self, act: Act, starts: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else {
            self.machine.reconnect(cx);
            return;
        };
        if local.read(cx).busy.is_some() {
            return;
        }
        if act == Act::Update {
            let question = match local.read(cx).identity_changed() {
                true => format!("{UPDATE_QUESTION} {IDENTITY_CHANGED}"),
                false => UPDATE_QUESTION.to_owned(),
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                Act::Update.label(),
                Some(&question),
                &[Act::Update.label(), "Cancel"],
                cx,
            );
            cx.spawn_in(window, async move |offline, cx| {
                if !matches!(answer.await, Ok(0)) {
                    return;
                }
                let _ = offline.update(cx, |offline, cx| {
                    offline.acted = true;
                    local.update(cx, |local, cx| {
                        local.act(LocalAction::Update { force: true }, cx)
                    });
                });
            })
            .detach();
            return;
        }
        if starts {
            self.acted = true;
            local.update(cx, |local, cx| local.act(LocalAction::Start, cx));
        } else {
            self.machine.reconnect(cx);
        }
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(cx.spawn(async move |offline, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = offline.update(cx, |offline, cx| {
                offline.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn details(&self, text: String, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let copied = self.copied.is_some();
        let glyph = Glyph::from(HugeIcon::ChevronDown);
        let chevron = svg()
            .path(glyph.asset_path(glyph.default_stroke()))
            .size(px(14.))
            .flex_none()
            .text_color(theme.text_tertiary)
            .group_hover(DETAILS_GROUP, |style| style.text_color(theme.text))
            .with_transformation(Transformation::rotate(percentage(if self.open {
                0.5
            } else {
                0.
            })));
        let toggle = div()
            .id("offline-details")
            .debug_selector(|| "offline-details".into())
            .group(DETAILS_GROUP)
            .mx_auto()
            .flex()
            .items_center()
            .gap_1()
            .rounded(RADIUS_DESKTOP.sm)
            .px_2()
            .py_1()
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .hover(|style| style.bg(theme.fill_hover).text_color(theme.text))
            .child("Details")
            .child(chevron)
            .cursor_pointer()
            .on_click(cx.listener(|offline, _, _, cx| {
                offline.open = !offline.open;
                cx.notify();
            }));
        let panel = self.open.then(|| {
            let copy_text = text.clone();
            div()
                .relative()
                .mt_2()
                .rounded(RADIUS_DESKTOP.md)
                .border_1()
                .border_color(theme.stroke_separator)
                .bg(theme.fill_subtle)
                .text_left()
                .child(
                    div()
                        .id("offline-details-text")
                        .max_h(px(224.))
                        .overflow_y_scroll()
                        .py(px(10.))
                        .pr(px(40.))
                        .pl(px(12.))
                        .font_family(mono_family(cx))
                        .text_step(PX_11_5)
                        .line_height(relative(1.55))
                        .text_color(theme.text_secondary)
                        .child(text),
                )
                .child(
                    div()
                        .id("offline-copy")
                        .debug_selector(|| "offline-copy".into())
                        .group(COPY_GROUP)
                        .absolute()
                        .top(px(6.))
                        .right(px(6.))
                        .size(px(26.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(RADIUS_DESKTOP.sm)
                        .text_color(theme.text_tertiary)
                        .hover(|style| style.bg(theme.fill_hover).text_color(theme.text))
                        .child(
                            Icon::new(
                                if copied {
                                    HugeIcon::Check
                                } else {
                                    HugeIcon::Copy
                                },
                                px(14.),
                                theme.text_tertiary,
                            )
                            .group_hover_color(COPY_GROUP, theme.text),
                        )
                        .cursor_pointer()
                        .on_click(cx.listener(move |offline, _, _, cx| {
                            offline.copy(copy_text.clone(), cx)
                        })),
                )
        });
        div()
            .mt_6()
            .w_full()
            .flex()
            .flex_col()
            .child(toggle)
            .children(panel)
            .into_any_element()
    }
}

impl Render for BackendOffline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((reason, message)) = self.failure(cx) else {
            return div().into_any_element();
        };
        let controller = self.local.as_ref().map(|local| local.read(cx));
        let info = controller.and_then(|controller| controller.info.clone());
        let busy = controller.is_some_and(|controller| controller.busy.is_some());
        let error = controller
            .and_then(|controller| controller.error.clone())
            .filter(|_| self.acted);
        let screen = screen(&reason, self.local.is_some(), info.as_ref());
        let detail = info
            .as_ref()
            .and_then(|info| info.fault_message().map(str::to_owned))
            .filter(|detail| {
                !detail.is_empty()
                    && (reason == "start_failed" || error.is_some())
                    && screen.act.is_some()
            });
        let alert = error.is_some();
        let summary = if screen.act.is_none() {
            UPDATE_SUMMARY.to_owned()
        } else {
            error.unwrap_or(message)
        };
        let details = detail.map(|detail| self.details(detail, cx));
        let theme = theme(cx);
        let (glyph, ink, fill) = match screen.tone {
            Tone::Failed => (HugeIcon::CircleAlert, theme.failed, theme.failed_soft),
            Tone::Setup => (HugeIcon::Download, theme.text_tertiary, theme.fill_hover),
            Tone::Neutral => (HugeIcon::Server, theme.text_tertiary, theme.fill_hover),
        };
        let button = screen.act.map(|act| {
            let starts = screen.starts;
            let label: SharedString = if busy { act.working() } else { act.label() }.into();
            let button = Button::primary("offline-act", label).disabled(busy);
            let button = match (busy, act) {
                (true, Act::Install | Act::Update) => button.busy_orb(
                    Orb::new("offline-act-orb")
                        .family(orb_family(cx))
                        .state(OrbState::Updating)
                        .flat(),
                ),
                (true, Act::Start | Act::Retry) => button.loading(true),
                (false, _) => button,
            };
            div()
                .mt_5()
                .flex()
                .items_center()
                .gap_2()
                .child(button.on_click(
                    cx.listener(move |offline, _, window, cx| offline.act(act, starts, window, cx)),
                ))
        });
        div()
            .id("backend-offline")
            .debug_selector(|| "backend-offline".into())
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .bg(theme.bg)
            .px_6()
            .py_10()
            .text_color(theme.text)
            .child(
                div()
                    .w_full()
                    .max_w(px(440.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .child(
                        div()
                            .size(px(40.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(RADIUS_DESKTOP.lg)
                            .bg(fill)
                            .child(Icon::new(glyph, px(20.), ink)),
                    )
                    .child(
                        div()
                            .mt_4()
                            .text_step(PX_15)
                            .font_weight(FontWeight::MEDIUM)
                            .child(screen.title),
                    )
                    .child(
                        div()
                            .debug_selector(|| "offline-summary".into())
                            .mt(px(6.))
                            .text_step(PX_13)
                            .line_height(relative(1.5))
                            .text_color(if alert {
                                theme.failed
                            } else {
                                theme.text_tertiary
                            })
                            .child(summary),
                    )
                    .children(button)
                    .children(details),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use gpui::{TestAppContext, VisualTestContext};
    use minicode_connection::link::{
        ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, RefusalReason,
    };
    use minicode_connection::machines::Machines;

    use super::*;
    use crate::device::DeviceSettings;

    const WAIT: Duration = Duration::from_secs(10);

    fn built(installed: Option<u32>, candidate: &str) -> ServiceStatus {
        let mut status = serde_json::json!({
            "namespace": "prod", "state": "running", "installed": true, "stopRequested": false,
            "candidate": {
                "build": { "buildId": "bundled", "version": "0.1.0", "protocol": 1 },
                "order": candidate, "protocolDiffers": true
            }
        });
        if let Some(protocol) = installed {
            status["installedBuild"] = serde_json::json!({ "buildId": "installed", "version": "0.2.0", "protocol": protocol });
        }
        serde_json::from_value(status).expect("a service status")
    }

    #[test]
    fn each_failure_names_its_title_tone_and_the_one_action_that_recovers_it() {
        let cases = [
            (
                "stopped",
                true,
                "Backend stopped",
                Tone::Neutral,
                Some(Act::Start),
                true,
            ),
            (
                "stopped",
                false,
                "Backend stopped",
                Tone::Neutral,
                Some(Act::Retry),
                false,
            ),
            (
                "not_installed",
                true,
                "Backend not installed",
                Tone::Setup,
                Some(Act::Install),
                true,
            ),
            (
                "start_failed",
                true,
                "Backend failed to start",
                Tone::Failed,
                Some(Act::Retry),
                true,
            ),
            (
                "start_failed",
                false,
                "Backend failed to start",
                Tone::Failed,
                Some(Act::Retry),
                false,
            ),
            (
                "protocol_mismatch",
                true,
                "Backend is a different version",
                Tone::Failed,
                Some(Act::Update),
                false,
            ),
            (
                "unpaired",
                true,
                "This device was unpaired",
                Tone::Failed,
                Some(Act::Retry),
                false,
            ),
            (
                "forbidden",
                true,
                "Backend connection failed",
                Tone::Failed,
                Some(Act::Retry),
                false,
            ),
            (
                "app_outdated",
                true,
                UPDATE_TITLE,
                Tone::Neutral,
                None,
                false,
            ),
        ];
        for (reason, lifecycle, title, tone, act, starts) in cases {
            assert_eq!(
                screen(reason, lifecycle, None),
                Screen {
                    tone,
                    title,
                    act,
                    starts
                },
                "{reason} lifecycle={lifecycle}"
            );
        }
    }

    #[test]
    fn a_protocol_mismatch_is_the_apps_to_fix_only_when_both_builds_say_the_app_is_older() {
        assert!(app_outdated(
            "protocol_mismatch",
            Some(&built(Some(9), "older"))
        ));
        assert!(!app_outdated(
            "protocol_mismatch",
            Some(&built(None, "older"))
        ));
        assert!(!app_outdated(
            "protocol_mismatch",
            Some(&built(Some(9), "newer"))
        ));
        assert!(!app_outdated(
            "start_failed",
            Some(&built(Some(9), "older"))
        ));
    }

    struct Refusing(Arc<AtomicUsize>);

    impl ConnectInfoSource for Refusing {
        fn connect_info(&self) -> InfoFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Err(InfoError::Refused(ConnectRefusal {
                    reason: RefusalReason::Stopped,
                    message: "The shared service is stopped.".into(),
                }))
            })
        }
    }

    struct Pending;

    impl ConnectInfoSource for Pending {
        fn connect_info(&self) -> InfoFuture {
            Box::pin(std::future::pending())
        }
    }

    fn mount(
        cx: &mut TestAppContext,
        source: Arc<dyn ConnectInfoSource>,
    ) -> (
        Entity<Shell>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
        tempfile::TempDir,
    ) {
        cx.executor().allow_parking();
        cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let handle = runtime.handle().clone();
        let data = tempfile::tempdir().expect("a temporary data root");
        let settings = DeviceSettings::load(data.path());
        let (shell, cx) = cx.add_window_view(|_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            let workspace =
                cx.new(|cx| Workspace::new(Some(machine.clone()), settings, None, None, false, cx));
            Shell::new(Some(machine), workspace, cx)
        });
        (shell, cx, runtime, data)
    }

    fn settle(cx: &mut VisualTestContext, done: impl Fn(&mut VisualTestContext) -> bool) {
        let started = Instant::now();
        while !done(cx) && started.elapsed() < WAIT {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn a_failed_local_backend_takes_the_window_and_retry_dials_again(cx: &mut TestAppContext) {
        let dials = Arc::new(AtomicUsize::new(0));
        let (shell, cx, _runtime, _data) = mount(cx, Arc::new(Refusing(dials.clone())));
        settle(cx, |cx| cx.debug_bounds("backend-offline").is_some());
        assert!(cx.debug_bounds("backend-offline").is_some());
        assert!(cx.debug_bounds("offline-details").is_none());
        let first = dials.load(Ordering::SeqCst);
        let offline = shell.read_with(cx, |shell, _| {
            shell.offline.clone().expect("the offline view")
        });
        offline.update_in(cx, |offline, window, cx| {
            offline.act(Act::Retry, false, window, cx)
        });
        settle(cx, |_| dials.load(Ordering::SeqCst) > first);
        assert!(dials.load(Ordering::SeqCst) > first);
    }

    #[gpui::test]
    fn a_connecting_backend_leaves_the_workspace_in_the_window(cx: &mut TestAppContext) {
        let (_shell, cx, _runtime, _data) = mount(cx, Arc::new(Pending));
        cx.run_until_parked();
        assert!(cx.debug_bounds("backend-offline").is_none());
    }

    fn launched(
        cx: &mut TestAppContext,
        source: Arc<dyn ConnectInfoSource>,
    ) -> (
        Entity<Shell>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
        tempfile::TempDir,
    ) {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("isolated connection runtime");
        let data = tempfile::tempdir().expect("isolated startup window");
        cx.update(|cx| {
            minicode_ui::locator::start_locating(cx);
            cx.set_global(crate::window::TitlebarGestures(std::rc::Rc::new(|_, _| {})));
            crate::settings::runtime::init(data.path(), cx);
        });
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let machines =
                cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            crate::app::main_shell(
                crate::app::MainWindow {
                    machine: Some(machine),
                    data_root: data.path().to_owned(),
                    screenshot: None,
                    drive: None,
                    glass: false,
                    global_hotkey: false,
                    notifications: crate::notifications::host::Effects::silent(),
                },
                window,
                cx,
            )
        });
        (shell, cx, runtime, data)
    }

    fn startup_input(cx: &mut VisualTestContext) {
        use gpui::{Modifiers, MouseButton, point, size};
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_resize(size(px(1280.), px(800.)));
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        for position in [
            point(px(1.), px(1.)),
            point(px(640.), px(400.)),
            point(px(1279.), px(799.)),
        ] {
            cx.simulate_mouse_move(position, None, Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_click(point(px(1.), px(1.)), Modifiers::none());
        cx.simulate_mouse_down(
            point(px(600.), px(400.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(
            point(px(620.), px(410.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_up(
            point(px(620.), px(410.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: point(px(640.), px(400.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(12.))),
            ..Default::default()
        });
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_modifiers_change(Modifiers::none());
        cx.simulate_keystrokes("tab shift-tab escape");
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
    }

    fn input_across_offline_deadlines(cx: &mut VisualTestContext) {
        startup_input(cx);
        for _ in 0..2 {
            cx.executor().advance_clock(Duration::from_secs(30));
            cx.run_until_parked();
            startup_input(cx);
        }
    }

    #[gpui::test]
    fn startup_input_before_the_first_connection_keeps_the_shell_alive(cx: &mut TestAppContext) {
        let (shell, cx, _runtime, _data) = launched(cx, Arc::new(Pending));
        cx.run_until_parked();
        input_across_offline_deadlines(cx);
        assert!(shell.read_with(cx, |shell, cx| {
            shell
                .offline
                .as_ref()
                .is_some_and(|offline| offline.read(cx).failure(cx).is_none())
        }));
        assert!(cx.debug_bounds("backend-offline").is_none());
    }

    #[gpui::test]
    fn startup_input_with_an_absent_backend_keeps_retry_available(cx: &mut TestAppContext) {
        let dials = Arc::new(AtomicUsize::new(0));
        let (shell, cx, _runtime, _data) = launched(cx, Arc::new(Refusing(dials.clone())));
        let failed = |cx: &mut VisualTestContext| {
            shell.read_with(cx, |shell, cx| {
                shell
                    .offline
                    .as_ref()
                    .is_some_and(|offline| offline.read(cx).failure(cx).is_some())
            })
        };
        settle(cx, |cx| cx.debug_bounds("backend-offline").is_some());
        input_across_offline_deadlines(cx);
        settle(cx, |cx| failed(cx));
        let retry = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("offline-act".into()),
            Some(minicode_ui::locator::Target::Press),
        )
        .expect("Retry remains available before the backend connects");
        cx.simulate_mouse_move(retry.bounds.center(), None, gpui::Modifiers::none());
        let before = dials.load(Ordering::SeqCst);
        cx.simulate_click(retry.bounds.center(), gpui::Modifiers::none());
        settle(cx, |cx| dials.load(Ordering::SeqCst) > before && failed(cx));
        assert!(dials.load(Ordering::SeqCst) > before);
        assert!(
            failed(cx),
            "the refused redial settles back on the failure and its Retry"
        );
    }

    #[gpui::test]
    fn startup_input_with_a_failed_local_service_keeps_details_operable(cx: &mut TestAppContext) {
        use minicode_connection::fake_service::{FakeService, OLDER, Service, app_bundle};
        use minicode_connection::local::{LocalHost, LocalPolicy, LocalPorts};
        use minicode_connection::minicode_desktop_service::State;
        let (shell, cx, runtime, data) = launched(cx, Arc::new(Pending));
        let offline = shell.read_with(cx, |shell, _| {
            shell.offline.clone().expect("offline screen")
        });
        let machine = offline.read_with(cx, |offline, _| offline.machine.clone());
        let fake = FakeService::default();
        let paths = fake.shared(data.path(), Service::Failed, OLDER);
        let exe = app_bundle(data.path(), "Minicode", "minicode", OLDER);
        let host = LocalHost::new(
            LocalPorts::bundled(
                paths,
                &exe,
                "Minicode",
                &minicode_connection::payload::Env {
                    host_bin: None,
                    appdir: None,
                    root: data.path().to_owned(),
                },
                fake.source(),
            ),
            LocalPolicy::AttachOnly,
            runtime.handle().clone(),
        );
        let local = cx
            .new(|cx| LocalController::new(host, machine.machines.clone(), machine.id.clone(), cx));
        settle(cx, |cx| {
            local.read_with(cx, |local, cx| {
                local.info.as_ref().is_some_and(|info| {
                    info.state == State::Failed && info.fault_message() == Some("synthetic fault")
                }) && matches!(machine.status(cx), Some(MachineStatus::Failed { reason, .. }) if reason == "start_failed")
            })
        });
        offline.update(cx, |offline, cx| {
            cx.observe(&local, |_, _, cx| cx.notify()).detach();
            offline.local = Some(local.clone());
            offline.acted = true;
            cx.notify();
        });
        settle(cx, |cx| cx.debug_bounds("offline-details").is_some());
        input_across_offline_deadlines(cx);
        let host = local.read_with(cx, |local, _| local.host().clone());
        let reread = runtime
            .block_on(host.inspect(true))
            .expect("the failed service can be read again");
        assert_eq!(
            reread,
            local.read_with(cx, |local, _| local
                .info
                .clone()
                .expect("failed service state"))
        );
        for opened in [true, false] {
            let details = cx
                .debug_bounds("offline-details")
                .expect("service diagnostics toggle");
            cx.simulate_mouse_move(details.center(), None, gpui::Modifiers::none());
            cx.simulate_click(details.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(offline.read_with(cx, |offline, _| offline.open), opened);
        }
        assert!(fake.mutations().is_empty());
    }
}
