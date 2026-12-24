use super::*;
use crate::composer::pill::PILL;
use crate::model_picker::MODEL_BUTTON;

fn text_bounds(
    composer: &Entity<Composer>,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<gpui::Pixels> {
    composer
        .read_with(cx, |composer, cx| composer.field.read(cx).text_bounds())
        .expect("the field drew")
}

fn field_focused(composer: &Entity<Composer>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| composer.read(cx).field.focus_handle(cx).is_focused(window))
}

#[cfg(target_os = "macos")]
fn placeholder_glyphs(composer: &Entity<Composer>, cx: &mut VisualTestContext) -> Vec<[f32; 4]> {
    let field = text_bounds(composer, cx);
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_glyph_bounds()
            .into_iter()
            .filter(|glyph| {
                let center = glyph.center();
                field.contains(&gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)))
            })
            .map(|glyph| {
                [
                    glyph.origin.x.0,
                    glyph.origin.y.0,
                    glyph.size.width.0,
                    glyph.size.height.0,
                ]
            })
            .collect()
    })
}

fn started_and_blurred(cx: &mut TestAppContext) -> (Entity<Composer>, &mut VisualTestContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "blocks": [{ "id": "u", "role": "user", "text": "Started" }] }),
        cx,
    );
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    let composer = composer(&host, cx);
    assert!(!field_focused(&composer, cx));
    (composer, cx)
}

#[gpui::test]
fn the_placeholder_stays_put_when_a_click_focuses_the_empty_field(cx: &mut TestAppContext) {
    let (composer, cx) = started_and_blurred(cx);
    let before = text_bounds(&composer, cx);
    let frame = cx.debug_bounds("composer").expect("the composer drew");
    let pill = cx.debug_bounds(PILL).expect("the pill drew");
    cx.simulate_click(
        before.origin + gpui::point(px(40.), px(8.)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(field_focused(&composer, cx));
    assert_eq!(text_bounds(&composer, cx), before);
    assert_eq!(
        cx.debug_bounds("composer"),
        Some(frame),
        "a click moved the composer"
    );
    assert_eq!(cx.debug_bounds(PILL), Some(pill), "a click moved the pill");
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("composer"),
        Some(frame),
        "blur moved the composer"
    );
    assert_eq!(text_bounds(&composer, cx), before, "blur moved the text");
}

#[gpui::test]
fn opening_the_model_card_and_typing_never_move_the_composer(cx: &mut TestAppContext) {
    let (composer, cx) = started_and_blurred(cx);
    let frame = cx.debug_bounds("composer").expect("the composer drew");
    let pill = cx.debug_bounds(PILL).expect("the pill drew");
    if let Some(button) = cx.debug_bounds(MODEL_BUTTON) {
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("composer"),
            Some(frame),
            "the card moved the composer"
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        let field = composer.read(cx).field.focus_handle(cx);
        window.focus(&field, cx);
    });
    cx.simulate_input("short");
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds(PILL),
        Some(pill),
        "typing one line moved the pill"
    );
}

#[gpui::test]
fn a_click_in_the_fields_padding_focuses_it_as_reacts_padded_textarea(cx: &mut TestAppContext) {
    let (composer, cx) = started_and_blurred(cx);
    let field = text_bounds(&composer, cx);
    cx.simulate_click(
        gpui::point(field.left() + px(40.), field.top() - px(6.)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(field_focused(&composer, cx), "the padding above the text");
    cx.update(|window, cx| window.blur(cx));
    cx.simulate_click(
        gpui::point(field.left() + px(40.), field.bottom() + px(10.)),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(field_focused(&composer, cx), "the padding below the text");
    assert_eq!(text_bounds(&composer, cx), field);
}

#[cfg(target_os = "macos")]
#[test]
fn every_composer_press_preserves_placeholder_geometry_at_wrapping_and_fractional_widths() {
    use gpui::{PlatformTextSystem, TestDispatcher};
    use std::sync::Arc;

    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("Inter test font");
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
    let (host, cx) = open(None, &mut app);
    follow(
        &host,
        false,
        serde_json::json!({
            "cwd": "/work", "branch": "main", "model": "claude:opus-5-5",
            "blocks": [{"id": "u", "role": "user", "text": "Started"}]
        }),
        cx,
    );
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| {
        composer.set_project(
            Some(crate::project_picker::PickerProject {
                path: "/work".into(),
                label: "work".into(),
                mark: crate::project_picker::plain_mark("/work"),
                listed: true,
            }),
            cx,
        )
    });
    let machine = composer.read_with(cx, |composer, _| composer.machine.clone());
    let catalog = serde_json::from_value(serde_json::json!({
        "models": {"claude": [{"id": "claude:opus-5-5", "harness": "claude", "name": "Claude Opus 5.5", "settings": [
            {"id": "effort", "label": "Effort", "kind": "select", "value": "low", "options": [{"value": "low", "label": "Low"}, {"value": "high", "label": "High"}]}
        ]}]}, "errors": {}
    })).expect("catalog");
    cx.update(|_, cx| {
        cx.set_global(crate::settings::remaining::local::Local {
            notes: true,
            sounds: false,
            suppress_async_ask_notices: false,
            quick_composer: false,
            diff_viewer: "editor".into(),
            follow_up: "queue".into(),
            undo_send: false,
            reveal_unsupported_files: false,
        });
        minicode_connection::model_catalogs::ModelCatalogs::shared(cx).update(
            cx,
            |catalogs, cx| {
                catalogs.set_state(
                    &machine.machines,
                    &machine.id,
                    Some("p"),
                    minicode_app_client::rules::models::ModelCatalogState::default()
                        .read(
                            minicode_connection::minicode_protocol::HarnessId::new("claude"),
                            &catalog,
                        )
                        .expect("ready catalog"),
                    cx,
                );
            },
        );
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    for scale in [1., 1.5, 2.] {
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked();
        for width in [260., 320., 480., 480.5, 640., 1024.] {
            host.update(cx, |host, cx| {
                host.width = px(width);
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.blur(cx));
            cx.run_until_parked();
            let before = text_bounds(&composer, cx);
            for selector in [
                "composer-plus",
                "composer-model",
                crate::access_picker::ACCESS_PICKER,
            ] {
                if width < 640.
                    && matches!(
                        selector,
                        "composer-model" | crate::access_picker::ACCESS_PICKER
                    )
                {
                    continue;
                }
                let bounds = cx
                    .debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{selector} is drawn"));
                let before_glyphs = placeholder_glyphs(&composer, cx);
                assert!(
                    !before_glyphs.is_empty(),
                    "Core Text paints the placeholder"
                );
                cx.simulate_mouse_down(
                    bounds.center(),
                    gpui::MouseButton::Left,
                    gpui::Modifiers::none(),
                );
                cx.run_until_parked();
                assert_eq!(
                    text_bounds(&composer, cx),
                    before,
                    "{selector} press at {width}"
                );
                assert_eq!(
                    placeholder_glyphs(&composer, cx),
                    before_glyphs,
                    "{selector} glyphs on press at {width}"
                );
                cx.simulate_mouse_up(
                    bounds.center(),
                    gpui::MouseButton::Left,
                    gpui::Modifiers::none(),
                );
                cx.run_until_parked();
                assert_eq!(
                    text_bounds(&composer, cx),
                    before,
                    "{selector} release at {width}"
                );
                cx.simulate_keystrokes("escape");
                cx.run_until_parked();
                for _ in 0..3 {
                    cx.update(|window, cx| window.simulate_next_frame(cx));
                    cx.run_until_parked();
                    assert_eq!(
                        text_bounds(&composer, cx),
                        before,
                        "{selector} later frame at {width}"
                    );
                }
            }
            let blurred_glyphs = placeholder_glyphs(&composer, cx);
            cx.simulate_click(
                before.origin + gpui::point(px(10.), px(8.)),
                gpui::Modifiers::none(),
            );
            cx.run_until_parked();
            assert!(field_focused(&composer, cx), "the field focuses at {width}");
            assert_eq!(text_bounds(&composer, cx), before, "focus at {width}");
            assert_eq!(
                placeholder_glyphs(&composer, cx),
                blurred_glyphs,
                "focused glyphs at {width}, scale {scale}"
            );
            cx.update(|window, cx| window.blur(cx));
            cx.run_until_parked();
            assert_eq!(text_bounds(&composer, cx), before, "blur at {width}");
            assert_eq!(
                placeholder_glyphs(&composer, cx),
                blurred_glyphs,
                "blurred glyphs at {width}, scale {scale}"
            );
        }
    }
}
