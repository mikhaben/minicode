use gpui::{AppContext, Entity, TestAppContext};
use minibot_native::accounts::AccountEvent;
use minibot_native::settings::Page;
use minibot_native::settings::session::SettingsSession;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::ClientKind;

const UNREACHABLE: &str = "ws://127.0.0.1:9/ws";

fn session(
    cx: &mut TestAppContext,
    root: &std::path::Path,
) -> (Entity<SettingsSession>, tokio::runtime::Runtime) {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("runtime");
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(
            runtime.handle().clone(),
            ClientOptions {
                device: None,
                version: None,
                stamp: None,
                id: "minibot-settings-accounts-test".into(),
                kind: ClientKind::Desktop,
                name: "Mini".into(),
                app: None,
                grant: None,
                features: Vec::new(),
                observer: None,
            },
        );
        for id in ["local", "atlas"] {
            machines.connect_url(MachineId(id.into()), UNREACHABLE, "00", cx);
        }
        machines
    });
    let root = root.to_path_buf();
    let session = cx.new(|cx| {
        let mut session = SettingsSession::new(
            machines,
            MachineId::local(),
            "This Mac".into(),
            true,
            &root,
            Page::Accounts,
            cx,
        );
        session.set_machines(
            vec![
                (MachineId::local(), "This Mac".into()),
                (MachineId("atlas".into()), "Atlas".into()),
            ],
            cx,
        );
        session
    });
    cx.run_until_parked();
    (session, runtime)
}

#[gpui::test]
fn picking_a_machine_in_accounts_moves_only_the_accounts_page(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("temp");
    let (session, _runtime) = session(cx, root.path());
    let atlas = MachineId("atlas".into());
    let before = cx.read(|cx| session.read(cx).accounts.clone());
    let picked = atlas.clone();
    cx.update(|cx| before.update(cx, |_, cx| cx.emit(AccountEvent::Machine(picked))));
    cx.run_until_parked();
    cx.read(|cx| {
        let session = session.read(cx);
        assert_eq!(session.accounts.read(cx).machine, atlas);
        assert_eq!(
            session.machine,
            MachineId::local(),
            "the rest of Settings stays"
        );
        assert_eq!(
            session.settings.read(cx).machine.as_deref(),
            Some(MachineId::local().0.as_str())
        );
        let accounts = session.accounts.read(cx);
        assert_eq!(accounts.machine, atlas);
        assert_eq!(accounts.machine_name, "Atlas");
        assert!(!accounts.local);
        assert_eq!(
            accounts.machines.len(),
            2,
            "the selector keeps every machine"
        );
        let shown = session.settings.read(cx).pages[&Page::Accounts].entity_id();
        assert_eq!(shown, session.accounts.entity_id());
        assert_ne!(shown, before.entity_id());
    });
}

fn landed(error: Option<&str>) -> minicode_connection::minicode_protocol::accounts::SignInProgress {
    serde_json::from_value(serde_json::json!({
        "signinId": "flow-1", "provider": "codex", "flow": "device", "state": "succeeded",
        "accountId": "landed", "reason": error.map(|_| "account_in_use"), "error": error,
    }))
    .expect("synthetic sign-in progress")
}

fn signed_in(cx: &mut TestAppContext, error: Option<&str>) -> Option<String> {
    cx.update(|cx| {
        cx.set_global(minicode_theme::minibot_tokens(
            minicode_theme::MiniMode::Night,
        ))
    });
    let root = tempfile::tempdir().expect("temp");
    let (session, _runtime) = session(cx, root.path());
    let accounts = cx.read(|cx| session.read(cx).accounts.clone());
    let provider = minicode_connection::minicode_protocol::accounts::AccountProvider::Codex;
    cx.update(|cx| {
        accounts.update(cx, |accounts, cx| {
            let mut waiting = landed(None);
            waiting.state = minicode_connection::minicode_protocol::accounts::SignInState::Waiting;
            accounts.session.update(cx, |session, cx| {
                session.open(
                    minicode_app_client::accounts::Dialog::SignIn(waiting.clone()),
                    cx,
                );
                session.receive_sign_in(provider, Some(waiting));
                session.receive_sign_in(provider, Some(landed(error)));
                cx.notify();
            });
        })
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let accounts = accounts.read(cx);
        assert!(
            accounts.dialog().is_none(),
            "a landed sign-in closes its dialog"
        );
        accounts
            .f
            .flow
            .not_activated
            .as_ref()
            .map(|(_, notice)| notice.clone())
    })
}

#[gpui::test]
fn a_signin_saved_but_not_activated_says_why_in_the_accounts_notice(cx: &mut TestAppContext) {
    let refusal = "1 running session uses this account; stop it first";
    assert_eq!(
        signed_in(cx, Some(refusal)).as_deref(),
        Some(format!("Signed in, but not activated: {refusal}").as_str())
    );
}

#[gpui::test]
fn an_activated_signin_leaves_the_accounts_notice_empty(cx: &mut TestAppContext) {
    assert_eq!(signed_in(cx, None), None);
}
