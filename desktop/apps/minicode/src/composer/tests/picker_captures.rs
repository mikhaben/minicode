use super::*;
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_launch::{Action, headless::Capture};
use minicode_ui::locator::Find;
use std::sync::Arc;

struct PickerHost(gpui::AnyView);

impl Render for PickerHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .items_end()
            .p(px(40.))
            .child(self.0.clone())
    }
}

#[test]
#[ignore = "off-screen picker menus; set PICKER_CAPTURE_OUT"]
fn capture_shared_picker_menus() {
    let out =
        std::path::PathBuf::from(std::env::var("PICKER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for (name, trigger, opened) in [
        ("branch", "branch-picker", "branch-picker-popover"),
        ("workspace", "workspace-mode", "workspace-mode-menu"),
        ("worktree", "working-copy-picker", "working-copies"),
        ("project", "project-picker", "project-picker-popover"),
    ] {
        let server = crate::support::serve("demo");
        let runtime = minicode_connection::runtime().expect("runtime");
        let handle = runtime.handle().clone();
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let data = tempfile::tempdir().expect("isolated preferences");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture.app().update(|cx| {
            crate::settings::runtime::init(data.path(), cx);
            minicode_ui::screenshot::enter_capture_mode(cx);
        });
        let connection = Rc::new(std::cell::RefCell::new(None));
        let connected = connection.clone();
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
            let machine = Machine::local(machines, source, cx);
            *connected.borrow_mut() = Some(machine.clone());
            let cwd = "/Users/demo/code/minicode".to_owned();
            let picker: gpui::AnyView = match name {
                "branch" => cx.new(|cx| minicode_source_control::branch_picker::BranchPicker::new(machine, cwd, cx)).into(),
                "workspace" => cx.new(|cx| minicode_source_control::workspace_picker::WorkspacePicker::new(machine, cwd, minicode_connection::minicode_protocol::sessions::WorkspaceMode::Current, None, cx)).into(),
                "worktree" => cx.new(|cx| minicode_source_control::worktree_picker::WorktreePicker::new(machine, cwd.clone(), cwd, false, cx)).into(),
                "project" => cx.new(|cx| {
                    let mut picker = crate::project_picker::ProjectPicker::new(cwd.clone(), cx);
                    picker.offer_new_project(true);
                    picker.set_projects(["minicode", "website", "notes"].map(|name| {
                        let path = format!("/Users/demo/code/{name}");
                        crate::project_picker::PickerProject { mark: crate::project_picker::plain_mark(&path), path, label: name.into(), listed: true }
                    }).to_vec(), cx);
                    picker
                }).into(),
                _ => unreachable!(),
            };
            PickerHost(picker)
        });
        capture
            .until(name, |app| {
                app.update(|cx| {
                    connection.borrow().as_ref().is_some_and(|machine| {
                        matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
                    })
                })
            })
            .expect("machine ready");
        capture.settle(name);
        capture
            .replay(
                name,
                vec![
                    Action::Click(Find::Id(trigger.into())),
                    Action::Wait(Find::Id(opened.into())),
                ],
            )
            .expect("picker opens");
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
        capture.save_locators(&out.join(format!("{name}.json")));
    }
}
