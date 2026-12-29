use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, TestAppContext, VisualTestContext, size};
use jiff::tz::TimeZone;
use minicode_app_client::rules::time::format_date;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::git::{GitRef, GitRefKind};

use super::*;
use minicode_app_client::rules::git_rules::commit_labels::{LabelKind, commit_labels};
use minicode_app_core::clock::{Clock, system_dates};

pub(super) const NOW_MS: i64 = 1_763_128_800_000;
const LONG_SUBJECT_CHARS: usize = 200;

pub(super) fn fixed_now() -> i64 {
    NOW_MS
}

pub(super) fn utc_clock() -> Rc<Clock> {
    Rc::new(Clock {
        tz: TimeZone::UTC,
        text: system_dates(),
        format: minicode_app_client::rules::time::ClockFormat::TwentyFourHour,
    })
}

pub(super) fn commit(
    sha: &str,
    parents: &[&str],
    author: &str,
    age_seconds: i64,
    subject: &str,
    refs: &[(&str, GitRefKind)],
) -> GitCommit {
    GitCommit {
        sha: sha.into(),
        short_sha: sha.chars().take(7).collect(),
        parents: parents.iter().map(|parent| (*parent).into()).collect(),
        author: author.into(),
        author_email: match author {
            "" => String::new(),
            author => author.to_lowercase().replace(' ', ".") + "@example.com",
        },
        timestamp: NOW_MS / 1000 - age_seconds,
        subject: subject.into(),
        refs: refs
            .iter()
            .map(|(name, kind)| GitRef {
                name: (*name).into(),
                kind: *kind,
            })
            .collect(),
        head: false,
    }
}

pub(super) fn long_subject() -> String {
    "Moved the retrieval pipeline's reranking step behind the cache so repeated questions skip it "
        .repeat(3)
        .chars()
        .take(LONG_SUBJECT_CHARS)
        .collect()
}

pub(super) fn seed(
    graph: &mut HistoryGraph,
    commits: Vec<GitCommit>,
    cx: &mut Context<HistoryGraph>,
) {
    graph._loading = None;
    graph.set_commits(commits);
    graph.error = None;
    graph.loaded = true;
    graph.set_branch(Some("main".into()), cx);
}

fn offline_machine(cx: &mut App, runtime: &tokio::runtime::Runtime) -> Machine {
    Machine {
        machines: cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options())),
        id: MachineId("synthetic".into()),
    }
}

pub(super) struct Pane {
    pub(super) graph: Entity<HistoryGraph>,
    pub(super) width: f32,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(div().w(px(self.width)).h_full().child(self.graph.clone()))
    }
}

fn history() -> Vec<GitCommit> {
    let mut head = commit(
        "c3000000",
        &["c2000000"],
        "Maya Chen",
        59,
        &long_subject(),
        &[("main", GitRefKind::Local), ("v2.4", GitRefKind::Tag)],
    );
    head.head = true;
    vec![
        head,
        commit(
            "c2000000",
            &["c1000000"],
            "Jonas Weber",
            5 * 60,
            "Cached embeddings",
            &[("streaming-responses", GitRefKind::Local)],
        ),
        commit(
            "c1000000",
            &["c0000000"],
            "",
            3 * 86_400,
            "Reranked passages",
            &[],
        ),
        commit(
            "c0000000",
            &[],
            "Priya Raman",
            8 * 86_400,
            "Set up chat storage",
            &[],
        ),
    ]
}

pub(super) struct Mounted {
    pub(super) pane: Entity<Pane>,
    pub(super) graph: Entity<HistoryGraph>,
    _root: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
}

pub(super) fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

pub(super) fn mounted(cx: &mut TestAppContext, width: f32) -> (Mounted, &mut VisualTestContext) {
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let root = tempfile::tempdir().expect("synthetic device settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let machine = cx.update(|cx| offline_machine(cx, &runtime));
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let graph = cx.new(|cx| {
            let mut graph = HistoryGraph::new(
                machine,
                "/synthetic/minicode".into(),
                fixed_now,
                utc_clock(),
                cx,
            );
            seed(&mut graph, history(), cx);
            graph
        });
        Pane { graph, width }
    });
    cx.simulate_resize(size(px(900.), px(400.)));
    cx.simulate_a11y_activation();
    settle(cx);
    let graph = pane.read_with(cx, |pane, _| pane.graph.clone());
    (
        Mounted {
            pane,
            graph,
            _root: root,
            _runtime: runtime,
        },
        cx,
    )
}

#[gpui::test]
fn the_author_name_hides_below_the_pane_threshold_and_the_avatar_and_age_remain(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, 520.);
    for (width, named) in [(520., true), (380., false), (288., false), (220., false)] {
        mounted.pane.update(cx, |pane, cx| {
            pane.width = width;
            cx.notify();
        });
        settle(cx);
        assert_eq!(
            cx.debug_bounds("history-author-name-0").is_some(),
            named,
            "the author name in a {width} px pane inside a 900 px window"
        );
        let avatar = cx
            .debug_bounds("history-author-0")
            .expect("the avatar stays");
        let age = cx.debug_bounds("history-age-0").expect("the age stays");
        assert!(
            avatar.right() <= age.left() && age.right() <= px(width),
            "{width}: avatar {avatar:?} age {age:?}"
        );
        let avatar = cx
            .debug_bounds("history-author-1")
            .expect("the second avatar");
        let title = cx.debug_bounds("history-title-1").expect("the title");
        let pill = cx
            .debug_bounds("history-label-1-0")
            .expect("the branch label");
        assert!(
            title.size.width > px(0.) && pill.right() <= avatar.left(),
            "{width}: the pill leaves the title room and stays left of the author: title {title:?} pill {pill:?} avatar {avatar:?}"
        );
        assert_eq!(
            cx.debug_bounds("history-label-name-1-0").is_some(),
            named,
            "{width}: the pill spells its ref only beside the author name"
        );
        let controls = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("the accessibility tree")
                .controls()
        });
        assert!(
            controls.contains(&minicode_ui::a11y::Control::new(
                "Image",
                "Branch streaming-responses"
            )),
            "{width}: a label keeps its ref name as its accessible name: {controls:?}"
        );
    }
}

#[gpui::test]
fn a_long_subject_truncates_before_the_pill_and_never_pushes_the_author_or_age_off_the_row(
    cx: &mut TestAppContext,
) {
    let (_mounted, cx) = mounted(cx, 520.);
    let row = cx.debug_bounds("history-row-0").expect("the head row");
    let title = cx.debug_bounds("history-title-0").expect("the title");
    let pill = cx.debug_bounds("history-label-0-0").expect("the ref label");
    let author = cx.debug_bounds("history-author-0").expect("the author");
    let age = cx.debug_bounds("history-age-0").expect("the age");
    assert!(
        title.right() <= pill.left(),
        "title {title:?} pill {pill:?}"
    );
    assert!(
        pill.right() <= author.left(),
        "pill {pill:?} author {author:?}"
    );
    assert!(
        author.right() <= age.left(),
        "author {author:?} age {age:?}"
    );
    assert!(age.right() <= row.right(), "age {age:?} row {row:?}");
}

#[gpui::test]
fn an_empty_author_shows_no_author_control(cx: &mut TestAppContext) {
    let (_mounted, cx) = mounted(cx, 520.);
    assert!(cx.debug_bounds("history-author-1").is_some());
    assert!(cx.debug_bounds("history-author-2").is_none());
    assert!(cx.debug_bounds("history-age-2").is_some());
}

#[gpui::test]
fn clicking_the_author_opens_its_popup_and_no_commit(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, 520.);
    let graph = mounted.graph.clone();
    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&graph, move |_, event: &HistoryEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    let author = cx.debug_bounds("history-author-1").expect("the author");
    cx.simulate_click(author.center(), gpui::Modifiers::none());
    settle(cx);
    assert!(cx.debug_bounds("history-author-popup").is_some());
    assert!(opened.borrow().is_empty(), "{:?}", opened.borrow());
    let title = cx.debug_bounds("history-title-1").expect("the title");
    cx.simulate_click(title.center(), gpui::Modifiers::none());
    assert_eq!(
        opened.borrow().len(),
        1,
        "a click beside the author still opens the commit"
    );
}

#[gpui::test]
fn an_earlier_year_date_keeps_the_author_column_aligned_with_same_year_rows(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, 520.);
    mounted.graph.update(cx, |graph, cx| {
        seed(
            graph,
            vec![
                commit(
                    "y2000000",
                    &["y1000000"],
                    "Maya Chen",
                    8 * 86_400,
                    "Same year",
                    &[],
                ),
                commit(
                    "y1000000",
                    &[],
                    "Jonas Weber",
                    400 * 86_400,
                    "Earlier year",
                    &[],
                ),
            ],
            cx,
        )
    });
    settle(cx);
    let same_year = cx
        .debug_bounds("history-author-0")
        .expect("the same-year author");
    let earlier_year = cx
        .debug_bounds("history-author-1")
        .expect("the earlier-year author");
    assert_eq!(
        same_year.left(),
        earlier_year.left(),
        "a date with a year must not push its row's author left"
    );
}

fn thirteen_lanes() -> Vec<GitCommit> {
    let octopus: Vec<String> = (0..13).map(|lane| format!("o{lane:07}")).collect();
    let parents: Vec<&str> = octopus.iter().map(String::as_str).collect();
    let mut commits = vec![
        commit(
            "t0000000",
            &["t1000000", "s0000000"],
            "Maya Chen",
            60,
            "Merged side",
            &[],
        ),
        commit(
            "s0000000",
            &["t1000000"],
            "Jonas Weber",
            120,
            "A two-lane row",
            &[],
        ),
        commit(
            "t1000000",
            &parents,
            "Priya Raman",
            180,
            "Octopus merge",
            &[],
        ),
    ];
    commits.extend(
        octopus
            .iter()
            .map(|sha| commit(sha, &["r0000000"], "Maya Chen", 240, "One of thirteen", &[])),
    );
    commits.push(commit("r0000000", &[], "Maya Chen", 300, "Root", &[]));
    commits
}

#[gpui::test]
fn one_thirteen_lane_stretch_leaves_a_two_lane_rows_title_room_at_the_default_width(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, 288.);
    mounted
        .graph
        .update(cx, |graph, cx| seed(graph, thirteen_lanes(), cx));
    settle(cx);
    let two_lanes = cx
        .debug_bounds("history-title-1")
        .expect("the two-lane title");
    let octopus = cx
        .debug_bounds("history-title-2")
        .expect("the octopus title");
    assert!(
        two_lanes.size.width >= px(60.),
        "the two-lane row's title keeps room: {two_lanes:?}"
    );
    assert!(
        octopus.left() > two_lanes.left(),
        "a row wider than the shared cap keeps its own graph width: {octopus:?} {two_lanes:?}"
    );
}

#[test]
fn a_tag_only_commit_draws_the_tag_glyph_in_its_compact_pill() {
    let rows = history_rows(vec![commit(
        "t0000000",
        &[],
        "Maya Chen",
        60,
        "Tagged",
        &[("v2.4", GitRefKind::Tag)],
    )]);
    let labels = commit_labels(&rows[0].item.refs, Some("main"));
    assert_eq!(super::labels::glyph(labels[0].kind), HugeIcon::Tag);
    assert_eq!(super::labels::glyph(LabelKind::Remote), HugeIcon::Cloud);
    assert_eq!(super::labels::glyph(LabelKind::Branch), HugeIcon::GitBranch);
}

#[gpui::test]
fn the_age_column_uses_the_shared_relative_time(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, 520.);
    let graph = mounted.graph.clone();
    let ages = graph.read_with(cx, |graph, _| {
        graph
            .rows()
            .iter()
            .map(|row| graph.age(&row.commit))
            .collect::<Vec<_>>()
    });
    let clock = utc_clock();
    let eight_days = format_date(
        NOW_MS - 8 * 86_400_000,
        NOW_MS,
        &clock.tz,
        clock.text.as_ref(),
    );
    assert_eq!(ages, ["now", "5m", "3d", eight_days.as_str()]);
    assert_ne!(eight_days, "8d");
}

#[test]
fn initials_take_the_first_and_last_words() {
    assert_eq!(initials("Maya Chen"), "MC");
    assert_eq!(initials("mikhaben"), "M");
    assert_eq!(initials("Jean-Luc van Damme"), "JD");
    assert_eq!(initials(""), "");
}

const SINGLE_LANE_ROWS: usize = 30;
const OCTOPUS_PARENTS: usize = 4;

fn single_lane_then_four_lanes() -> Vec<GitCommit> {
    let linear: Vec<String> = (0..SINGLE_LANE_ROWS)
        .map(|row| format!("l{row:07}"))
        .collect();
    let octopus: Vec<String> = (0..OCTOPUS_PARENTS)
        .map(|lane| format!("p{lane:07}"))
        .collect();
    let mut commits: Vec<GitCommit> = linear
        .iter()
        .enumerate()
        .map(|(row, sha)| {
            let parent = linear.get(row + 1).map_or("m0000000", String::as_str);
            commit(sha, &[parent], "Maya Chen", 60, "A single-lane commit", &[])
        })
        .collect();
    let parents: Vec<&str> = octopus.iter().map(String::as_str).collect();
    commits.push(commit(
        "m0000000",
        &parents,
        "Maya Chen",
        120,
        "Octopus",
        &[],
    ));
    commits.extend(
        octopus
            .iter()
            .map(|sha| commit(sha, &["r0000000"], "Maya Chen", 180, "One of four", &[])),
    );
    commits.push(commit("r0000000", &[], "Maya Chen", 240, "Root", &[]));
    commits
}

fn graph_column(mounted: &Mounted, cx: &mut VisualTestContext) -> f32 {
    mounted.graph.read_with(cx, |graph, _| graph.graph_width)
}

fn title_left(cx: &mut VisualTestContext, index: usize) -> gpui::Pixels {
    let selector: &'static str = format!("history-title-{index}").leak();
    cx.debug_bounds(selector).expect("a drawn title").left()
}

fn scroll_to(mounted: &Mounted, index: usize, cx: &mut VisualTestContext) {
    mounted.graph.update(cx, |graph, _| {
        graph
            .scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Bottom)
    });
}

#[gpui::test]
fn the_graph_column_is_as_wide_as_the_widest_graph_among_the_rows_on_screen(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, 520.);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    mounted.graph.update(cx, |graph, cx| {
        seed(graph, single_lane_then_four_lanes(), cx)
    });
    settle(cx);
    let (single, four) = mounted.graph.read_with(cx, |graph, _| {
        let rows = graph.rows();
        (rows[0].graph.width, rows[SINGLE_LANE_ROWS + 2].graph.width)
    });
    assert!(
        four > single,
        "the fixture's lower rows draw more lanes: {four} {single}"
    );
    assert_eq!(
        graph_column(&mounted, cx),
        single,
        "rows far below the screen widen the column above"
    );
    let row = cx.debug_bounds("history-row-0").expect("the first row");
    assert_eq!(title_left(cx, 0), row.left() + px(single + 4.));

    let last = SINGLE_LANE_ROWS + OCTOPUS_PARENTS + 1;
    scroll_to(&mounted, last, cx);
    mounted.graph.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(
        graph_column(&mounted, cx),
        four,
        "a scroll the list applies while drawing leaves the column on the rows above"
    );
    let graph = mounted.graph.clone();
    let drawn = cx.update(|window, cx| graph.read(cx).drawn_rows(window).rows);
    assert!(drawn.contains(&(SINGLE_LANE_ROWS + 2)), "{drawn:?}");
    let lefts: Vec<_> = drawn
        .filter(|index| *index <= last)
        .map(|index| title_left(cx, index))
        .collect();
    assert!(
        lefts.windows(2).all(|pair| pair[0] == pair[1]),
        "titles on screen share one left edge: {lefts:?}"
    );
}

#[gpui::test]
fn scrolling_moves_the_graph_column_with_the_motion_helper_and_then_holds_still(
    cx: &mut TestAppContext,
) {
    let (mounted, cx) = mounted(cx, 520.);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    mounted.graph.update(cx, |graph, cx| {
        seed(graph, single_lane_then_four_lanes(), cx)
    });
    settle(cx);
    let narrow = graph_column(&mounted, cx);
    scroll_to(&mounted, SINGLE_LANE_ROWS + OCTOPUS_PARENTS + 1, cx);
    settle(cx);
    let wide = mounted.graph.read_with(cx, |graph, _| {
        graph.rows()[SINGLE_LANE_ROWS + 2].graph.width
    });
    assert_eq!(
        graph_column(&mounted, cx),
        narrow,
        "the column jumped to {wide} without easing"
    );
    cx.executor().advance_clock(minicode_theme::MOTION.base / 2);
    settle(cx);
    let moving = graph_column(&mounted, cx);
    assert!(
        narrow < moving && moving < wide,
        "halfway through the motion the column sits between {narrow} and {wide}: {moving}"
    );
    cx.executor().advance_clock(minicode_theme::MOTION.base);
    settle(cx);
    assert_eq!(graph_column(&mounted, cx), wide);
    for _ in 0..3 {
        cx.executor().advance_clock(minicode_theme::MOTION.base);
        settle(cx);
        assert_eq!(
            graph_column(&mounted, cx),
            wide,
            "the same rows on screen keep one width"
        );
    }
}

#[gpui::test]
fn the_motion_tick_alone_carries_the_graph_column_to_its_width(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, 520.);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    mounted.graph.update(cx, |graph, cx| {
        seed(graph, single_lane_then_four_lanes(), cx)
    });
    settle(cx);
    let narrow = graph_column(&mounted, cx);
    let wide = mounted.graph.read_with(cx, |graph, _| {
        graph.rows()[SINGLE_LANE_ROWS + 2].graph.width
    });
    scroll_to(&mounted, SINGLE_LANE_ROWS + OCTOPUS_PARENTS + 1, cx);
    mounted.graph.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let mut seen = vec![graph_column(&mounted, cx)];
    let ticks = minicode_theme::MOTION.base.as_millis() / minicode_ui::motion::TICK.as_millis() + 2;
    for _ in 0..ticks {
        cx.executor().advance_clock(minicode_ui::motion::TICK);
        cx.run_until_parked();
        seen.push(graph_column(&mounted, cx));
    }
    assert!(
        seen.iter().any(|width| narrow < *width && *width < wide),
        "no frame between {narrow} and {wide}: {seen:?}"
    );
    assert_eq!(
        seen.last().copied(),
        Some(wide),
        "the motion tick stopped short of the target: {seen:?}"
    );
}

#[gpui::test]
fn the_time_column_is_exactly_as_wide_as_its_widest_time(cx: &mut TestAppContext) {
    let (mounted, cx) = mounted(cx, 520.);
    mounted.graph.update(cx, |graph, cx| {
        seed(
            graph,
            vec![
                commit("n2000000", &["n1000000"], "Maya Chen", 10, "Just now", &[]),
                commit("n1000000", &[], "Maya Chen", 20, "Also just now", &[]),
            ],
            cx,
        )
    });
    settle(cx);
    let now_only = cx.debug_bounds("history-age-0").expect("the age cell");
    assert!(
        now_only.size.width > px(0.) && now_only.size.width < px(44.),
        "\"now\" alone keeps no 44 px floor: {now_only:?}"
    );
    mounted
        .graph
        .update(cx, |graph, cx| seed(graph, history(), cx));
    settle(cx);
    let ages = cx
        .debug_bounds("history-age-3")
        .expect("the dated age cell");
    let width = mounted.graph.read_with(cx, |graph, _| graph.age_width);
    assert_eq!(ages.size.width, px(width));
    assert!(ages.size.width > now_only.size.width, "{ages:?}");
}

#[gpui::test]
fn a_short_author_name_sits_one_column_gap_before_the_time(cx: &mut TestAppContext) {
    use super::row::{AUTHOR_GAP, AUTHOR_NAME_MAX, AVATAR, COLUMN_GAP};
    let (mounted, cx) = mounted(cx, 900.);
    mounted.graph.update(cx, |graph, cx| {
        seed(
            graph,
            vec![commit("a1000000", &[], "Al", 60, "Short author", &[])],
            cx,
        )
    });
    settle(cx);
    let name = cx.debug_bounds("history-author-name-0").expect("the name");
    let age = cx.debug_bounds("history-age-0").expect("the age");
    let gap = age.left() - name.right();
    assert!(
        gap >= px(COLUMN_GAP) && gap < px(COLUMN_GAP + 1.),
        "dead space between the name {name:?} and the time {age:?}: the name's measured width is rounded up to a whole pixel, no more"
    );

    let long = "Bartholomew Montgomery-Fitzwilliam of the Northern Reaches";
    mounted.graph.update(cx, |graph, cx| {
        seed(
            graph,
            vec![
                commit("b2000000", &["b1000000"], long, 60, "Long author", &[]),
                commit("b1000000", &[], "Al", 120, "Short author", &[]),
            ],
            cx,
        )
    });
    settle(cx);
    let avatar = cx
        .debug_bounds("history-author-1")
        .expect("the short author");
    let age = cx.debug_bounds("history-age-1").expect("the age");
    assert_eq!(
        age.left() - avatar.left(),
        px(AVATAR + AUTHOR_GAP + AUTHOR_NAME_MAX + COLUMN_GAP),
        "the widest name caps at {AUTHOR_NAME_MAX} px and sets every row's column"
    );
    let name = cx
        .debug_bounds("history-author-name-0")
        .expect("the long name");
    assert!(name.size.width <= px(AUTHOR_NAME_MAX), "{name:?}");
}
