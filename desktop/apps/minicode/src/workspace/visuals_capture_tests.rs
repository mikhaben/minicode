use std::path::PathBuf;

use minicode_launch::parity::parse_actions;

use super::feed_send_capture_tests::{STEP, open_served};
use crate::support;

const SETTLE_FRAMES: usize = 6;

const CLEAR_TOASTS: &str = r#"[{"click_label":"Dismiss harness updates"},{"click_label":"Hide: Polish the session sidebar"}]"#;

const CHARTS: [&str; 9] = [
    "visual-stats",
    "visual-meters",
    "visual-bar",
    "visual-grouped",
    "visual-stacked",
    "visual-horizontal",
    "visual-line",
    "visual-area",
    "visual-donut",
];

const OTHERS: [&str; 9] = [
    "visual-callouts",
    "visual-svg",
    "visual-row",
    "visual-unknown",
    "visual-empty",
    "visual-many",
    "mermaid-flowchart",
    "mermaid-sequence",
    "mermaid-state",
];

fn capture(sessions: &[&str]) {
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let mut strip = open_served(&out, support::serve_fixture("demo", "visuals"));
    let workspace = strip.workspace.clone();
    let window = strip.window;
    strip
        .capture
        .replay(
            "clear toasts",
            parse_actions(CLEAR_TOASTS).expect("toast actions"),
        )
        .expect("the demo toasts dismiss");
    for session in sessions {
        strip
            .capture
            .app()
            .update_window(window, |_, window, cx| {
                workspace.update(cx, |workspace, cx| workspace.open_id(session, window, cx));
            })
            .expect("the capture window is open");
        for _ in 0..SETTLE_FRAMES {
            strip.frame(STEP);
        }
        strip.save(session);
    }
}

#[test]
#[ignore = "off-screen frames of every visual chart block from the mock server's visuals fixture; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_visual_numbers_and_charts() {
    capture(&CHARTS);
}

#[test]
#[ignore = "off-screen frames of the other visual blocks and every Mermaid kind from the mock server's visuals fixture; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_visual_callouts_drawings_rows_and_mermaid_kinds() {
    capture(&OTHERS);
}

const UNREACHABLE: &str = "mock-remote";
const SETTLE_LIMIT: usize = 200;

fn settle_until(
    strip: &mut super::feed_send_capture_tests::Strip,
    label: &str,
    ready: impl Fn(&super::Workspace) -> bool,
) {
    let workspace = strip.workspace.clone();
    let window = strip.window;
    for _ in 0..SETTLE_LIMIT {
        let done = strip
            .capture
            .app()
            .update_window(window, |_, _, cx| ready(workspace.read(cx)))
            .expect("the capture window is open");
        if done {
            return;
        }
        strip.frame(STEP);
    }
    panic!("{label} did not happen within {SETTLE_LIMIT} frames");
}

#[test]
#[ignore = "off-screen frame of the rail holding an unreachable machine's dimmed rows after its link drops; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_an_unreachable_machines_rows_dimmed_in_the_rail() {
    use minicode_connection::minicode_protocol::remote::{MachineIdParams, MachinesDisconnect};
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("the proof directory");
    let server = support::serve("demo");
    let runtime = minicode_connection::runtime().expect("a control runtime");
    let control = support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let mut strip = open_served(&out, server);
    strip
        .capture
        .replay(
            "clear toasts",
            parse_actions(CLEAR_TOASTS).expect("toast actions"),
        )
        .expect("the demo toasts dismiss");
    let shows_remote = |workspace: &super::Workspace| {
        workspace
            .sessions
            .rows()
            .any(|row| crate::scope::unscoped(&row.id).0.as_deref() == Some(UNREACHABLE))
    };
    settle_until(
        &mut strip,
        "the remote machine's rows arrive",
        |workspace| shows_remote(workspace) && workspace.remotes.contains_key(UNREACHABLE),
    );
    let workspace = strip.workspace.clone();
    strip
        .capture
        .app()
        .update_window(strip.window, |_, _, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.pick_scope(
                    crate::scope::MachineScope::One(Some(UNREACHABLE.into())),
                    cx,
                )
            })
        })
        .expect("the capture window is open");
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    strip.save("reachable-machine-rail");
    control.call::<MachinesDisconnect>(MachineIdParams {
        id: "machine-gateway".into(),
    });
    settle_until(&mut strip, "the machine becomes unreachable", |workspace| {
        shows_remote(workspace) && workspace.machine_unreachable(Some(UNREACHABLE))
    });
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    strip.save("unreachable-machine-rail");
}

#[test]
#[ignore = "off-screen multi-machine presentation; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_multi_machine_repository_groups_and_new_chat() {
    use crate::rail::{Item, SectionKind};
    use minicode_app_client::rules::navigator::SessionSort;
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("proof directory");
    let mut strip = open_served(&out, support::serve("demo"));
    strip
        .capture
        .replay(
            "clear toasts",
            parse_actions(CLEAR_TOASTS).expect("actions"),
        )
        .expect("toasts dismiss");
    settle_until(&mut strip, "both machines have sessions", |workspace| {
        [None, Some(UNREACHABLE)].iter().all(|env| {
            workspace
                .sessions
                .projects()
                .iter()
                .any(|project| project.env.as_deref() == *env && !project.rows.is_empty())
        })
    });
    let workspace = strip.workspace.clone();
    let (local, remote, remote_session) = strip
        .capture
        .app()
        .update_window(strip.window, |_, _, cx| {
            workspace.update(cx, |workspace, cx| {
                let members = [None, Some(UNREACHABLE)].map(|env| {
                    let project = workspace
                        .sessions
                        .projects()
                        .iter()
                        .find(|project| project.env.as_deref() == env && !project.rows.is_empty())
                        .expect("fixture project");
                    (project.cwd.clone(), project.rows[0].id.clone())
                });
                for (path, _) in &members {
                    workspace
                        .sessions
                        .repository_keys
                        .insert(path.clone(), "synthetic.invalid/owner/shared".into());
                }
                workspace.set_session_sort(SessionSort::Project, cx);
                (
                    members[0].0.clone(),
                    members[1].0.clone(),
                    members[1].1.clone(),
                )
            })
        })
        .expect("capture window");
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    strip.capture.app().update_window(strip.window, |_, _, cx| {
        let workspace = workspace.read(cx);
        let headers = workspace.rail_items.iter().filter(|item| matches!(&item.item, Item::Header { kind: SectionKind::Project { project, .. }, .. } if project == &local || project == &remote)).count();
        assert_eq!(headers, 1, "one repository header with merging enabled");
    }).expect("capture window");
    strip.save("merged-machine-project");
    strip
        .capture
        .app()
        .update_window(strip.window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_id(&remote_session, window, cx)
            });
        })
        .expect("capture window");
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    strip.save("remote-machine-tab");
    strip
        .capture
        .app()
        .update_window(strip.window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace
                    .settings
                    .set(crate::listing::repositories::GROUP_ACROSS_MACHINES, "false")
                    .expect("device preference");
                workspace.refresh_rail(cx);
                workspace.new_session(None, window, cx);
            });
        })
        .expect("capture window");
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    strip.capture.app().update_window(strip.window, |_, _, cx| {
        let workspace = workspace.read(cx);
        let headers = workspace.rail_items.iter().filter(|item| matches!(&item.item, Item::Header { kind: SectionKind::Project { project, .. }, .. } if project == &local || project == &remote)).count();
        assert_eq!(headers, 2, "the stored toggle restores physical headers");
    }).expect("capture window");
    strip.save("separate-machines-new-chat");
}

#[test]
#[ignore = "off-screen frames of the local machine's low and full disk notices; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_low_and_full_disk_notices() {
    use minicode_connection::minicode_protocol::backend::{MachineStorage, StorageLevel};
    const GIB: u64 = 1 << 30;
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("proof directory");
    let mut strip = open_served(&out, support::serve("demo"));
    strip
        .capture
        .replay(
            "clear toasts",
            parse_actions(CLEAR_TOASTS).expect("actions"),
        )
        .expect("toasts dismiss");
    settle_until(&mut strip, "the local machine is identified", |workspace| {
        workspace.environment_id.is_some()
    });
    let workspace = strip.workspace.clone();
    for (name, level, available) in [
        ("disk-low", StorageLevel::Low, 18 * GIB),
        ("disk-full", StorageLevel::Critical, GIB + 4 * GIB / 10),
    ] {
        strip
            .capture
            .app()
            .update_window(strip.window, |_, _, cx| {
                workspace.update(cx, |workspace, cx| {
                    let machine = workspace.environment_id.clone().expect("identified");
                    let storage = MachineStorage {
                        level,
                        available_bytes: available,
                        total_bytes: 926 * GIB,
                        low_bytes: 25 * GIB,
                        critical_bytes: 2 * GIB,
                    };
                    workspace.note_storage(&machine, "capture-boot".into(), Some(storage), cx);
                })
            })
            .expect("capture window");
        for _ in 0..SETTLE_FRAMES {
            strip.frame(STEP);
        }
        strip.save(name);
    }
}

#[test]
#[ignore = "off-screen frame of a hovered idle rail row whose Archive button sits on the row's vertical centre; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_a_hovered_rows_archive_button_on_its_centre() {
    use crate::rail::Item;
    use gpui::{Modifiers, MouseMoveEvent, PlatformInput, px};
    use minicode_app_client::rules::session_list::RowIndicatorKind;
    use minicode_ui::locator::{Find, find};
    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("proof directory");
    let mut strip = open_served(&out, support::serve("demo"));
    strip
        .capture
        .replay(
            "clear toasts",
            parse_actions(CLEAR_TOASTS).expect("actions"),
        )
        .expect("toasts dismiss");
    let single_line_idle = |item: &crate::rail::RailItem| match &item.item {
        Item::Session(card)
            if card.indicator.kind == RowIndicatorKind::Time
                && card.linked.is_none()
                && card.branch.is_none()
                && !card.automation =>
        {
            Some((
                crate::rail::selector(&item.key),
                card.label.clone(),
                format!("Archive {}", card.title),
            ))
        }
        _ => None,
    };
    settle_until(&mut strip, "an idle row is listed", |workspace| {
        workspace
            .rail_items
            .iter()
            .any(|item| single_line_idle(item).is_some())
    });
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    let workspace = strip.workspace.clone();
    let window = strip.window;
    let rows = strip
        .capture
        .app()
        .update_window(window, |_, _, cx| {
            workspace
                .read(cx)
                .rail_items
                .iter()
                .filter_map(single_line_idle)
                .collect::<Vec<_>>()
        })
        .expect("capture window");
    strip
        .capture
        .app()
        .update(minicode_ui::locator::start_locating);
    let located = strip
        .capture
        .app()
        .update_window(window, |_, window, cx| {
            minicode_ui::locator::fresh_frame(window, cx)
        })
        .expect("capture window");
    let (row_label, archive_label, archive) = rows
        .into_iter()
        .find_map(|(selector, row, archive)| {
            find(&located, &Find::Id(format!("{selector}-archive")), None)
                .map(|found| (row, archive, found.bounds))
        })
        .expect("a drawn idle row has an Archive button");
    strip
        .capture
        .app()
        .update_window(window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: archive.center(),
                    pressed_button: None,
                    modifiers: Modifiers::none(),
                }),
                cx,
            );
        })
        .expect("capture window");
    for _ in 0..SETTLE_FRAMES {
        strip.frame(STEP);
    }
    let row = strip
        .capture
        .app()
        .update_window(window, |_, window, cx| {
            let hover = minicode_ui::theme(cx).fill_subtle;
            let scale = window.scale_factor();
            window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background.as_solid() == Some(hover))
                .map(|quad| quad.bounds.map(|edge| px(edge.0 / scale)))
                .find(|bounds| bounds.contains(&archive.center()))
        })
        .expect("capture window")
        .expect("the hovered row paints its fill under Archive");
    let offset = archive.center().y - row.center().y;
    eprintln!(
        "{row_label}: row {row:?} centre {:?}, {archive_label} {archive:?} centre {:?}, offset {offset:?}",
        row.center().y,
        archive.center().y
    );
    assert!(
        offset.abs() <= px(0.5),
        "{archive_label} must sit on its row's vertical centre, off by {offset:?}"
    );
    strip.save("hovered-row-archive");
}

#[test]
#[ignore = "off-screen frames of real-world and broken-parameter visuals; set VISUALS_CAPTURE_OUT to a scratch directory"]
fn capture_visual_stress_and_broken_params() {
    use gpui::{
        Context, IntoElement, ListAlignment, ListState, ParentElement, Render, Styled, Window,
        WindowAppearance, div, list, px,
    };
    use minicode_connection::minicode_protocol::sessions::Block;
    use minicode_connection::minicode_protocol::visuals::{
        CalloutBlock, CalloutTone, ChartBlock, ChartType, Component, Meter, MetersBlock,
        ReferenceLine, RowBlock, Series, StatTile, StatsBlock, SvgBlock, Trend, VisualBlock,
        VisualColor,
    };
    use minicode_launch::headless::Capture;
    use minicode_theme::{DEFAULT_APPEARANCE, VisualInk, derive_theme};
    use minicode_ui::visuals::Visual;
    use std::sync::Arc;

    struct Sheet {
        width: f32,
        state: ListState,
        block: Arc<Block>,
        prose: &'static str,
    }

    impl Render for Sheet {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = derive_theme(&DEFAULT_APPEARANCE);
            let ink = VisualInk::of(&theme);
            let block = self.block.clone();
            let prose = self.prose;
            let _ = cx;
            div()
                .size_full()
                .bg(theme.bg)
                .p(px(20.))
                .flex()
                .justify_center()
                .child(
                    div().w(px(self.width)).h_full().flex().flex_col().child(
                        list(self.state.clone(), move |ix, _, _| match ix {
                            0 => div()
                                .w_full()
                                .pb(px(10.))
                                .child(Visual::of(&block, ink).expect("capture visual block"))
                                .into_any_element(),
                            _ => div()
                                .w_full()
                                .text_color(theme.text)
                                .child(prose)
                                .into_any_element(),
                        })
                        .size_full(),
                    ),
                )
        }
    }

    let out = PathBuf::from(std::env::var("VISUALS_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("proof directory");

    let pipeline_svg = r#"<svg viewBox="0 0 880 256" font-family="system-ui, -apple-system, sans-serif"><text x="16" y="24" font-size="12" font-weight="600" fill="var(--red)">CURRENT: Direct-to-develop with cold build shards, 0 PR tests, and bundled bypass ruleset</text><rect x="16" y="36" width="182" height="68" rx="8" fill="var(--surface)" stroke="var(--amber)" stroke-width="1.5"/><text x="107" y="62" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Draft Toggle Loop</text><text x="107" y="80" font-size="11" text-anchor="middle" fill="var(--muted)">49% draft no-op CI runs</text><text x="107" y="95" font-size="11" text-anchor="middle" fill="var(--muted)">11 pkgs need prebuilt dist/</text><rect x="232" y="36" width="196" height="68" rx="8" fill="var(--surface)" stroke="var(--red)" stroke-width="1.5"/><text x="330" y="62" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">10 Cold Shards (16-47m)</text><text x="330" y="80" font-size="11" text-anchor="middle" fill="var(--muted)">build repeated on every VM</text><rect x="462" y="36" width="194" height="68" rx="8" fill="var(--surface)" stroke="var(--red)" stroke-width="1.5"/><text x="559" y="62" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Single Ruleset Deadlock</text><rect x="690" y="36" width="174" height="68" rx="8" fill="var(--surface)" stroke="var(--red)" stroke-width="1.5"/><text x="777" y="62" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Poisoned develop</text><line x1="16" y1="126" x2="864" y2="126" stroke="var(--hairline)" stroke-width="1"/><text x="16" y="152" font-size="12" font-weight="600" fill="var(--green)">TARGET: Buildless worktree, fast pre-submit, and merge queue</text><rect x="16" y="164" width="182" height="68" rx="8" fill="var(--surface)" stroke="var(--blue)" stroke-width="1.5"/><text x="107" y="190" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Buildless Worktree</text><rect x="232" y="164" width="196" height="68" rx="8" fill="var(--surface)" stroke="var(--green)" stroke-width="1.5"/><text x="330" y="190" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Fast Pre-Submit (4-6m)</text><rect x="462" y="164" width="194" height="68" rx="8" fill="var(--surface)" stroke="var(--green)" stroke-width="1.5"/><text x="559" y="190" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Merge Queue</text><rect x="690" y="164" width="174" height="68" rx="8" fill="var(--surface)" stroke="var(--green)" stroke-width="1.5"/><text x="777" y="190" font-size="12" font-weight="600" text-anchor="middle" fill="var(--text)">Always-Green Trunk</text></svg>"#;

    let scenes: [(&str, f32, VisualBlock, &str); 3] = [
        (
            "stress-svg-and-prose",
            960.,
            VisualBlock {
                id: "s-svg".into(),
                title: "Pipeline comparison".into(),
                revision: 1,
                blocks: vec![Component::Svg(SvgBlock {
                    title: Some("Current vs target monorepo pipeline".into()),
                    svg: pipeline_svg.into(),
                })],
            },
            "Following prose paragraph right under the SVG card. None of the diagram boxes may touch or overlap this text.",
        ),
        (
            "stress-telemetry-row",
            860.,
            VisualBlock {
                id: "s-row".into(),
                title: "Telemetry".into(),
                revision: 1,
                blocks: vec![
                    Component::Stats(StatsBlock {
                        tiles: vec![
                            StatTile {
                                label: "PR #3418 CI wall time".into(),
                                value: "129m".into(),
                                color: Some(VisualColor::Red),
                                delta: Some("~35m coding (4h 18m total wall time)".into()),
                                trend: Some(Trend::Up),
                                up_is_good: Some(false),
                                spark: vec![90., 110., 105., 129.],
                                spark_color: None,
                            },
                            StatTile {
                                label: "Merged without green CI".into(),
                                value: "33.7%".into(),
                                color: Some(VisualColor::Red),
                                delta: Some("31 of 92 recent PRs".into()),
                                trend: Some(Trend::Up),
                                up_is_good: Some(false),
                                spark: Vec::new(),
                                spark_color: None,
                            },
                            StatTile {
                                label: "Cache hits".into(),
                                value: "92.4%".into(),
                                color: Some(VisualColor::Green),
                                delta: Some("+4 pts".into()),
                                trend: Some(Trend::Up),
                                up_is_good: Some(true),
                                spark: vec![84., 86., 89., 92.4],
                                spark_color: None,
                            },
                            StatTile {
                                label: "Draft no-op".into(),
                                value: "49%".into(),
                                color: None,
                                delta: Some("steady".into()),
                                trend: Some(Trend::Flat),
                                up_is_good: None,
                                spark: Vec::new(),
                                spark_color: None,
                            },
                        ],
                    }),
                    Component::Row(RowBlock {
                        blocks: vec![
                            Component::Chart(ChartBlock {
                                chart: ChartType::Donut,
                                title: Some("CI state at merge (last 92 merged PRs)".into()),
                                labels: vec![
                                    "Green before merge (46)".into(),
                                    "Merged mid-CI, later failed (22)".into(),
                                    "Merged mid-CI, later passed (15)".into(),
                                    "Merged after CI failed (9)".into(),
                                ],
                                series: vec![Series {
                                    name: "Merged PRs".into(),
                                    values: vec![46., 22., 15., 9.],
                                    color: None,
                                    slice_colors: Vec::new(),
                                }],
                                stacked: None,
                                unit: Some("PRs".into()),
                                reference: None,
                            }),
                            Component::Chart(ChartBlock {
                                chart: ChartType::Bar,
                                title: Some("CI wall time by outcome".into()),
                                labels: vec![
                                    "Passing PR CI".into(),
                                    "Cancelled PR CI".into(),
                                    "Failing PR CI".into(),
                                    "Nightly suite".into(),
                                ],
                                series: vec![
                                    Series {
                                        name: "Median".into(),
                                        values: vec![18., 11., 24., 47.],
                                        color: None,
                                        slice_colors: Vec::new(),
                                    },
                                    Series {
                                        name: "p90".into(),
                                        values: vec![34., 26., 49., 62.],
                                        color: None,
                                        slice_colors: Vec::new(),
                                    },
                                ],
                                stacked: None,
                                unit: Some("min".into()),
                                reference: Some(ReferenceLine {
                                    value: 30.,
                                    label: "30m target budget".into(),
                                }),
                            }),
                        ],
                    }),
                ],
            },
            "End of telemetry block.",
        ),
        (
            "stress-broken-params",
            760.,
            VisualBlock {
                id: "s-broken".into(),
                title: "Broken params".into(),
                revision: 1,
                blocks: vec![
                    Component::Row(RowBlock {
                        blocks: vec![
                            Component::Chart(ChartBlock {
                                chart: ChartType::HorizontalBar,
                                title: Some("3-series unstacked ranks".into()),
                                labels: vec![
                                    "replay::composer_jump_baselines".into(),
                                    "service_install::launchd_plist".into(),
                                ],
                                series: vec![
                                    Series {
                                        name: "Cold".into(),
                                        values: vec![125_500., 48_200.],
                                        color: None,
                                        slice_colors: Vec::new(),
                                    },
                                    Series {
                                        name: "Warm".into(),
                                        values: vec![64_000., 22_000.],
                                        color: None,
                                        slice_colors: Vec::new(),
                                    },
                                    Series {
                                        name: "Cached".into(),
                                        values: vec![12_000., 8_400.],
                                        color: None,
                                        slice_colors: Vec::new(),
                                    },
                                ],
                                stacked: Some(false),
                                unit: Some("req/s".into()),
                                reference: None,
                            }),
                            Component::Meters(MetersBlock {
                                title: Some("Broken meters & long text".into()),
                                meters: vec![
                                    Meter {
                                        label: "Disk usage with a very long label".into(),
                                        value: f64::NAN,
                                        max: -10.,
                                        text: Some("extremely long meter text reading that should truncate cleanly".into()),
                                        mark: Some(f64::INFINITY),
                                        color: None,
                                    },
                                    Meter {
                                        label: "Valid meter".into(),
                                        value: 75.,
                                        max: 100.,
                                        text: None,
                                        mark: Some(80.),
                                        color: None,
                                    },
                                ],
                            }),
                        ],
                    }),
                    Component::Row(RowBlock {
                        blocks: vec![
                            Component::Svg(SvgBlock {
                                title: Some("Broken SVG fallback".into()),
                                svg: "<svg><broken".into(),
                            }),
                            Component::Stats(StatsBlock { tiles: Vec::new() }),
                        ],
                    }),
                    Component::Callout(CalloutBlock {
                        tone: CalloutTone::Warning,
                        text: "Every broken, empty, non-finite, and crowded block stays inside its frame.".into(),
                    }),
                ],
            },
            "End of broken-parameter sheet.",
        ),
    ];

    for (name, width, visual, prose) in scenes {
        let mut capture = Capture::new(minicode_ui::IconAssets);
        let block = Arc::new(Block::Visual(visual));
        capture.open(WindowAppearance::Dark, move |_, _| Sheet {
            width,
            state: ListState::new(2, ListAlignment::Top, px(200.)),
            block,
            prose,
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("{name}.png")));
    }
}
