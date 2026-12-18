use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyWindowHandle, AppContext, Context, Entity, IntoElement, Render, Window, WindowAppearance,
    point, px,
};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::{
    ProjectIdentity, ProjectUpdateParams, ProjectsAdd, ProjectsLogoSet, ProjectsOpenParams,
    ProjectsUpdate,
};
use minicode_launch::Screenshot;
use minicode_launch::headless::Capture;
use minicode_launch::parity::parse_actions;

use super::*;
use crate::app::{MainWindow, client_options, main_shell};
use crate::machine::Machine;
use crate::support;

const STATE: &str = "minicode-rail-demo";
const FOURTH_PROJECT: &str = "/Users/demo/code/orbit-identity";
const LOGO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="8" fill="#7c5cff"/><path d="M10 10h12L10 22h12" fill="none" stroke="#ffffff" stroke-width="3"/></svg>"##;

struct Root(Entity<crate::offline::Shell>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0.clone()
    }
}

pub(super) struct Identities {
    pub(super) capture: Capture,
    window: AnyWindowHandle,
    pub(super) workspace: Entity<Workspace>,
    out: PathBuf,
    _server: support::MockServer,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl Identities {
    pub(super) fn save(&mut self, name: &str) {
        self.capture.settle(STATE);
        self.capture.save_png(&self.out.join(format!("{name}.png")));
    }

    pub(super) fn act(
        &mut self,
        act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>),
    ) {
        let workspace = self.workspace.clone();
        self.capture
            .app()
            .update_window(self.window, |_, window, cx| {
                workspace.update(cx, |workspace, cx| act(workspace, window, cx))
            })
            .expect("the capture window is open");
    }
}

pub(super) fn open(out: &Path) -> Identities {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let data = tempfile::tempdir().expect("an isolated data root");
    let parity = minicode_launch::parity_state(STATE).expect("the rail capture state");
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
        state: STATE.into(),
        out: out.join("stage.png"),
        actions: parse_actions(r#"[{"wait_id":"rail-new"}]"#).expect("rail readiness"),
    };
    let view = Rc::new(RefCell::new(None));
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
    capture.stage(&staged, STATE);
    let window = capture.app().update(|cx| cx.windows()[0]);
    let workspace = view.borrow().clone().expect("the staged workspace");
    Identities {
        capture,
        window,
        workspace,
        out: out.to_owned(),
        _server: server,
        _runtime: runtime,
        _data: data,
    }
}

fn identity_update(project_id: String, identity: ProjectIdentity) -> ProjectUpdateParams {
    match identity {
        ProjectIdentity::Icon => ProjectUpdateParams {
            icon: Some("terminal".into()),
            color_index: Some(4),
            ..crate::project_appearance::metadata::identity(project_id, identity)
        },
        ProjectIdentity::Mascot => ProjectUpdateParams {
            mascot: Some("robot".into()),
            color_index: Some(1),
            ..crate::project_appearance::metadata::identity(project_id, identity)
        },
        ProjectIdentity::Logo => ProjectUpdateParams {
            color_index: Some(2),
            ..crate::project_appearance::metadata::identity(project_id, identity)
        },
        ProjectIdentity::None | ProjectIdentity::Unknown => ProjectUpdateParams {
            clear_color: true,
            ..crate::project_appearance::metadata::identity(project_id, ProjectIdentity::None)
        },
    }
}

#[test]
#[ignore = "off-screen project identity proof; set PROJECT_IDENTITY_CAPTURE_OUT to a scratch directory"]
fn capture_project_identities() {
    let out = PathBuf::from(
        std::env::var("PROJECT_IDENTITY_CAPTURE_OUT").expect("PROJECT_IDENTITY_CAPTURE_OUT"),
    );
    std::fs::create_dir_all(&out).expect("the proof directory");
    let mut shots = open(&out);
    let identities = [
        ProjectIdentity::None,
        ProjectIdentity::Icon,
        ProjectIdentity::Mascot,
        ProjectIdentity::Logo,
    ];
    let local = |workspace: &Workspace| {
        workspace
            .sessions
            .projects()
            .iter()
            .filter(|project| project.env.is_none() && project.listed)
            .map(|project| (crate::scope::unscoped(&project.id).1, project.cwd.clone()))
            .collect::<Vec<_>>()
    };
    shots.act(|workspace, _, cx| {
        let machine = workspace.machine.clone().expect("the local machine");
        machine
            .request::<ProjectsAdd>(
                ProjectsOpenParams {
                    cwd: FOURTH_PROJECT.into(),
                    app: None,
                },
                cx,
            )
            .detach();
    });
    let workspace = shots.workspace.clone();
    shots
        .capture
        .until("a fourth local project is listed", move |cx| {
            cx.update(|cx| {
                local(workspace.read(cx))
                    .iter()
                    .any(|(_, cwd)| cwd == FOURTH_PROJECT)
            })
        })
        .expect("the demo daemon lists the added project");
    let projects = shots.capture.app().update(|cx| {
        let mut projects = local(shots.workspace.read(cx));
        projects.truncate(identities.len());
        projects
    });
    assert_eq!(
        projects.len(),
        identities.len(),
        "the demo world lists one local project per identity: {projects:?}"
    );
    let (logo_id, logo_cwd) = projects[3].clone();
    let logo_file = shots._data.path().join("identity-logo.svg");
    std::fs::write(&logo_file, LOGO).expect("a synthetic logo");
    let upload = crate::project_appearance::logos::upload(&logo_file, logo_id)
        .expect("a synthetic logo upload");
    let updates = projects
        .iter()
        .zip(identities)
        .map(|((id, _), identity)| identity_update(id.clone(), identity))
        .collect::<Vec<_>>();
    shots.act(|workspace, _, cx| {
        let machine = workspace.machine.clone().expect("the local machine");
        machine.request::<ProjectsLogoSet>(upload, cx).detach();
        for params in updates {
            machine.request::<ProjectsUpdate>(params, cx).detach();
        }
    });
    let workspace = shots.workspace.clone();
    let wanted = projects.clone();
    shots
        .capture
        .until("project identities and the logo saved", move |cx| {
            cx.update(|cx| {
                let listed = workspace.read(cx).sessions.projects();
                matches!(
                    crate::project_appearance::logos::shown(&logo_cwd, cx),
                    Some(crate::project_appearance::logos::Shown::Read(_))
                ) && wanted.iter().zip(identities).all(|((_, cwd), identity)| {
                    listed.iter().any(|project| {
                        &project.cwd == cwd && project.look.identity.unwrap_or_default() == identity
                    })
                })
            })
        })
        .expect("the daemon saves every identity");
    shots.save("rail");
    for ((_, cwd), identity) in projects.iter().zip(identities) {
        let name = format!("{identity:?}").to_lowercase();
        let cwd = cwd.clone();
        shots.act(|workspace, window, cx| {
            workspace.open_draft(None, None, cwd.clone(), None, window, cx);
        });
        shots.save(&format!("composer-{name}"));
        shots.act(|workspace, window, cx| {
            workspace.open_project_menu(&cwd, point(px(240.), px(160.)), window, cx);
        });
        shots.save(&format!("popover-{name}"));
        shots
            .capture
            .replay(
                &format!("appearance-{name}"),
                vec![
                    minicode_launch::Action::Click(minicode_ui::locator::Find::Label(
                        "Appearance".into(),
                    )),
                    minicode_launch::Action::Wait(minicode_ui::locator::Find::Label("None".into())),
                ],
            )
            .expect("Appearance side menu opens");
        shots.save(&format!("appearance-{name}"));
        shots.act(|workspace, _, cx| workspace.close_rail_menu_on_scroll(cx));
    }
}
