use gpui::{VisualTestContext, point, px, size};

pub fn bounds(cx: &mut VisualTestContext, label: &str) -> gpui::Bounds<gpui::Pixels> {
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

pub fn click(cx: &mut VisualTestContext, label: &str) {
    press_drawn(cx, PressQuery::Name(None, label));
}

pub fn click_role(cx: &mut VisualTestContext, role: &str, label: &str) {
    press_drawn(cx, PressQuery::Name(Some(role), label));
}

pub fn press(cx: &mut VisualTestContext, id: &str) {
    press_drawn(cx, PressQuery::Id(id));
}

pub fn press_debug(cx: &mut VisualTestContext, id: &'static str) {
    press_drawn(cx, PressQuery::Debug(id));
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

#[cfg(test)]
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
