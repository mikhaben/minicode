use gpui::{TestAppContext, VisualTestContext};
use jiff::tz::TimeZone;
use minibot_native::machines::{MachineTile, MachinesPage};
use minibot_native::this_app::{
    DEFAULT_NAME, IDENTITY_FILE, ThisApp, parse_identity, peer_identity,
};
use minicode_app_client::rules::machines::MachineIdentityChange;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::auth::{DeviceIdentity, DeviceView};
use minicode_platform::date::SystemDateText;
use minicode_theme::MiniMode;
use serde_json::json;
use std::rc::Rc;

fn renamed(name: &str) -> MachineIdentityChange {
    MachineIdentityChange {
        name: Some(name.into()),
        icon: Some("laptop".into()),
    }
}

#[test]
fn a_fresh_install_pairs_unstamped_under_the_default_name_and_a_saved_name_survives_a_restart() {
    let root = tempfile::tempdir().expect("a scratch data root");
    let fresh = ThisApp::load(root.path());
    let pairing = peer_identity(fresh.identity());
    assert_eq!(
        (pairing.name.as_str(), pairing.updated_at),
        (DEFAULT_NAME, 0)
    );

    let mut app = fresh;
    app.save(&renamed("Studio app"), 1_700_000_000_000)
        .expect("a valid name saves");
    let restarted = ThisApp::load(root.path());
    assert_eq!(
        restarted.identity(),
        &DeviceIdentity {
            name: "Studio app".into(),
            icon: Some("laptop".into()),
            updated_at: 1_700_000_000_000,
        }
    );
}

#[test]
fn a_machines_newer_copy_is_adopted_and_an_older_one_ignored() {
    let root = tempfile::tempdir().expect("a scratch data root");
    let mut app = ThisApp::load(root.path());
    app.save(&renamed("Mine"), 2_000).expect("saved");
    let older = DeviceIdentity {
        name: "Old".into(),
        icon: None,
        updated_at: 1_000,
    };
    assert_eq!(app.adopt(&older), None);
    let newer = DeviceIdentity {
        name: "Renamed there".into(),
        icon: None,
        updated_at: 3_000,
    };
    assert_eq!(
        app.adopt(&newer).map(|kept| kept.name),
        Some("Renamed there".into())
    );
    assert_eq!(ThisApp::load(root.path()).identity().name, "Renamed there");
}

#[test]
fn a_stored_identity_with_no_name_or_an_unknown_icon_is_not_sent_as_is() {
    assert_eq!(parse_identity("not json").name, DEFAULT_NAME);
    assert_eq!(
        parse_identity(r#"{"name":"  ","updatedAt":5}"#).name,
        DEFAULT_NAME
    );
    let odd_icon = parse_identity(r#"{"name":"Desk","icon":"spaceship","updatedAt":5}"#);
    assert_eq!((odd_icon.name.as_str(), odd_icon.icon), ("Desk", None));
    assert!(IDENTITY_FILE.ends_with(".json"));
}

fn device(id: &str, name: &str) -> DeviceView {
    serde_json::from_value(json!({
        "deviceId": id, "name": name, "kind": "desktop", "app": "minibot",
        "createdAt": 1, "lastSeenAt": 0
    }))
    .expect("a synthetic device")
}

fn page<'a>(
    cx: &'a mut TestAppContext,
    root: &std::path::Path,
) -> (gpui::Entity<MachinesPage>, &'a mut VisualTestContext) {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    let app = ThisApp::load(root);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
        cx.set_global(app);
    });
    let (page, cx) = cx.add_window_view(|_, _| {
        MachinesPage::new(
            Rc::new(|| 1_800_000_000_000),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        )
    });
    let remote = MachineId("studio".into());
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.set_tiles(
                vec![
                    MachineTile {
                        id: MachineId::local(),
                        name: "This Mac".into(),
                        address: "This Mac".into(),
                        local: true,
                        connect_again: None,
                        own: None,
                    },
                    MachineTile {
                        id: remote.clone(),
                        name: "Studio".into(),
                        address: "studio.local".into(),
                        local: false,
                        connect_again: None,
                        own: Some("me".into()),
                    },
                ],
                cx,
            );
            page.update_panel(
                &remote,
                |panel| {
                    panel.online = true;
                    panel.devices = Some(vec![device("me", "Mini Mac"), device("other", "Pocket")]);
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    (page, cx)
}

#[gpui::test]
fn this_mac_shows_the_app_build_and_identity_and_a_paired_machine_marks_this_app(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("a scratch data root");
    let (page, cx) = page(cx, root.path());
    assert!(cx.debug_bounds("about-app-build").is_some());
    assert!(cx.debug_bounds("edit-app").is_some());
    assert!(cx.debug_bounds("this-app").is_none());

    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.selected = Some(MachineId("studio".into()));
            cx.notify();
        })
    });
    cx.run_until_parked();
    let marker = cx
        .debug_bounds("this-app")
        .expect("this app's row is marked");
    let own = cx.debug_bounds("device-me").expect("this app's row");
    let other = cx
        .debug_bounds("device-other")
        .expect("another device's row");
    assert!(own.contains(&marker.center()));
    assert!(!other.contains(&marker.center()));
    assert!(cx.debug_bounds("about-app-build").is_none());
}
