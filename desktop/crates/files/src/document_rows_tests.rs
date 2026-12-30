use gpui::{ListOffset, TestAppContext, px};

use super::super::tests::preview;

fn fence(lines: usize) -> String {
    let body = (0..lines)
        .map(|line| format!("let line_{line} = {line};"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("```rust\n{body}\n```")
}

fn list(items: usize, needle_at: usize) -> String {
    (0..items)
        .map(|item| match item == needle_at {
            true => "- the needle item".to_owned(),
            false => format!("- item {item}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn long_plan() -> String {
    let mut parts = vec!["---\ntitle: Plan\n---\n# Plan".to_owned()];
    for section in 0..4 {
        parts.push(format!("## Section {section}"));
        parts.push("A paragraph about this section. ".repeat(6));
        parts.push(fence(120));
        let rows = (0..40)
            .map(|row| format!("| step {row} | owner {row} |"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("| Step | Owner |\n| --- | --- |\n{rows}"));
    }
    parts.join("\n\n")
}

#[gpui::test]
fn find_reveals_a_match_deep_inside_a_split_list(cx: &mut TestAppContext) {
    let (preview, cx) = preview(cx);
    let text = format!("# Plan\n\n{}", list(100, 90));
    preview.update(cx, |preview, cx| preview.rebuild(&text, cx));
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("needle");
    cx.run_until_parked();
    assert_eq!(
        preview.read_with(cx, |preview, _| preview.find_label()),
        "1 of 1"
    );
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    preview.read_with(cx, |preview, _| {
        let (row, _) = super::super::locate(&preview.find.count.per_block, preview.find.current)
            .expect("the match's row");
        assert!(row > 2, "the match sits in a later piece of the list");
        let state = preview.document.state();
        let shown = state
            .bounds_for_item(preview.document.lead() + row)
            .expect("the match's row is drawn");
        assert!(
            state.viewport_bounds().intersects(&shown),
            "the match's row is inside the viewport"
        );
    });
}

#[gpui::test]
fn no_row_of_a_long_plan_in_the_preview_outgrows_its_viewport(cx: &mut TestAppContext) {
    let (preview, cx) = preview(cx);
    let text = long_plan();
    preview.update(cx, |preview, cx| preview.rebuild(&text, cx));
    let rows = preview.read_with(cx, |preview, _| preview.document.state().item_count());
    assert!(rows > 40, "the plan is split into many rows");
    for item_ix in (0..rows).step_by(5) {
        preview.update(cx, |preview, _| {
            preview.document.state().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = preview.read_with(cx, |preview, _| preview.document.list().record_tall_rows());
        assert_eq!(tall, 0, "a row from {item_ix} outgrew the preview");
    }
}
