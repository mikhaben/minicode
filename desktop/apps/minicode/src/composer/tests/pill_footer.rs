use super::*;
use crate::composer::footer::{COMPOSER_FOOTER, FOOTER_DIVIDER};
use crate::composer::pill::PILL;
use crate::model_picker::{CARD_FAST, CARD_MODEL, MODEL_BUTTON, MODEL_CARD, MODEL_NAME};
use minicode_ui::a11y::{Control, Tree};
use minicode_ui::effort_rail::{EFFORT_FILL, EFFORT_RAIL, EFFORT_THUMB};

pub(super) fn controls(cx: &mut VisualTestContext) -> Vec<Control> {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("a reader tree")
        .controls()
}

fn bounds(id: &'static str, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"))
}

pub(super) fn click(id: &'static str, cx: &mut VisualTestContext) {
    let center = bounds(id, cx).center();
    cx.simulate_click(center, gpui::Modifiers::none());
    cx.run_until_parked();
}

const OPUS: &str = "Claude Opus 5.5";

fn catalog(name: &str) -> minicode_connection::minicode_protocol::sessions::HostModelCatalog {
    serde_json::from_value(serde_json::json!({
        "models": {"claude": [{
            "id": "claude:opus-5-5", "harness": "claude", "name": name,
            "settings": [
                {"id": "effort", "label": "Effort", "kind": "select", "value": "high", "options": [
                    {"value": "low", "label": "Low"}, {"value": "medium", "label": "Medium"},
                    {"value": "high", "label": "High"}, {"value": "xhigh", "label": "Extra High"},
                    {"value": "max", "label": "Max"}, {"value": "ultracode", "label": "Ultracode"},
                    {"value": "ultrathink", "label": "Ultrathink"}
                ]},
                {"id": "fast", "label": "Fast mode", "kind": "select", "value": "false", "options": [
                    {"value": "false", "label": "Off"}, {"value": "true", "label": "On"}
                ]},
                {"id": "context", "label": "Context window", "kind": "select", "value": "200k", "options": [
                    {"value": "200k", "label": "200K"}, {"value": "1m", "label": "1M"}
                ]}
            ]
        }]},
        "errors": {}
    }))
    .expect("a catalog")
}

fn publish_catalog(machine: &Machine, name: &str, cx: &mut gpui::App) {
    use minicode_app_client::rules::models::ModelCatalogState;
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_connection::model_catalogs::ModelCatalogs;
    let catalog = catalog(name);
    ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
        catalogs.set_state(
            &machine.machines,
            &machine.id,
            Some("p"),
            ModelCatalogState::default()
                .read(HarnessId::new("claude"), &catalog)
                .expect("a read catalog"),
            cx,
        )
    });
}

fn card_models_ready(host: &Entity<Host>, name: &str, cx: &mut VisualTestContext) {
    let machine = composer(host, cx).read_with(cx, |composer, _| composer.machine.clone());
    cx.update(|_, cx| publish_catalog(&machine, name, cx));
    cx.run_until_parked();
}

pub(super) fn started(
    fast: bool,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    started_at("high", fast, cx)
}

fn started_at<'a>(
    effort: &str,
    fast: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<Host>, &'a mut VisualTestContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({
            "model": "claude:opus-5-5",
            "modelSettings": { "effort": effort, "fast": if fast { "true" } else { "false" } },
            "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
        }),
        cx,
    );
    card_models_ready(&host, OPUS, cx);
    host.update(cx, |host, cx| {
        host.width = px(720.);
        cx.notify();
    });
    cx.run_until_parked();
    (host, cx)
}

#[gpui::test]
fn an_empty_draft_is_one_pill_with_plus_at_the_left_and_a_round_send_at_the_right(
    cx: &mut TestAppContext,
) {
    let (_host, cx) = started(false, cx);
    let pill = bounds(PILL, cx);
    let plus = bounds("composer-plus", cx);
    let send = bounds("composer-send", cx);
    assert!(pill.contains(&plus.center()) && pill.contains(&send.center()));
    assert!(plus.right() < send.left());
    assert_eq!(send.size.width, send.size.height, "send is square");
    assert_eq!(send.size.width, px(ACTION_SIZE));
    let radius = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                let center = quad.bounds.center();
                send.contains(&gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)))
                    && (quad.bounds.size.width.0 / scale - ACTION_SIZE).abs() < 0.5
            })
            .map(|quad| quad.corner_radii.top_left.0 / scale)
            .next()
    });
    assert!(
        radius.is_some_and(|radius| (radius - ACTION_SIZE / 2.).abs() < 0.5),
        "send paints as a circle, a corner radius of half its {ACTION_SIZE} pt side, not {radius:?}"
    );
    assert!(
        (plus.center().y - send.center().y).abs() < px(1.),
        "one row"
    );
}

#[gpui::test]
fn a_second_line_moves_the_text_above_plus_and_send(cx: &mut TestAppContext) {
    let (host, cx) = started(false, cx);
    composer(&host, cx).update(cx, |composer, cx| composer.set_text("one\ntwo", cx));
    cx.run_until_parked();
    let field = composer(&host, cx)
        .read_with(cx, |composer, cx| composer.field.read(cx).text_bounds())
        .expect("the field drew");
    let plus = bounds("composer-plus", cx);
    assert!(
        field.bottom() <= plus.top(),
        "text {field:?} above plus {plus:?}"
    );
}

#[gpui::test]
fn a_working_agent_turns_the_round_send_into_stop(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        true,
        serde_json::json!({ "model": "claude:opus-5-5" }),
        cx,
    );
    let pill = bounds(PILL, cx);
    let stop = bounds("composer-stop", cx);
    assert!(pill.contains(&stop.center()));
    assert_eq!(stop.size.width, stop.size.height);
}

#[gpui::test]
fn the_footer_under_the_pill_holds_the_model_button_access_and_no_toolbar_inside(
    cx: &mut TestAppContext,
) {
    let (_host, cx) = started(false, cx);
    let pill = bounds(PILL, cx);
    let footer = bounds(COMPOSER_FOOTER, cx);
    assert!(
        footer.top() >= pill.bottom(),
        "the footer sits under the pill"
    );
    for id in [MODEL_BUTTON, crate::access_picker::ACCESS_PICKER] {
        let control = bounds(id, cx);
        assert!(
            footer.contains(&control.center()),
            "{id} lives in the footer"
        );
        assert!(!pill.contains(&control.center()), "{id} left the pill");
    }
    let drawn = controls(cx);
    assert!(
        drawn
            .iter()
            .any(|control| control.role == "Button" && control.name.starts_with("Opus 5.5, High")),
        "{drawn:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn fast_on_puts_a_filled_amber_bolt_on_the_footer_model_button() {
    use gpui::frame_stats;
    use minicode_launch::headless::Capture;
    use std::cell::RefCell;
    let runtime = minicode_connection::runtime().expect("runtime");
    let root = tempfile::tempdir().expect("isolated settings");
    let sprites = Rc::new(RefCell::new(Vec::new()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let sprites = sprites.clone();
        move |scene, _, scale, _, _| {
            *sprites.borrow_mut() = scene
                .monochrome_sprites
                .iter()
                .filter(|sprite| frame_stats::is_svg_tile(sprite.tile))
                .map(|sprite| {
                    let center = sprite.bounds.center();
                    (
                        gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)),
                        sprite.color,
                        sprite.bounds,
                    )
                })
                .collect::<Vec<_>>();
        }
    });
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        minicode_ui::locator::start_locating(cx);
    });
    let handle = runtime.handle().clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        publish_catalog(&machine, OPUS, cx);
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        composer.update(cx, |composer, cx| {
            composer.follow_session(
                &host_session(
                    false,
                    serde_json::json!({
                        "model": "claude:opus-5-5",
                        "modelSettings": { "effort": "high", "fast": "true" },
                        "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
                    }),
                ),
                cx,
            )
        });
        PaintHost(composer)
    });
    capture.settle("fast");
    frame_stats::stop_observing_draws();
    let needs = capture.app().update(|cx| minicode_ui::theme(cx).needs);
    let button = capture
        .app()
        .update(|cx| {
            minicode_ui::locator::located(cx)
                .iter()
                .find(|located| located.id.as_deref() == Some(MODEL_BUTTON))
                .map(|located| located.bounds)
        })
        .expect("the footer model button is drawn");
    let bolt = sprites
        .borrow()
        .iter()
        .find(|(center, color, _)| button.contains(center) && *color == needs)
        .map(|(_, _, bounds)| *bounds);
    let bolt = bolt.unwrap_or_else(|| {
        panic!("Fast on must paint a bolt in the needs amber inside the model button {button:?}")
    });
    let window = capture.app().update(|cx| cx.windows()[0]);
    let image = capture
        .app()
        .capture_screenshot(window)
        .expect("the Metal headless renderer draws the composer");
    let amber = gpui::Rgba::from(needs);
    let near = |channel: u8, of: f32| (f32::from(channel) - of * 255.).abs() <= AMBER_TOLERANCE;
    let (left, top) = (bolt.origin.x.0 as u32, bolt.origin.y.0 as u32);
    let (wide, tall) = (bolt.size.width.0 as u32, bolt.size.height.0 as u32);
    let inked = (left..left + wide)
        .flat_map(|x| (top..top + tall).map(move |y| (x, y)))
        .filter(|(x, y)| {
            let pixel = image.get_pixel(*x, *y).0;
            near(pixel[0], amber.r) && near(pixel[1], amber.g) && near(pixel[2], amber.b)
        })
        .count();
    let share = inked as f32 / (wide * tall) as f32;
    assert!(
        share >= FILLED_BOLT_SHARE,
        "Fast on draws the filled bolt: amber covers {share:.3} of its {wide}x{tall} box"
    );
}

#[cfg(target_os = "macos")]
const AMBER_TOLERANCE: f32 = 48.;
#[cfg(target_os = "macos")]
const FILLED_BOLT_SHARE: f32 = 0.18;

#[cfg(target_os = "macos")]
struct PaintHost(Entity<Composer>);

#[cfg(target_os = "macos")]
impl Render for PaintHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(720.)).child(self.0.clone())
    }
}

#[gpui::test]
fn the_model_card_opens_above_its_button_with_fast_effort_and_context_rows(
    cx: &mut TestAppContext,
) {
    let (_host, cx) = started(false, cx);
    let button = bounds(MODEL_BUTTON, cx);
    click(MODEL_BUTTON, cx);
    let card = bounds(MODEL_CARD, cx);
    assert!(
        card.bottom() <= button.top(),
        "the card opens above the button"
    );
    let name = bounds(CARD_MODEL, cx);
    let fast = bounds(CARD_FAST, cx);
    assert!(name.right() <= fast.left(), "name left, Fast right");
    assert!(cx.debug_bounds(EFFORT_RAIL).is_some());
    assert!(cx.debug_bounds("composer-card-context").is_some());
    let drawn = controls(cx);
    assert!(
        drawn.contains(&Control::new("Switch", "Fast mode")),
        "{drawn:?}"
    );
    assert!(
        drawn.contains(&Control::new("Slider", "Effort: High")),
        "{drawn:?}"
    );
    let access = bounds(crate::access_picker::ACCESS_PICKER, cx);
    assert!(
        !card.contains(&access.center()),
        "access is not in the card"
    );
}

#[gpui::test]
fn a_fast_click_strikes_before_the_machine_confirms_the_setting(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    click(CARD_FAST, cx);
    assert!(cx.debug_bounds("composer-fast-strike").is_some());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(220));
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("composer-fast-strike").is_none());
}

#[gpui::test]
fn the_model_card_insets_its_name_fast_switch_and_last_row_by_the_card_inset(
    cx: &mut TestAppContext,
) {
    use minicode_ui::menu::picker::CARD_INSET;
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    let card = bounds(MODEL_CARD, cx);
    let name = bounds(CARD_MODEL, cx);
    let fast = bounds(CARD_FAST, cx);
    let last = bounds("composer-card-context", cx);
    let sides = [
        ("top", name.top() - card.top()),
        ("left", name.left() - card.left()),
        ("right", card.right() - fast.right()),
        ("bottom", card.bottom() - last.bottom()),
    ];
    for (side, inset) in sides {
        assert_eq!(
            inset, CARD_INSET,
            "{side}: {card:?} {name:?} {fast:?} {last:?}"
        );
    }
    let rail = bounds(EFFORT_RAIL, cx);
    assert_eq!(
        rail.left() - card.left(),
        CARD_INSET,
        "the rail lines up with the name"
    );
}

#[gpui::test]
fn the_model_name_opens_the_existing_list_beside_the_card(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    click(CARD_MODEL, cx);
    let card = bounds(MODEL_CARD, cx);
    let flyout = bounds("model-flyout", cx);
    assert!(
        flyout.left() >= card.right(),
        "the list sits beside the card"
    );
    assert!(cx.debug_bounds("model-row-claude:opus-5-5").is_some());
}

#[gpui::test]
fn escape_closes_the_card_and_returns_focus_to_the_model_button(cx: &mut TestAppContext) {
    let (host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    assert!(cx.debug_bounds(MODEL_CARD).is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds(MODEL_CARD).is_none());
    let composer = composer(&host, cx);
    assert!(cx.update(|window, cx| {
        composer
            .read(cx)
            .model_picker()
            .is_some_and(|picker| picker.read(cx).card_button_focused(window))
    }));
}

#[gpui::test]
fn the_access_button_opens_the_existing_access_menu(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(crate::access_picker::ACCESS_PICKER, cx);
    let drawn = controls(cx);
    for mode in ["Supervised", "Auto-accept edits", "Full access"] {
        assert!(
            drawn.iter().any(|control| control.name.starts_with(mode)),
            "{mode} among {drawn:?}"
        );
    }
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let drawn = controls(cx);
    assert!(
        !drawn
            .iter()
            .any(|control| control.name.starts_with("Auto-accept edits")),
        "Esc closes the access menu: {drawn:?}"
    );
}

#[gpui::test]
fn every_attachment_is_one_card_with_its_meta_and_a_floating_remove(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let attachment: Attachment = serde_json::from_value(serde_json::json!({
        "name": "notes.md", "path": "/synthetic/notes.md", "mimeType": "text/markdown",
        "kind": "file", "size": 9216,
        "origin": { "kind": "mobile", "deviceId": "synthetic-phone" }
    }))
    .expect("a phone attachment");
    composer(&host, cx).update(cx, |composer, cx| composer.recall("", vec![attachment], cx));
    cx.run_until_parked();
    let drawn = controls(cx);
    assert!(
        drawn.iter().any(|control| control.role == "Group"
            && control.name.starts_with("notes.md, From phone · MD")),
        "{drawn:?}"
    );
    let card = bounds("composer-file-notes.md", cx);
    let remove = bounds("composer-remove-notes.md", cx);
    assert!(
        remove.top() < card.top() && remove.right() > card.right(),
        "× floats over the corner"
    );
}

const LONG_NAME: &str = "Claude Opus 5.5 Extended Thinking Research Preview With A Very Long Name";
const FOOTER_CONTROLS: [&str; 4] = [
    MODEL_BUTTON,
    crate::access_picker::ACCESS_PICKER,
    "footer-running-terminals",
    "composer-context",
];

fn crowded(fast: bool, cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
    use crate::usage_footer::{RunningTerminal, UsageFooter};
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({
            "model": "claude:opus-5-5",
            "runtimeMode": "full-access",
            "modelSettings": { "effort": "high", "fast": if fast { "true" } else { "false" } },
            "context": { "used": 88000, "window": 200000 },
            "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
        }),
        cx,
    );
    card_models_ready(&host, LONG_NAME, cx);
    let status = cx.new(|cx| {
        let mut status = UsageFooter::new(Rc::new(|_, _, _| {}), cx);
        crate::usage_footer::tests::show_usage(&mut status, cx);
        status.set_terminals(
            vec![RunningTerminal {
                id: "t".into(),
                process: "pnpm run dev --filter every-package-in-the-workspace --watch".into(),
                cwd: "/synthetic".into(),
                label: "synthetic".into(),
            }],
            false,
            true,
            true,
            cx,
        );
        status
    });
    composer(&host, cx).update(cx, |composer, cx| composer.show_status(status, cx));
    cx.run_until_parked();
    (host, cx)
}

pub(super) fn sized(host: &Entity<Host>, width: f32, cx: &mut VisualTestContext) {
    host.update(cx, |host, cx| {
        host.width = px(width);
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

pub(super) fn every_control_inside_the_footer(ids: &[&'static str], cx: &mut VisualTestContext) {
    let footer = bounds(COMPOSER_FOOTER, cx);
    for &id in ids {
        let control = bounds(id, cx);
        assert!(
            control.left() >= footer.left()
                && control.right() <= footer.right()
                && control.top() >= footer.top()
                && control.bottom() <= footer.bottom(),
            "{id} {control:?} falls outside the footer {footer:?}"
        );
    }
}

#[gpui::test]
fn a_narrow_footer_compacts_to_one_row_and_keeps_every_controls_accessible_name(
    cx: &mut TestAppContext,
) {
    let (host, cx) = crowded(false, cx);
    sized(&host, 1200., cx);
    let labelled = controls(cx);
    let wide = bounds(COMPOSER_FOOTER, cx);
    sized(&host, 400., cx);
    let narrow = bounds(COMPOSER_FOOTER, cx);
    assert_eq!(
        narrow.size.height, wide.size.height,
        "{wide:?} to {narrow:?}"
    );
    every_control_inside_the_footer(&FOOTER_CONTROLS, cx);
    every_control_inside_the_footer(&["footer-provider-usage"], cx);
    for id in [
        MODEL_NAME,
        crate::model_picker::MODEL_EFFORT,
        "access-picker-label",
        "footer-terminal-label",
        "footer-usage-windows",
    ] {
        assert!(cx.debug_bounds(id).is_none(), "{id}");
    }
    let compact = controls(cx);
    for prefix in [
        "Opus",
        "Access: Full access",
        "Running terminals",
        "44% context used",
    ] {
        let control = labelled
            .iter()
            .find(|control| control.name.starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix} among {labelled:?}"));
        assert!(compact.contains(control), "{control:?} among {compact:?}");
    }
}

#[gpui::test]
fn the_narrowest_conversation_keeps_its_icons_and_menus(cx: &mut TestAppContext) {
    use crate::composer::footer::{FOOTER_PAD_X, NARROWEST_CONVERSATION};
    let (host, cx) = crowded(true, cx);
    sized(
        &host,
        NARROWEST_CONVERSATION - 2. * crate::session_view::COMPOSER_INSET,
        cx,
    );
    every_control_inside_the_footer(&FOOTER_CONTROLS, cx);
    every_control_inside_the_footer(&["footer-provider-usage"], cx);
    for label in [
        "composer-model-fast",
        MODEL_NAME,
        "access-picker-label",
        "footer-terminal-label",
    ] {
        assert!(cx.debug_bounds(label).is_none(), "{label}");
    }
    let footer = bounds(COMPOSER_FOOTER, cx);
    assert_eq!(
        bounds("composer-context", cx).right(),
        footer.right() - px(FOOTER_PAD_X)
    );
    click(MODEL_BUTTON, cx);
    assert!(
        cx.debug_bounds(MODEL_CARD).is_some(),
        "the compact model button opens the card"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click(crate::access_picker::ACCESS_PICKER, cx);
    assert!(
        cx.debug_bounds(crate::access_picker::ACCESS_MENU).is_some(),
        "the compact access button opens its menu"
    );
}

#[gpui::test]
fn the_compacted_footer_stays_one_row_and_restores_labels_after_resizing(cx: &mut TestAppContext) {
    let (host, cx) = crowded(true, cx);
    sized(&host, 1200., cx);
    let single_row = bounds(COMPOSER_FOOTER, cx).size.height;
    for (width, compact) in [(640., true), (400., true), (1200., false)] {
        sized(&host, width, cx);
        let pill = bounds(PILL, cx);
        let footer = bounds(COMPOSER_FOOTER, cx);
        assert_eq!(
            footer.size.height, single_row,
            "the footer stays one row at {width}: {footer:?}"
        );
        assert!(
            (footer.size.width - pill.size.width).abs() < px(1.),
            "the footer spans the composer at {width}: {footer:?} under {pill:?}"
        );
        assert_eq!(cx.debug_bounds(MODEL_NAME).is_none(), compact, "{width}");
        every_control_inside_the_footer(&FOOTER_CONTROLS, cx);
    }
}

#[gpui::test]
fn the_effort_thumb_and_fill_sit_centred_inside_the_rails_border(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    let rail = bounds(EFFORT_RAIL, cx);
    let thumb = bounds(EFFORT_THUMB, cx);
    let fill = bounds(EFFORT_FILL, cx);
    let above = thumb.top() - rail.top();
    let below = rail.bottom() - thumb.bottom();
    assert!(
        (above - below).abs() < px(0.5),
        "the thumb is centred in the rail: {above:?} above, {below:?} below"
    );
    assert!(
        fill.top() > rail.top() && fill.bottom() < rail.bottom(),
        "the fill stays inside the rail's border: {fill:?} in {rail:?}"
    );
    assert!(
        fill.left() > rail.left() && fill.right() > thumb.right(),
        "the fill starts inside the rail and rounds past the thumb: {fill:?} {thumb:?}"
    );
}

#[gpui::test]
fn the_footer_divider_between_usage_and_the_model_draws_in_the_dim_text_ink(
    cx: &mut TestAppContext,
) {
    let (host, cx) = crowded(false, cx);
    sized(&host, 1200., cx);
    let divider = bounds(FOOTER_DIVIDER, cx);
    let faint = cx.update(|_, cx| minicode_ui::theme(cx).text_faint);
    let painted = cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let center = quad.bounds.center();
            divider.contains(&gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)))
                && quad.background == gpui::solid_background(faint)
        })
    });
    assert!(
        painted,
        "the divider at {divider:?} paints in text_faint, the dim text ink"
    );
}

fn effort_fill_is(
    effort: &str,
    end: impl Fn(&minicode_theme::Theme) -> gpui::Hsla,
    cx: &mut TestAppContext,
) {
    let (_host, cx) = started_at(effort, false, cx);
    cx.update(|_, cx| minicode_ui::screenshot::enter_capture_mode(cx));
    click(MODEL_BUTTON, cx);
    let fill = bounds(EFFORT_FILL, cx);
    let theme = cx.update(|_, cx| *minicode_ui::theme(cx));
    let ramp = gpui::linear_gradient(
        90.,
        gpui::linear_color_stop(theme.text, 0.),
        gpui::linear_color_stop(end(&theme), 1.),
    );
    let painted = cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let center = quad.bounds.center();
            fill.contains(&gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)))
                && quad.background == ramp
        })
    });
    assert!(
        painted,
        "{effort}: the effort fill {fill:?} ramps from neutral into its own ink {ramp:?}"
    );
}

#[gpui::test]
fn the_ultra_efforts_run_the_slider_ramp_on_from_violet_into_red(
    high: &mut TestAppContext,
    max: &mut TestAppContext,
    ultracode: &mut TestAppContext,
    ultrathink: &mut TestAppContext,
) {
    effort_fill_is("high", |theme| theme.link, high);
    effort_fill_is("max", |theme| theme.command, max);
    effort_fill_is(
        "ultracode",
        |theme| theme.command.blend(theme.failed.opacity(0.5)),
        ultracode,
    );
    effort_fill_is("ultrathink", |theme| theme.failed, ultrathink);
}

#[cfg(target_os = "macos")]
fn capture_footer(
    name: &str,
    effort: &str,
    fast: bool,
    card: bool,
    out: &std::path::Path,
    strike: Option<bool>,
) {
    use minicode_launch::{Action, headless::Capture};
    use minicode_ui::locator::Find;
    let runtime = minicode_connection::runtime().expect("runtime");
    let root = tempfile::tempdir().expect("isolated settings");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        if let Some(reduced) = strike {
            cx.set_reduce_motion(reduced);
        } else {
            minicode_ui::screenshot::enter_capture_mode(cx);
        }
        minicode_ui::locator::start_locating(cx);
    });
    let handle = runtime.handle().clone();
    let effort = effort.to_owned();
    let shown = Rc::new(std::cell::RefCell::new(None));
    let drawn = shown.clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        publish_catalog(&machine, OPUS, cx);
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        *drawn.borrow_mut() = Some(composer.clone());
        let status = cx.new(|cx| {
            let mut status = crate::usage_footer::UsageFooter::new(Rc::new(|_, _, _| {}), cx);
            crate::usage_footer::tests::show_usage(&mut status, cx);
            status
        });
        composer.update(cx, |composer, cx| {
            composer.follow_session(
                &host_session(
                    false,
                    serde_json::json!({
                        "model": "claude:opus-5-5",
                        "modelSettings": { "effort": effort, "fast": if fast { "true" } else { "false" } },
                        "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
                    }),
                ),
                cx,
            );
            composer.show_status(status, cx);
        });
        CardHost(composer)
    });
    capture.settle(name);
    if card {
        capture
            .replay(name, vec![Action::Click(Find::Id(MODEL_BUTTON.into()))])
            .expect("the model card opens");
        capture.settle(name);
    }
    if strike.is_some() {
        let window = capture.app().update(|cx| cx.windows()[0]);
        capture.app().update(minicode_ui::locator::start_locating);
        capture
            .app()
            .update_window(window, |_, window, cx| {
                let frame = minicode_ui::locator::fresh_frame(window, cx);
                let target = minicode_ui::locator::find(&frame, &Find::Id(CARD_FAST.into()), None)
                    .expect("fast button")
                    .clone();
                minicode_ui::locator::press(&target, window, cx);
            })
            .expect("composer window");
        capture.app().run_until_parked();
        let composer = shown.borrow().clone().expect("capture composer");
        capture.app().update(|cx| {
            composer.update(cx, |composer, cx| {
                composer.follow_session(&host_session(false, serde_json::json!({
                "model":"claude:opus-5-5", "modelSettings":{"effort":"high","fast":"true"},
                "blocks":[{"id":"u","role":"user","text":"Started"}]
            })), cx);
            })
        });
        let mut first = None;
        let mut last = None;
        let mut previous = 0;
        for at in [0, 33, 66, 132, 220] {
            capture
                .app()
                .advance_clock(std::time::Duration::from_millis(at - previous));
            capture.app().run_until_parked();
            capture
                .app()
                .update_window(window, |_, window, cx| {
                    window.simulate_next_frame(cx);
                })
                .expect("strike frame");
            capture.save_png(&out.join(format!("{name}-{at}.png")));
            let image = capture
                .app()
                .capture_screenshot(window)
                .expect("strike pixels");
            if first.is_none() {
                first = Some(image.clone());
            }
            last = Some(image);
            previous = at;
        }
        assert_eq!(
            first == last,
            strike == Some(true),
            "only reduced motion stays still"
        );
        return;
    }
    capture.save_png(&out.join(format!("{name}.png")));
}

#[cfg(target_os = "macos")]
struct CardHost(Entity<Composer>);

#[cfg(target_os = "macos")]
impl Render for CardHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .items_end()
            .justify_center()
            .p(px(24.))
            .child(div().w(px(720.)).child(self.0.clone()))
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen effort levels, the fast bolt and the footer divider; set FOOTER_CAPTURE_OUT"]
fn capture_effort_levels_fast_and_the_footer_divider() {
    let out =
        std::path::PathBuf::from(std::env::var("FOOTER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    for level in [
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
        "ultracode",
        "ultrathink",
    ] {
        capture_footer(&format!("effort-{level}"), level, true, true, &out, None);
    }
    capture_footer("footer-fast-on", "high", true, false, &out, None);
    capture_footer("footer-fast-off", "high", false, false, &out, None);
    capture_footer("card-fast-off", "high", false, true, &out, None);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen lightning strike frames; set FOOTER_CAPTURE_OUT"]
fn capture_fast_strike_and_reduced_motion() {
    let out =
        std::path::PathBuf::from(std::env::var("FOOTER_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture directory");
    capture_footer("strike", "high", false, true, &out, Some(false));
    capture_footer("strike-reduced", "high", false, true, &out, Some(true));
}

fn press_at(at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn after_a_model_is_picked_a_click_where_its_list_was_closes_the_card(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    click(CARD_MODEL, cx);
    let list = bounds("model-flyout", cx);
    click("model-row-claude:opus-5-5", cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("model-flyout").is_none(),
        "picking closes the list"
    );
    assert!(
        cx.debug_bounds(MODEL_CARD).is_some(),
        "the card stays for more changes"
    );
    press_at(list.center(), cx);
    assert!(
        cx.debug_bounds(MODEL_CARD).is_none(),
        "a click where the closed list was is outside the card"
    );
}

#[gpui::test]
fn one_click_outside_closes_the_card_and_its_open_list(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    click(CARD_MODEL, cx);
    assert!(cx.debug_bounds("model-flyout").is_some());
    press_at(gpui::point(px(2.), px(2.)), cx);
    assert!(cx.debug_bounds("model-flyout").is_none(), "the list closes");
    assert!(
        cx.debug_bounds(MODEL_CARD).is_none(),
        "the card closes with it"
    );
}

#[gpui::test]
fn a_click_outside_closes_the_card_with_the_recent_models_menu_beside_it(cx: &mut TestAppContext) {
    let (_host, cx) = started(false, cx);
    click(MODEL_BUTTON, cx);
    click(CARD_MODEL, cx);
    let list = bounds("model-flyout", cx);
    click(CARD_MODEL, cx);
    assert!(
        cx.debug_bounds("model-flyout").is_none(),
        "the name closes its list again"
    );
    let button = bounds(MODEL_BUTTON, cx).center();
    cx.simulate_mouse_down(button, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.simulate_mouse_up(button, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("model-recent-menu").is_some(),
        "right-click opens recent models"
    );
    assert!(cx.debug_bounds(MODEL_CARD).is_some());
    press_at(list.center(), cx);
    assert!(
        cx.debug_bounds("model-recent-menu").is_none(),
        "the recent menu closes"
    );
    assert!(
        cx.debug_bounds(MODEL_CARD).is_none(),
        "the card closes with it"
    );
}
