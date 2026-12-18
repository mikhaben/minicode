use super::archives::{ArchiveMachine, Archives};
use super::context::{PageContext, Project};
use super::inbox::Inbox;
use super::worktree_policy::WorktreePolicy;
use super::worktree_settings::WorktreeSettings;
use crate::machine::Machine;
use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_launch::{Action, headless::Capture};
use minicode_ui::locator::Find;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

const ARCHIVED_SESSIONS: usize = 60;
const PROJECT_WORKTREES_SCROLL: f32 = 560.;

struct Framed<V> {
    page: Entity<V>,
    scrolled: Option<f32>,
}

impl<V: Render> Render for Framed<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = minicode_ui::theme(cx);
        let Some(scrolled) = self.scrolled else {
            return div()
                .size_full()
                .bg(theme.bg)
                .text_color(theme.text)
                .child(self.page.clone())
                .into_any_element();
        };
        div()
            .id("settings-kit-capture")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .text_color(theme.text)
            .px(px(48.))
            .py(px(32.))
            .child(
                div()
                    .mt(px(-scrolled))
                    .max_w(px(860.))
                    .child(self.page.clone()),
            )
            .into_any_element()
    }
}

fn out(name: &str) -> PathBuf {
    let root = PathBuf::from(
        std::env::var("SETTINGS_KIT_CAPTURE_OUT").expect("isolated capture output directory"),
    );
    let out = root.join(name);
    std::fs::create_dir_all(&out).expect("capture directory");
    out
}

type Captured<V> = (
    Capture,
    Entity<V>,
    tempfile::TempDir,
    crate::support::MockServer,
    tokio::runtime::Runtime,
);

pub(in crate::settings) fn capture<V: Render + 'static>(
    scrolled: f32,
    build: impl FnOnce(Machine, &mut Context<V>) -> V + 'static,
) -> Captured<V> {
    capture_scenario("demo", scrolled, build)
}

pub(in crate::settings) fn capture_scenario<V: Render + 'static>(
    scenario: &str,
    scrolled: f32,
    build: impl FnOnce(Machine, &mut Context<V>) -> V + 'static,
) -> Captured<V> {
    open(scenario, Some(scrolled), build)
}

pub(in crate::settings) fn capture_window<V: Render + 'static>(
    build: impl FnOnce(Machine, &mut Context<V>) -> V + 'static,
) -> Captured<V> {
    open("demo", None, build)
}

fn open<V: Render + 'static>(
    scenario: &str,
    scrolled: Option<f32>,
    build: impl FnOnce(Machine, &mut Context<V>) -> V + 'static,
) -> Captured<V> {
    let server = crate::support::serve(scenario);
    let root = tempfile::tempdir().expect("synthetic settings");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(root.path(), cx));
    let staged = Rc::new(RefCell::new(None));
    let slot = staged.clone();
    let handle = runtime.handle().clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine::local(machines, source, cx);
        let page = cx.new(|cx| build(machine, cx));
        *slot.borrow_mut() = Some(page.clone());
        Framed { page, scrolled }
    });
    let page = staged.borrow().clone().expect("capture page");
    (capture, page, root, server, runtime)
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_worktrees_settings() {
    let out = out("worktrees");
    let (mut capture, page, _root, _server, _runtime) = capture(0., WorktreePolicy::new);
    capture
        .until("worktree settings", |app| {
            app.update(|cx| page.read(cx).loaded_for_capture(cx))
        })
        .expect("settings loaded");
    capture.settle("worktrees-default");
    capture.save_png(&out.join("default.png"));
    capture.save_locators(&out.join("default-locators.json"));
    capture
        .replay(
            "worktrees-inactive-on",
            vec![
                Action::Click(Find::Id("worktree-inactive".into())),
                Action::Wait(Find::Id("worktree-inactive-field".into())),
            ],
        )
        .expect("the inactive rule turns on");
    capture.settle("worktrees-inactive-on");
    capture.save_png(&out.join("inactive-on.png"));
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_project_worktrees() {
    let out = out("project-worktrees");
    let (mut capture, page, _root, server, runtime) =
        capture(PROJECT_WORKTREES_SCROLL, |machine, cx| {
            WorktreeSettings::new(machine, "/Users/demo/code/minicode".into(), true, cx)
        });
    capture
        .until("worktrees loaded", |app| {
            app.update(|cx| page.read(cx).loaded_for_capture(cx))
        })
        .expect("worktrees loaded");
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams,
    };
    for number in 1..=6 {
        faults.call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: "project-minicode".into(),
            branch: format!("capture/worktree-{number}"),
            ..Default::default()
        });
    }
    capture
        .replay(
            "refresh worktrees",
            vec![
                Action::Click(Find::Id("worktrees-refresh".into())),
                Action::Wait(Find::Id("worktrees-pages-next".into())),
            ],
        )
        .expect("paged worktree list loads");
    capture.settle("project-worktrees-listed");
    capture.save_png(&out.join("listed.png"));
    capture.save_locators(&out.join("listed-locators.json"));
    capture
        .replay(
            "confirm bulk removal",
            vec![Action::Click(Find::Id("worktrees-remove-all".into()))],
        )
        .expect("bulk removal confirmation opens");
    capture.settle("project-worktrees-bulk-confirmation");
    capture.save_png(&out.join("bulk-confirmation.png"));
}

struct CustomSwatches {
    appearance: Entity<crate::settings::appearance::AppearancePage>,
}

impl Render for CustomSwatches {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(div().w(px(220.)).child(crate::swatches::color_swatches(
                None,
                None,
                &theme,
                |_, _, _| {},
                |_, _| {},
                cx,
            )))
            .child(self.appearance.clone())
    }
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_custom_colour_swatches() {
    let out = out("custom-colour");
    let (mut capture, _page, _root, _server, _runtime) = capture(0., |_, cx| {
        let store = cx
            .global::<crate::settings::runtime::SettingsRuntime>()
            .store
            .clone();
        CustomSwatches {
            appearance: cx.new(|cx| crate::settings::appearance::AppearancePage::new(store, cx)),
        }
    });
    capture.settle("custom-colour");
    capture.save_png(&out.join("swatches.png"));
    capture.save_locators(&out.join("swatches-locators.json"));
    capture
        .replay(
            "custom-accent-open",
            vec![
                Action::Click(Find::Id("accent-color-custom".into())),
                Action::Wait(Find::Id("custom-accent-popover".into())),
            ],
        )
        .expect("custom accent opens");
    capture.settle("custom-accent-open");
    capture.save_png(&out.join("custom-accent-open.png"));
}

fn archived_session(index: usize) -> serde_json::Value {
    serde_json::json!({
        "id": format!("archived-{index}"), "projectId": "project", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 1_760_000_000_000_i64 - index as i64 * 3_600_000,
        "title": format!("Synthetic archived session {index}"), "harness": if index.is_multiple_of(2) { "claude" } else { "codex" },
        "cwd": "/synthetic", "model": "claude:model", "runtimeMode": "supervised", "archived": true
    })
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_archived_settings() {
    let out = out("archived");
    let (mut capture, page, _root, _server, _runtime) = capture(0., |machine, cx| {
        let context = PageContext {
            project: Some(Project {
                machine: machine.id.clone(),
                id: "project".into(),
                cwd: "/synthetic/minicode".into(),
            }),
            ..Default::default()
        };
        Archives::new(
            vec![ArchiveMachine::new(machine, "Synthetic machine".into())],
            context,
            cx,
        )
    });
    let sessions: Vec<_> = (0..ARCHIVED_SESSIONS)
        .map(|index| {
            serde_json::from_value(archived_session(index)).expect("synthetic archived session")
        })
        .collect();
    for (shown, name) in [(0, "first"), (2, "last")] {
        let staged = sessions.clone();
        capture
            .app()
            .update(|cx| page.update(cx, |page, cx| page.stage_for_capture(staged, shown, cx)));
        capture.settle(&format!("archived-{name}"));
        capture.save_png(&out.join(format!("{name}.png")));
        capture.save_locators(&out.join(format!("{name}-locators.json")));
    }
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_inbox_connections() {
    let out = out("inbox");
    let (mut capture, _page, _root, _server, _runtime) = capture(0., Inbox::new);
    capture
        .replay(
            "inbox-gitlab-disconnect",
            vec![Action::Click(Find::Id("disconnect-gitlab".into()))],
        )
        .expect("GitLab disconnects in the mock host");
    capture
        .replay(
            "inbox-gitlab-form",
            vec![Action::Wait(Find::Id("connect-gitlab".into()))],
        )
        .expect("the GitLab form shows");
    capture.settle("inbox-connections");
    capture.save_png(&out.join("connections.png"));
    capture.save_locators(&out.join("connections-locators.json"));
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_appearance_pages() {
    let out = out("appearance");
    for (name, scrolled, chat) in [
        ("appearance-top", 0., false),
        ("appearance-middle", 760., false),
        ("appearance-bottom", 1520., false),
        ("chat", 0., true),
    ] {
        let (mut capture, _page, _root, _server, _runtime) = capture(scrolled, move |_, cx| {
            let store = cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .store
                .clone();
            let mut page = crate::settings::appearance::AppearancePage::new(store, cx);
            page.chat = chat;
            page
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
    }
    let (mut capture, _view, _root, _server, _runtime) = capture_window(|machine, cx| {
        let runtime = cx
            .global::<crate::settings::runtime::SettingsRuntime>()
            .clone();
        let mut view = crate::settings::view::SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "This Mac".into(),
                machine,
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        );
        view.select("appearance".into(), cx);
        view
    });
    capture.settle("settings-view-appearance");
    capture.save_png(&out.join("settings-view-appearance.png"));
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; SETTINGS_KIT_CAPTURE_OUT names the output directory"]
fn capture_plugins_settings() {
    let out = out("plugins");
    let (mut capture, page, _root, _server, _runtime) = capture(0., super::plugins::Plugins::new);
    capture
        .until("plugins", |app| {
            app.update(|cx| page.read(cx).listed().is_some())
        })
        .expect("plugins listed");
    capture.settle("plugins-listed");
    capture.save_png(&out.join("listed.png"));
    capture.save_locators(&out.join("listed-locators.json"));
}
