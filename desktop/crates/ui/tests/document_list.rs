use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Context, IntoElement, ListOffset, ParentElement, Render, Styled, TestAppContext, Window, div,
    list, px,
};
use minicode_markdown::{Block, Document, TopBlock};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::document::{
    CODE_PIECE_LINES, DocumentList, LIST_PIECE_ITEMS, TABLE_PIECE_ROWS, pieces,
};
use minicode_ui::markdown::MarkdownLook;

const VIEWPORT: f32 = 480.;

fn look() -> Rc<MarkdownLook> {
    Rc::new(MarkdownLook::minicode(
        &derive_theme(&DEFAULT_APPEARANCE),
        "Menlo",
    ))
}

fn fence(lines: usize, language: &str) -> String {
    let body = (0..lines)
        .map(|line| format!("let line_{line} = {line};"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("```{language}\n{body}\n```")
}

fn table(rows: usize) -> String {
    let body = (0..rows)
        .map(|row| format!("| step {row} | owner {row} |"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("| Step | Owner |\n| --- | --- |\n{body}")
}

fn items(count: usize) -> String {
    (0..count)
        .map(|item| format!("{}. item {item}", item + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

fn long_plan() -> String {
    let mut parts = vec!["# Plan".to_owned()];
    for section in 0..6 {
        parts.push(format!("## Section {section}"));
        parts.push("A paragraph about this section. ".repeat(6));
        parts.push(fence(120, "rust"));
        parts.push(table(40));
        parts.push(items(40));
    }
    parts.join("\n\n")
}

fn top(text: &str) -> Arc<TopBlock> {
    Document::with_hard_breaks(text).blocks()[0].clone()
}

#[test]
fn a_long_fence_splits_into_pieces_that_rejoin_to_its_code() {
    let text = fence(CODE_PIECE_LINES * 3 + 5, "rust");
    let block = top(&text);
    let Block::Code { code: whole, .. } = &block.block else {
        panic!("a fence");
    };
    let split = pieces(&block);
    assert_eq!(split.len(), 4);
    let codes: Vec<String> = split
        .iter()
        .map(|(piece_block, _)| match &piece_block.block {
            Block::Code { code, .. } => code.clone(),
            other => panic!("a code piece, not {other:?}"),
        })
        .collect();
    assert_eq!(codes.join("\n"), whole.trim_end_matches('\n'));
    let shapes: Vec<(bool, bool, usize)> = split
        .iter()
        .map(|(_, piece)| {
            let piece = piece.as_ref().expect("a piece");
            assert_eq!(piece.whole_code.as_deref(), Some(whole.as_str()));
            (piece.first, piece.last, piece.offset)
        })
        .collect();
    assert_eq!(
        shapes,
        [
            (true, false, 0),
            (false, false, CODE_PIECE_LINES),
            (false, false, CODE_PIECE_LINES * 2),
            (false, true, CODE_PIECE_LINES * 3),
        ]
    );
}

#[test]
fn a_long_table_keeps_its_header_on_the_first_piece_and_every_row_once() {
    let block = top(&table(TABLE_PIECE_ROWS * 2 + 3));
    let split = pieces(&block);
    let shapes: Vec<(usize, bool)> = split
        .iter()
        .map(|(piece_block, _)| match &piece_block.block {
            Block::Table { header, rows, .. } => {
                (rows.len(), header.iter().any(|cell| !cell.is_empty()))
            }
            other => panic!("a table piece, not {other:?}"),
        })
        .collect();
    assert_eq!(
        shapes,
        [
            (TABLE_PIECE_ROWS, true),
            (TABLE_PIECE_ROWS, false),
            (3, false)
        ]
    );
}

#[test]
fn a_long_list_splits_with_offsets_that_keep_its_numbering() {
    let block = top(&items(LIST_PIECE_ITEMS * 2 + 1));
    let offsets: Vec<(usize, usize)> = pieces(&block)
        .iter()
        .map(|(piece_block, piece)| match &piece_block.block {
            Block::List { items, .. } => (items.len(), piece.as_ref().expect("a piece").offset),
            other => panic!("a list piece, not {other:?}"),
        })
        .collect();
    assert_eq!(
        offsets,
        [
            (LIST_PIECE_ITEMS, 0),
            (LIST_PIECE_ITEMS, LIST_PIECE_ITEMS),
            (1, LIST_PIECE_ITEMS * 2)
        ]
    );
}

#[test]
fn short_blocks_and_diagrams_stay_whole() {
    for text in [
        fence(CODE_PIECE_LINES, "rust"),
        fence(CODE_PIECE_LINES * 4, "mermaid"),
        table(TABLE_PIECE_ROWS),
        items(LIST_PIECE_ITEMS),
        "A paragraph.".to_owned(),
    ] {
        let split = pieces(&top(&text));
        assert_eq!(split.len(), 1, "{text}");
        assert_eq!(split[0].1, None);
    }
}

#[test]
fn pieces_of_one_block_sit_flush_and_separate_blocks_keep_their_gap() {
    let text = format!(
        "Intro paragraph.\n\n{}",
        fence(CODE_PIECE_LINES * 2, "rust")
    );
    let document = Document::with_hard_breaks(&text);
    let mut list = DocumentList::default();
    list.sync(&text, document.blocks(), &[]);
    let look = look();
    assert_eq!(list.rows().len(), 3);
    assert!(list.gap(1, &look) > px(0.), "the fence keeps its gap");
    assert_eq!(list.gap(2, &look), px(0.), "its second piece sits flush");
}

struct Plan {
    document: DocumentList,
    look: Rc<MarkdownLook>,
}

impl Render for Plan {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(720.)).h(px(VIEWPORT)).child(
            list(
                self.document.state().clone(),
                cx.processor(|plan, row, _, _| {
                    div()
                        .pt(plan.document.gap(row, &plan.look))
                        .child(plan.document.markdown(row, "plan-", plan.look.clone()))
                        .into_any_element()
                }),
            )
            .size_full(),
        )
    }
}

#[gpui::test]
fn no_row_of_a_long_plan_outgrows_the_viewport(cx: &mut TestAppContext) {
    let text = long_plan();
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut document = DocumentList::default();
        document.sync(&text, Document::with_hard_breaks(&text).blocks(), &[]);
        Plan {
            document,
            look: look(),
        }
    });
    let rows = view.read_with(cx, |plan, _| plan.document.rows().len());
    for item_ix in (0..rows).step_by(7) {
        view.update(cx, |plan, _| {
            plan.document.state().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = view.read_with(cx, |plan, _| plan.document.list().record_tall_rows());
        assert_eq!(tall, 0, "a row from {item_ix} outgrew {VIEWPORT} points");
    }
}
