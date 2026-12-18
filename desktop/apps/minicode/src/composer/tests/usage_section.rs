use std::rc::Rc;

use super::*;
use crate::composer::footer::{COMPOSER_FOOTER, FOOTER_DIVIDER, FOOTER_PAD_X};
use crate::model_picker::MODEL_BUTTON;
use crate::usage_footer::UsageFooter;
use crate::usage_footer::tests as usage;

const USAGE: &str = "footer-provider-usage";

type Shown = fn(&mut UsageFooter, &mut gpui::Context<UsageFooter>);

fn drawn(id: &'static str, cx: &mut VisualTestContext) -> Option<gpui::Bounds<gpui::Pixels>> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(id)
}

#[gpui::test]
fn the_footer_draws_the_usage_section_and_its_divider_only_with_usage_figures(
    cx: &mut TestAppContext,
) {
    let (host, cx) = super::pill_footer::started(false, cx);
    host.update(cx, |host, cx| {
        host.width = px(1200.);
        cx.notify();
    });
    let status = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    composer(&host, cx).update(cx, |composer, cx| composer.show_status(status.clone(), cx));
    let empty: [(&str, Shown); 2] = [
        ("while usage loads", usage::wait_for_usage),
        ("when usage has no figures", usage::show_no_figures),
    ];
    for (state, show) in empty {
        status.update(cx, show);
        assert!(drawn(USAGE, cx).is_none(), "no usage section {state}");
        assert!(drawn(FOOTER_DIVIDER, cx).is_none(), "no divider {state}");
        let footer = drawn(COMPOSER_FOOTER, cx).expect("the footer");
        let model = drawn(MODEL_BUTTON, cx).expect("the model picker");
        assert_eq!(
            model.left(),
            footer.left() + px(FOOTER_PAD_X),
            "the model picker takes the section's place {state}"
        );
    }
    status.update(cx, usage::show_usage);
    let section = drawn(USAGE, cx).expect("figures draw the usage section");
    let divider = drawn(FOOTER_DIVIDER, cx).expect("figures draw the divider");
    let model = drawn(MODEL_BUTTON, cx).expect("the model picker");
    assert!(
        section.right() <= divider.left() && divider.right() <= model.left(),
        "usage, divider, then the model: {section:?} {divider:?} {model:?}"
    );
    status.update(cx, usage::ask_to_sign_in);
    assert!(
        drawn(USAGE, cx).is_some() && drawn(FOOTER_DIVIDER, cx).is_some(),
        "a sign-in request keeps the section that opens the sign-in"
    );
}

fn described(cx: &mut VisualTestContext, label: &str) -> Option<String> {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tree: serde_json::Value = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("an accessibility tree");
    tree["nodes"]
        .as_object()
        .expect("the tree lists its nodes")
        .values()
        .find(|node| node["aria"]["label"] == label)
        .and_then(|node| node["aria"]["description"].as_str().map(str::to_owned))
}

#[gpui::test]
fn a_stale_read_hides_the_usage_section_and_a_recent_failed_read_keeps_its_figures(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::accounts::STALE_READ_AFTER_MS;
    let (host, cx) = super::pill_footer::started(false, cx);
    host.update(cx, |host, cx| {
        host.width = px(1200.);
        cx.notify();
    });
    let status = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    composer(&host, cx).update(cx, |composer, cx| composer.show_status(status.clone(), cx));
    status.update(cx, |status, cx| {
        usage::show_failed_read(status, STALE_READ_AFTER_MS + 60_000, cx)
    });
    assert!(drawn(USAGE, cx).is_none(), "no stale bars in the footer");
    assert!(
        drawn(FOOTER_DIVIDER, cx).is_none(),
        "no divider for stale usage"
    );
    let footer = drawn(COMPOSER_FOOTER, cx).expect("the footer");
    let model = drawn(MODEL_BUTTON, cx).expect("the model picker");
    assert_eq!(model.left(), footer.left() + px(FOOTER_PAD_X));
    status.update(cx, |status, cx| usage::show_failed_read(status, 60_000, cx));
    assert!(
        drawn(USAGE, cx).is_some() && drawn(FOOTER_DIVIDER, cx).is_some(),
        "a read that failed a minute after good figures keeps them, marked outdated"
    );
}

#[gpui::test]
fn a_blocked_login_replaces_the_figures_and_its_details_offer_its_one_action(
    cx: &mut TestAppContext,
) {
    use crate::usage_footer::entries::ACCOUNT_BLOCKED_SELECTOR;
    let blocks: [(Shown, &str, &str, &str); 2] = [
        (
            usage::show_paused,
            "Claude Code usage details",
            usage::PAUSED_MESSAGE,
            "Open billing",
        ),
        (
            usage::show_codex_without_plan,
            "Codex usage details",
            usage::NO_PLAN_MESSAGE,
            "See plans",
        ),
    ];
    for (show, label, message, action) in blocks {
        let (host, cx) = super::pill_footer::started(false, cx);
        host.update(cx, |host, cx| {
            host.width = px(1200.);
            cx.notify();
        });
        let status = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
        composer(&host, cx).update(cx, |composer, cx| composer.show_status(status.clone(), cx));
        status.update(cx, show);
        assert!(
            drawn(ACCOUNT_BLOCKED_SELECTOR, cx).is_some(),
            "the section warns that {label} is blocked"
        );
        assert!(drawn(FOOTER_DIVIDER, cx).is_some());
        assert_eq!(
            described(cx, label).as_deref(),
            Some(message),
            "the block's message replaces the last read's windows"
        );
        let section = drawn(USAGE, cx).expect("the usage section");
        cx.simulate_click(section.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let controls = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("a reader tree")
            .controls();
        assert!(
            controls
                .iter()
                .any(|control| control.role == "Button" && control.name == action),
            "the details offer {action}: {controls:?}"
        );
    }
}
