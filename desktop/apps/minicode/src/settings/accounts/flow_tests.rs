use gpui::{AppContext, TestAppContext};
use minicode_app_client::accounts::{AccountCall, Dialog, Op, PlaceDraft};
use minicode_connection::minicode_protocol::accounts::{AccountProvider, AccountsMoveParams};

use super::AccountsPage;
use super::test_support::{edit_snapshot, labels, run};
use crate::settings::flow_tests::{Fixture, until};

struct ProviderCard(gpui::Entity<AccountsPage>);

impl gpui::Render for ProviderCard {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        gpui::div().size_full().child(self.0.clone())
    }
}

#[gpui::test]
fn a_place_picker_draws_destinations_as_rows_and_activates_the_chosen_one(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|_, cx| {
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    minicode_launch::testing::wait_for(
        cx,
        &minicode_ui::locator::Find::Id("account-actions-parked".into()),
        None,
        std::time::Duration::from_secs(20),
    );
    page.update(cx, |page, cx| {
        let login = page
            .view()
            .logins
            .into_iter()
            .find(|login| login.id == "parked")
            .expect("parked fixture login");
        let draft = PlaceDraft {
            to: String::new(),
            ..PlaceDraft::new(
                &page.view(),
                &login,
                minicode_app_client::rules::accounts::PlaceAction::Activate,
                page.f.snapshot.as_ref(),
            )
        };
        page.open_dialog(Dialog::Place(draft), cx);
    });
    let row = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id("account-destination-@pi".into()),
        None,
    )
    .expect("destination is a reachable row, not hidden in a dropdown");
    cx.simulate_click(row.bounds.center(), gpui::Modifiers::none());
    let confirm = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id("account-confirm".into()),
        Some(minicode_ui::locator::Target::Press),
    )
    .expect("the chosen destination enables Activate");
    cx.simulate_click(confirm.bounds.center(), gpui::Modifiers::none());
    let started = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        if !fixture.calls("accounts.activate").is_empty() {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "chosen destination is sent"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let calls = fixture.calls("accounts.activate");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["placeId"], "@pi");
}

#[gpui::test]
fn each_visible_provider_add_login_and_login_menu_opens_the_selected_account(
    cx: &mut TestAppContext,
) {
    use crate::settings::view::control_tests::{click, press};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    for provider in [
        AccountProvider::Claude,
        AccountProvider::Codex,
        AccountProvider::Opencode,
    ] {
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            AccountsPage::new(fixture.machine.clone(), provider, cx)
        });
        cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
        cx.simulate_a11y_activation();
        until(cx, "provider loaded", |cx| {
            page.read(cx).f.snapshot.is_some()
        });
        click(cx, "Add login");
        if provider != AccountProvider::Opencode {
            assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
            click(cx, "Setup token");
        }
        assert!(page.read_with(cx, |page, _| matches!(
            page.dialog(),
            Some(Dialog::Secret { account: None, .. })
        )));
        minicode_launch::testing::render_frame(cx);
        click(cx, "Cancel");
        assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
        let ids = page.read_with(cx, |page, _| {
            page.view()
                .logins
                .into_iter()
                .map(|login| login.id)
                .collect::<Vec<_>>()
        });
        for id in ids {
            let trigger = minicode_launch::testing::locate(
                cx,
                &minicode_ui::locator::Find::Id(format!("account-actions-{id}")),
                Some(minicode_ui::locator::Target::Press),
            )
            .expect("login action trigger");
            assert_eq!(
                trigger.bounds.size,
                gpui::size(gpui::px(28.), gpui::px(28.))
            );
            cx.update(|window, _| {
                let scale = window.scale_factor();
                let card = window
                    .painted_quads()
                    .into_iter()
                    .find(|quad| {
                        quad.corner_radii.top_left.0
                            == f32::from(minicode_theme::RADIUS_DESKTOP.md) * scale
                            && quad.bounds.size.width.0 > 100. * scale
                            && quad.bounds.contains(&gpui::point(
                                gpui::ScaledPixels(f32::from(trigger.bounds.center().x) * scale),
                                gpui::ScaledPixels(f32::from(trigger.bounds.center().y) * scale),
                            ))
                    })
                    .expect("login tile");
                assert_eq!(
                    f32::from(trigger.bounds.top()),
                    card.bounds.top().0 / scale + 14. + 1. - 4.
                );
            });
            press(cx, &format!("account-actions-{id}"));
            assert_eq!(page.read_with(cx, |page, _| page.menu.clone()), Some(id));
            minicode_launch::testing::render_frame(cx);
            cx.simulate_keystrokes("escape");
            assert!(page.read_with(cx, |page, _| page.menu.is_none()));
        }
        if provider != AccountProvider::Opencode {
            let before = fixture.calls("accounts.signin.start").len();
            click(cx, "Add login");
            cx.simulate_keystrokes("escape");
            minicode_launch::testing::render_frame(cx);
            assert!(cx.debug_bounds("account-add-menu-items").is_none());
            assert_eq!(
                cx.update(|window, _| minicode_ui::a11y::Tree::read(window)
                    .expect("reader")
                    .focused()
                    .map(|control| control.name)),
                Some("Add login".into())
            );
            click(cx, "Add login");
            click(cx, "Browser login");
            until(cx, "browser sign-in requested", |_| {
                fixture.calls("accounts.signin.start").len() > before
            });
            let calls = fixture.calls("accounts.signin.start");
            assert_eq!(
                calls.last().expect("sign-in request")["params"]["provider"],
                match provider {
                    AccountProvider::Claude => "claude",
                    AccountProvider::Codex => "codex",
                    _ => unreachable!(),
                }
            );
        }
    }
}

#[gpui::test]
fn provider_headers_keep_the_cards_round_corners_with_and_without_logins(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let page = cx.new(|cx| AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx));
    let (_, cx) = cx.add_window_view(|_, _| ProviderCard(page.clone()));
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    for empty in [false, true] {
        if empty {
            page.update(cx, |page, cx| {
                edit_snapshot(page, cx, |snapshot| {
                    snapshot.accounts.clear();
                    snapshot.places.clear();
                })
            });
        }
        minicode_launch::testing::render_frame(cx);
        cx.update(|window, _| {
            let header = window
                .painted_quads()
                .into_iter()
                .find(|quad| quad.background.as_solid().is_none())
                .expect("provider header gradient");
            let radius = f32::from(minicode_theme::RADIUS_DESKTOP.lg) * window.scale_factor();
            assert_eq!(header.corner_radii.top_left.0, radius);
            assert_eq!(header.corner_radii.top_right.0, radius);
            if empty {
                assert_eq!(header.corner_radii.bottom_left.0, radius);
                assert_eq!(header.corner_radii.bottom_right.0, radius);
            }
        });
    }
}

#[gpui::test]
fn an_empty_provider_has_only_its_header_without_a_blank_login_band(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let page =
        cx.new(|cx| AccountsPage::new(fixture.machine.clone(), AccountProvider::Opencode, cx));
    let (_, cx) = cx.add_window_view(|_, _| ProviderCard(page.clone()));
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            snapshot.accounts.clear();
            snapshot.places.clear();
        })
    });
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        let quads = window.painted_quads();
        let header = quads
            .iter()
            .find(|quad| quad.background.as_solid().is_none())
            .expect("provider header");
        let border = window.scale_factor();
        let card = quads
            .iter()
            .find(|quad| {
                (quad.bounds.size.width.0 - header.bounds.size.width.0 - 2. * border).abs() < 0.5
                    && quad.corner_radii.top_left.0 > 0.
            })
            .expect("provider card");
        assert_eq!(
            card.bounds.size.height.0,
            header.bounds.size.height.0 + 2. * border
        );
    });
    cx.simulate_a11y_activation();
    crate::settings::view::control_tests::click(cx, "Add login");
    assert!(page.read_with(cx, |page, _| matches!(
        page.dialog(),
        Some(Dialog::Secret { account: None, .. })
    )));
}

#[gpui::test]
fn unmanaged_providers_offer_a_locked_add_menu_but_no_token_mutation(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::click;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page.update(cx, |page, cx| {
        edit_snapshot(page, cx, |snapshot| {
            snapshot.manager.status =
                minicode_connection::minicode_protocol::accounts::ManagerState::Unmanaged
        })
    });
    cx.simulate_a11y_activation();
    click(cx, "Add login");
    assert!(cx.debug_bounds("account-add-menu-items").is_some());
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Label("Setup token".into()),
            Some(minicode_ui::locator::Target::Press)
        )
        .is_none()
    );
    let disabled = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Label("Setup token".into()),
        Some(minicode_ui::locator::Target::Surface),
    )
    .expect("disabled token choice stays visible");
    cx.simulate_click(disabled.bounds.center(), gpui::Modifiers::none());
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
    assert!(fixture.calls("accounts.addToken").is_empty());
}

#[gpui::test]
fn adding_a_named_token_saves_its_label_on_that_machine(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let page = cx.new(|cx| AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx));
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Secret {
                provider: AccountProvider::Claude,
                account: None,
            },
            cx,
        );
        page.token_name
            .update(cx, |field, cx| field.set_text("Work token", cx));
        page.secret.update(cx, |field, cx| {
            field.set_text(
                format!(
                    "{}-synthetic",
                    minicode_app_client::rules::accounts::CLAUDE_TOKEN_PREFIX
                ),
                cx,
            )
        });
        page.confirm(cx);
    });
    until(cx, "token label is saved and served", |cx| {
        let page = page.read(cx);
        assert!(page.error().is_none(), "named token: {:?}", page.error());
        !page.busy()
            && !page
                .f
                .jobs
                .any_running(AccountProvider::Claude, |op| matches!(op, Op::Label(_)))
            && page
                .view()
                .logins
                .iter()
                .any(|login| login.display_name("claude") == "Work token")
    });
    assert_eq!(fixture.calls("accounts.addToken").len(), 1);
    let labels = fixture.calls("settings.set");
    assert!(labels.iter().any(|call| {
        call["params"]["key"] == "accounts.labels"
            && call["params"]["value"]
                .as_object()
                .is_some_and(|labels| labels.values().any(|label| label == "Work token"))
    }));
}

#[cfg(target_os = "macos")]
#[test]
fn login_menu_items_reserve_their_icon_column_and_rename_the_selected_login() {
    use crate::settings::view::control_tests::{bounds, click, press};
    use gpui::PlatformTextSystem;
    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("shared Inter test font");
    let mut context = TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        std::sync::Arc::new(text),
    );
    let fixture = Fixture::new(&mut context);
    context.update(minicode_ui::field::bind_keys);
    context.update(minicode_ui::locator::start_locating);
    let (page, cx) = context.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    cx.simulate_a11y_activation();
    press(cx, "account-actions-parked");
    for label in ["Rename", "Activate", "Forget"] {
        let row = bounds(cx, label);
        let left = cx.update(|window, _| {
            let scale = window.scale_factor();
            window
                .painted_glyph_bounds()
                .iter()
                .filter_map(|glyph| {
                    let center = glyph.center();
                    row.contains(&gpui::point(
                        gpui::px(center.x.0 / scale),
                        gpui::px(center.y.0 / scale),
                    ))
                    .then_some(glyph.left().0 / scale)
                })
                .reduce(f32::min)
                .expect("menu item glyphs")
        });
        assert!(
            left > f32::from(row.left()) + 14. + 10.,
            "{label} has an icon before its text: {left}, {row:?}"
        );
    }
    click(cx, "Rename");
    assert!(page.read_with(
        cx,
        |page, _| matches!(page.dialog(), Some(Dialog::Name { account, .. }) if account == "parked")
    ));
    page.update(cx, |page, cx| {
        page.secret
            .update(cx, |field, cx| field.set_text("Renamed login", cx))
    });
    cx.simulate_keystrokes("enter");
    until(cx, "renamed login served", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.label.as_deref() == Some("Renamed login"))
    });
}

#[gpui::test]
fn disconnected_accounts_keep_the_snapshot_refuse_edits_and_reopen_the_machine_topics(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::accounts::AccountsParkParams;
    use minicode_connection::minicode_protocol::settings::{
        SettingKey, SettingsSet, SettingsSetParams,
    };
    let fixture = Fixture::new(cx);
    let page = cx.new(|cx| AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx));
    until(cx, "initial accounts", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    let faults = fixture.faults();
    faults.drop_link();
    until(cx, "accounts become read only", |cx| {
        !page.read(cx).f.online
    });
    fixture
        .sent
        .frames
        .lock()
        .expect("observed commands")
        .clear();
    page.update(cx, |page, cx| {
        assert!(page.f.snapshot.is_some());
        run(
            page,
            AccountCall::Park(AccountsParkParams {
                provider: AccountProvider::Claude,
                place_id: "default".into(),
                force: false,
                keep_running: false,
            }),
            cx,
        );
    });
    assert!(fixture.calls("accounts.park").is_empty());
    page.update(cx, |page, cx| {
        page.set_error(None, cx);
        page.session.update(cx, |session, cx| {
            session.store_token(
                AccountProvider::Claude,
                None,
                "synthetic-offline-token".into(),
                String::new(),
                cx,
            )
        });
    });
    assert!(
        page.read_with(cx, |page, _| page.error())
            .is_some_and(|error| error.contains("offline")),
        "an offline token submission explains why it cannot run"
    );
    assert!(fixture.calls("accounts.addToken").is_empty());
    page.update(cx, |page, cx| {
        page.set_error(None, cx);
        page.session.update(cx, |session, cx| {
            session.sign_in(
                AccountProvider::Claude,
                minicode_connection::minicode_protocol::accounts::SignInFlow::Code,
                None,
                cx,
            )
        });
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.error()).as_deref(),
        Some("This machine is offline. Reconnect before changing accounts."),
        "an offline sign-in start says why it did not start"
    );
    assert!(fixture.calls("accounts.signin.start").is_empty());
    let key = minicode_app_client::rules::accounts::account_label_key("demo");
    faults.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::AccountsLabels,
        value: serde_json::json!({key.clone():"Changed while offline"}),
    });
    faults.release_link();
    until(
        cx,
        "account settings reopen after the machine returns",
        |cx| {
            labels(page.read(cx), cx)
                .get(&key)
                .is_some_and(|name| name == "Changed while offline")
        },
    );
}

#[gpui::test]
fn the_auto_rotate_disclosure_can_exclude_a_login_on_its_machine(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (overview, cx) =
        cx.add_window_view(|_, cx| super::AccountsOverview::new(fixture.machine.clone(), cx));
    minicode_launch::testing::wait_for(
        cx,
        &minicode_ui::locator::Find::Id("rotation-expand-claude".into()),
        None,
        std::time::Duration::from_secs(20),
    );
    let click = |cx: &mut gpui::VisualTestContext, id: &str| {
        let target =
            minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None)
                .unwrap_or_else(|| panic!("{id} is reachable"));
        cx.simulate_click(target.bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, "rotation-expand-claude");
    click(cx, "rotation-login-parked");
    let started = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        let excluded = overview.read_with(cx, |overview, cx| {
            overview.pages[0]
                .read(cx)
                .f
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.rotation.as_ref())
                .is_some_and(|rotation| {
                    rotation
                        .excluded_account_ids
                        .iter()
                        .any(|id| id == "parked")
                })
        });
        if excluded {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "the machine must publish the excluded login"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let calls = fixture.calls("accounts.rotation.set");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["provider"], "claude");
    assert_eq!(calls[0]["params"]["accountId"], "parked");
    assert_eq!(calls[0]["params"]["included"], false);
    click(cx, "rotation-provider-claude");
    until(cx, "auto-rotate provider choice saved", |_| {
        fixture.calls("accounts.rotation.set").len() == 2
    });
    let calls = fixture.calls("accounts.rotation.set");
    assert_eq!(calls[1]["params"]["provider"], "claude");
    assert!(calls[1]["params"]["enabled"].is_boolean());
}

#[gpui::test]
fn moving_a_login_sends_one_request_and_updates_the_watched_places(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let page = cx.new(|cx| AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx));
    until(cx, "accounts snapshot", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page.update(cx, |page, cx| {
        run(
            page,
            AccountCall::Move(AccountsMoveParams {
                provider: AccountProvider::Claude,
                from_place_id: "default".into(),
                to_place_id: "@pi".into(),
                force: true,
            }),
            cx,
        );
    });
    until(cx, "synthetic login moves to the idle pi place", |cx| {
        let page = page.read(cx);
        assert!(page.error().is_none(), "setup failed: {:?}", page.error());
        !page.busy()
            && !page.running(&Op::Place("demo".into()))
            && page.f.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.places.iter().any(|place| {
                    place.id == "@pi"
                        && place
                            .login
                            .as_ref()
                            .is_some_and(|login| login.account_id == "demo")
                })
            })
    });
    fixture
        .sent
        .frames
        .lock()
        .expect("completed fixture setup")
        .clear();
    page.update(cx, |page, cx| {
        let call = AccountCall::Move(AccountsMoveParams {
            provider: AccountProvider::Claude,
            from_place_id: "@pi".into(),
            to_place_id: "default".into(),
            force: false,
        });
        run(page, call.clone(), cx);
        run(page, call, cx);
    });
    until(cx, "move refreshes both place assignments", |cx| {
        let page = page.read(cx);
        assert!(page.error().is_none(), "move failed: {:?}", page.error());
        !page.busy()
            && !page.running(&Op::Place("demo".into()))
            && page.f.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .places
                    .iter()
                    .any(|place| place.id == "@pi" && place.login.is_none())
                    && snapshot.places.iter().any(|place| {
                        place.id == "default"
                            && place
                                .login
                                .as_ref()
                                .is_some_and(|login| login.account_id == "demo")
                    })
            })
    });
    let calls = fixture.calls("accounts.move");
    assert_eq!(calls.len(), 1, "a repeated click cannot duplicate a move");
    assert_eq!(calls[0]["params"]["fromPlaceId"], "@pi");
    assert_eq!(calls[0]["params"]["toPlaceId"], "default");
}
