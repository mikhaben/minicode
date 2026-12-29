use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext as _, px, size};
use minicode_app_client::rules::git_rules::graph::GRAPH_ROW_PX;
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::git::{
    GitCommitDetails, GitCommitter, GitHistoryCursor, GitRef, GitRefKind,
};
use minicode_launch::headless::Capture;

use super::card_tests::long_title;
use super::column_tests::{commit, fixed_now, long_subject, seed, utc_clock};
use super::*;
use minicode_app_core::testing::settle_capture;

const HEIGHT: f32 = 420.;
const CARD_HEIGHT: f32 = 720.;
const SHORT_PANE: f32 = 320.;
const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const ZOOM: f32 = 1.5;
const ZOOMED_WINDOW: f32 = 780.;
const DEMO_CWD: &str = "/Users/demo/code/minicode";
const DEMO_EMAIL: &str = "demo@example.com";
const POPUP_ROW: usize = 9;
const WAIT_LIMIT: Duration = Duration::from_secs(15);

fn demo_history() -> Vec<GitCommit> {
    let mut commits = history();
    let demo_sha = "a".repeat(40);
    let renamed = commits[POPUP_ROW].sha.clone();
    for commit in &mut commits {
        if commit.author == "Maya Chen" {
            commit.author_email = DEMO_EMAIL.into();
        }
        for parent in &mut commit.parents {
            if *parent == renamed {
                parent.clone_from(&demo_sha);
            }
        }
    }
    commits[POPUP_ROW].sha = demo_sha;
    commits[POPUP_ROW].short_sha = "aaaaaaa".into();
    commits
}

fn wait(capture: &mut Capture, window: AnyWindowHandle, what: &str, ready: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        settle_capture(capture, window);
        if capture.app().update(|cx| ready(cx)) {
            return;
        }
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "{what}: not ready within {WAIT_LIMIT:?}"
        );
    }
}

fn history() -> Vec<GitCommit> {
    let (maya, jonas, priya) = ("Maya Chen", "Jonas Weber", "Priya Raman");
    let mut head = commit(
        "c9a1f00",
        &["c8b2e11"],
        maya,
        2 * MINUTE,
        "Released v2.4",
        &[
            ("main", GitRefKind::Local),
            ("origin/main", GitRefKind::Remote),
            ("v2.4", GitRefKind::Tag),
        ],
    );
    head.head = true;
    vec![
        head,
        commit(
            "c8b2e11",
            &["c7c3d22", "s2d4c33"],
            jonas,
            18 * MINUTE,
            "Merged streaming-responses into main",
            &[],
        ),
        commit(
            "s2d4c33",
            &["s1e5b44"],
            priya,
            HOUR,
            "Rendered assistant replies token by token",
            &[("streaming-responses", GitRefKind::Local)],
        ),
        commit(
            "s1e5b44",
            &["c7c3d22"],
            priya,
            2 * HOUR,
            "Buffered partial tool calls while streaming",
            &[],
        ),
        commit(
            "c7c3d22",
            &["c6f6a55", "t2a7f66"],
            jonas,
            3 * HOUR,
            "Merged hybrid-search into main",
            &[],
        ),
        commit(
            "t2a7f66",
            &["t1b8e77"],
            maya,
            5 * HOUR,
            "Cached embeddings for repeated document chunks",
            &[("hybrid-search", GitRefKind::Local)],
        ),
        commit(
            "t1b8e77",
            &["c5c9d88"],
            maya,
            6 * HOUR,
            &long_subject(),
            &[],
        ),
        commit(
            "c6f6a55",
            &["c5c9d88"],
            priya,
            8 * HOUR,
            "Fixed citation links in generated answers",
            &[],
        ),
        commit(
            "c5c9d88",
            &["c4d0c99"],
            jonas,
            2 * DAY,
            "Added eval suite for answer accuracy",
            &[],
        ),
        commit(
            "c4d0c99",
            &["c3e1baa"],
            maya,
            3 * DAY,
            "Retried rate-limited model calls with backoff",
            &[],
        ),
        commit(
            "c3e1baa",
            &[],
            maya,
            9 * DAY,
            "Set up chat interface and conversation storage",
            &[],
        ),
    ]
}

#[derive(Debug)]
struct Geometry {
    pitch: f32,
    dot: f32,
    ring: f32,
}

fn geometry(window: &Window) -> Geometry {
    let current = lane_color(LaneColor::Current);
    let mut discs: Vec<(f32, f32)> = window
        .painted_quads()
        .iter()
        .filter(|quad| quad.background.as_solid() == Some(current))
        .filter(|quad| (quad.bounds.size.width.0 - quad.bounds.size.height.0).abs() < 0.01)
        .map(|quad| {
            (
                quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.,
                quad.bounds.size.width.0,
            )
        })
        .collect();
    discs.sort_by(|a, b| a.0.total_cmp(&b.0));
    Geometry {
        pitch: discs
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].0)
            .filter(|gap| *gap > 1.)
            .fold(f32::MAX, f32::min),
        dot: discs.iter().map(|disc| disc.1).fold(f32::MAX, f32::min),
        ring: discs.first().map(|disc| disc.1).unwrap_or_default(),
    }
}

struct Demo {
    machine: Machine,
    server: minicode_app_core::testing::support::MockServer,
    runtime: tokio::runtime::Runtime,
}

fn demo(capture: &mut Capture) -> Demo {
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    capture.app().update(|cx| {
        minicode_app_core::testing::init_theme(cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let server = minicode_app_core::testing::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = capture.app().update(|cx| {
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_app_core::client_options::client_options(),
            )
        });
        Machine::local(machines, source, cx)
    });
    let opening = Instant::now();
    while !capture
        .app()
        .update(|cx| matches!(machine.status(cx), Some(MachineStatus::Open { .. })))
    {
        assert!(
            opening.elapsed() < WAIT_LIMIT,
            "the mock connection did not open within {WAIT_LIMIT:?}"
        );
        capture.app().run_until_parked();
    }
    Demo {
        machine,
        server,
        runtime,
    }
}

#[test]
#[ignore = "off-screen capture of the History tab; HISTORY_CAPTURE_OUT saves the frames"]
fn capture_history_states() {
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let session = demo(&mut capture);
    let machine = session.machine.clone();
    let out = std::env::var_os("HISTORY_CAPTURE_OUT").map(PathBuf::from);
    let mut shoot = |name: &str, width: f32, zoom: f32, popup: bool| {
        let machine = machine.clone();
        let window = capture
            .app()
            .open_window(size(px(width), px(HEIGHT)), move |_, cx| {
                cx.new(|cx| {
                    let mut graph =
                        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx);
                    seed(&mut graph, demo_history(), cx);
                    graph.ask_authors(false, cx);
                    graph
                })
            })
            .expect("off-screen History");
        let graph = capture
            .app()
            .update_window(window.into(), |_, window, _| {
                window.root::<HistoryGraph>().flatten()
            })
            .expect("the History window")
            .expect("the History view");
        wait(
            &mut capture,
            window.into(),
            "the demo author's avatar",
            |cx| {
                let graph = graph.read(cx);
                graph.known_author(&graph.rows()[0].commit).is_some()
            },
        );
        if popup {
            let sha = graph.update(capture.app(), |graph, cx| {
                let sha = graph.rows()[POPUP_ROW].commit.sha.clone();
                graph.toggle_author(&sha, cx);
                sha
            });
            wait(&mut capture, window.into(), "the popup's counts", |cx| {
                matches!(
                    graph.read(cx).changed(&sha),
                    Some(author_popup::Changed::Counted { .. })
                )
            });
        }
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.set_content_zoom(zoom, cx)
            })
            .expect("zoom the window");
        settle_capture(&mut capture, window.into());
        let (scale, measured, wide) = capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                (
                    window.scale_factor(),
                    geometry(window),
                    window
                        .root::<HistoryGraph>()
                        .flatten()
                        .is_some_and(|graph| graph.read(cx).wide),
                )
            })
            .expect("measure the graph");
        let image = capture
            .app()
            .capture_screenshot(window.into())
            .expect("a History image");
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).expect("capture folder");
            image
                .save(dir.join(format!("{name}.png")))
                .expect("save capture");
        }
        (scale, measured, wide)
    };
    let mut plain = None;
    for (width, named) in [(520., true), (380., false), (288., false), (220., false)] {
        let (scale, measured, wide) = shoot(&format!("history-{width}"), width, 1., false);
        assert_eq!(wide, named, "the author name at a {width} px pane");
        plain.get_or_insert((scale, measured));
    }
    let (scale, plain) = plain.expect("the 520 px capture");
    let (zoomed_scale, zoomed, wide) = shoot("history-520-zoom-150", ZOOMED_WINDOW, ZOOM, false);
    assert!(wide, "780 points at 150% keep the 520 px layout");
    assert_eq!(zoomed_scale, scale * ZOOM);
    for (what, base, scaled) in [
        ("row pitch", plain.pitch, zoomed.pitch),
        ("node dot", plain.dot, zoomed.dot),
        ("head ring", plain.ring, zoomed.ring),
    ] {
        assert!(
            (scaled - base * ZOOM).abs() <= 1.,
            "{what}: {base} device px at 100% and {scaled} at 150%"
        );
    }
    eprintln!("history geometry at scale {scale}: {plain:?}; at {zoomed_scale}: {zoomed:?}");
    shoot("history-popup", 520., 1., true);
}

const SINGLE_LANE_TOP: usize = 20;
const SINGLE_LANE_TAIL: usize = 18;
const PAGED_POPUP_ROW: usize = 6;

fn paged_history() -> Vec<GitCommit> {
    let authors = ["Maya Chen", "Jonas Weber", "Priya Raman", "Al"];
    let subjects = [
        "Cached embeddings for repeated document chunks",
        "Fixed citation links in generated answers",
        "Retried rate-limited model calls with backoff",
        "Rendered assistant replies token by token",
    ];
    let linear = |prefix: &str, count: usize, then: &str, age: i64| -> Vec<GitCommit> {
        (0..count)
            .map(|row| {
                let parent = if row + 1 == count {
                    then.to_owned()
                } else {
                    format!("{prefix}{:06}", row + 1)
                };
                commit(
                    &format!("{prefix}{row:06}"),
                    &[parent.as_str()],
                    authors[row % authors.len()],
                    age + row as i64 * 37 * MINUTE,
                    subjects[row % subjects.len()],
                    &[],
                )
            })
            .collect()
    };
    let mut commits = linear("ta", SINGLE_LANE_TOP, "m1000000", 2 * MINUTE);
    commits[0].head = true;
    commits[0].refs = vec![
        GitRef {
            name: "main".into(),
            kind: GitRefKind::Local,
        },
        GitRef {
            name: "origin/main".into(),
            kind: GitRefKind::Remote,
        },
    ];
    let lanes_age = 2 * DAY;
    commits.extend([
        commit(
            "m1000000",
            &["m2000000", "b1000000"],
            "Jonas Weber",
            lanes_age,
            "Merged hybrid-search into main",
            &[],
        ),
        commit(
            "b1000000",
            &["b2000000"],
            "Maya Chen",
            lanes_age + HOUR,
            "Ranked passages by hybrid score",
            &[("hybrid-search", GitRefKind::Local)],
        ),
        commit(
            "m2000000",
            &["m3000000", "c1000000"],
            "Priya Raman",
            lanes_age + 2 * HOUR,
            "Merged streaming-responses into main",
            &[],
        ),
        commit(
            "c1000000",
            &["c2000000"],
            "Priya Raman",
            lanes_age + 3 * HOUR,
            "Streamed tool calls",
            &[("streaming-responses", GitRefKind::Local)],
        ),
        commit(
            "b2000000",
            &["m3000000"],
            "Maya Chen",
            lanes_age + 4 * HOUR,
            "Indexed passages for keyword search",
            &[],
        ),
        commit(
            "c2000000",
            &["m3000000"],
            "Priya Raman",
            lanes_age + 5 * HOUR,
            "Buffered partial replies",
            &[],
        ),
        commit(
            "m3000000",
            &["tb000000"],
            "Jonas Weber",
            lanes_age + 6 * HOUR,
            "Added eval suite for answer accuracy",
            &[],
        ),
    ]);
    commits.extend(linear("tb", SINGLE_LANE_TAIL, "", 3 * DAY));
    let last = commits.last_mut().expect("the tail");
    last.parents.clear();
    let demo_sha = "a".repeat(40);
    let renamed = commits[PAGED_POPUP_ROW].sha.clone();
    for commit in &mut commits {
        if commit.author == "Maya Chen" {
            commit.author_email = DEMO_EMAIL.into();
        }
        for parent in &mut commit.parents {
            if *parent == renamed {
                parent.clone_from(&demo_sha);
            }
        }
    }
    commits[PAGED_POPUP_ROW].sha = demo_sha;
    commits[PAGED_POPUP_ROW].short_sha = "aaaaaaa".into();
    commits
}

#[derive(Clone, Copy)]
enum Place {
    Top,
    Lanes,
    End,
}

#[test]
#[ignore = "off-screen capture of the paged History tab; HISTORY_CAPTURE_OUT saves the frames"]
fn capture_history_paged_columns() {
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let session = demo(&mut capture);
    let faults = minicode_app_core::testing::support::mock_fault::FaultControl::open(
        session.runtime.handle(),
        &session.server,
    );
    faults.send(serde_json::json!({ "action": "hold", "method": "git.history" }));
    let out = std::env::var_os("HISTORY_CAPTURE_OUT").map(PathBuf::from);
    let commits = paged_history();
    let next = GitHistoryCursor {
        tips: vec![commits[0].sha.clone()],
        skip: commits.len() as u32,
    };
    let mut shoot = |name: &str, width: f32, place: Place, failed: bool, popup: bool| {
        let (machine, commits, next) = (session.machine.clone(), commits.clone(), next.clone());
        let window = capture
            .app()
            .open_window(size(px(width), px(HEIGHT)), move |_, cx| {
                cx.new(|cx| {
                    let mut graph =
                        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx);
                    seed(&mut graph, commits, cx);
                    graph.pages.next = Some(next);
                    graph.ask_authors(false, cx);
                    graph
                })
            })
            .expect("off-screen History");
        let graph = capture
            .app()
            .update_window(window.into(), |_, window, _| {
                window.root::<HistoryGraph>().flatten()
            })
            .expect("the History window")
            .expect("the History view");
        wait(
            &mut capture,
            window.into(),
            "the demo author's avatar",
            |cx| {
                let graph = graph.read(cx);
                graph.known_author(&graph.rows()[0].commit).is_some()
            },
        );
        let count = capture.app().update(|cx| graph.read(cx).rows().len());
        let shown = match place {
            Place::Top => 0,
            Place::Lanes => SINGLE_LANE_TOP - 2,
            Place::End => count,
        };
        graph.update(capture.app(), |graph, cx| {
            if failed {
                graph.pages.error = Some("Unknown commit".into());
            }
            graph
                .scroll
                .scroll_to_item(shown, gpui::ScrollStrategy::Top);
            if popup {
                let sha = graph.rows()[PAGED_POPUP_ROW].commit.sha.clone();
                graph.toggle_author(&sha, cx);
            }
            cx.notify();
        });
        if popup {
            wait(&mut capture, window.into(), "the popup's counts", |cx| {
                let graph = graph.read(cx);
                matches!(
                    graph.changed(&graph.rows()[PAGED_POPUP_ROW].commit.sha),
                    Some(author_popup::Changed::Counted { .. })
                )
            });
        }
        settle_capture(&mut capture, window.into());
        settle_capture(&mut capture, window.into());
        let (column, first) = capture.app().update(|cx| {
            let graph = graph.read(cx);
            (graph.graph_width, graph.rows()[0].graph.width)
        });
        let image = capture
            .app()
            .capture_screenshot(window.into())
            .expect("a History image");
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).expect("capture folder");
            image
                .save(dir.join(format!("{name}.png")))
                .expect("save capture");
        }
        (column, first)
    };
    for width in [380., 520., 900.] {
        let (column, single) = shoot(
            &format!("paged-{width}-top"),
            width,
            Place::Top,
            false,
            false,
        );
        assert_eq!(
            column, single,
            "{width}: the lanes below the screen widen the top rows' column"
        );
    }
    let (column, single) = shoot("paged-520-lanes", 520., Place::Lanes, false, false);
    assert!(
        column > single,
        "the multi-lane stretch widens its column: {column}"
    );
    shoot("paged-520-end-loading", 520., Place::End, false, false);
    shoot("paged-520-end-failed", 520., Place::End, true, false);
    shoot("paged-900-popup", 900., Place::Top, false, true);
    shoot("paged-380-popup", 380., Place::Top, false, true);
}

const MEASURED_COMMITS: usize = 5_000;
const MEASURED_AUTHORS: usize = 40;
const MEASURE_PASSES: usize = 5;

#[test]
#[ignore = "times the History column measurement over 5,000 commits; run in release"]
fn measure_the_column_widths_of_five_thousand_commits() {
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let session = demo(&mut capture);
    let names: Vec<String> = (0..MEASURED_AUTHORS)
        .map(|index| format!("Author Number {index}"))
        .collect();
    let commits: Vec<GitCommit> = (0..MEASURED_COMMITS)
        .map(|index| {
            let parent = format!("{:040x}", index + 1);
            commit(
                &format!("{index:040x}"),
                &[parent.as_str()],
                &names[index % MEASURED_AUTHORS],
                index as i64 * 37 * MINUTE,
                "Measured",
                &[],
            )
        })
        .collect();
    let machine = session.machine.clone();
    let window = capture
        .app()
        .open_window(size(px(900.), px(HEIGHT)), move |_, cx| {
            cx.new(|cx| {
                let mut graph = HistoryGraph::new(
                    machine,
                    "/synthetic/measured".into(),
                    fixed_now,
                    utc_clock(),
                    cx,
                );
                seed(&mut graph, commits, cx);
                graph
            })
        })
        .expect("off-screen History");
    let passes = capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            let graph = window
                .root::<HistoryGraph>()
                .flatten()
                .expect("the History view");
            (0..MEASURE_PASSES)
                .map(|_| {
                    graph.update(cx, |graph, _| {
                        graph.ages_measured_at = None;
                        graph.names_measured = false;
                        let started = Instant::now();
                        graph.measure_ages(window);
                        graph.measure_names(window);
                        started.elapsed()
                    })
                })
                .collect::<Vec<_>>()
        })
        .expect("the History window");
    eprintln!(
        "History column measurement over {MEASURED_COMMITS} commits: first pass {:?}, then {:?}",
        passes[0],
        &passes[1..]
    );
}

fn labelled_rows() -> Vec<GitCommit> {
    let tag = [("v2.4", GitRefKind::Tag)];
    let two = [
        ("main", GitRefKind::Local),
        ("origin/main", GitRefKind::Remote),
        ("v2.3", GitRefKind::Tag),
    ];
    let five = [
        ("release", GitRefKind::Local),
        ("v2.2", GitRefKind::Tag),
        ("hotfix-streaming", GitRefKind::Local),
        ("origin/review", GitRefKind::Remote),
        ("experiment", GitRefKind::Local),
    ];
    let mut head = commit(
        "e3000000",
        &["e2000000"],
        "Maya Chen",
        2 * MINUTE,
        "Released v2.4",
        &tag,
    );
    head.head = true;
    vec![
        head,
        commit(
            "e2000000",
            &["e1000000"],
            "Jonas Weber",
            HOUR,
            "Merged streaming-responses into main",
            &two,
        ),
        commit(
            "e1000000",
            &["e0000000"],
            "Priya Raman",
            DAY,
            &long_subject(),
            &five,
        ),
        commit(
            "e0000000",
            &[],
            "Maya Chen",
            2 * DAY,
            "Set up chat storage",
            &[],
        ),
    ]
}

fn long_details() -> GitCommitDetails {
    GitCommitDetails {
        body: (1..=40)
            .map(|line| match line % 7 {
                0 => String::new(),
                _ => format!("Line {line}: the reranker now reads cached embeddings first."),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        truncated: true,
        committer: GitCommitter {
            name: "Demo Developer".into(),
            email: DEMO_EMAIL.into(),
            timestamp: 0,
        },
    }
}

#[test]
#[ignore = "off-screen capture of History labels and the commit card; HISTORY_CAPTURE_OUT saves the frames"]
fn capture_history_labels_and_card() {
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let session = demo(&mut capture);
    let out = std::env::var_os("HISTORY_CAPTURE_OUT").map(PathBuf::from);
    let save = |capture: &mut Capture, window: AnyWindowHandle, name: &str| {
        settle_capture(capture, window);
        settle_capture(capture, window);
        let image = capture
            .app()
            .capture_screenshot(window)
            .expect("a History image");
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).expect("capture folder");
            image
                .save(dir.join(format!("{name}.png")))
                .expect("save capture");
        }
    };
    for width in [380., 520., 900.] {
        let machine = session.machine.clone();
        let window = capture
            .app()
            .open_window(size(px(width), px(HEIGHT)), move |_, cx| {
                cx.new(|cx| {
                    let mut graph =
                        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx);
                    seed(&mut graph, labelled_rows(), cx);
                    graph
                })
            })
            .expect("off-screen History");
        save(&mut capture, window.into(), &format!("labels-{width}"));
    }
    for (name, width, height, row, long, title) in [
        ("card-288-committer", 288., CARD_HEIGHT, 2, false, false),
        ("card-900-committer", 900., CARD_HEIGHT, 2, false, false),
        ("card-288-no-body", 288., CARD_HEIGHT, 0, false, false),
        ("card-900-no-body", 900., CARD_HEIGHT, 0, false, false),
        ("card-288-long-body", 288., CARD_HEIGHT, 2, true, false),
        ("card-900-long-body", 900., CARD_HEIGHT, 2, true, false),
        ("card-long-title-288", 288., CARD_HEIGHT, 2, false, true),
        ("card-short-pane", 288., SHORT_PANE, 2, false, true),
    ] {
        let machine = session.machine.clone();
        let window = capture
            .app()
            .open_window(size(px(width), px(height)), move |_, cx| {
                cx.new(|cx| {
                    let mut graph =
                        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx);
                    graph.set_branch(Some("main".into()), cx);
                    graph
                })
            })
            .expect("off-screen History");
        let graph = capture
            .app()
            .update_window(window.into(), |_, window, _| {
                window.root::<HistoryGraph>().flatten()
            })
            .expect("the History window")
            .expect("the History view");
        wait(&mut capture, window.into(), "the demo history", |cx| {
            graph.read(cx).rows().len() == 4
        });
        let sha = graph.update(capture.app(), |graph, cx| {
            let sha = graph.rows()[row].commit.sha.clone();
            if title {
                graph.rows[row].commit.subject = long_title();
            }
            if long {
                graph
                    .popup
                    .details
                    .insert(sha.clone(), commit_card::Details::Read(long_details()));
            }
            graph.toggle_author(&sha, cx);
            sha
        });
        wait(
            &mut capture,
            window.into(),
            "the card's details and counts",
            |cx| {
                let graph = graph.read(cx);
                matches!(graph.details(&sha), Some(commit_card::Details::Read(_)))
                    && matches!(
                        graph.changed(&sha),
                        Some(author_popup::Changed::Counted { .. })
                    )
            },
        );
        save(&mut capture, window.into(), name);
    }
}

const SHORT_HEAD: &str = "Ship release notes";
const LABEL_PILL: f32 = 16.;
const SWEEP_WIDEST: u32 = 900;
const SWEEP_AUTHOR: &str = "Alexandria Montgomery-Fitzgerald";

fn first_label_left(capture: &mut Capture, window: AnyWindowHandle) -> f32 {
    capture
        .app()
        .update_window(window, |_, window, _| {
            let scale = window.scale_factor();
            let head = lane_color(LaneColor::Current);
            let quads = window.painted_quads();
            let row_middle = quads
                .iter()
                .filter(|quad| quad.background.as_solid() == Some(head))
                .map(|quad| quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.)
                .fold(f32::MAX, f32::min);
            quads
                .iter()
                .filter(|quad| (quad.bounds.size.height.0 - LABEL_PILL * scale).abs() < 0.01)
                .filter(|quad| {
                    let middle = quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.;
                    (middle - row_middle).abs() < GRAPH_ROW_PX * scale / 2.
                })
                .map(|quad| quad.bounds.origin.x.0 / scale)
                .reduce(f32::min)
        })
        .expect("the History window")
        .expect("a label pill on the HEAD row")
}

#[test]
#[ignore = "real font metrics: a short HEAD title keeps its whole width at the label fit boundary"]
fn capture_history_head_title_keeps_its_width_at_the_label_fit_boundary() {
    let mut capture = Capture::new(minicode_ui::IconAssets);
    let session = demo(&mut capture);
    let machine = session.machine.clone();
    let mut head = commit(
        "f1000000",
        &["f0000000"],
        SWEEP_AUTHOR,
        MINUTE,
        SHORT_HEAD,
        &[
            ("main", GitRefKind::Local),
            ("v2.4.0-rc.1", GitRefKind::Tag),
            ("release-candidate-four", GitRefKind::Local),
            ("hotfix-streaming-replies", GitRefKind::Local),
        ],
    );
    head.head = true;
    let rows = vec![
        head,
        commit("f0000000", &[], SWEEP_AUTHOR, DAY, "Root", &[]),
    ];
    let window = capture
        .app()
        .open_window(size(px(SWEEP_WIDEST as f32), px(HEIGHT)), move |_, cx| {
            let graph = cx.new(|cx| {
                let mut graph =
                    HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx);
                seed(&mut graph, rows, cx);
                graph
            });
            cx.new(|_| super::column_tests::Pane {
                graph,
                width: SWEEP_WIDEST as f32,
            })
        })
        .expect("off-screen History");
    let window: AnyWindowHandle = window.into();
    let pane = capture
        .app()
        .update_window(window, |_, window, _| {
            window.root::<super::column_tests::Pane>().flatten()
        })
        .expect("the History window")
        .expect("the History pane");
    settle_capture(&mut capture, window);
    let (semibold, regular) = capture
        .app()
        .update_window(window, |_, window, _| {
            (
                row::weighted_width(window, ROW_TEXT, gpui::FontWeight::SEMIBOLD, SHORT_HEAD),
                row::text_width(window, ROW_TEXT, SHORT_HEAD),
            )
        })
        .expect("the History window");
    assert!(
        semibold < labels::TITLE_MIN && semibold - regular >= 2.,
        "the HEAD title must be short and wider in semibold: {semibold} against {regular}"
    );
    let whole = first_label_left(&mut capture, window);
    let mut drawn = std::collections::BTreeSet::new();
    for width in (row::AUTHOR_NAME_MIN_PANE as u32..SWEEP_WIDEST).rev() {
        pane.update(capture.app(), |pane, cx| {
            pane.width = width as f32;
            cx.notify();
        });
        settle_capture(&mut capture, window);
        let left = first_label_left(&mut capture, window);
        drawn.insert(pills(&mut capture, window));
        assert!(
            left >= whole - 0.5,
            "{width}: the labels took the HEAD title's width: first label at {left}, at {whole} beside the whole title"
        );
    }
    assert!(
        drawn.len() >= 2,
        "the sweep crossed no label fit boundary: {drawn:?}"
    );
}

fn pills(capture: &mut Capture, window: AnyWindowHandle) -> Vec<i32> {
    capture
        .app()
        .update_window(window, |_, window, _| {
            let scale = window.scale_factor();
            window
                .painted_quads()
                .iter()
                .filter(|quad| (quad.bounds.size.height.0 - LABEL_PILL * scale).abs() < 0.01)
                .map(|quad| (quad.bounds.size.width.0 / scale).round() as i32)
                .collect()
        })
        .expect("the History window")
}
