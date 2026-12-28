use std::cell::RefCell;
use std::rc::Rc;

use gpui::frame_stats;
use minicode_app_client::rules::session_list::{SessionRowStatus, session_row_indicator};
use minicode_launch::headless::Capture;

use super::indicator::status_ink;
use super::*;

const ROW: f32 = 28.;
const COLUMN: f32 = 160.;
const INSET: f32 = 8.;
const LIMITED_PARENT: usize = 7;
const ASKS_WHILE_WORKING: usize = 8;
const ROWS: [(SessionRowStatus, u32); 9] = [
    (SessionRowStatus::Working, 0),
    (SessionRowStatus::Working, 3),
    (SessionRowStatus::Sending, 0),
    (SessionRowStatus::Background, 0),
    (SessionRowStatus::Unseen, 0),
    (SessionRowStatus::Failed, 0),
    (SessionRowStatus::Needs, 0),
    (SessionRowStatus::Working, 2),
    (SessionRowStatus::Needs, 3),
];

fn cell(column: usize, row: usize) -> gpui::Bounds<Pixels> {
    gpui::Bounds::new(
        gpui::point(
            px(INSET + column as f32 * COLUMN),
            px(INSET + row as f32 * ROW),
        ),
        gpui::size(px(COLUMN), px(ROW)),
    )
}

fn row_card(row: usize) -> Card {
    let (status, agents) = ROWS[row];
    Card {
        id: format!("r{row}"),
        title: "Row".into(),
        label: "Row".into(),
        time: "2h".into(),
        scheduled_resume: None,
        usage_limited: row == LIMITED_PARENT,
        works_on: (row == ASKS_WHILE_WORKING).then_some(RowIndicatorKind::Working),
        updated_at: 0,
        activity_at: 0,
        order_at: 0,
        pinned: false,
        archived: false,
        indicator: session_row_indicator(status, agents, false),
        agents,
        agent_counts: Default::default(),
        needs_approval: status == SessionRowStatus::Needs,
        linked: None,
        branch: None,
        automation: false,
        draft: false,
        cwd: "/synthetic".into(),
        unread_at: None,
    }
}

struct StatusSheet;

impl gpui::Render for StatusSheet {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let cells = OrbFamily::ALL
            .into_iter()
            .enumerate()
            .flat_map(|(column, family)| (0..ROWS.len()).map(move |row| (column, family, row)));
        div()
            .size_full()
            .relative()
            .bg(theme.bg)
            .children(cells.map(|(column, family, row)| {
                let at = cell(column, row);
                div()
                    .absolute()
                    .left(at.left())
                    .top(at.top())
                    .h(at.size.height)
                    .flex()
                    .items_center()
                    .child(indicator(
                        format!("{column}-{row}"),
                        &row_card(row),
                        false,
                        family,
                        &theme,
                    ))
            }))
            .children(
                [
                    minicode_ui::OrbPalette::new(
                        minicode_ui::OrbPaletteMode::Monochrome,
                        minicode_ui::OrbStatusColors::Palette,
                        minicode_ui::OrbColors::DEFAULT,
                    ),
                    minicode_ui::orb_palette(cx),
                ]
                .into_iter()
                .enumerate()
                .map(|(column, palette)| {
                    let place = cell(column, ROWS.len());
                    div().absolute().left(place.left()).top(place.top()).child(
                        super::header::project_counts(
                            &format!("counts-{column}"),
                            ProjectCounts {
                                needs: 2,
                                working: 2,
                                failed: 1,
                                done: 1,
                                latest: RowIndicatorKind::Needs,
                            },
                            &theme,
                            palette,
                        ),
                    )
                }),
            )
    }
}

#[test]
fn vivid_status_words_draw_flat_in_their_status_ink_in_every_family() {
    let root = tempfile::tempdir().expect("isolated settings");
    let glyphs = Rc::new(RefCell::new(Vec::new()));
    frame_stats::enable();
    frame_stats::observe_draws({
        let glyphs = glyphs.clone();
        move |scene, _, scale, _, _| {
            *glyphs.borrow_mut() = scene
                .monochrome_sprites
                .iter()
                .filter(|sprite| !frame_stats::is_svg_tile(sprite.tile))
                .map(|sprite| {
                    let center = sprite.bounds.center();
                    (
                        gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)),
                        sprite.color,
                    )
                })
                .collect::<Vec<_>>();
        }
    });
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        let mut prefs = cx
            .try_global::<crate::settings::appearance::Preferences>()
            .cloned()
            .unwrap_or_default();
        prefs.vivid_status = true;
        prefs.apply(cx);
    });
    capture.open(gpui::WindowAppearance::Dark, |_, _| StatusSheet);
    capture.settle("vivid status words");
    frame_stats::stop_observing_draws();
    if let Some(out) = std::env::var_os("RAIL_STATUS_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("capture directory");
        capture.save_png(&out.join("rail-status-words.png"));
    }
    let (theme, palette) = capture
        .app()
        .update(|cx| (*minicode_ui::theme(cx), minicode_ui::orb_palette(cx)));
    let glyphs = glyphs.borrow();
    let mut wrong = Vec::new();
    for (column, family) in OrbFamily::ALL.into_iter().enumerate() {
        for (row, (status, agents)) in ROWS.into_iter().enumerate() {
            let bounds = cell(column, row);
            let inks: Vec<gpui::Hsla> = glyphs
                .iter()
                .filter(|(center, _)| bounds.contains(center))
                .map(|(_, ink)| *ink)
                .collect();
            let kind = match status {
                SessionRowStatus::Working => RowIndicatorKind::Working,
                SessionRowStatus::Sending => RowIndicatorKind::Sending,
                SessionRowStatus::Background => RowIndicatorKind::Background,
                SessionRowStatus::Unseen => RowIndicatorKind::Unseen,
                SessionRowStatus::Failed => RowIndicatorKind::Failed,
                SessionRowStatus::Needs => RowIndicatorKind::Needs,
                _ => panic!("the status sheet lists active status words"),
            };
            let expected = status_ink(kind, &theme, palette);
            if inks.is_empty() || inks.iter().any(|ink| *ink != expected) {
                wrong.push(format!(
                    "{family:?} {status:?} with {agents} agents: expected {expected:?}, drew {inks:?}"
                ));
            }
        }
    }
    assert_eq!(
        status_ink(RowIndicatorKind::Working, &theme, palette),
        status_ink(RowIndicatorKind::Sending, &theme, palette),
        "Working and Sending share one palette ink"
    );
    assert!(
        wrong.is_empty(),
        "status words must draw in one flat status ink:\n{}",
        wrong.join("\n")
    );
}

struct TaskSurfaceProof {
    scroll: gpui::ScrollHandle,
}

impl gpui::Render for TaskSurfaceProof {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        use minicode_connection::minicode_protocol::sessions::{TaskItem, TaskStatus, TasksBlock};
        use minicode_ui::{Orb, TaskMark, orb, orb_family};

        let theme = *minicode_ui::theme(cx);
        let family = orb_family(cx);
        let block = TasksBlock {
            id: "proof-tasks".into(),
            text: String::new(),
            key: None,
            provider_session_id: None,
            explanation: None,
            items: vec![
                TaskItem {
                    id: None,
                    text: "Verify Matrix 29 approved motions".into(),
                    status: TaskStatus::Completed,
                },
                TaskItem {
                    id: None,
                    text: "Render Dots 29 approved motions".into(),
                    status: TaskStatus::InProgress,
                },
                TaskItem {
                    id: None,
                    text: "Check light and dark contrast".into(),
                    status: TaskStatus::Pending,
                },
                TaskItem {
                    id: None,
                    text: "Cancelled fallback task".into(),
                    status: TaskStatus::Cancelled,
                },
            ],
        };
        let pill = orb::occluding(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(6.))
                .rounded(px(999.))
                .bg(theme.surface_sheet)
                .border_1()
                .border_color(theme.stroke_control)
                .child(
                    Orb::task("proof-pill-work", TaskMark::Working)
                        .size(px(14.))
                        .family(family),
                )
                .child(
                    Orb::task("proof-pill-done", TaskMark::Completed)
                        .size(px(14.))
                        .family(family),
                )
                .child(
                    Orb::task("proof-pill-cancel", TaskMark::Cancelled)
                        .size(px(14.))
                        .family(family),
                ),
        );
        orb::layer_root(
            div()
                .size_full()
                .bg(theme.bg)
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(div().flex().justify_end().child(pill))
                .children(crate::task_card::docked_task_card(
                    &block,
                    &theme,
                    "Menlo".into(),
                    &self.scroll,
                    Some((true, Rc::new(|_, _| {}))),
                )),
        )
    }
}

struct DisplaySectionProof {
    page: gpui::Entity<crate::settings::appearance::AppearancePage>,
}

impl gpui::Render for DisplaySectionProof {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        div()
            .size_full()
            .bg(theme.bg)
            .overflow_hidden()
            .child(div().mt(px(-620.)).p(px(24.)).child(self.page.clone()))
    }
}

#[test]
#[ignore = "real Minicode rail, task card, occluding pill and Appearance captures; set ORB_UI_CAPTURE_OUT"]
fn capture_flat_rail_tasks_and_appearance() {
    let out =
        std::path::PathBuf::from(std::env::var("ORB_UI_CAPTURE_OUT").expect("ORB_UI_CAPTURE_OUT"));
    std::fs::create_dir_all(&out).expect("capture directory");

    let run = |name: &str, family: &str, palette: &str, status: &str, vivid: bool, kind: u8| {
        let root = tempfile::tempdir().expect("isolated settings");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        let store = capture.app().update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            minicode_ui::screenshot::enter_capture_mode(cx);
            let runtime = cx
                .global::<crate::settings::runtime::SettingsRuntime>()
                .clone();
            let mut prefs = cx
                .try_global::<crate::settings::appearance::Preferences>()
                .cloned()
                .unwrap_or_default();
            prefs.orb_style = family.into();
            prefs.orb_palette = palette.into();
            prefs.orb_status_colors = status.into();
            prefs.vivid_status = vivid;
            prefs.apply(cx);
            runtime.store
        });
        match kind {
            0 => capture.open(gpui::WindowAppearance::Dark, |_, _| StatusSheet),
            1 => capture.open(gpui::WindowAppearance::Dark, |_, _| TaskSurfaceProof {
                scroll: gpui::ScrollHandle::new(),
            }),
            _ => {
                capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
                    let page =
                        cx.new(|cx| crate::settings::appearance::AppearancePage::new(store, cx));
                    DisplaySectionProof { page }
                });
            }
        }
        capture.settle(name);
        capture.save_png(&out.join(name));
    };

    run(
        "ui-rail-flat-full-special.png",
        "matrix",
        "full",
        "special",
        true,
        0,
    );
    run(
        "ui-tasks-matrix-full.png",
        "matrix",
        "full",
        "special",
        false,
        1,
    );
    run(
        "ui-tasks-dots-tinted.png",
        "dots",
        "tinted",
        "special",
        false,
        1,
    );
    run(
        "ui-appearance-display.png",
        "matrix",
        "full",
        "special",
        false,
        2,
    );
}
