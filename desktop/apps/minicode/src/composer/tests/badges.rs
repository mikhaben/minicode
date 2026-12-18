use super::*;
use crate::composer::badges::{BADGES, MORE_BADGES, badge_pills};
use crate::composer::workspace::WORKSPACE_BUBBLE;
use minicode_app_client::rules::{BADGE_NAMESPACE, session_badges};
use minicode_connection::minicode_protocol::sessions::{AttrValue, Attributes};

const ABOVE: &str = "composer-above";
const LONG: [&str; 3] = [
    "a-thirty-two-character-badge-001",
    "a-thirty-two-character-badge-002",
    "a-thirty-two-character-badge-003",
];
const FIRST_THREE: [&str; 3] = ["composer-badge-a", "composer-badge-b", "composer-badge-c"];

pub(super) fn badge_attributes(badges: &[(&str, &str)]) -> Attributes {
    if badges.is_empty() {
        return Attributes::new();
    }
    let values: std::collections::BTreeMap<_, _> = badges
        .iter()
        .map(|(key, text)| ((*key).to_owned(), AttrValue::Text((*text).to_owned())))
        .collect();
    Attributes::from([(BADGE_NAMESPACE.to_owned(), values)])
}

fn started() -> serde_json::Value {
    serde_json::json!({
        "cwd": "/work", "branch": "main",
        "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
    })
}

fn blank() -> serde_json::Value {
    serde_json::json!({ "cwd": "/work", "branch": "main", "worktreeBase": "main", "blocks": [] })
}

fn follow_badged(
    host: &Entity<Host>,
    extra: serde_json::Value,
    badges: &[(&str, &str)],
    cx: &mut VisualTestContext,
) {
    let composer = composer(host, cx);
    let mut session = host_session(false, extra);
    session.attributes = badge_attributes(badges);
    composer.update(cx, |composer, cx| composer.follow_session(&session, cx));
    cx.run_until_parked();
}

fn bounds(id: &'static str, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    let drawn = cx.debug_bounds(id);
    drawn.unwrap_or_else(|| panic!("{id} is drawn"))
}

#[gpui::test]
fn a_started_session_shows_its_badge_at_the_right(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow_badged(&host, started(), &[("role", "captain")], cx);
    assert!(
        cx.debug_bounds(WORKSPACE_BUBBLE).is_none(),
        "a started session has no workspace bubble"
    );
    let row = bounds(ABOVE, cx);
    let pill = bounds("composer-badge-role", cx);
    assert_eq!(
        bounds(BADGES, cx).right(),
        row.right(),
        "the group ends at the row's right"
    );
    assert_eq!(pill.right(), row.right(), "the pill ends the row");
    assert!(
        pill.left() > row.left(),
        "the pill sits at the right, not the left"
    );
}

#[gpui::test]
fn an_attribute_only_update_repaints_and_clearing_removes_the_row(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow_badged(&host, started(), &[("role", "captain")], cx);
    assert!(cx.debug_bounds("composer-badge-role").is_some());
    let two = [("lane", "ui"), ("role", "captain")];
    follow_badged(&host, started(), &two, cx);
    assert!(
        cx.debug_bounds("composer-badge-lane").is_some(),
        "a badge added by an attribute-only update repaints"
    );
    follow_badged(&host, started(), &[], cx);
    for id in [ABOVE, BADGES, "composer-badge-role", "composer-badge-lane"] {
        assert!(cx.debug_bounds(id).is_none(), "{id} is gone once cleared");
    }
}

#[gpui::test]
fn a_blank_session_keeps_the_bubble_left_and_the_badge_right(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow_badged(&host, blank(), &[], cx);
    let alone = bounds(WORKSPACE_BUBBLE, cx);
    follow_badged(&host, blank(), &[("role", "captain")], cx);
    let row = bounds(ABOVE, cx);
    let bubble = bounds(WORKSPACE_BUBBLE, cx);
    let pill = bounds("composer-badge-role", cx);
    assert_eq!(bubble, alone, "the badge leaves the bubble where it was");
    assert_eq!(bubble.left(), row.left(), "the bubble starts the row");
    assert_eq!(bounds(BADGES, cx).right(), row.right(), "it ends the row");
    assert!(pill.left() >= bubble.right(), "after the bubble");
    assert_eq!(
        pill.size.height, bubble.size.height,
        "the pill is the bubble's height"
    );
    assert_eq!(pill.top(), bubble.top(), "both sit on one row");
}

#[gpui::test]
fn a_queued_message_editor_draws_no_badges(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, _| {
        composer.queued_editor = Some(gpui::WeakEntity::new_invalid());
    });
    follow_badged(&host, started(), &[("role", "captain")], cx);
    for id in [ABOVE, BADGES, "composer-badge-role"] {
        assert!(
            cx.debug_bounds(id).is_none(),
            "{id} belongs to the composer, not the queued-message editor"
        );
    }
}

#[gpui::test]
fn five_badges_show_three_and_a_plus_two(cx: &mut TestAppContext) {
    let five = [
        ("e", "five"),
        ("c", "three"),
        ("a", "one"),
        ("d", "four"),
        ("b", "two"),
    ];
    assert_eq!(
        badge_pills(&session_badges(&badge_attributes(&five))),
        [
            ("composer-badge-a".to_owned(), "one".to_owned()),
            ("composer-badge-b".to_owned(), "two".to_owned()),
            ("composer-badge-c".to_owned(), "three".to_owned()),
            (MORE_BADGES.to_owned(), "+2".to_owned()),
        ]
    );
    let (host, cx) = open(None, cx);
    follow_badged(&host, started(), &five, cx);
    for id in FIRST_THREE.into_iter().chain([MORE_BADGES]) {
        assert!(cx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    for id in ["composer-badge-d", "composer-badge-e"] {
        assert!(cx.debug_bounds(id).is_none(), "{id} folds into +2");
    }
    assert!(
        bounds("composer-badge-c", cx).right() <= bounds(MORE_BADGES, cx).left(),
        "+2 follows the shown badges"
    );
}

#[gpui::test]
fn long_badges_in_a_narrow_composer_truncate_without_moving_the_left_controls(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    host.update(cx, |host, cx| {
        host.width = px(420.);
        cx.notify();
    });
    follow_badged(&host, blank(), &[], cx);
    let alone = bounds(WORKSPACE_BUBBLE, cx);
    let long = [("a", LONG[0]), ("b", LONG[1]), ("c", LONG[2])];
    follow_badged(&host, blank(), &long, cx);
    let row = bounds(ABOVE, cx);
    assert_eq!(row.size.width, px(420.), "the row spans the composer");
    assert_eq!(
        bounds(WORKSPACE_BUBBLE, cx),
        alone,
        "long badges never move or shrink the left controls"
    );
    for id in FIRST_THREE {
        let pill = bounds(id, cx);
        assert!(pill.left() >= alone.right(), "{id} follows the bubble");
        assert!(pill.right() <= row.right(), "{id} stays inside the row");
        assert_eq!(pill.size.height, alone.size.height, "{id} never wraps");
    }
}

#[gpui::test]
fn a_narrow_composer_shrinks_only_the_long_badges_and_shares_them_equally(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let mixed = [
        ("a", LONG[0]),
        ("b", LONG[1]),
        ("c", "ui"),
        ("d", "four"),
        ("e", "five"),
    ];
    let widths = |cx: &mut VisualTestContext| {
        [
            "composer-badge-a",
            "composer-badge-b",
            "composer-badge-c",
            MORE_BADGES,
        ]
        .map(|id| bounds(id, cx).size.width)
    };
    host.update(cx, |host, cx| {
        host.width = px(760.);
        cx.notify();
    });
    follow_badged(&host, started(), &mixed, cx);
    let [wide, _, short, more] = widths(cx);
    host.update(cx, |host, cx| {
        host.width = px(420.);
        cx.notify();
    });
    cx.run_until_parked();
    let [first, second, narrow_short, narrow_more] = widths(cx);
    assert_eq!(narrow_short, short, "a short badge keeps its width");
    assert_eq!(narrow_more, more, "+2 keeps its width");
    assert!(first < wide, "the long badges give up the width");
    let device_pixel = cx.update(|window, _| 1. / window.scale_factor());
    assert!(
        (f32::from(first) - f32::from(second)).abs() <= device_pixel,
        "the long badges share it equally, up to one device pixel of layout rounding: {first:?} and {second:?}"
    );
    assert!(bounds(MORE_BADGES, cx).right() <= bounds(ABOVE, cx).right());
}

#[gpui::test]
fn the_workspace_bubble_and_badges_are_frosted_glass_tinted_like_the_composer(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    follow_badged(&host, blank(), &[("role", "captain")], cx);
    let bubble = bounds(WORKSPACE_BUBBLE, cx);
    let pill = bounds("composer-badge-role", cx);
    let (frosted, tint, scale) = cx.update(|window, cx| {
        let frosted: Vec<_> = window
            .painted_quads()
            .iter()
            .filter(|quad| gpui::backdrop_filter(quad).is_some())
            .map(|quad| (quad.bounds, quad.background))
            .collect();
        let tint = minicode_ui::glass_pill::floating_tint(minicode_ui::theme(cx).surface_raise);
        (frosted, tint, window.scale_factor())
    });
    for (name, drawn) in [("workspace bubble", bubble), ("badge", pill)] {
        assert!(
            frosted
                .iter()
                .any(|(at, fill)| *at == drawn.scale(scale) && *fill == tint.into()),
            "the {name} is frosted glass in the composer's tint: {frosted:?}"
        );
    }
}
