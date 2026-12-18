use super::*;
use crate::project_picker::PickerProject;
use minicode_app_client::rules::appearance::{PROJECT_MASCOTS, Paint, ProjectMark};
use minicode_connection::machines::Machines;
use minicode_launch::headless::Capture;

struct HeadingPage(Entity<SessionView>);

impl Render for HeadingPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .child(self.0.clone())
    }
}

#[test]
#[ignore = "off-screen named empty-chat heading; set PICKER_CAPTURE_OUT"]
fn capture_named_empty_chat_headings() {
    let out =
        std::path::PathBuf::from(std::env::var("PICKER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for kind in ["mascot", "logo", "folder", "long"] {
        for width in [360., 960.] {
            let data = tempfile::tempdir().expect("isolated preferences");
            let runtime = minicode_connection::runtime().expect("runtime");
            let handle = runtime.handle().clone();
            let mut capture = Capture::new(minicode_ui::IconAssets);
            capture.app().update(|cx| {
                crate::settings::runtime::init(data.path(), cx);
                minicode_ui::screenshot::enter_capture_mode(cx);
            });
            if kind == "logo" {
                let logo = data.path().join("logo.svg");
                std::fs::write(&logo, br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="#7c5cff"/><path d="M10 10h12L10 22h12" fill="none" stroke="#ffffff" stroke-width="3"/></svg>"##).expect("synthetic logo");
                capture.app().update(|cx| {
                    crate::project_appearance::logos::seed("/synthetic/minicode", logo, cx);
                });
            }
            let server = crate::support::serve_manual("demo");
            let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
            let project = control
                .call::<minicode_connection::minicode_protocol::sessions::ProjectsAdd>(
                    minicode_connection::minicode_protocol::sessions::ProjectsOpenParams {
                        cwd: "/synthetic/minicode".into(),
                        app: None,
                    },
                );
            let session = control
                .call::<minicode_connection::minicode_protocol::sessions::SessionsCreate>(
                    serde_json::from_value(serde_json::json!({
                        "projectId": project.id, "workspaceMode": "current", "harness": "claude",
                        "model": "claude:opus-5-5", "runtimeMode": "supervised"
                    }))
                    .expect("unstarted session"),
                )
                .session_id;
            let source = std::sync::Arc::new(minicode_connection::link::ConnectInfo {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            });
            let opened = Rc::new(std::cell::RefCell::new(None));
            let staged = opened.clone();
            capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
                let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
                let machine = Machine::local(machines, source, cx);
                let input = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                let view = cx.new(|cx| {
                    SessionView::new(
                        DraftKey {
                            environment_id: "local".into(),
                            session_id: session.clone(),
                        },
                        session,
                        input,
                        machine,
                        Rc::new(Clock::system()),
                        cx,
                    )
                });
                *staged.borrow_mut() = Some(view.clone());
                HeadingPage(view)
            });
            let view: Entity<SessionView> = opened.borrow().as_ref().expect("view").clone();
            capture
                .until("empty session and model catalog ready", |app| {
                    app.update(|cx| {
                        let view = view.read(cx);
                        view.reading == Reading::Loaded
                            && !view.composer.read(cx).models_pending(cx)
                    })
                })
                .expect("empty session ready");
            view.update(capture.app(), |view, cx| {
                view.empty_project.picker.update(cx, |picker, cx| {
                    picker.set_projects(if kind == "folder" { Vec::new() } else { vec![PickerProject {
                        path: "/synthetic/minicode".into(),
                        label: if kind == "long" { "An exceptionally long project name that must fit before the question mark".into() } else { "minicode".into() },
                        mark: if kind == "logo" { ProjectMark::Logo { project: "/synthetic/minicode".into() } } else { ProjectMark::Mascot { mascot: &PROJECT_MASCOTS[0], color: Paint::Palette(2) } },
                        listed: true,
                    }] }, cx);
                });
            });
            let window = capture.app().update(|cx| cx.windows()[0]);
            capture
                .app()
                .update_window(window, |_, window, cx| {
                    window.resize(gpui::size(px(width), px(640.)));
                    window.bounds_changed(cx);
                    assert_eq!(window.viewport_size(), gpui::size(px(width), px(640.)));
                })
                .expect("resize");
            let name = format!("heading-{kind}-{width}");
            capture.settle(&name);
            capture.save_png(&out.join(format!("{name}.png")));
            capture.save_locators(&out.join(format!("{name}.json")));
        }
    }
}
