use std::sync::Arc;

use gpui::TestAppContext;
use minicode_app_client::rules::diff::SystemClock;
use minicode_app_client::rules::diff::unified::{
    FoldDirection, UNIFIED_CONTEXT_DEFAULT, UnifiedBlock, build_unified_file,
};
use minicode_app_client::rules::diff::window::DiffViewRow;
use minicode_app_client::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use minicode_app_core::diff_comment::{comment_location, comment_text};
use minicode_app_core::testing::keyboard;
use minicode_native::settings::appearance::Preferences;
use minicode_native::source_control::diff_view::{
    DiffFileModel, DiffItem, DiffView, MAX_DIFF_HIGHLIGHT_CHARS, diff_tokens,
};
use minicode_syntax::editor::EditorCategory;

fn line(kind: UnifiedLineKind, text: &str, old: Option<u64>, new: Option<u64>) -> UnifiedLine {
    UnifiedLine {
        kind,
        text: text.into(),
        old_number: old,
        new_number: new,
        pos: None,
    }
}

fn covered(
    tokens: &[(std::ops::Range<usize>, EditorCategory)],
    text: &str,
    word: &str,
) -> Option<EditorCategory> {
    let at = text.find(word)?;
    tokens
        .iter()
        .find(|(range, _)| range.start <= at && at + word.len() <= range.end)
        .map(|(_, category)| *category)
}

#[test]
fn a_comment_on_a_deleted_line_cites_the_old_line_number() {
    let deleted = line(UnifiedLineKind::Del, "gone();", Some(7), None);
    assert_eq!(comment_location("src/a.ts", &deleted), "src/a.ts:7");
    assert_eq!(
        comment_text("src/a.ts", &deleted, "  Why remove this?\r\n"),
        "Diff comment on `src/a.ts:7` (deleted line):\n\n> -gone();\n\nWhy remove this?"
    );
    let added = line(UnifiedLineKind::Add, "kept();", None, Some(9));
    assert_eq!(comment_location("src/a.ts", &added), "src/a.ts:9");
    assert_eq!(comment_text("src/a.ts", &added, " \n "), "");
}

#[test]
fn a_deleted_line_is_coloured_from_the_old_side_and_an_added_line_from_the_new() {
    let lines = vec![
        line(UnifiedLineKind::Hunk, "@@ -1,4 +1,3 @@", None, None),
        line(UnifiedLineKind::Context, "const a = 1;", Some(1), Some(1)),
        line(UnifiedLineKind::Del, "/* start", Some(2), None),
        line(UnifiedLineKind::Del, "still comment */", Some(3), None),
        line(UnifiedLineKind::Add, "let b = \"x\";", None, Some(2)),
        line(UnifiedLineKind::Context, "a;", Some(4), Some(3)),
    ];
    let tokens = diff_tokens("src/a.ts", &lines);
    assert_eq!(tokens.len(), lines.len());
    assert!(tokens[0].is_empty(), "the hunk header is not code");
    assert_eq!(
        covered(&tokens[3], "still comment */", "still"),
        Some(EditorCategory::Comment),
        "the comment opened on the line before carries over on the old side"
    );
    assert_eq!(
        covered(&tokens[4], "let b = \"x\";", "let"),
        Some(EditorCategory::Keyword)
    );
    assert_eq!(
        covered(&tokens[4], "let b = \"x\";", "\"x\""),
        Some(EditorCategory::String)
    );
    assert_eq!(
        covered(&tokens[1], "const a = 1;", "1"),
        Some(EditorCategory::Number)
    );
}

#[test]
fn a_diff_past_the_highlight_budget_or_in_an_unknown_language_stays_plain() {
    let long = "x".repeat(MAX_DIFF_HIGHLIGHT_CHARS);
    let lines = vec![
        line(UnifiedLineKind::Context, "let a = 1;", Some(1), Some(1)),
        line(UnifiedLineKind::Add, &long, None, Some(2)),
    ];
    assert!(diff_tokens("src/a.ts", &lines).iter().all(Vec::is_empty));
    let plain = vec![line(UnifiedLineKind::Add, "let a = 1;", None, Some(1))];
    assert!(
        diff_tokens("notes.unknown-ext", &plain)
            .iter()
            .all(Vec::is_empty)
    );
}

fn model(id: &str, original: &str, current: &str) -> DiffFileModel {
    let unified = build_unified_file(original, current, UNIFIED_CONTEXT_DEFAULT, &SystemClock);
    DiffFileModel {
        id: id.into(),
        path: format!("src/{id}.ts"),
        label: format!("src/{id}.ts"),
        binary: false,
        too_large: false,
        empty_message: None,
        additions: unified.additions as u64,
        deletions: unified.deletions as u64,
        blocks: Arc::new(unified.blocks),
        lines: Arc::new(unified.lines),
        can_stage: true,
        can_discard: true,
        can_stage_hunk: true,
    }
}

fn numbered(count: usize, changed: Option<usize>) -> String {
    (0..count)
        .map(|at| {
            if Some(at) == changed {
                format!("changed {at}\n")
            } else {
                format!("line {at}\n")
            }
        })
        .collect()
}

fn line_texts(rows: &[DiffViewRow]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| match row {
            DiffViewRow::Line { line, .. } => Some(line.text.clone()),
            DiffViewRow::Fold { .. } => None,
        })
        .collect()
}

#[gpui::test]
fn a_20000_line_diff_renders_only_window_rows(cx: &mut TestAppContext) {
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|_, _| DiffView::new());
    view.update(cx, |view, cx| {
        view.set_files(vec![model("big", "", &numbered(20_000, None))], cx)
    });
    cx.run_until_parked();
    view.update(cx, |view, _| {
        let rows = view
            .items()
            .iter()
            .filter(|item| matches!(item, DiffItem::Row { .. }))
            .count();
        assert_eq!(rows, 20_000, "every line is a list item");
        let drawn = view.drawn_items().expect("the list drew its first rows");
        assert_eq!(drawn.start, 0);
        assert!(
            drawn.len() < 500,
            "only the window's rows are built, not {} of {}",
            drawn.len(),
            view.items().len()
        );
    });
}

#[gpui::test]
fn clearing_a_diff_removes_old_rows_and_accepts_new_files(cx: &mut TestAppContext) {
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|_, _| DiffView::new());
    view.update(cx, |view, cx| {
        view.set_files(vec![model("old", "before\n", "after\n")], cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.set_files(Vec::new(), cx);
        assert_eq!(view.file_count(), 0);
        assert!(view.items().is_empty());
        assert!(view.rows("old").is_none());
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.set_files(vec![model("new", "", "new content\n")], cx);
        assert_eq!(view.file_count(), 1);
        assert!(view.rows("old").is_none());
        assert_eq!(
            line_texts(view.rows("new").expect("replacement file is open")),
            ["new content"]
        );
    });
    cx.run_until_parked();
    view.update(cx, |view, _| {
        assert!(
            !view
                .drawn_items()
                .expect("replacement diff draws")
                .is_empty()
        );
    });
}

#[gpui::test]
fn reordered_diff_files_keep_the_readers_file_at_the_top(cx: &mut TestAppContext) {
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|_, _| DiffView::new());
    let first = model("first", "", &numbered(1_000, None));
    let second = model("second", "", &numbered(1_000, None));
    view.update(cx, |view, cx| {
        view.set_files(vec![first.clone(), second.clone()], cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| view.set_focus(Some("second".into()), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let drawn = view.drawn_items().expect("focused file draws");
        assert!(drawn.contains(&1_001));
        assert!(drawn.start > 500, "the first file is above the viewport");
        view.set_focus(None, cx);
        view.set_files(vec![second.clone(), first], cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(view.drawn_items().expect("reordered diff draws").start, 0);
        view.set_files(vec![second], cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, _| {
        assert_eq!(view.drawn_items().expect("shortened diff draws").start, 0);
        assert_eq!(view.file_count(), 1);
    });
}

#[gpui::test]
fn expanding_a_fold_reveals_exactly_its_lines(cx: &mut TestAppContext) {
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|_, _| DiffView::new());
    let file = model("folded", &numbered(60, None), &numbered(60, Some(40)));
    let (fold, folded) = file
        .blocks
        .iter()
        .find_map(|block| match block {
            UnifiedBlock::Fold { id, lines } => Some((id.clone(), lines.clone())),
            UnifiedBlock::Hunk { .. } => None,
        })
        .expect("the unchanged head folds");
    let folded: Vec<String> = folded.into_iter().map(|line| line.text).collect();
    assert!(folded.len() > 20, "the fold is longer than one step");
    view.update(cx, |view, cx| view.set_files(vec![file], cx));
    let before = view.update(cx, |view, _| view.rows("folded").expect("open").to_vec());
    assert!(matches!(
        before.first(),
        Some(DiffViewRow::Fold { hidden, .. }) if *hidden == folded.len()
    ));

    view.update(cx, |view, cx| {
        view.reveal("folded", &fold, FoldDirection::Down, cx)
    });
    let stepped = view.update(cx, |view, _| view.rows("folded").expect("open").to_vec());
    assert_eq!(line_texts(&stepped[..20]), folded[..20]);
    assert!(matches!(
        stepped[20],
        DiffViewRow::Fold { hidden, .. } if hidden == folded.len() - 20
    ));

    view.update(cx, |view, cx| {
        view.reveal("folded", &fold, FoldDirection::All, cx)
    });
    let opened = view.update(cx, |view, _| view.rows("folded").expect("open").to_vec());
    assert!(
        !opened
            .iter()
            .any(|row| matches!(row, DiffViewRow::Fold { id, .. } if *id == fold))
    );
    assert_eq!(line_texts(&opened[..folded.len()]), folded);
    assert_eq!(
        line_texts(&opened).len(),
        line_texts(&before).len() + folded.len()
    );
    cx.run_until_parked();
}

#[gpui::test]
fn visible_diff_toolbar_headers_fold_and_file_actions_change_the_real_diff(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        DiffView::new()
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    view.update(cx, |view, cx| {
        view.set_files(
            vec![model("one", &numbered(60, None), &numbered(60, Some(58)))],
            cx,
        )
    });
    let press = |cx: &mut gpui::VisualTestContext, label: &str| {
        minicode_launch::testing::render_frame(cx);
        let controls = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("reader")
                .measurements()
        });
        let rows = controls
            .iter()
            .filter(|control| control.control.role == "Button" && control.control.name == label)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "visible named diff action {label}");
        let b = rows[0].bounds;
        cx.simulate_click(
            gpui::point(
                gpui::px((b[0] + b[2] / 2.) as f32),
                gpui::px((b[1] + b[3] / 2.) as f32),
            ),
            gpui::Modifiers::none(),
        );
    };
    press(cx, "Collapse all files");
    assert_eq!(view.read_with(cx, |view, _| view.items().len()), 1);
    press(cx, "Expand all files");
    assert!(view.read_with(cx, |view, _| view.items().len() > 1));
    press(cx, "src/one.ts");
    assert_eq!(view.read_with(cx, |view, _| view.items().len()), 1);
    press(cx, "src/one.ts");
    let before = view.read_with(cx, |view, _| view.rows("one").expect("rows").len());
    press(cx, "Expand unmodified lines upward");
    assert!(view.read_with(cx, |view, _| view.rows("one").expect("rows").len() > before));
    let before = view.read_with(cx, |view, _| view.rows("one").expect("rows").len());
    press(cx, "Expand unmodified lines downward");
    assert!(view.read_with(cx, |view, _| view.rows("one").expect("rows").len() > before));
    press(cx, "Expand all unmodified lines");
    assert!(view.read_with(cx, |view, _| {
        view.rows("one")
            .expect("rows")
            .iter()
            .all(|row| !matches!(row, DiffViewRow::Fold { .. }))
    }));
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(
            &view,
            move |_, event: &minicode_native::source_control::diff_view::DiffEvent, _| {
                output.borrow_mut().push(event.clone())
            },
        )
    });
    press(cx, "Stage file");
    press(cx, "Discard file");
    assert_eq!(
        *events.borrow(),
        [
            minicode_native::source_control::diff_view::DiffEvent::StageFile("one".into()),
            minicode_native::source_control::diff_view::DiffEvent::DiscardFile("one".into())
        ]
    );
}

fn shows(cx: &mut gpui::VisualTestContext, role: &str, name: &str) -> bool {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls()
            .contains(&minicode_ui::a11y::Control::new(role, name))
    })
}

#[gpui::test]
fn every_diff_control_works_from_the_keyboard(cx: &mut TestAppContext) {
    use minicode_native::source_control::diff_view::DiffEvent;
    cx.update(|cx| Preferences::default().apply(cx));
    let (view, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        DiffView::new()
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    view.update(cx, |view, cx| {
        view.set_files(
            vec![model("one", &numbered(60, None), &numbered(60, Some(58)))],
            cx,
        )
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &DiffEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    let rows = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |view, _| view.rows("one").expect("rows").len())
    };

    keyboard::press(cx, "Button", "Collapse all files");
    assert!(!view.read_with(cx, |view, _| view.is_open("one")));
    keyboard::press(cx, "Button", "Expand all files");
    assert!(view.read_with(cx, |view, _| view.is_open("one")));
    keyboard::press(cx, "Button", "src/one.ts");
    assert!(!view.read_with(cx, |view, _| view.is_open("one")));
    keyboard::key(cx, "space");
    assert!(view.read_with(cx, |view, _| view.is_open("one")));

    keyboard::press(cx, "Button", "Stage hunk");
    keyboard::press(cx, "Button", "Comment on line 59");
    let dialog = "Comment on src/one.ts:59";
    assert!(shows(cx, "Dialog", dialog), "the comment opens");
    keyboard::press(cx, "Button", "Cancel comment");
    assert!(!shows(cx, "Dialog", dialog), "Cancel comment closes it");
    keyboard::press(cx, "Button", "Comment on line 59");
    cx.simulate_input("Looks off");
    keyboard::press(cx, "Button", "Add to chat");
    assert!(!shows(cx, "Dialog", dialog), "adding closes it");

    let before = rows(cx);
    keyboard::press(cx, "Button", "Expand unmodified lines upward");
    assert!(rows(cx) > before);
    let before = rows(cx);
    keyboard::press(cx, "Button", "Expand unmodified lines downward");
    assert!(rows(cx) > before);
    keyboard::press(cx, "Button", "Expand all unmodified lines");
    assert!(view.read_with(cx, |view, _| {
        view.rows("one")
            .expect("rows")
            .iter()
            .all(|row| !matches!(row, DiffViewRow::Fold { .. }))
    }));
    keyboard::press(cx, "Button", "Stage file");
    keyboard::press(cx, "Button", "Discard file");

    let events = events.borrow();
    assert!(
        matches!(&events[..], [
            DiffEvent::StageHunk { id, .. },
            DiffEvent::Comment(comment),
            DiffEvent::StageFile(staged),
            DiffEvent::DiscardFile(discarded),
        ] if id == "one" && comment.contains("Looks off") && staged == "one" && discarded == "one"),
        "{events:?}"
    );
}
