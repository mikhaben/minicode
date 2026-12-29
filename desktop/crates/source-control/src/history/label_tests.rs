use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::git::GitRefKind;
use minicode_ui::a11y::{Control, Tree};

use super::column_tests::{Mounted, commit, long_subject, mounted, seed, settle};
use super::*;

const NARROW: f32 = 380.;
const MIDDLE: f32 = 520.;
const WIDE: f32 = 900.;
const TITLE_MIN: f32 = 120.;
const LONG_AUTHOR: &str = "Alexandria Montgomery-Fitzgerald";

const ONE: &[(&str, GitRefKind)] = &[("v2.4", GitRefKind::Tag)];
const TWO: &[(&str, GitRefKind)] = &[
    ("main", GitRefKind::Local),
    ("origin/main", GitRefKind::Remote),
    ("v2.4", GitRefKind::Tag),
];
const FIVE: &[(&str, GitRefKind)] = &[
    ("main", GitRefKind::Local),
    ("origin/main", GitRefKind::Remote),
    ("v2.4", GitRefKind::Tag),
    ("feature", GitRefKind::Local),
    ("release", GitRefKind::Local),
    ("origin/review", GitRefKind::Remote),
];
const FIVE_LONG: &[(&str, GitRefKind)] = &[
    (
        "release-candidate-for-the-fourth-quarter",
        GitRefKind::Local,
    ),
    (
        "hotfix-for-the-streaming-regression-in-replies",
        GitRefKind::Local,
    ),
    ("experiment-with-hybrid-search-ranking", GitRefKind::Local),
    ("v2.4.0-release-candidate-one", GitRefKind::Tag),
    ("origin/someone-elses-review-branch", GitRefKind::Remote),
];

fn labelled(author: &str, refs: &[(&str, GitRefKind)]) -> Vec<GitCommit> {
    let mut head = commit("l0000000", &["l1000000"], author, 60, &long_subject(), refs);
    head.head = true;
    vec![head, commit("l1000000", &[], author, 120, "Root", &[])]
}

fn show(mounted: &Mounted, width: f32, commits: Vec<GitCommit>, cx: &mut VisualTestContext) {
    mounted.pane.update(cx, |pane, cx| {
        pane.width = width;
        cx.notify();
    });
    mounted
        .graph
        .update(cx, |graph, cx| seed(graph, commits, cx));
    settle(cx);
}

#[derive(Debug, PartialEq)]
struct Drawn {
    labels: usize,
    named: usize,
    more: bool,
}

fn drawn(cx: &mut VisualTestContext) -> Drawn {
    let present =
        |cx: &mut VisualTestContext, selector: String| cx.debug_bounds(selector.leak()).is_some();
    let labels = (0..6)
        .filter(|n| present(cx, format!("history-label-0-{n}")))
        .count();
    let named = (0..6)
        .filter(|n| present(cx, format!("history-label-name-0-{n}")))
        .count();
    Drawn {
        labels,
        named,
        more: present(cx, "history-labels-more-0".to_owned()),
    }
}

fn row_name(cx: &mut VisualTestContext) -> String {
    cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .into_iter()
            .find(|control| control.role == "Button" && control.name.starts_with("l000000 "))
            .map(|control| control.name)
            .expect("the labelled row")
    })
}

fn more_label(cx: &mut VisualTestContext, hidden: usize) -> bool {
    let wanted = Control::new("Image", &format!("{hidden} more labels"));
    cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .contains(&wanted)
    })
}

#[gpui::test]
fn each_row_draws_up_to_two_labels_and_counts_the_rest_at_every_width(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, MIDDLE);
    for (refs, count) in [(ONE, 1), (TWO, 2), (FIVE, 5)] {
        for width in [NARROW, MIDDLE, WIDE] {
            show(&mounted, width, labelled("Maya Chen", refs), cx);
            let compact = width < row::AUTHOR_NAME_MIN_PANE;
            let expected = if compact {
                Drawn {
                    labels: 1,
                    named: 0,
                    more: count > 1,
                }
            } else {
                Drawn {
                    labels: count.min(2),
                    named: count.min(2),
                    more: count > 2,
                }
            };
            assert_eq!(drawn(cx), expected, "{count} labels in a {width} px pane");
            let hidden = count - expected.labels;
            if hidden > 0 {
                assert!(
                    more_label(cx, hidden),
                    "{width}: the count names {hidden} more"
                );
            }
            let title = cx.debug_bounds("history-title-0").expect("the title");
            let author = cx.debug_bounds("history-author-0").expect("the author");
            let last = cx
                .debug_bounds(if expected.more {
                    "history-labels-more-0"
                } else {
                    "history-label-0-0"
                })
                .expect("the last label");
            assert!(
                title.size.width >= px(TITLE_MIN) || compact,
                "{width}: the labels pushed the title under its minimum: {title:?}"
            );
            assert!(
                title.right() <= last.left() && last.right() <= author.left(),
                "{width}: title {title:?} labels end {last:?} author {author:?}"
            );
            let name = row_name(cx);
            for (label, _) in refs {
                assert!(
                    name.contains(label),
                    "{width}: the row's accessible name leaves out {label}: {name}"
                );
            }
        }
    }
}

#[gpui::test]
fn a_tag_and_a_remote_only_branch_draw_their_own_glyphs_in_the_wide_pane(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, WIDE);
    show(
        &mounted,
        WIDE,
        labelled(
            "Maya Chen",
            &[
                ("v2.4", GitRefKind::Tag),
                ("origin/review", GitRefKind::Remote),
            ],
        ),
        cx,
    );
    let names = cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
    });
    for spoken in ["Tag v2.4", "Remote branch origin/review"] {
        assert!(
            names.contains(&Control::new("Image", spoken)),
            "the wide label is not drawn as a {spoken}: {names:?}"
        );
    }
}

#[gpui::test]
fn labels_give_way_second_label_first_then_the_first_name_and_keep_the_count(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, WIDE);
    let mut seen = Vec::new();
    for width in [900., 760., 640., 560., 500., 460., 430.] {
        show(&mounted, width, labelled(LONG_AUTHOR, FIVE_LONG), cx);
        let now = drawn(cx);
        assert!(
            now.more,
            "{width}: labels were hidden without a count: {now:?}"
        );
        assert!(now.labels >= 1, "{width}: no label left: {now:?}");
        assert!(
            more_label(cx, FIVE_LONG.len() - now.labels),
            "{width}: the count does not cover every hidden label: {now:?}"
        );
        seen.push((now.labels, now.named));
    }
    assert_eq!(
        seen.first(),
        Some(&(2, 2)),
        "a 900 px pane drops a label: {seen:?}"
    );
    assert_eq!(
        seen.last(),
        Some(&(1, 0)),
        "a crowded wide row keeps a name: {seen:?}"
    );
    assert!(
        seen.contains(&(1, 1)),
        "the second label and the first name went together: {seen:?}"
    );
    assert!(
        seen.windows(2).all(|pair| pair[0] >= pair[1]),
        "labels came back as the pane narrowed: {seen:?}"
    );
}
