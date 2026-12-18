use std::rc::Rc;

use gpui::{
    AnyView, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::machine_status::LinkState;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::accounts::{AccountProvider, AccountsSnapshot};
use minicode_connection::minicode_protocol::auth::PairingCreated;
use minicode_platform::date::SystemDateText;
use serde_json::{Value, json};

use crate::accounts::{Accounts, test_support};
use crate::background::{BackgroundStops, StopAnswer};
use crate::machine_choice::{MachinePicker, MachineRow};
use crate::machine_dialogs::{ConfirmDialog, Confirmed, MachineDialog};
use crate::machines::{MachineTile, MachinesPage};
use minicode_app_client::accounts::{Dialog, PlaceDraft, ResetIntent};
use minicode_app_client::rules::accounts::PlaceAction;

const NOW: i64 = 1_800_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Forget,
    TokenHidden,
    TokenShown,
    Rename,
    ApiKey,
    AddAccount,
    AddCodex,
    AddOpencode,
    SignInCode,
    SignInBrowser,
    Place,
    PlaceIdle,
    OwnUse,
    Reset,
    Race,
    Blocked,
    MachineConfirm,
    MachineIdentity,
    PairMachine,
    PairDevice,
    PairDeviceCode,
    PairDeviceRemote,
    BackgroundStop,
    BackgroundRefused,
    MachinePicker,
}

impl Stage {
    pub const ALL: [Stage; 25] = [
        Stage::Forget,
        Stage::TokenHidden,
        Stage::TokenShown,
        Stage::Rename,
        Stage::ApiKey,
        Stage::AddAccount,
        Stage::AddCodex,
        Stage::AddOpencode,
        Stage::SignInCode,
        Stage::SignInBrowser,
        Stage::Place,
        Stage::PlaceIdle,
        Stage::OwnUse,
        Stage::Reset,
        Stage::Race,
        Stage::Blocked,
        Stage::MachineConfirm,
        Stage::MachineIdentity,
        Stage::PairMachine,
        Stage::PairDevice,
        Stage::PairDeviceCode,
        Stage::PairDeviceRemote,
        Stage::BackgroundStop,
        Stage::BackgroundRefused,
        Stage::MachinePicker,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Stage::Forget => "forget",
            Stage::TokenHidden => "token-hidden",
            Stage::TokenShown => "token-shown",
            Stage::Rename => "rename-login",
            Stage::ApiKey => "api-key",
            Stage::AddAccount => "add-account",
            Stage::AddCodex => "add-codex",
            Stage::AddOpencode => "add-opencode",
            Stage::SignInCode => "sign-in-code",
            Stage::SignInBrowser => "sign-in-browser",
            Stage::Place => "place",
            Stage::PlaceIdle => "place-idle",
            Stage::OwnUse => "own-use",
            Stage::Reset => "reset",
            Stage::Race => "race",
            Stage::Blocked => "blocked",
            Stage::MachineConfirm => "machine-confirm",
            Stage::MachineIdentity => "machine-identity",
            Stage::PairMachine => "pair-machine",
            Stage::PairDevice => "pair-device",
            Stage::PairDeviceCode => "pair-device-code",
            Stage::PairDeviceRemote => "pair-device-remote",
            Stage::BackgroundStop => "background-stop",
            Stage::BackgroundRefused => "background-refused",
            Stage::MachinePicker => "machine-picker",
        }
    }
}

pub struct Host(AnyView);

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<minicode_theme::MiniTokens>();
        div()
            .size_full()
            .bg(tokens.panel)
            .font_family(tokens.font_ui)
            .text_color(tokens.ink)
            .child(self.0.clone())
    }
}

fn snapshot(wire: Value) -> AccountsSnapshot {
    serde_json::from_value(wire).expect("synthetic accounts")
}

fn parked() -> AccountsSnapshot {
    snapshot(json!({
        "accounts":[
            {"id":"login-one","provider":"claude","kind":"oauth","identityKey":"synthetic","placeIds":[],"createdAt":0,"pooled":true,"status":"ok"},
            {"id":"token-one","provider":"claude","kind":"token","identityKey":"token:token-one","placeIds":[],"createdAt":0,"pooled":true,"status":"ok"}
        ],
        "places":[
            {"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":2,"harness":"claude","label":"Claude","spawnable":true},
            {"id":"destination","provider":"claude","path":"/synthetic/other","native":false,"liveSessions":0,"harness":"pi","label":"Pi","spawnable":true}
        ],
        "manager":{"status":"managing"}
    }))
}

fn behind_token() -> AccountsSnapshot {
    snapshot(json!({
        "accounts":[
            {"id":"own","provider":"claude","kind":"oauth","identityKey":"own","placeIds":["native"],"createdAt":0,"pooled":true,"status":"ok"},
            {"id":"token","provider":"claude","kind":"token","identityKey":"token","placeIds":["native"],"createdAt":0,"pooled":true,"status":"ok"}
        ],
        "places":[{"id":"native","provider":"claude","path":"/synthetic","native":true,"liveSessions":2,"harness":"claude","label":"Claude","spawnable":true,"login":{"kind":"token","accountId":"token"}}],
        "manager":{"status":"managing"}
    }))
}

fn place_draft() -> PlaceDraft {
    PlaceDraft {
        provider: AccountProvider::Claude,
        account: "token-one".into(),
        action: PlaceAction::Activate,
        from: String::new(),
        to: "native".into(),
        keep: false,
        force: false,
    }
}

fn accounts(stage: Stage, cx: &mut Context<Host>) -> Entity<Accounts> {
    cx.new(|cx| {
        let mut accounts = test_support::idle(cx);
        accounts.machine_name = "Studio".into();
        accounts.local = matches!(stage, Stage::AddCodex);
        test_support::seed(&mut accounts, cx, |store| {
            store.now = NOW;
            store.labels.insert(
                minicode_app_client::rules::accounts::account_label_key("login-one"),
                "Studio backup".into(),
            );
            let mut snapshot = if stage == Stage::OwnUse {
                behind_token()
            } else {
                parked()
            };
            if stage == Stage::PlaceIdle {
                for place in &mut snapshot.places {
                    place.live_sessions = 0;
                }
            }
            store.snapshots.insert(AccountProvider::Claude, snapshot);
        });
        let login = parked().accounts[0].clone();
        let token = Dialog::Reveal {
            provider: AccountProvider::Claude,
            account: "token-one".into(),
            value: Some("sk-ant-oat01-synthetic-0000".into()),
        };
        let progress = |flow: &str| {
            serde_json::from_value(json!({"signinId":"flow-1","provider":"claude","flow":flow,"state":"waiting","url":"https://example.invalid/signin"}))
                .expect("synthetic sign-in progress")
        };
        let dialog = match stage {
            Stage::Forget => {
                accounts.open_forget(&login, cx);
                None
            }
            Stage::Rename => {
                accounts.open_name(&login, cx);
                None
            }
            Stage::AddAccount => {
                accounts.open_add(AccountProvider::Claude, None, cx);
                None
            }
            Stage::AddCodex => {
                accounts.open_add(AccountProvider::Codex, None, cx);
                None
            }
            Stage::AddOpencode => {
                accounts.open_add(AccountProvider::Opencode, None, cx);
                None
            }
            Stage::Blocked => Some(Dialog::Blocked("Park it first".into())),
            Stage::TokenHidden => Some(token),
            Stage::TokenShown => {
                test_support::show_secret(&mut accounts);
                Some(token)
            }
            Stage::ApiKey => Some(Dialog::Secret {
                provider: AccountProvider::Opencode,
                account: None,
            }),
            Stage::SignInCode => Some(Dialog::SignIn(progress("code"))),
            Stage::SignInBrowser => Some(Dialog::SignIn(progress("loopback"))),
            Stage::Place | Stage::PlaceIdle => Some(Dialog::Place(place_draft())),
            Stage::OwnUse => Some(Dialog::OwnUse {
                provider: AccountProvider::Claude,
                account: "own".into(),
                place: "native".into(),
            }),
            Stage::Reset => Some(Dialog::Reset {
                intent: ResetIntent {
                    provider: AccountProvider::Codex,
                    account: "login-one".into(),
                    place_id: "native".into(),
                    credit: "credit-one".into(),
                    identity: "synthetic".into(),
                    key: "synthetic:credit-one".into(),
                },
                name: "Studio backup".into(),
                title: "Full reset".into(),
                expires_at: Some(NOW),
            }),
            Stage::Race => Some(Dialog::Race {
                draft: place_draft(),
                message: "A chat on Claude started running after this page was read.".into(),
            }),
            _ => unreachable!("{stage:?} is not an accounts dialog"),
        };
        if let Some(dialog) = dialog {
            accounts
                .session
                .update(cx, |session, cx| session.open(dialog, cx));
        }
        accounts
    })
}

fn tile(local: bool) -> MachineTile {
    MachineTile {
        id: if local {
            MachineId::local()
        } else {
            MachineId("boreal".into())
        },
        name: if local { "Studio" } else { "Boreal" }.into(),
        address: if local { "This Mac" } else { "boreal.example" }.into(),
        local,
        connect_again: None,
        own: None,
    }
}

fn machines(stage: Stage, window: &mut Window, cx: &mut Context<Host>) -> Entity<MachinesPage> {
    let page = cx.new(|_| {
        MachinesPage::new(
            Rc::new(|| NOW),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        )
    });
    page.update(cx, |page, cx| {
        page.set_tiles(vec![tile(true), tile(false)], cx);
        page.update_panel(&MachineId::local(), |panel| panel.online = true, cx);
        match stage {
            Stage::MachineConfirm => {
                page.dialog = Some(MachineDialog::Confirm(ConfirmDialog {
                    title: "Remove Boreal?".into(),
                    body: "This Mac forgets Boreal. Pair it again to bring it back.".into(),
                    label: "Remove",
                    danger: true,
                    then: Confirmed::Disconnect(MachineId("boreal".into())),
                }))
            }
            Stage::MachineIdentity => page.edit_machine(&tile(true), window, cx),
            Stage::PairMachine => page.open_pair_machine(
                "Add a machine",
                "https://boreal.example/pair#code=SYNTHETIC",
                window,
                cx,
            ),
            Stage::PairDevice => page.open_pair_device(&tile(true), window, cx),
            Stage::PairDeviceCode => {
                page.open_pair_device(&tile(true), window, cx);
                page.pairing_created(
                    Ok(PairingCreated {
                        code: "ABCD".into(),
                        expires_at: NOW + 300_000,
                        link: "https://studio.example/pair#code=ABCD-SYNTHETIC".into(),
                        qr: None,
                    }),
                    cx,
                );
            }
            Stage::PairDeviceRemote => page.open_pair_device(&tile(false), window, cx),
            _ => unreachable!("{stage:?} is not a machine dialog"),
        }
    });
    page
}

fn background(stage: Stage, cx: &mut Context<Host>) -> Entity<BackgroundStops> {
    let home = serde_json::from_value(json!({
        "projectId": "p", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
        "session": { "id": "root", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "blocks": [],
            "backgroundTasks": ["pnpm dev"] }
    }))
    .expect("a synthetic home session");
    let stops = cx.new(|_| {
        let mut stops = BackgroundStops::new("root", true);
        stops.session(Some(&home));
        stops.projects(vec!["p".into()]);
        stops.agents(Vec::new());
        stops.active(Vec::new());
        stops
    });
    stops.update(cx, |stops, cx| {
        stops.ask(cx);
        if stage == Stage::BackgroundRefused {
            stops.confirm(cx);
            let id = stops.command_id().expect("a stop was sent");
            stops.answer(
                &id,
                StopAnswer::Refused("The machine refused to stop pnpm dev.".into()),
                cx,
            );
        }
    });
    stops
}

fn picker(cx: &mut Context<Host>) -> Entity<MachinePicker> {
    let picker = cx.new(|_| MachinePicker::default());
    picker.update(cx, |picker, cx| {
        picker.show(
            vec![
                MachineRow {
                    id: MachineId::local(),
                    name: "Studio".into(),
                    status: LinkState::Open,
                },
                MachineRow {
                    id: MachineId("boreal".into()),
                    name: "Boreal".into(),
                    status: LinkState::Connecting,
                },
            ],
            Some(MachineId::local()),
            cx,
        )
    });
    picker
}

pub fn stage(stage: Stage, window: &mut Window, cx: &mut Context<Host>) -> Host {
    Host(match stage {
        Stage::MachineConfirm
        | Stage::MachineIdentity
        | Stage::PairMachine
        | Stage::PairDevice
        | Stage::PairDeviceCode
        | Stage::PairDeviceRemote => machines(stage, window, cx).into(),
        Stage::BackgroundStop | Stage::BackgroundRefused => background(stage, cx).into(),
        Stage::MachinePicker => picker(cx).into(),
        _ => accounts(stage, cx).into(),
    })
}
