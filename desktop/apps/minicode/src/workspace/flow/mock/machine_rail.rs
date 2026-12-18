use minicode_app_client::rules::machine_status::{BannerAction, ConnectionTone};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_connection::minicode_protocol::remote::{
    MachineIdParams, MachinesConnect, MachinesDisconnect,
};

use super::journeys::{click, demo_flow, until_drawn};
use super::*;
use crate::composer::MACHINE_CHIP;
use crate::scope::MachineScope;
use crate::scope::host_path;
use crate::support::mock_fault::FaultControl;
use crate::workspace::machine_states::MachineStatusLine;
use minicode_connection::leases::{Leases, ReadState};
use minicode_connection::minicode_protocol::accounts::AccountsTopic;

const REMOTE: &str = "mock-remote";
const GATEWAY: &str = "machine-gateway";
const SCOPE_CONNECT: &str = "machine-scope-menu-item-3-action";
const CHIP_CONNECT: &str = "composer-machine-menu-item-2-action";
const LOCAL_ATTENTION: &str = "machine-scope-menu-item-2-attention";
const REMOTE_ATTENTION: &str = "machine-scope-menu-item-3-attention";
const SCOPE_NOTE: &str = "machine-scope-note";
const ACCOUNT_KEYS: [&str; 3] = ["claude", "codex", "opencode"];

#[gpui::test]
fn a_remote_sign_in_notice_opens_connections_instead_of_a_placeholder(cx: &mut TestAppContext) {
    let settings = tempfile::tempdir().expect("isolated notice settings");
    cx.update(|cx| crate::settings::runtime::init(settings.path(), cx));
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "stress") else {
        return;
    };
    flow.until("the remote machine needs sign-in", |workspace, _| {
        (workspace.shown_machine_state("mock-offline") == ConnectionState::NeedsSignIn)
            .then_some(())
    });
    until_drawn(&mut flow, "machine-action-mock-offline");
    click(&mut flow, "machine-action-mock-offline");
    flow.until(
        "Connections opens from the remote notice",
        |workspace, _| workspace.settings_view.as_ref().map(|_| ()),
    );
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .problems
            .iter()
            .all(|problem| !problem.contains("not in this build"))
    }));
}

fn accounts_read(flow: &mut Flow, envs: &[Option<&str>]) {
    let leases = flow.cx.update(|_, cx| Leases::<AccountsTopic>::shared(cx));
    flow.until("every machine's logins are read", |workspace, cx| {
        envs.iter()
            .all(|env| {
                workspace.machine_of(*env).is_some_and(|machine| {
                    ACCOUNT_KEYS.iter().all(|key| {
                        matches!(leases.read(cx).state(&machine.id, key), ReadState::Live(_))
                    })
                })
            })
            .then_some(())
    });
}

fn scope_note(flow: &mut Flow) -> (Option<String>, String) {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let trigger = workspace.scope_trigger(cx).expect("the scope trigger");
        (
            trigger.note.map(|note| note.to_string()),
            trigger.name.to_string(),
        )
    })
}

fn open_scope_menu(flow: &mut Flow) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.toggle_scope_menu(window, cx)
    });
    until_drawn(flow, SCOPE_CONNECT_ROW);
}

const SCOPE_CONNECT_ROW: &str = "machine-scope-menu-item-3";

fn remote_header(
    workspace: &Workspace,
    cx: &App,
) -> Option<(ConnectionTone, Option<MachineStatusLine>)> {
    workspace
        .machine_choices_with_states(cx)
        .into_iter()
        .find(|machine| machine.env.as_deref() == Some(REMOTE))
        .map(|machine| {
            (
                crate::workspace::machine_states::dot_tone(&machine.state),
                workspace.machine_line(&machine.state, cx),
            )
        })
}

fn disconnected(flow: &mut Flow, control: &FaultControl) {
    control.call::<MachinesDisconnect>(MachineIdParams { id: GATEWAY.into() });
    let header = flow.until(
        "the rail says the machine is disconnected",
        |workspace, cx| remote_header(workspace, cx).filter(|(_, line)| line.is_some()),
    );
    assert_eq!(
        header,
        (
            ConnectionTone::Off,
            Some(MachineStatusLine {
                word: "Disconnected",
                detail: Some("sessions keep running".into()),
                failed: false,
                action: Some(BannerAction::Connect),
            })
        )
    );
}

fn assert_action_visible(flow: &mut Flow, selector: &'static str) {
    let drawn = until_drawn(flow, selector);
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    let visible = minicode_launch::testing::locate(
        flow.cx,
        &minicode_ui::locator::Find::Id(selector.into()),
        Some(minicode_ui::locator::Target::Press),
    )
    .expect("the action is visible");
    assert!(
        visible.bounds.contains(&drawn.center())
            && (visible.bounds.size.width - drawn.size.width).abs() <= gpui::px(0.5),
        "{selector} must be fully visible: drawn {drawn:?}, visible {:?}",
        visible.bounds,
    );
}

fn connect_sent(flow: &mut Flow, control: &FaultControl, times: usize) {
    flow.until_sent("\"method\":\"machines.connect\"", times);
    control.call::<MachinesConnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until(
        "the reconnected machine's header is quiet again",
        |workspace, cx| {
            remote_header(workspace, cx)
                .filter(|(tone, line)| *tone == ConnectionTone::On && line.is_none())
                .map(|_| ())
        },
    );
}

#[gpui::test]
fn the_rail_uses_machine_icons_with_hover_cards_and_machine_pickers_offer_connect(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    let (_local, remote) = flow.until(
        "both machines list projects without machine sections",
        |workspace, cx| {
            let model = workspace.rail_model(cx);
            let local = model
                .projects
                .iter()
                .find(|project| host_path(&project.path).0.is_none())?;
            let remote = model
                .projects
                .iter()
                .find(|project| host_path(&project.path).0.as_deref() == Some(REMOTE))?;
            Some((local.path.clone(), remote.path.clone()))
        },
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        for path in [&_local, &remote] {
            workspace
                .sessions
                .repository_keys
                .insert(path.clone(), "host/team/repo".into());
        }
        workspace.refresh_rail(cx);
    });
    let mark = format!("project-{remote}-machine-{REMOTE}");
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(
            workspace
                .project_machine_badges(&_local, "local", cx)
                .is_empty()
        );
        assert_eq!(
            workspace
                .project_machine_badges(&remote, "remote", cx)
                .len(),
            1
        );
        assert!(!workspace.scope_trigger(cx).expect("scope").active);
    });
    let bounds = until_drawn(&mut flow, &mark);
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .machine_badge(None, "local-machine-mark".into(), cx)
            .is_none()
    }));
    flow.cx
        .simulate_mouse_move(bounds.center(), None, gpui::Modifiers::none());
    until_drawn(&mut flow, &format!("{mark}-content"));
    flow.cx.simulate_mouse_move(
        gpui::point(gpui::px(900.), gpui::px(20.)),
        None,
        gpui::Modifiers::none(),
    );

    accounts_read(&mut flow, &[None, Some(REMOTE)]);
    open_scope_menu(&mut flow);
    assert!(flow.cx.debug_bounds(LOCAL_ATTENTION).is_none());
    assert!(flow.cx.debug_bounds(REMOTE_ATTENTION).is_none());
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.menu = None;
        workspace.pick_scope(MachineScope::One(Some(REMOTE.into())), cx);
    });
    flow.cx.run_until_parked();
    assert_eq!(scope_note(&mut flow).0, None);
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.scope_trigger(cx).expect("scope").active
    }));
    assert!(flow.cx.debug_bounds(SCOPE_NOTE).is_none());
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.pick_scope(MachineScope::All, cx)
    });

    disconnected(&mut flow, &control);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.toggle_scope_menu(window, cx)
    });
    assert_action_visible(&mut flow, SCOPE_CONNECT);
    click(&mut flow, SCOPE_CONNECT);
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(workspace.menu.is_none(), "the row's action closes the menu");
    });
    connect_sent(&mut flow, &control, 1);

    disconnected(&mut flow, &control);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    click(&mut flow, MACHINE_CHIP);
    assert_action_visible(&mut flow, CHIP_CONNECT);
    click(&mut flow, CHIP_CONNECT);
    connect_sent(&mut flow, &control, 2);
}

#[gpui::test]
fn a_machine_whose_logins_need_the_owner_is_marked_in_the_picker_and_noted_from_other_machines(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "stress") else {
        return;
    };
    flow.until("this computer's logins need the owner", |workspace, cx| {
        workspace
            .machine_choices_with_states(cx)
            .iter()
            .any(|choice| choice.env.is_none() && choice.trouble)
            .then_some(())
    });
    open_scope_menu(&mut flow);
    until_drawn(&mut flow, LOCAL_ATTENTION);
    assert_eq!(
        scope_note(&mut flow).0,
        None,
        "All machines carries no note"
    );

    let local = flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.menu = None;
        workspace.pick_scope(MachineScope::One(Some(REMOTE.into())), cx);
        workspace.local_name()
    });
    flow.cx.run_until_parked();
    let (note, name) = scope_note(&mut flow);
    let note = note.expect("the remote scope notes this computer's logins");
    assert!(
        note.starts_with("Logins need attention on ") && note.contains(&local),
        "{note}"
    );
    assert!(name.ends_with(&format!(". {note}")), "{name}");
    until_drawn(&mut flow, SCOPE_NOTE);
}
