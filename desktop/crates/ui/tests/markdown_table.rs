use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Bounds, Context, IntoElement, ParentElement, Pixels, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use minicode_markdown::{Document, TopBlock};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::document::pieces;
use minicode_ui::markdown::{CodeScrolls, Markdown, MarkdownLook, Piece};

const LONG: &str = "Follow up on an agent by starting its next turn when it is idle or steering the turn it is running, and say what changed since it last reported";
const SCHEDULER_TABLE: &str = "\
| Scheduler setting | First visible text for the short question | Short answer finished before the long prompt got its turn | Median wait after cached coding turns |
| --- | --- | --- | --- |
| `TF_FILL_ROUNDS=1` | 24.3–34.7 s | 0 of 3 | 4.9 s |";

struct Host {
    width: f32,
    parts: Vec<(Vec<Arc<TopBlock>>, Option<Piece>)>,
    look: Rc<MarkdownLook>,
    scrolls: CodeScrolls,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .flex()
            .flex_col()
            .children(self.parts.iter().enumerate().map(|(at, (blocks, piece))| {
                Markdown::new(format!("table-{at}"), blocks.clone(), self.look.clone())
                    .piece(piece.clone())
                    .code_scrolls(self.scrolls.clone())
            }))
    }
}

fn mount<'a>(text: &str, width: f32, cx: &'a mut TestAppContext) -> &'a mut VisualTestContext {
    let (_, cx) = cx.add_window_view(|_, _| host(text, width));
    cx.run_until_parked();
    cx
}

fn host(text: &str, width: f32) -> Host {
    let top = Document::with_hard_breaks(text).blocks()[0].clone();
    let parts = pieces(&top)
        .into_iter()
        .map(|(block, piece)| (vec![block], piece))
        .collect();
    let look = Rc::new(MarkdownLook::minicode(
        &derive_theme(&DEFAULT_APPEARANCE),
        "Menlo",
    ));
    Host {
        width,
        parts,
        look,
        scrolls: CodeScrolls::default(),
    }
}

fn cell(cx: &mut VisualTestContext, row: usize, column: usize) -> Bounds<Pixels> {
    cx.debug_bounds(Box::leak(
        format!("table-cell-{row}:{column}").into_boxed_str(),
    ))
    .unwrap_or_else(|| panic!("cell {row}:{column} is drawn"))
}

fn commands(rows: &[(&str, &str)]) -> String {
    let body = rows
        .iter()
        .map(|(command, does)| format!("| `{command}` | {does} |"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("| Command | What it does |\n| --- | --- |\n{body}")
}

#[gpui::test]
fn long_headers_wrap_within_their_columns(cx: &mut TestAppContext) {
    let cx = mount(SCHEDULER_TABLE, 950., cx);
    for column in 0..4 {
        let header = cell(cx, 0, column);
        let body = cell(cx, 1, column);
        assert_eq!(header.left(), body.left());
        assert_eq!(header.size.width, body.size.width);
        assert!(header.right() <= px(950.));
    }
    let header = cell(cx, 0, 2);
    let body = cell(cx, 1, 2);
    assert!(
        header.size.height > body.size.height,
        "long header should occupy more lines than the short body: {header:?} {body:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Metal capture"]
fn capture_markdown_table_headers() {
    use gpui::{AppContext, HeadlessAppContext, size};
    use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
    use minicode_ui::icon::IconAssets;

    let out = std::path::PathBuf::from(std::env::var_os("TABLE_CAPTURE_OUT").expect("output path"));
    std::fs::create_dir_all(&out).expect("capture directory");
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    for width in [950., 480.] {
        let window = cx
            .open_window(size(px(width), px(240.)), |_, cx| {
                cx.new(|_| host(SCHEDULER_TABLE, width))
            })
            .expect("headless table")
            .into();
        cx.run_until_parked();
        cx.capture_screenshot(window)
            .expect("table screenshot")
            .save(out.join(format!("table-{width}.png")))
            .expect("save table screenshot");
    }
    for width in [920., 760., 520.] {
        let window = cx
            .open_window(size(px(width), px(640.)), |_, cx| {
                cx.new(|_| host(PLAN_TABLE, width))
            })
            .expect("headless plan table")
            .into();
        cx.run_until_parked();
        cx.capture_screenshot(window)
            .expect("plan table screenshot")
            .save(out.join(format!("plan-table-{width}.png")))
            .expect("save plan table screenshot");
    }
}

#[gpui::test]
fn a_short_command_column_takes_its_content_width_and_the_description_the_rest(
    cx: &mut TestAppContext,
) {
    let text = commands(&[
        ("whoami", "Who"),
        ("sessions unarchive", "Bring them back"),
        ("sessions send", LONG),
    ]);
    let cx = mount(&text, 900., cx);
    let (command, does) = (cell(cx, 1, 0), cell(cx, 1, 1));
    assert!(
        command.size.width * 3. < does.size.width,
        "the commands column {command:?} leaves the descriptions {does:?} the room"
    );
    assert!(
        does.right() <= px(900.),
        "the descriptions {does:?} end inside the table"
    );
    for row in 0..=3 {
        assert_eq!(
            cell(cx, row, 0).size.width,
            command.size.width,
            "row {row} lines its column up"
        );
    }
    assert_eq!(
        cell(cx, 2, 0).size.height,
        cell(cx, 1, 0).size.height,
        "the longest command stays on one line"
    );
    assert!(
        cell(cx, 3, 1).size.height > cell(cx, 1, 1).size.height,
        "the long description wraps instead"
    );
}

#[gpui::test]
fn two_long_columns_share_the_width_and_neither_is_squeezed_out(cx: &mut TestAppContext) {
    let text = format!("| Before | After |\n| --- | --- |\n| {LONG} | {LONG} {LONG} |");
    let cx = mount(&text, 600., cx);
    let (before, after) = (cell(cx, 1, 0), cell(cx, 1, 1));
    let table = before.size.width + after.size.width;
    assert!(
        before.size.width > table * 0.25 && after.size.width > table * 0.25,
        "both long columns keep a fair share: {before:?} {after:?}"
    );
    assert!(
        after.size.width > before.size.width,
        "the longer column gets more"
    );
}

#[gpui::test]
fn every_piece_of_a_long_table_lines_its_columns_up_with_the_first(cx: &mut TestAppContext) {
    let mut rows: Vec<(&str, &str)> = vec![("whoami", "Who"); 24];
    rows.push(("sessions unarchive --all", "Bring them back"));
    let cx = mount(&commands(&rows), 900., cx);
    let first = cell(cx, 1, 0);
    let last = cell(cx, 25, 0);
    assert_eq!(
        last.size.width, first.size.width,
        "a command in the last piece widens the column in every piece"
    );
    assert_eq!(
        last.size.height, first.size.height,
        "and still fits on one line"
    );
}

#[gpui::test]
fn a_table_narrower_than_its_longest_words_keeps_every_column_visible(cx: &mut TestAppContext) {
    let text = commands(&[("sessions-unarchive-everything-now", LONG)]);
    let cx = mount(&text, 160., cx);
    let scroll = cx
        .debug_bounds("markdown-table-scroll")
        .expect("table scroll container");
    assert!(scroll.right() <= px(160.));
    let first = cell(cx, 1, 0);
    let second = cell(cx, 1, 1);
    assert!(
        first.size.width >= px(180.) && second.size.width >= px(180.),
        "columns preserve readable minimum widths instead of squeezing to 48px: {first:?} {second:?}"
    );
    assert!(second.right() > scroll.right());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(-10_000.), px(0.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Started,
    });
    cx.run_until_parked();
    assert!(
        (cell(cx, 1, 1).right() - scroll.right()).abs() <= px(2.),
        "horizontal scroll reveals the end of the final column"
    );
}

const PLAN_TABLE: &str = "\
| User situation | What happens today / risk | How our plan handles it |
| --- | --- | --- |
| **User is NOT signed into Blade** (first run, signed out, or using an offline licence key) and flips Remote Access ON | Offline-licensed workspaces open without a Blade session (`shell-home.ts`); current Zero connect chains two browser OAuth popups in a row (`zero-link-sign-in.ts`). | Flipping the switch starts **Blade sign-in first** with inline `\"Finish sign-in in your browser\"` + `Reopen` / `Cancel`. Right after callback, atlas checks subscription: if active, it enables Remote Access automatically; if not subscribed, it transitions inline to `\"Subscribe ($5/mo)\"`. Cancelling sign-in returns the switch cleanly to OFF. |
| **User is signed in, has no `$5/mo` subscription yet, and flips the switch** | No subscription flow exists on `/atlas` yet. | Inline `$5/month` prompt opens Stripe Checkout via Console `/atlas`. On payment, deep link `<appId>://remote-subscribed` plus window-focus polling (`0, 2, 4, 8, 16, 30s`) turns the switch ON automatically and reveals **Copy link**. |
| **Browser is logged into a different Blade email than Atlas desktop** | Current OAuth handoff and Stripe return do not verify account match before opening checkout or binding Link (`zero-link-service.ts`, `purchase-return.ts`). | Enforce `linkJwt.sub === bladeAccount.sub` on link handoff, and pass the expected account ID/email hint into Console checkout so Console warns `\"Browser is signed in as X, Atlas opened this for Y\"` before taking payment on the wrong account. |
| **Library already bound to Account A, user signs into Atlas as Account B** | Service fails internally with `atlas-link-library-other-account` (`desktop-link-account.ts`) and UI shows a generic failure dialog. | Show a clear message naming that this Library belongs to another Blade account and guiding the user to sign back into that account. |";

#[gpui::test]
fn prose_columns_keep_readable_minimum_width_and_scroll_when_container_narrows(
    cx: &mut TestAppContext,
) {
    let wide = mount(PLAN_TABLE, 920., cx);
    let col0_wide = cell(wide, 2, 0);
    let col1_wide = cell(wide, 4, 1);
    let col2_wide = cell(wide, 3, 2);
    assert!(
        col0_wide.size.width >= px(180.),
        "first prose column keeps a readable width instead of squeezing into a 1-word ribbon: {col0_wide:?}"
    );
    assert!(
        col2_wide.right() <= px(920.),
        "at 920px all three columns fit inside the table without overflowing: {col0_wide:?} {col1_wide:?} {col2_wide:?}"
    );

    let narrow = mount(PLAN_TABLE, 520., cx);
    let scroll = narrow
        .debug_bounds("markdown-table-scroll")
        .expect("table scroll container");
    assert!(scroll.right() <= px(520.));
    let col0_narrow = cell(narrow, 2, 0);
    let col1_narrow = cell(narrow, 4, 1);
    assert!(
        col0_narrow.size.width >= px(180.) && col1_narrow.size.width >= px(180.),
        "narrow viewport preserves readable prose columns and scrolls horizontally: {col0_narrow:?} {col1_narrow:?}"
    );
    assert!(cell(narrow, 3, 2).right() > scroll.right());
    narrow.simulate_event(gpui::ScrollWheelEvent {
        position: scroll.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(-10_000.), px(0.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Started,
    });
    narrow.run_until_parked();
    assert!(
        (cell(narrow, 3, 2).right() - scroll.right()).abs() <= px(2.),
        "scrolling horizontally reaches the right edge of the table"
    );
}

#[gpui::test]
fn every_piece_of_a_wide_split_table_scrolls_sideways_together(cx: &mut TestAppContext) {
    let mut rows: Vec<(&str, &str)> = vec![("sessions-unarchive-everything-now", LONG); 25];
    rows[24] = ("sessions-unarchive-everything-now", LONG);
    let cx = mount(&commands(&rows), 260., cx);
    let first_cell = cell(cx, 1, 0);
    let before_first = first_cell.left();
    let before_last = cell(cx, 25, 0).left();
    assert_eq!(before_first, before_last);
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(40.), first_cell.center().y),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(-60.), px(0.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Started,
    });
    cx.run_until_parked();
    assert_eq!(cell(cx, 1, 0).left(), before_first - px(60.));
    assert_eq!(
        cell(cx, 25, 0).left(),
        before_last - px(60.),
        "later pieces of a split table scroll in lockstep with the first piece"
    );
}

#[gpui::test]
fn all_short_table_fills_full_width_to_the_inner_right_edge(cx: &mut TestAppContext) {
    let cx = mount("| A | B |\n| --- | --- |\n| 1 | 2 |", 760., cx);
    let scroll = cx
        .debug_bounds("markdown-table-scroll")
        .expect("table scroll container");
    let first = cell(cx, 1, 0);
    let last_head = cell(cx, 0, 1);
    let last_body = cell(cx, 1, 1);
    assert!(
        first.size.width < px(80.),
        "short leading column stays compact: {first:?}"
    );
    assert!(
        (scroll.right() - last_head.right()).abs() <= px(1.)
            && (scroll.right() - last_body.right()).abs() <= px(1.),
        "last column stretches to the inner right edge of the table frame: scroll={scroll:?} head={last_head:?} body={last_body:?}"
    );
}

#[gpui::test]
fn unsplit_table_reuses_column_fits_across_redraws_and_invalidates_on_look_change(
    cx: &mut TestAppContext,
) {
    use minicode_theme::{MiniMode, minibot_tokens};

    let markdown = "\
| Column | File | Detail | Status |
| --- | --- | --- | --- |
| 1 | `src/markdown.rs` | First row summary | ok |
| 2 | `src/markdown/table.rs` | Second row summary | ok |
| 3 | `src/markdown/blocks.rs` | Third row summary | ok |
| 4 | `src/markdown/link_controls.rs` | Fourth row summary | ok |
| 5 | `src/markdown/inline_code.rs` | Fifth row summary | ok |";
    let blocks = Document::with_hard_breaks(markdown).blocks().to_vec();
    let look = Rc::new(MarkdownLook::minicode(
        &derive_theme(&DEFAULT_APPEARANCE),
        "Menlo",
    ));
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let (host, cx) = cx.add_window_view(move |_, _| Host {
        width: 720.,
        parts: vec![(blocks, None)],
        look,
        scrolls: CodeScrolls::default(),
    });
    cx.run_until_parked();
    let count_fits = || {
        gpui::frame_stats::take()
            .counters
            .iter()
            .find_map(|(name, value)| (*name == "markdown table fits computed").then_some(*value))
            .unwrap_or(0)
    };
    let initial = count_fits();
    assert!(
        initial >= 1,
        "first draw computes unsplit table fits: {initial}"
    );

    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let warm = count_fits();
    assert_eq!(
        warm, 0,
        "redraw of an unchanged unsplit table must reuse cached column fits"
    );

    host.update(cx, |host, cx| {
        host.look = Rc::new(MarkdownLook::minibot(&minibot_tokens(MiniMode::Night)));
        cx.notify();
    });
    cx.run_until_parked();
    let invalidated = count_fits();
    assert_eq!(
        invalidated, 1,
        "changing typography/look must recompute cached unsplit table fits"
    );

    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let warm_after = count_fits();
    assert_eq!(
        warm_after, 0,
        "redraw after look change reuses the updated unsplit table fits"
    );
}
