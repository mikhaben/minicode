use super::*;

fn card(id: &str) -> Card {
    Card {
        id: id.into(),
        title: id.into(),
        label: id.into(),
        time: "2h".into(),
        scheduled_resume: None,
        usage_limited: false,
        works_on: None,
        updated_at: 0,
        activity_at: 0,
        order_at: 0,
        pinned: false,
        archived: false,
        indicator: SessionRowIndicator {
            kind: RowIndicatorKind::Time,
            label: None,
        },
        agents: 0,
        agent_counts: Default::default(),
        needs_approval: false,
        linked: None,
        branch: None,
        automation: false,
        draft: false,
        cwd: "/work/p".into(),
        unread_at: None,
    }
}

#[test]
fn a_collapsed_project_counts_waiting_working_done_and_unread_failed_sessions_including_folders() {
    let mut sections = vec![
        project("p", &["working", "done"]),
        folder("f", true, &["question", "error", "old-error"]),
    ];
    sections[0].cards[0].indicator.kind = RowIndicatorKind::Working;
    sections[0].cards[1].indicator.kind = RowIndicatorKind::Unseen;
    sections[0].cards[1].unread_at = Some(30);
    sections[1].cards[0].indicator.kind = RowIndicatorKind::Needs;
    sections[1].cards[1].indicator.kind = RowIndicatorKind::Failed;
    sections[1].cards[1].unread_at = Some(20);
    sections[1].cards[2].indicator.kind = RowIndicatorKind::Failed;
    let folded = HashSet::from(["p".to_owned()]);
    let counts = |sections: &[Section], folded: &HashSet<String>| {
        rail_items(sections, folded)
            .into_iter()
            .find_map(|row| match row.item {
                Item::Header {
                    kind: SectionKind::Project { .. },
                    counts,
                    ..
                } => counts,
                _ => None,
            })
    };
    assert_eq!(
        counts(&sections, &folded),
        Some(ProjectCounts {
            needs: 1,
            working: 1,
            failed: 1,
            done: 1,
            latest: RowIndicatorKind::Needs,
        })
    );
    assert_eq!(counts(&sections, &HashSet::new()), None);
    for section in &mut sections {
        for card in &mut section.cards {
            card.indicator.kind = RowIndicatorKind::Time;
        }
    }
    assert_eq!(counts(&sections, &folded), None);
}

struct FoldedProject {
    sections: Vec<Section>,
    palette: minicode_ui::OrbPalette,
}

impl gpui::Render for FoldedProject {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = minicode_ui::theme(cx);
        div().flex().items_start().children(
            rail_items(&self.sections, &HashSet::from(["p".to_owned()]))
                .into_iter()
                .filter_map(|row| match row.item {
                    Item::Header {
                        counts: Some(counts),
                        ..
                    } => Some(super::header::project_counts(
                        "p",
                        counts,
                        theme,
                        self.palette,
                    )),
                    _ => None,
                }),
        )
    }
}

fn folded_project(
    sections: Vec<Section>,
    palette: minicode_ui::OrbPalette,
    cx: &mut gpui::TestAppContext,
) -> (Entity<FoldedProject>, &mut gpui::VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
    });
    let (view, cx) = cx.add_window_view(|_, _| FoldedProject { sections, palette });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    (view, cx)
}

fn assert_count_fill(cx: &mut gpui::VisualTestContext, expected: gpui::Hsla) {
    let bounds = cx
        .debug_bounds("rail-project-count-p")
        .expect("one count square");
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let fills = window
            .painted_quads()
            .iter()
            .filter(|quad| {
                gpui::point(
                    px(quad.bounds.origin.x.0 / scale),
                    px(quad.bounds.origin.y.0 / scale),
                ) == bounds.origin
                    && gpui::size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ) == bounds.size
            })
            .filter_map(|quad| quad.background.as_solid())
            .collect::<Vec<_>>();
        assert_eq!(fills, vec![expected], "the single count's painted fill");
    });
}

#[gpui::test]
fn an_unseen_done_only_project_is_not_omitted_from_the_count(cx: &mut gpui::TestAppContext) {
    let mut sections = vec![project("p", &[]), folder("f", true, &["done"])];
    sections[1].cards[0].indicator.kind = RowIndicatorKind::Unseen;
    let palette = minicode_ui::OrbPalette::default();
    let (_, cx) = folded_project(sections, palette, cx);
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    assert_count_fill(cx, theme.done);
    assert_eq!(spoken_status(cx), ["1 need attention: 1 done"]);
}

#[gpui::test]
fn the_count_fill_follows_the_latest_counted_update_not_kind_priority(
    cx: &mut gpui::TestAppContext,
) {
    let mut sections = vec![project("p", &["needs", "working", "idle", "read-error"])];
    sections[0].cards[0].indicator.kind = RowIndicatorKind::Needs;
    sections[0].cards[0].updated_at = 10;
    sections[0].cards[1].indicator.kind = RowIndicatorKind::Working;
    sections[0].cards[1].updated_at = 20;
    sections[0].cards[2].updated_at = 100;
    sections[0].cards[3].indicator.kind = RowIndicatorKind::Failed;
    sections[0].cards[3].updated_at = 100;
    let palette = minicode_ui::OrbPalette::new(
        minicode_ui::OrbPaletteMode::Full,
        minicode_ui::OrbStatusColors::Special,
        minicode_ui::OrbColors::DEFAULT,
    );
    let (view, cx) = folded_project(sections, palette, cx);
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    assert_count_fill(
        cx,
        super::indicator::status_ink(RowIndicatorKind::Working, &theme, palette),
    );
    assert_eq!(
        spoken_status(cx),
        ["2 need attention: 1 needs you, 1 working"]
    );
    view.update(cx, |view, cx| {
        view.sections[0].cards[0].updated_at = 30;
        cx.notify();
    });
    cx.run_until_parked();
    assert_count_fill(cx, theme.needs);
}

#[gpui::test]
fn palette_status_off_uses_configured_orb_palette_for_the_single_attention_count(
    cx: &mut gpui::TestAppContext,
) {
    let mut sections = vec![project("p", &["needs", "done"])];
    sections[0].cards[0].indicator.kind = RowIndicatorKind::Needs;
    sections[0].cards[1].indicator.kind = RowIndicatorKind::Unseen;
    let palette = minicode_ui::OrbPalette::new(
        minicode_ui::OrbPaletteMode::Monochrome,
        minicode_ui::OrbStatusColors::Palette,
        minicode_ui::OrbColors::DEFAULT,
    );
    let (_, cx) = folded_project(sections, palette, cx);
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    let expected = super::indicator::status_ink(RowIndicatorKind::Needs, &theme, palette);
    assert_ne!(expected, theme.needs);
    assert_count_fill(cx, expected);
    assert_eq!(spoken_status(cx), ["2 need attention: 1 needs you, 1 done"]);
}

#[test]
fn tied_count_updates_keep_display_order_including_folders_before_project_rows() {
    let mut sections = vec![
        project("p", &["needs"]),
        folder("f", false, &["sending", "background"]),
    ];
    sections[0].cards[0].indicator.kind = RowIndicatorKind::Needs;
    sections[1].cards[0].indicator.kind = RowIndicatorKind::Sending;
    sections[1].cards[1].indicator.kind = RowIndicatorKind::Background;
    let rows = rail_items(&sections, &HashSet::from(["p".to_owned()]));
    let counts = rows
        .iter()
        .find_map(|row| match row.item {
            Item::Header { counts, .. } => counts,
            _ => None,
        })
        .expect("attention count");
    assert_eq!(counts.total(), 3);
    assert_eq!(counts.working, 2);
    assert_eq!(counts.latest, RowIndicatorKind::Sending);
}

fn section(kind: SectionKind, key: &str, rows: &[&str]) -> Section {
    Section {
        kind,
        key: key.into(),
        title: key.into(),
        cards: rows.iter().map(|id| card(id)).collect(),
    }
}

fn folder(key: &str, collapsed: bool, rows: &[&str]) -> Section {
    section(
        SectionKind::Folder {
            project: "/work/p".into(),
            folder_id: key.into(),
            collapsed,
            mark: None,
            tint: None,
        },
        key,
        rows,
    )
}

fn outline(items: &[RailItem]) -> Vec<(String, Piece)> {
    items
        .iter()
        .map(|item| {
            let name = match &item.key {
                RailKey::Header(section) => format!("header {section}"),
                RailKey::Session { id, .. } => format!("row {id}"),
                RailKey::NewSession(section) => format!("new {section}"),
            };
            (name, item.piece)
        })
        .collect()
}

const fn boxed_row(first: bool, last: bool, closes: bool, margin: u8) -> Piece {
    Piece {
        boxed: true,
        round_top: false,
        round_bottom: closes,
        rule_above: false,
        inset_x: BOX_PAD,
        pad_top: if first { BOX_PAD } else { 0 },
        pad_bottom: if last { BOX_PAD } else { ROW_GAP },
        margin_bottom: margin,
    }
}

#[test]
fn a_box_is_one_rounded_card_from_header_to_footer_and_flat_rows_end_with_their_gap() {
    let sections = [
        section(SectionKind::Pinned, "pinned", &["a", "b"]),
        folder("f", false, &["c"]),
        section(SectionKind::Flat, "priority", &["d", "e"]),
    ];
    let items = rail_items(&sections, &HashSet::new());
    let header = Piece {
        boxed: true,
        round_top: true,
        ..Piece::default()
    };
    assert_eq!(
        outline(&items),
        vec![
            ("header pinned".into(), header),
            ("row a".into(), boxed_row(true, false, false, 0)),
            ("row b".into(), boxed_row(false, true, true, BOX_GAP)),
            ("header f".into(), header),
            ("row c".into(), boxed_row(true, true, false, 0)),
            (
                "new f".into(),
                Piece {
                    boxed: true,
                    round_bottom: true,
                    rule_above: true,
                    inset_x: BOX_PAD,
                    pad_top: BOX_PAD,
                    pad_bottom: BOX_PAD,
                    margin_bottom: BOX_GAP,
                    ..Piece::default()
                }
            ),
            (
                "row d".into(),
                Piece {
                    pad_bottom: ROW_GAP,
                    ..Piece::default()
                }
            ),
            (
                "row e".into(),
                Piece {
                    pad_bottom: FLAT_END,
                    ..Piece::default()
                }
            ),
        ]
    );
}

#[test]
fn collapsed_boxes_stack_tight_and_the_last_before_other_rows_keeps_its_gap() {
    let sections = [
        section(SectionKind::Reminders, "reminders", &["a"]),
        folder("f", true, &["b"]),
        section(SectionKind::Flat, "priority", &["c"]),
    ];
    let folded = HashSet::from(["reminders".to_string()]);
    let items = rail_items(&sections, &folded);
    let closed = |margin| Piece {
        boxed: true,
        round_top: true,
        round_bottom: true,
        margin_bottom: margin,
        ..Piece::default()
    };
    assert_eq!(
        outline(&items)[..2],
        [
            ("header reminders".to_string(), closed(0)),
            ("header f".to_string(), closed(BOX_GAP)),
        ]
    );
    assert_eq!(items.len(), 3);
}

#[test]
fn a_rows_signature_changes_with_what_it_shows_and_not_otherwise() {
    let sections = [section(SectionKind::Flat, "priority", &["a"])];
    let first = rail_items(&sections, &HashSet::new())[0].row();
    let again = rail_items(&sections, &HashSet::new())[0].row();
    assert_eq!(first, again);
    let mut renamed = sections.clone();
    renamed[0].cards[0].title = "renamed".into();
    let changed = rail_items(&renamed, &HashSet::new())[0].row();
    assert_eq!(changed.key, first.key);
    assert_ne!(changed.signature, first.signature);
    for change in [
        |card: &mut Card| card.branch = Some("feature".into()),
        |card: &mut Card| card.automation = true,
        |card: &mut Card| card.draft = true,
    ] {
        let mut footer = sections.clone();
        change(&mut footer[0].cards[0]);
        let changed = rail_items(&footer, &HashSet::new())[0].row();
        assert_ne!(changed.signature, first.signature);
    }
}

#[test]
fn collapsed_pinned_reminders_and_folders_count_like_a_project_and_open_ones_show_none() {
    let mut cards = vec![
        card("needs"),
        card("background"),
        card("done"),
        card("read-error"),
        card("idle"),
    ];
    cards[0].indicator.kind = RowIndicatorKind::Needs;
    cards[1].indicator.kind = RowIndicatorKind::Background;
    cards[1].updated_at = 9;
    cards[2].indicator.kind = RowIndicatorKind::Unseen;
    cards[3].indicator.kind = RowIndicatorKind::Failed;
    let counted = Some(ProjectCounts {
        needs: 1,
        working: 1,
        failed: 0,
        done: 1,
        latest: RowIndicatorKind::Background,
    });
    let header = |mut group: Section, cards: &[Card], folded: &[&str]| {
        group.cards = cards.to_vec();
        let key = group.key.clone();
        let folded: HashSet<String> = folded.iter().map(|key| (*key).to_owned()).collect();
        rail_items(&[project("p", &[]), group], &folded)
            .into_iter()
            .find_map(|row| match (row.key, row.item) {
                (RailKey::Header(found), Item::Header { counts, .. }) if found == key => {
                    Some(counts)
                }
                _ => None,
            })
            .expect("the group header")
    };
    for (key, kind) in [
        ("pinned", SectionKind::Pinned),
        ("reminders", SectionKind::Reminders),
    ] {
        let group = || section(kind.clone(), key, &[]);
        assert_eq!(header(group(), &cards, &[key]), counted, "folded {key}");
        assert_eq!(header(group(), &cards, &[]), None, "open {key}");
        assert_eq!(header(group(), &cards[4..], &[key]), None, "idle {key}");
    }
    assert_eq!(header(folder("f", true, &[]), &cards, &[]), counted);
    assert_eq!(header(folder("f", false, &[]), &cards, &[]), None);
    assert_eq!(header(folder("f", true, &[]), &cards[4..], &[]), None);
}

#[test]
fn rail_status_ink_follows_orb_palette_and_status_colors_independently_of_vivid_words() {
    use super::indicator::status_ink;
    use minicode_ui::{OrbColors, OrbPalette, OrbPaletteMode, OrbStatusColors};
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    let mono_special = OrbPalette::new(
        OrbPaletteMode::Monochrome,
        OrbStatusColors::Special,
        OrbColors::DEFAULT,
    );
    let full_special = OrbPalette::new(
        OrbPaletteMode::Full,
        OrbStatusColors::Special,
        OrbColors::DEFAULT,
    );
    let full_palette = OrbPalette::new(
        OrbPaletteMode::Full,
        OrbStatusColors::Palette,
        OrbColors::DEFAULT,
    );
    for kind in [
        RowIndicatorKind::Working,
        RowIndicatorKind::Sending,
        RowIndicatorKind::Background,
    ] {
        assert_ne!(
            status_ink(kind, &theme, full_special),
            status_ink(kind, &theme, mono_special),
            "{kind:?} follows Orb palette"
        );
        assert_eq!(
            status_ink(kind, &theme, full_special),
            gpui::Hsla::from(OrbColors::DEFAULT.main),
            "{kind:?} Full color uses palette main"
        );
    }
    assert_eq!(
        status_ink(RowIndicatorKind::Needs, &theme, mono_special),
        theme.needs
    );
    assert_eq!(
        status_ink(RowIndicatorKind::Unseen, &theme, mono_special),
        theme.done
    );
    assert_eq!(
        status_ink(RowIndicatorKind::Failed, &theme, mono_special),
        theme.failed
    );
    assert_ne!(
        status_ink(RowIndicatorKind::Needs, &theme, full_palette),
        theme.needs
    );
}

struct WorkingStatus {
    agents: u32,
}

impl gpui::Render for WorkingStatus {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let mut working = card("w");
        working.indicator = SessionRowIndicator {
            kind: RowIndicatorKind::Working,
            label: None,
        };
        working.agents = self.agents;
        div().flex().child(
            div()
                .debug_selector(|| "working-status".into())
                .flex()
                .flex_none()
                .child(indicator(
                    "w".into(),
                    &working,
                    false,
                    OrbFamily::Dots,
                    &theme,
                )),
        )
    }
}

#[gpui::test]
fn a_working_row_without_agents_ends_at_its_orb_with_no_space_for_a_count(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ))
    });
    let (status, cx) = cx.add_window_view(|_, _| WorkingStatus { agents: 0 });
    cx.run_until_parked();
    let bare = cx.debug_bounds("working-status").expect("the status");
    let orb = cx.debug_bounds("rail-orb-w").expect("the working orb");
    assert!(
        (bare.right() - orb.right()).abs() < px(0.5),
        "no count, so nothing after the orb: {bare:?} {orb:?}"
    );
    status.update(cx, |status, cx| {
        status.agents = 2;
        cx.notify();
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    let counted = cx.debug_bounds("working-status").expect("the status");
    assert!(
        counted.size.width > bare.size.width,
        "a count adds its own width: {counted:?} {bare:?}"
    );
}

struct VividRow {
    agents: u32,
}

impl gpui::Render for VividRow {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let mut working = card("v");
        working.indicator = minicode_app_client::rules::session_list::session_row_indicator(
            minicode_app_client::rules::session_list::SessionRowStatus::Working,
            self.agents,
            false,
        );
        working.agents = self.agents;
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(
                div()
                    .debug_selector(|| "vivid-status".into())
                    .flex()
                    .flex_none()
                    .child(indicator(
                        "v".into(),
                        &working,
                        false,
                        OrbFamily::Dots,
                        &theme,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "spinner-budget".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(STATUS_GAP))
                    .text_step(META_TEXT)
                    .font_features(tabular_nums())
                    .child(div().flex_none().size(px(minicode_ui::orb::DEFAULT_SIZE)))
                    .child(if self.agents == 0 {
                        "Working".to_owned()
                    } else {
                        format!("{} working", self.agents)
                    }),
            )
    }
}

fn spoken_status(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .into_iter()
            .filter(|control| control.role.to_lowercase().contains("status"))
            .map(|control| control.name)
            .collect()
    })
}

fn vivid_row(vivid: bool, cx: &mut gpui::TestAppContext) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        cx.set_global(crate::settings::appearance::Preferences {
            vivid_status: vivid,
            ..Default::default()
        });
    });
    let (_, cx) = cx.add_window_view(|_, _| VividRow { agents: 3 });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn a_working_row_with_three_agents_shows_only_3_without_vivid_status(
    cx: &mut gpui::TestAppContext,
) {
    let plain = spoken_status(vivid_row(false, cx));
    assert_eq!(plain, vec!["3".to_owned()]);
}

#[gpui::test]
fn vivid_status_words_a_working_row_with_three_agents_as_3_working_without_trailing_dots(
    cx: &mut gpui::TestAppContext,
) {
    let vivid = spoken_status(vivid_row(true, cx));
    assert_eq!(vivid, vec!["3 working".to_owned()]);
}

#[test]
fn rail_status_words_drop_their_trailing_dots() {
    for (word, shown) in [
        ("Working...", "Working"),
        ("Sending\u{2026}", "Sending"),
        ("Background...", "Background"),
        ("Done", "Done"),
    ] {
        assert_eq!(super::indicator::without_trailing_dots(word), shown);
    }
}

#[gpui::test]
fn vivid_status_words_take_no_more_width_than_a_spinner_and_the_same_words(
    cx: &mut gpui::TestAppContext,
) {
    let cx = vivid_row(true, cx);
    let status = cx.debug_bounds("vivid-status").expect("the status");
    let budget = cx.debug_bounds("spinner-budget").expect("the budget row");
    assert_eq!(
        status.size.width, budget.size.width,
        "the words row is wider than a spinner and its words: {status:?} {budget:?}"
    );
}

fn project(key: &str, rows: &[&str]) -> Section {
    section(
        SectionKind::Project {
            project: "/work/p".into(),
            mark: None,
        },
        key,
        rows,
    )
}

struct NeedsRows;

impl gpui::Render for NeedsRows {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let needs = |id: &str, label: &str| Card {
            label: label.into(),
            indicator: SessionRowIndicator {
                kind: RowIndicatorKind::Needs,
                label: None,
            },
            ..card(id)
        };
        div()
            .flex()
            .flex_col()
            .child(indicator(
                "q".into(),
                &needs("q", "q, Needs input: question"),
                false,
                OrbFamily::Rings,
                &theme,
            ))
            .child(indicator(
                "a".into(),
                &needs("a", "a, Needs input"),
                false,
                OrbFamily::Rings,
                &theme,
            ))
            .child(indicator(
                "open".into(),
                &Card {
                    works_on: Some(RowIndicatorKind::Working),
                    agents: 3,
                    ..needs("open", "open, Needs input: question")
                },
                false,
                OrbFamily::Rings,
                &theme,
            ))
    }
}

fn needs_rows(vivid: bool, cx: &mut gpui::TestAppContext) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        cx.set_global(crate::settings::appearance::Preferences {
            vivid_status: vivid,
            ..Default::default()
        });
    });
    let (_, cx) = cx.add_window_view(|_, _| NeedsRows);
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn rows_waiting_on_the_owner_draw_only_the_orb_without_vivid_status(cx: &mut gpui::TestAppContext) {
    let words = spoken_status(needs_rows(false, cx));
    assert!(
        !words
            .iter()
            .any(|word| word == "Approval" || word == "Question"),
        "{words:?}"
    );
}

#[gpui::test]
fn vivid_status_words_rows_waiting_on_the_owner_as_approval_and_question(
    cx: &mut gpui::TestAppContext,
) {
    let words = spoken_status(needs_rows(true, cx));
    for word in ["Approval", "Question", "Question, 3 working"] {
        assert!(words.iter().any(|said| said == word), "{word}: {words:?}");
    }
}

#[gpui::test]
fn a_row_waiting_on_a_question_draws_the_feeds_question_orb_and_an_approval_keeps_attention(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        minicode_ui::locator::start_locating(cx);
    });
    let (_, cx) = cx.add_window_view(|_, _| NeedsRows);
    cx.run_until_parked();
    let drawn = |cx: &mut gpui::VisualTestContext, id: &str| {
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id(format!("rail-orb-{id}")),
            None,
        )
        .map(|located| located.label.to_string())
    };
    assert_eq!(drawn(cx, "q").as_deref(), Some("Question"));
    assert_eq!(drawn(cx, "a").as_deref(), Some("Attention"));
    assert_eq!(drawn(cx, "open").as_deref(), Some("Question"));
    assert_eq!(drawn(cx, "open-work").as_deref(), Some("Working"));
    assert_eq!(drawn(cx, "q-work"), None);
}

#[test]
fn only_a_pinned_row_outside_the_pinned_group_draws_the_pin() {
    let mut pinned = card("a");
    pinned.pinned = true;
    let key = |section: &str| RailKey::Session {
        section: section.into(),
        id: "a".into(),
    };
    assert!(
        !super::shows_pin(
            &key(minicode_app_client::rules::navigator::PINNED_SECTION),
            &pinned
        ),
        "the Pinned group already says it"
    );
    assert!(
        super::shows_pin(&key("f"), &pinned),
        "a pinned row kept in its folder still shows it is pinned"
    );
    assert!(!super::shows_pin(&key("f"), &card("a")));
}

struct BreakdownRows;

impl gpui::Render for BreakdownRows {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let mut mixed = card("mixed");
        mixed.indicator = minicode_app_client::rules::session_list::session_row_indicator(
            minicode_app_client::rules::session_list::SessionRowStatus::Working,
            8,
            false,
        );
        mixed.agents = 8;
        mixed.agent_counts = ActiveAgentCounts {
            running: 1,
            sending: 0,
            background: 7,
        };
        let mut bg = card("bg");
        bg.indicator = SessionRowIndicator {
            kind: RowIndicatorKind::Background,
            label: Some("7 background...".into()),
        };
        bg.agents = 7;
        bg.agent_counts = ActiveAgentCounts {
            running: 0,
            sending: 0,
            background: 7,
        };
        div()
            .p(px(16.))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(indicator(
                "mixed".into(),
                &mixed,
                false,
                OrbFamily::Dots,
                &theme,
            ))
            .child(indicator("bg".into(), &bg, false, OrbFamily::Dots, &theme))
    }
}

#[gpui::test]
fn rail_agent_counts_display_total_and_show_breakdown_tooltip_on_hover(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(minicode_theme::derive_theme(
            &minicode_theme::DEFAULT_APPEARANCE,
        ));
        cx.set_global(crate::settings::appearance::Preferences {
            vivid_status: false,
            ..Default::default()
        });
    });
    let (_, cx) = cx.add_window_view(|_, _| BreakdownRows);
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let mut statuses = spoken_status(cx);
    statuses.sort();
    assert_eq!(statuses, vec!["7".to_owned(), "8".to_owned()]);
    let tree: serde_json::Value = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("a11y tree");
    let description_for = |label: &str| {
        tree["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .find(|node| node["aria"]["label"] == label)
            .and_then(|node| node["aria"]["description"].as_str().map(str::to_owned))
    };
    assert_eq!(
        description_for("8").as_deref(),
        Some("1 running \u{b7} 7 background")
    );
    assert_eq!(description_for("7").as_deref(), Some("7 background"));

    let mixed_bounds = cx
        .debug_bounds("mixed-status")
        .expect("mixed status indicator");
    cx.simulate_mouse_move(mixed_bounds.center(), None, gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip 1 running \u{b7} 7 background")
            .is_some(),
        "hovering the rail count opens its breakdown tooltip"
    );

    let bg_bounds = cx
        .debug_bounds("bg-status")
        .expect("background status indicator");
    cx.simulate_mouse_move(bg_bounds.center(), None, gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip 7 background").is_some(),
        "hovering a background-only rail count opens its breakdown tooltip"
    );

    cx.update(|window, cx| {
        cx.set_global(crate::settings::appearance::Preferences {
            vivid_status: true,
            ..Default::default()
        });
        window.refresh();
    });
    cx.run_until_parked();
    let mut vivid_statuses = spoken_status(cx);
    vivid_statuses.sort();
    assert_eq!(
        vivid_statuses,
        vec!["7 background".to_owned(), "8 working".to_owned()]
    );
}
