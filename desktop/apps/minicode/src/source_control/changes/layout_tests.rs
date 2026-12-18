use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{TestAppContext, size};

struct PanelHost(Entity<ChangesPanel>);

impl Render for PanelHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "changes-panel-inner".into())
            .size_full()
            .bg(theme(cx).bg)
            .flex()
            .flex_col()
            .child(
                self.0
                    .clone()
                    .cached(gpui::StyleRefinement::default().size_full().min_w_0()),
            )
    }
}

#[test]
#[ignore = "off-screen synthetic Changes panel; PANEL_LAYOUT_CAPTURE_OUT names the output directory"]
fn capture_changes_panel_layout() {
    use minicode_connection::link::ConnectInfo;
    use minicode_connection::machines::Machines;
    use minicode_launch::headless::Capture;
    use std::{cell::RefCell, sync::Arc};
    let out = std::path::PathBuf::from(
        std::env::var("PANEL_LAYOUT_CAPTURE_OUT").expect("output directory"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    let server = crate::support::serve("demo");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let root = tempfile::tempdir().expect("synthetic settings");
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
    capture.open(gpui::WindowAppearance::Dark, move |window, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine::local(machines, source, cx);
        let panel = cx.new(|cx| {
            ChangesPanel::new(
                machine,
                "/synthetic/project".into(),
                false,
                HarnessId::new("claude"),
                window,
                cx,
            )
        });
        *slot.borrow_mut() = Some(panel.clone());
        PanelHost(panel)
    });
    let window = capture.app().update(|cx| cx.windows()[0]);
    capture
        .app()
        .update_window(window, |_, window, cx| {
            window.resize(size(px(340.), px(600.)));
            window.bounds_changed(cx);
        })
        .expect("resize capture");
    let panel = staged.borrow().clone().expect("capture panel");
    capture
        .until("index loaded", |app| {
            app.update(|cx| panel.read(cx).index.is_some())
        })
        .expect("index arrives");
    capture.app().update(|cx| {
        panel.update(cx, |panel, cx| {
            let index = panel.index.as_mut().expect("index");
            index.branch = Some("main".into());
            index.sync.remote = None;
            index.files.clear();
            index.staged_total = 0;
            index.unstaged_total = 0;
            panel.rebuild(cx);
        })
    });
    capture.settle("changes-empty");
    capture.save_png(&out.join("changes-empty.png"));
}

#[gpui::test]
fn changes_content_fills_the_cached_panel_after_resize(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = cx.add_window_view(|window, cx| {
        PanelHost(cx.new(|cx| {
            ChangesPanel::new(
                fixture.machine.clone(),
                "/synthetic/project".into(),
                false,
                HarnessId::new("claude"),
                window,
                cx,
            )
        }))
    });
    until(cx, "index loaded", |cx| {
        host.read(cx).0.read(cx).index.is_some()
    });
    host.read_with(cx, |host, _| host.0.clone())
        .update(cx, |panel, cx| {
            let index = panel.index.as_mut().expect("loaded index");
            index.files.clear();
            index.staged_total = 0;
            index.unstaged_total = 0;
            panel.rebuild(cx);
        });
    for width in [280., 520., 340.] {
        cx.simulate_resize(size(px(width), px(600.)));
        cx.update(|window, cx| window.bounds_changed(cx));
        minicode_launch::testing::render_frame(cx);
        let inner = cx
            .debug_bounds("changes-panel-inner")
            .expect("panel bounds");
        for selector in [
            "changes-content",
            "changes-header",
            "changes-commit-box",
            "changes-empty",
        ] {
            let content = cx.debug_bounds(selector).expect(selector);
            assert_eq!(
                content.right(),
                inner.right(),
                "{selector} at width {width}: {content:?} versus {inner:?}"
            );
            assert_eq!(content.left(), inner.left(), "{selector}");
        }
    }
}
