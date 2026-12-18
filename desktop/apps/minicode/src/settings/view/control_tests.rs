use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, size};

fn mount(cx: &mut TestAppContext) -> (Entity<SettingsView>, &mut VisualTestContext, Fixture) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let runtime = cx.read(|cx| {
        cx.global::<super::super::runtime::SettingsRuntime>()
            .clone()
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsView::new(
            vec![SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    (view, cx, fixture)
}

pub(crate) fn bounds(cx: &mut VisualTestContext, label: &str) -> gpui::Bounds<gpui::Pixels> {
    role_bounds(cx, None, label)
}

fn role_bounds(
    cx: &mut VisualTestContext,
    role: Option<&str>,
    label: &str,
) -> gpui::Bounds<gpui::Pixels> {
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .measurements()
    });
    let matches = controls
        .iter()
        .filter(|control| {
            control.control.name == label && role.is_none_or(|role| control.control.role == role)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matches.len(),
        1,
        "one visible control named {label}: {controls:?}"
    );
    let b = matches[0].bounds.map(|value| value as f32);
    gpui::Bounds::new(point(px(b[0]), px(b[1])), size(px(b[2]), px(b[3])))
}

pub(crate) fn click(cx: &mut VisualTestContext, label: &str) {
    press_drawn(cx, PressQuery::Name(None, label));
}

enum PressQuery<'a> {
    Name(Option<&'a str>, &'a str),
    Id(&'a str),
    Debug(&'static str),
}

fn press_drawn(cx: &mut VisualTestContext, query: PressQuery<'_>) {
    use minicode_ui::locator::{self, Find, Target};
    cx.update(|_, cx| {
        if !locator::locating(cx) {
            locator::start_locating(cx);
        }
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let debug = if let PressQuery::Debug(selector) = &query {
        minicode_launch::testing::render_frame(cx);
        Some(
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("drawn control {selector}")),
        )
    } else {
        None
    };
    let result = minicode_launch::testing::with_frame(cx, |frame, window, cx| {
        let target = match &query {
            PressQuery::Id(id) => locator::find(frame, &Find::Id((*id).into()), None)
                .cloned()
                .ok_or_else(|| format!("no drawn control with id {id}")),
            PressQuery::Debug(id) => {
                if let Some(found) = locator::find(frame, &Find::Id((*id).into()), None) {
                    Ok(found.clone())
                } else {
                    let controls = minicode_ui::a11y::Tree::read(window)
                        .expect("reader")
                        .measurements();
                    let found = controls.into_iter().find(|row| {
                        let b = row.bounds.map(|value| value as f32);
                        Some(gpui::Bounds::new(
                            point(px(b[0]), px(b[1])),
                            size(px(b[2]), px(b[3])),
                        )) == debug
                    });
                    found
                        .ok_or_else(|| format!("no accessible control at debug selector {id}"))
                        .and_then(|row| accessible_press(frame, row, window))
                }
            }
            PressQuery::Name(role, label) => {
                let controls = minicode_ui::a11y::Tree::read(window)
                    .expect("reader")
                    .measurements();
                let mut matches = controls
                    .into_iter()
                    .filter(|row| {
                        row.control.name == *label
                            && role.is_none_or(|role| row.control.role == role)
                    })
                    .collect::<Vec<_>>();
                if matches.len() != 1 {
                    Err(format!(
                        "expected one control named {label}, found {}: {matches:?}",
                        matches.len()
                    ))
                } else {
                    accessible_press(frame, matches.remove(0), window)
                }
            }
        };
        let target = target?;
        if target.target == Target::Surface {
            return Err(format!("{} is disabled or busy", target.label));
        }
        locator::press(&target, window, cx);
        Ok(())
    });
    result.unwrap_or_else(|error| panic!("target is not clickable: {error}"));
    cx.run_until_parked();
}

fn accessible_press(
    frame: &[minicode_ui::locator::Located],
    row: minicode_ui::a11y::MeasuredControl,
    window: &gpui::Window,
) -> Result<minicode_ui::locator::Located, String> {
    use minicode_ui::locator::{Located, Target};
    if !row.visible() {
        return Err(format!(
            "{} is clipped out of the current frame",
            row.control.name
        ));
    }
    let [x, y, width, height] = row.bounds.map(|value| px(value as f32));
    let [left, top, clip_width, clip_height] = row.clip.map(|value| px(value as f32));
    let bounds = gpui::Bounds::new(point(x, y), size(width, height)).intersect(&gpui::Bounds::new(
        point(left, top),
        size(clip_width, clip_height),
    ));
    if let Some(found) = frame.iter().find(|found| {
        found.label.as_ref() == row.control.name && found.bounds.contains(&bounds.center())
    }) {
        return Ok(found.clone());
    }
    let tree: serde_json::Value =
        serde_json::from_str(&window.debug_a11y_tree_json().expect("reader"))
            .expect("accessible frame");
    let clickable = tree["nodes"]
        .as_object()
        .expect("accessible nodes")
        .values()
        .any(|node| {
            node["accesskit_id"].as_str() == Some(row.id.as_str())
                && node["aria"]["on_action"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|action| action == "Click"))
        });
    if !clickable {
        return Err(format!(
            "{} {} has no click action",
            row.control.role, row.control.name
        ));
    }
    Ok(Located {
        target: Target::Press,
        id: Some(row.id.into()),
        label: row.control.name.into(),
        bounds,
    })
}

#[gpui::test]
fn providers_machine_picker_sits_with_the_page_heading(cx: &mut TestAppContext) {
    let (view, cx, fixture) = mount(cx);
    view.update(cx, |view, cx| {
        view.targets.push(SettingsTarget {
            name: "Remote fixture".into(),
            machine: Machine {
                machines: fixture.machine.machines.clone(),
                id: minicode_connection::machines::MachineId("fixture-remote".into()),
            },
        });
        view.select("clis".into(), cx);
    });
    minicode_launch::testing::render_frame(cx);
    let title = cx
        .debug_bounds("settings-page-heading")
        .expect("Providers heading");
    let picker = bounds(cx, "Machine: Synthetic machine");
    assert!(picker.left() > title.right());
    assert!((picker.center().y - title.center().y).abs() < px(5.));
    click(cx, "Machine: Synthetic machine");
    click(cx, "Remote fixture");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 1);
}

#[gpui::test]
fn chat_machine_picker_sits_with_the_page_heading_for_machine_held_sections(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mount(cx);
    cx.simulate_resize(size(px(1440.), px(1800.)));
    view.update(cx, |view, cx| {
        view.targets.push(SettingsTarget {
            name: "Remote fixture".into(),
            machine: Machine {
                machines: fixture.machine.machines.clone(),
                id: minicode_connection::machines::MachineId("fixture-remote".into()),
            },
        });
        view.select("chat".into(), cx);
    });
    let data = cx.update(|_, cx| {
        crate::settings::remaining::data::Data::shared(fixture.machine.clone(), cx)
    });
    until(
        cx,
        "chat settings and model catalogs settle before opening the picker",
        |cx| {
            data.read(cx).loaded
                && minicode_connection::model_catalogs::ModelCatalogs::read_shared(cx)
                    .and_then(|catalogs| catalogs.state(&fixture.machine.id, None))
                    .is_some_and(|state| {
                        state.settled(&minicode_app_client::rules::catalog::HARNESSES)
                    })
        },
    );
    minicode_launch::testing::render_frame(cx);
    let title = cx
        .debug_bounds("settings-page-heading")
        .expect("Chat heading");
    let picker = bounds(cx, "Machine: Synthetic machine");
    assert!(picker.left() > title.right());
    assert!((picker.center().y - title.center().y).abs() < px(5.));
    click(cx, "Machine: Synthetic machine");
    click(cx, "Remote fixture");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 1);
    click(cx, "Machine: Remote fixture");
    click(cx, "Synthetic machine");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 0);
}

pub(crate) fn click_role(cx: &mut VisualTestContext, role: &str, label: &str) {
    press_drawn(cx, PressQuery::Name(Some(role), label));
}

pub(crate) fn press(cx: &mut VisualTestContext, id: &str) {
    press_drawn(cx, PressQuery::Id(id));
}

pub(crate) fn press_debug(cx: &mut VisualTestContext, id: &'static str) {
    press_drawn(cx, PressQuery::Debug(id));
}

#[gpui::test]
fn every_visible_settings_navigation_button_opens_its_named_page(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mount(cx);
    for group in super::super::sections::GROUPS {
        for &(page, label) in group.sections {
            click(cx, label);
            view.read_with(cx, |view, _| assert_eq!(view.page(), page, "{label}"));
        }
    }
    click(cx, "Search settings");
    cx.simulate_input("Sounds");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(cx, |view, _| view.page().to_owned()),
        "general"
    );
    assert!(view.read_with(cx, |view, cx| view.search.read(cx).text().is_empty()));
    let dismissed = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = dismissed.clone();
    let _event =
        cx.update(|_, cx| cx.subscribe(&view, move |_, _: &Dismiss, _| observed.set(true)));
    click(cx, "Back");
    assert!(dismissed.get());
}

#[gpui::test]
fn general_visible_switches_save_their_local_or_machine_choice(cx: &mut TestAppContext) {
    use crate::settings::remaining::{
        data::Data,
        local::{Local, NOTES, QUICK_COMPOSER, SOUNDS},
    };
    let (view, cx, fixture) = mount(cx);
    view.update(cx, |view, cx| view.select("general".into(), cx));
    let data = cx.update(|_, cx| Data::shared(fixture.machine.clone(), cx));
    until(cx, "general settings loaded", |cx| data.read(cx).app_loaded);
    let store = view.read_with(cx, |view, _| view.store.clone());
    for (label, key) in [
        ("Sounds", SOUNDS),
        ("Notes", NOTES),
        ("Quick composer", QUICK_COMPOSER),
    ] {
        let before = Local::load(&store);
        click(cx, label);
        assert_eq!(
            store.borrow().get(key),
            Some("0"),
            "{label} starts enabled and saves off"
        );
        click(cx, label);
        let after = Local::load(&store);
        assert_eq!(
            (after.sounds, after.notes, after.quick_composer),
            (before.sounds, before.notes, before.quick_composer)
        );
    }
    let before = data.read_with(cx, |data, _| data.values().app.notifications_enabled);
    click(cx, "Notifications");
    until(cx, "notification choice served", |cx| {
        let data = data.read(cx);
        data.values().app.notifications_enabled != before
            && !data.disabled("notifications.enabled", cx)
    });
}

#[gpui::test]
fn appearance_visible_sliders_swatches_glass_and_restore_persist_their_changes(
    cx: &mut TestAppContext,
) {
    let (view, cx, _fixture) = mount(cx);
    view.update(cx, |view, cx| view.select("appearance".into(), cx));
    let page = view.read_with(cx, |view, _| view.appearance.clone().expect("appearance"));
    for label in [
        "Hue",
        "Saturation",
        "Background lightness",
        "Sidebar opacity",
        "Blur radius",
    ] {
        let before = page.read_with(cx, |page, _| {
            serde_json::to_value(&page.prefs).expect("preferences")
        });
        let track = bounds(cx, label);
        cx.simulate_click(
            point(track.left() + track.size.width * 0.7, track.center().y),
            Modifiers::none(),
        );
        let after = page.read_with(cx, |page, _| {
            serde_json::to_value(&page.prefs).expect("preferences")
        });
        assert_ne!(before, after, "{label} changes its preference");
    }
    for label in ["Blue", "Violet", "Pink", "Red", "Amber", "Green", "Default"] {
        let before = page.read_with(cx, |page, _| page.prefs.accent.clone());
        click(cx, label);
        let after = page.read_with(cx, |page, _| page.prefs.accent.clone());
        assert_ne!(before, after, "{label} selects its accent");
    }
    click(cx, "Custom color");
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Label("Hex color".into()),
            None
        )
        .is_some()
    );
    cx.simulate_keystrokes("escape");
    let before = page.read_with(cx, |page, _| page.prefs.body_glass);
    click(cx, "Main pane glass");
    assert_ne!(page.read_with(cx, |page, _| page.prefs.body_glass), before);
    click(cx, "Restore defaults");
    let store = view.read_with(cx, |view, _| view.store.clone());
    assert_eq!(
        super::super::appearance::Preferences::load(&store.borrow()).expect("saved defaults"),
        super::super::appearance::Preferences::default()
    );
}

mod pointer_tests {
    use super::{click, click_role, press, press_debug};
    use gpui::{
        Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Role,
        StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext, Window, div,
        prelude::FluentBuilder, px,
    };
    use minicode_ui::a11y::Named;

    struct MovingControl {
        disabled: bool,
        moved: bool,
        clicks: usize,
    }

    impl Render for MovingControl {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        cx.spawn(async move |control, cx| {
                            let _ = control.update(cx, |control, cx| {
                                control.moved = true;
                                cx.notify();
                            });
                        })
                        .detach();
                    }),
                )
                .child(
                    div()
                        .id("moving-control")
                        .debug_selector(|| "moving-control".into())
                        .named(Role::Button, "Moving control")
                        .mt(px(if self.moved { 40. } else { 0. }))
                        .w(px(100.))
                        .h(px(20.))
                        .children(minicode_ui::locator::locator(
                            cx,
                            if self.disabled {
                                minicode_ui::locator::Target::Surface
                            } else {
                                minicode_ui::locator::Target::Press
                            },
                            Some("moving-control".into()),
                            "Moving control".into(),
                        ))
                        .when(!self.disabled, |control| {
                            control.on_click(cx.listener(|control, _, _, _| control.clicks += 1))
                        }),
                )
        }
    }

    fn mount(
        cx: &mut TestAppContext,
        disabled: bool,
    ) -> (Entity<MovingControl>, &mut VisualTestContext) {
        cx.update(minicode_ui::locator::start_locating);
        let (control, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            MovingControl {
                disabled,
                moved: false,
                clicks: 0,
            }
        });
        cx.simulate_a11y_activation();
        (control, cx)
    }

    const PRESSES: [fn(&mut VisualTestContext); 4] = [
        |cx| press(cx, "moving-control"),
        |cx| click(cx, "Moving control"),
        |cx| click_role(cx, "Button", "Moving control"),
        |cx| press_debug(cx, "moving-control"),
    ];

    #[gpui::test]
    fn pointer_helpers_finish_the_click_before_queued_layout_moves_the_control(
        cx: &mut TestAppContext,
    ) {
        let (control, cx) = mount(cx, false);
        for (index, press) in PRESSES.into_iter().enumerate() {
            control.update(cx, |control, cx| {
                control.moved = false;
                control.clicks = 0;
                cx.notify();
            });
            press(cx);
            assert!(
                control.read_with(cx, |control, _| control.moved),
                "helper {index} ran the queued layout change"
            );
            assert_eq!(
                control.read_with(cx, |control, _| control.clicks),
                1,
                "helper {index} delivered the click"
            );
        }
    }

    #[gpui::test]
    fn pointer_helpers_reject_disabled_targets_before_sending_pointer_events(
        cx: &mut TestAppContext,
    ) {
        let (control, cx) = mount(cx, true);
        for (index, press) in PRESSES.into_iter().enumerate() {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| press(cx)));
            assert!(
                result.is_err(),
                "helper {index} must reject a disabled target"
            );
            assert!(
                !control.read_with(cx, |control, _| control.moved),
                "helper {index} must send no pointer event"
            );
            assert_eq!(control.read_with(cx, |control, _| control.clicks), 0);
        }
    }
}
