use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    ClipboardItem, Context, IntoElement, Modifiers, ParentElement, Pixels, Render, Styled,
    StyledText, TestAppContext, TextGap, TextLayout, TextSize, VisualTestContext, Window, div,
    point, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::code_block::{COPIED_FOR, CodePath};
use minicode_ui::markdown::{
    GlyphMetrics, InlineCodeHeight, InlineCodeLook, Markdown, MarkdownLook, Spacing, collapsed_gaps,
};

type Seen = Rc<RefCell<Vec<String>>>;
type Paths = Rc<RefCell<Vec<CodePath>>>;

struct Host {
    document: Document,
    look: Rc<MarkdownLook>,
    links: Seen,
    copies: Seen,
    paths: Paths,
    writes: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (links, copies, paths) = (self.links.clone(), self.copies.clone(), self.paths.clone());
        let writes = self.writes;
        div().w(px(480.)).child(
            Markdown::new("reply", self.document.blocks().to_vec(), self.look.clone())
                .on_link(move |link, _, _| links.borrow_mut().push(link.to_owned()))
                .on_copy(move |code, _, cx| {
                    copies.borrow_mut().push(code.to_owned());
                    if writes {
                        cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()));
                    }
                })
                .on_code_path(move |path, _, _| paths.borrow_mut().push(path.clone())),
        )
    }
}

fn minicode() -> MarkdownLook {
    MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo")
}

fn minibot() -> MarkdownLook {
    MarkdownLook::minibot(&minibot_tokens(MiniMode::Night))
}

fn mount<'a>(
    text: &str,
    look: MarkdownLook,
    cx: &'a mut TestAppContext,
) -> (Seen, Seen, Paths, &'a mut VisualTestContext) {
    mount_copying(text, look, true, cx)
}

fn mount_copying<'a>(
    text: &str,
    look: MarkdownLook,
    writes: bool,
    cx: &'a mut TestAppContext,
) -> (Seen, Seen, Paths, &'a mut VisualTestContext) {
    let (links, copies, paths): (Seen, Seen, Paths) = Default::default();
    let host = Host {
        document: Document::new(text),
        look: Rc::new(look),
        links: links.clone(),
        copies: copies.clone(),
        paths: paths.clone(),
        writes,
    };
    let (_, cx) = cx.add_window_view(move |_, _| host);
    cx.run_until_parked();
    (links, copies, paths, cx)
}

fn open<'a>(
    text: &str,
    look: MarkdownLook,
    cx: &'a mut TestAppContext,
) -> (Seen, Seen, &'a mut VisualTestContext) {
    let (links, copies, _, cx) = mount(text, look, cx);
    (links, copies, cx)
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

struct SpacedReply {
    layout: Rc<RefCell<TextLayout>>,
    padding: Pixels,
}

impl Render for SpacedReply {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = "café inline value before another wrapped line";
        let range = "café ".len().."café inline value".len();
        let styled = StyledText::new(text)
            .with_gaps(vec![
                TextGap {
                    at: range.start,
                    width: self.padding,
                    opens: true,
                },
                TextGap {
                    at: range.end,
                    width: self.padding,
                    opens: false,
                },
            ])
            .with_sizes(vec![TextSize {
                range: range.clone(),
                size: px(12.),
            }])
            .with_atomic(vec![range]);
        *self.layout.borrow_mut() = styled.layout().clone();
        div().w(px(140.)).text_size(px(14.)).child(styled)
    }
}

#[gpui::test]
fn redraw_reuses_styled_glyph_geometry_and_new_padding_relayouts_it(cx: &mut TestAppContext) {
    let layout = Rc::new(RefCell::new(TextLayout::default()));
    let (host, cx) = cx.add_window_view(|_, _| SpacedReply {
        layout: layout.clone(),
        padding: px(2.),
    });
    cx.run_until_parked();
    let first = layout.borrow().line_layouts()[0].clone();
    assert!(!first.wrap_boundaries.is_empty());

    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let redrawn = layout.borrow().line_layouts()[0].clone();
    assert!(
        Arc::ptr_eq(&first, &redrawn),
        "scroll redraw reshaped the line"
    );

    host.update(cx, |host, cx| {
        host.padding = px(6.);
        cx.notify();
    });
    cx.run_until_parked();
    let repadded = layout.borrow().line_layouts()[0].clone();
    assert_eq!(
        repadded.unwrapped_layout.width - first.unwrapped_layout.width,
        px(8.),
    );
}

mod ui {
    mod markdown {
        use super::super::*;

        #[test]
        fn neighbouring_margins_collapse_to_the_larger_one() {
            assert_eq!(
                collapsed_gaps(&[
                    Spacing::new(16., 16.),
                    Spacing::new(24., 8.),
                    Spacing::new(0., 12.),
                ]),
                [px(0.), px(24.), px(8.)]
            );
        }

        #[gpui::test]
        fn an_opening_heading_keeps_its_css_top_margin(cx: &mut TestAppContext) {
            let (_, _, cx) = open("## Title\n\nBody.", minicode(), cx);
            let heading = bounds(cx, "markdown-block-0");
            assert_eq!(heading.top(), px(24.), "{heading:?}");
        }

        #[gpui::test]
        fn a_heading_after_a_paragraph_sits_its_own_top_margin_below(cx: &mut TestAppContext) {
            let (_, _, cx) = open("Intro.\n\n## Title\n\nBody.", minicode(), cx);
            let first = bounds(cx, "markdown-block-0");
            let heading = bounds(cx, "markdown-block-1");
            let body = bounds(cx, "markdown-block-2");
            assert_eq!(first.top(), px(0.));
            assert_eq!(heading.top() - first.bottom(), px(24.));
            assert_eq!(body.top() - heading.bottom(), px(16.));
        }

        #[gpui::test]
        fn clicking_a_link_reports_its_target(cx: &mut TestAppContext) {
            let (links, _, cx) = open("[the docs](https://docs.example/a) here", minicode(), cx);
            let block = bounds(cx, "markdown-block-0");
            cx.simulate_click(
                point(block.left() + px(8.), block.center().y),
                Modifiers::none(),
            );
            cx.run_until_parked();
            assert_eq!(*links.borrow(), ["https://docs.example/a"]);
            cx.simulate_click(
                point(block.right() - px(8.), block.center().y),
                Modifiers::none(),
            );
            cx.run_until_parked();
            assert_eq!(links.borrow().len(), 1);
        }

        #[gpui::test]
        fn minibot_code_copies_its_text_from_the_language_pill(cx: &mut TestAppContext) {
            let (_, copies, cx) = open("```rust\nfn main() {}\n```\n", minibot(), cx);
            let pill = bounds(cx, "markdown-copy");
            assert_eq!(pill.size.height, px(32.));
            cx.simulate_click(pill.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(*copies.borrow(), ["fn main() {}"]);
        }

        #[gpui::test]
        fn minibot_code_says_copied_then_returns_to_its_language(cx: &mut TestAppContext) {
            let (_, _, _, cx) = mount_copying("```rust\nfn main() {}\n```\n", minibot(), true, cx);
            let pill = bounds(cx, "markdown-copy");
            cx.simulate_click(pill.center(), Modifiers::none());
            cx.run_until_parked();
            assert!(cx.debug_bounds("markdown-copy-copied").is_some());
            cx.executor().advance_clock(COPIED_FOR);
            cx.run_until_parked();
            assert!(cx.debug_bounds("markdown-copy-copied").is_none());
            assert!(cx.debug_bounds("markdown-copy").is_some());
        }

        #[gpui::test]
        fn minibot_code_says_copy_failed_when_the_clipboard_did_not_take_it(
            cx: &mut TestAppContext,
        ) {
            let (_, copies, _, cx) =
                mount_copying("```rust\nfn main() {}\n```\n", minibot(), false, cx);
            let pill = bounds(cx, "markdown-copy");
            cx.simulate_click(pill.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(copies.borrow().len(), 1);
            assert!(cx.debug_bounds("markdown-copy-failed").is_some());
            assert!(cx.debug_bounds("markdown-copy-copied").is_none());
        }

        fn offset(
            cx: &mut VisualTestContext,
            selector: &'static str,
        ) -> (gpui::Pixels, gpui::Pixels) {
            let shell = bounds(cx, "markdown-block-0");
            let part = bounds(cx, selector);
            (part.left() - shell.left(), part.top() - shell.top())
        }

        #[gpui::test]
        fn minicode_code_draws_the_desktop_header_icon_copy_and_gutter(cx: &mut TestAppContext) {
            let source = "```rust\nfn main() {\n    let s = \"hi\";\n}\n```\n";
            let (_, _, cx) = open(source, minicode(), cx);
            assert!(cx.debug_bounds("markdown-copy").is_none());
            let shell = bounds(cx, "markdown-block-0");
            assert_eq!(offset(cx, "markdown-code-header"), (px(1.), px(1.)));
            assert_eq!(bounds(cx, "markdown-code-header").size.height, px(36.));
            assert_eq!(offset(cx, "markdown-code-label"), (px(35.), px(11.)));
            assert_eq!(offset(cx, "markdown-code-icon"), (px(10.), px(10.)));
            assert_eq!(bounds(cx, "markdown-code-icon").size.height, px(16.));
            let copy = bounds(cx, "markdown-code-copy");
            assert_eq!(shell.right() - copy.right(), px(8.));
            assert_eq!(copy.top() - shell.top(), px(6.));
            assert_eq!(copy.size, gpui::size(px(24.), px(24.)));
            let body = bounds(cx, "markdown-code-body");
            assert_eq!(body.top() - shell.top(), px(37.));
            let gutter = bounds(cx, "markdown-code-gutter");
            assert_eq!(gutter.size.width, px(24.));
            assert_eq!(gutter.left(), body.left());
            assert_eq!(shell.bottom() - body.bottom(), px(1.));
            assert!(body.size.height >= px(20. + 3. * 24.));
        }

        #[gpui::test]
        fn an_untagged_fence_has_no_header_icon_or_label_but_still_copies(cx: &mut TestAppContext) {
            let (_, _, cx) = open("```\nuntagged\n```\n", minicode(), cx);
            for missing in [
                "markdown-code-header",
                "markdown-code-icon",
                "markdown-code-label",
                "markdown-code-fallback",
            ] {
                assert!(cx.debug_bounds(missing).is_none(), "{missing}");
            }
            assert_eq!(offset(cx, "markdown-code-body").1, px(1.));
            assert!(cx.debug_bounds("markdown-code-copy").is_some());
        }

        #[gpui::test]
        fn a_text_fence_shows_its_own_name_in_place_of_the_header_label(cx: &mut TestAppContext) {
            let (_, _, cx) = open("```text\nplain words\n```\n", minicode(), cx);
            assert!(cx.debug_bounds("markdown-code-label").is_none());
            assert!(cx.debug_bounds("markdown-code-header").is_some());
            assert_eq!(offset(cx, "markdown-code-fallback"), (px(34.), px(10.)));
            assert!(cx.debug_bounds("markdown-code-icon").is_some());
        }

        #[gpui::test]
        fn no_line_numbers_drops_the_gutter(cx: &mut TestAppContext) {
            let (_, _, cx) = open("```ts noLineNumbers\nconst a = 1;\n```\n", minicode(), cx);
            assert!(cx.debug_bounds("markdown-code-gutter").is_none());
            assert!(cx.debug_bounds("markdown-code-label").is_some());
        }

        #[gpui::test]
        fn a_cited_path_replaces_the_label_and_opens_at_its_first_line(cx: &mut TestAppContext) {
            let (_, _, paths, cx) =
                mount("```12:13:src/lib.rs\nfn two() {}\n```\n", minicode(), cx);
            assert!(cx.debug_bounds("markdown-code-label").is_none());
            assert_eq!(offset(cx, "markdown-code-path"), (px(34.), px(10.)));
            let path = bounds(cx, "markdown-code-path");
            cx.simulate_click(path.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(
                *paths.borrow(),
                [CodePath {
                    path: "src/lib.rs".into(),
                    line: Some(12)
                }]
            );
        }

        #[gpui::test]
        fn copying_minicode_code_shows_copied_until_it_restores(cx: &mut TestAppContext) {
            let (_, copies, cx) = open("```rust\nfn main() {}\n```\n", minicode(), cx);
            let copy = bounds(cx, "markdown-code-copy");
            cx.simulate_click(copy.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(*copies.borrow(), ["fn main() {}"]);
            assert!(cx.debug_bounds("markdown-code-copied").is_some());
            cx.executor()
                .advance_clock(COPIED_FOR - std::time::Duration::from_millis(1));
            cx.run_until_parked();
            assert!(cx.debug_bounds("markdown-code-copied").is_some());
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(1));
            cx.run_until_parked();
            assert!(cx.debug_bounds("markdown-code-copied").is_none());
            assert!(cx.debug_bounds("markdown-code-copy").is_some());
        }

        #[gpui::test]
        fn under_reduced_motion_copying_swaps_the_glyph_without_asking_for_frames(
            cx: &mut TestAppContext,
        ) {
            let (_, copies, cx) = open("```rust\nfn main() {}\n```\n", minicode(), cx);
            let copy = bounds(cx, "markdown-code-copy");
            cx.simulate_click(copy.center(), Modifiers::none());
            cx.run_until_parked();
            assert!(
                cx.update(|window, cx| window.simulate_next_frame(cx)) > 0,
                "the glyph morphs frame by frame"
            );
            cx.executor().advance_clock(COPIED_FOR);
            cx.run_until_parked();
            while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(100));
                cx.run_until_parked();
            }
            cx.update(|_, cx| cx.set_reduce_motion(true));
            cx.simulate_click(copy.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(copies.borrow().len(), 2);
            assert!(cx.debug_bounds("markdown-code-copied").is_some());
            assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
        }

        #[gpui::test]
        fn minibot_draws_an_alert_with_no_minicode_theme(cx: &mut TestAppContext) {
            let source = "> [!WARNING]\n> Mind the gap";
            let (_, _, cx) = open(source, minibot(), cx);
            let alert = bounds(cx, "markdown-alert");
            let block = bounds(cx, "markdown-block-0");
            assert_eq!(alert, block);
            assert!(alert.size.height > px(15. * 1.5 * 2.), "{alert:?}");
        }

        #[gpui::test]
        fn minicode_draws_an_alert_marker_as_a_plain_quote(cx: &mut TestAppContext) {
            let (_, _, cx) = open("> [!WARNING]\n> Mind the gap", minicode(), cx);
            assert!(cx.debug_bounds("markdown-alert").is_none());
            assert!(cx.debug_bounds("markdown-block-0").is_some());
        }

        fn chips(cx: &mut VisualTestContext, look: &MarkdownLook) -> Vec<(gpui::Bounds<f32>, f32)> {
            let fill = look.inline_code.fill;
            cx.update(|window, _| {
                let scale = window.scale_factor();
                window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| quad.background.as_solid() == Some(fill))
                    .map(|quad| {
                        let b = quad.bounds;
                        (
                            gpui::Bounds::new(
                                point(b.origin.x.0 / scale, b.origin.y.0 / scale),
                                gpui::size(b.size.width.0 / scale, b.size.height.0 / scale),
                            ),
                            quad.corner_radii.top_left.0 / scale,
                        )
                    })
                    .collect()
            })
        }

        fn mono(look: &MarkdownLook, weight: gpui::FontWeight) -> gpui::Font {
            let mut font = gpui::font(look.mono_family.clone());
            font.weight = weight;
            font
        }

        fn mono_width(
            cx: &mut VisualTestContext,
            look: &MarkdownLook,
            text: &str,
            size: gpui::Pixels,
            weight: gpui::FontWeight,
        ) -> f32 {
            let font = mono(look, weight);
            cx.update(|window, _| {
                let run = gpui::TextRun {
                    len: text.len(),
                    font,
                    color: gpui::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                f32::from(
                    window
                        .text_system()
                        .layout_line(text, size * look.inline_code.em, &[run], None)
                        .width,
                )
            })
        }

        fn within_a_device_pixel(cx: &mut VisualTestContext, actual: f32, expected: f32) {
            let device_pixel = cx.update(|window, _| 1. / window.scale_factor());
            assert!(
                (actual - expected).abs() <= device_pixel,
                "{actual} is not within a device pixel of {expected}"
            );
        }

        #[gpui::test]
        fn minicode_inline_code_is_a_padded_rounded_box_the_height_of_its_line(
            cx: &mut TestAppContext,
        ) {
            let look = minicode();
            let (_, _, cx) = open("Run `pnpm` now.", look.clone(), cx);
            let chips = chips(cx, &look);
            let [(chip, radius)] = chips.as_slice() else {
                panic!("one inline code box, got {chips:?}");
            };
            let glyphs = mono_width(
                cx,
                &look,
                "pnpm",
                look.text_size.px(),
                gpui::FontWeight::NORMAL,
            );
            within_a_device_pixel(
                cx,
                chip.size.width,
                glyphs + 2. * f32::from(look.inline_code.pad_x),
            );
            assert_eq!(chip.size.height, 24.);
            assert_eq!(*radius, f32::from(look.inline_code.radius));
        }

        #[gpui::test]
        fn minibot_inline_code_pads_its_glyphs_not_its_line(cx: &mut TestAppContext) {
            let look = minibot();
            let (_, _, cx) = open("Run `pnpm` now.", look.clone(), cx);
            let chips = chips(cx, &look);
            let [(chip, radius)] = chips.as_slice() else {
                panic!("one inline code box, got {chips:?}");
            };
            let glyphs = mono_width(
                cx,
                &look,
                "pnpm",
                look.text_size.px(),
                gpui::FontWeight::NORMAL,
            );
            within_a_device_pixel(
                cx,
                chip.size.width,
                glyphs + 2. * f32::from(look.inline_code.pad_x),
            );
            let code = cx.update(|window, _| {
                GlyphMetrics::of(
                    &mono(&look, gpui::FontWeight::NORMAL),
                    look.text_size.px() * look.inline_code.em,
                    window,
                )
            });
            let InlineCodeHeight::Glyphs { pad_y } = look.inline_code.height else {
                panic!("MiniBot pads its glyphs");
            };
            within_a_device_pixel(
                cx,
                chip.size.height,
                f32::from(code.ascent + code.descent + pad_y * 2.),
            );
            assert_eq!(*radius, f32::from(look.inline_code.radius));
        }

        #[gpui::test]
        fn inline_code_in_a_heading_is_sized_from_the_heading(cx: &mut TestAppContext) {
            let look = minicode();
            let (_, _, cx) = open("## Run `pnpm` now", look.clone(), cx);
            let chips = chips(cx, &look);
            let [(chip, _)] = chips.as_slice() else {
                panic!("one inline code box, got {chips:?}");
            };
            let glyphs = mono_width(
                cx,
                &look,
                "pnpm",
                look.headings[1].size.px(),
                look.heading_weight,
            );
            within_a_device_pixel(
                cx,
                chip.size.width,
                glyphs + 2. * f32::from(look.inline_code.pad_x),
            );
        }

        #[gpui::test]
        fn inline_code_broken_across_lines_draws_a_box_on_each(cx: &mut TestAppContext) {
            let look = minicode();
            let long = "word ".repeat(24);
            let source = format!("Before `{}` after.", long.trim());
            let (_, _, cx) = open(&source, look.clone(), cx);
            let chips = chips(cx, &look);
            assert!(chips.len() >= 2, "{chips:?}");
            assert!(
                chips
                    .windows(2)
                    .all(|pair| pair[1].0.origin.y > pair[0].0.origin.y),
                "{chips:?}"
            );
            let block = bounds(cx, "markdown-block-0");
            let first = chips[0].0;
            assert_eq!(
                first.origin.x,
                f32::from(block.left()),
                "a code span longer than its row starts a row of its own"
            );
            assert!(first.origin.y > f32::from(block.top()), "{chips:?}");
        }

        #[gpui::test]
        fn minicode_moves_inline_code_that_would_straddle_a_row_to_the_next_whole(
            cx: &mut TestAppContext,
        ) {
            let split = MarkdownLook {
                inline_code: InlineCodeLook {
                    atomic: false,
                    ..minicode().inline_code
                },
                ..minicode()
            };
            let source = (1..60)
                .map(|words| format!("{}`npm run build` done.", "word ".repeat(words)))
                .find(|source| {
                    let (_, _, cx) = open(source, split.clone(), cx);
                    chips(cx, &split).len() == 2
                })
                .expect("some paragraph splits the code across two rows");
            let look = minicode();
            let (_, _, cx) = open(&source, look.clone(), cx);
            let chips = chips(cx, &look);
            let [(chip, _)] = chips.as_slice() else {
                panic!("one box for code moved whole, got {chips:?}");
            };
            let block = bounds(cx, "markdown-block-0");
            assert_eq!(chip.origin.x, f32::from(block.left()), "{chip:?}");
            assert!(chip.origin.y > f32::from(block.top()), "{chip:?}");
        }

        #[gpui::test]
        fn minibot_breaks_inline_code_across_rows_as_plain_inline_text(cx: &mut TestAppContext) {
            let look = minibot();
            let found = (1..60).any(|words| {
                let source = format!("{}`npm run build` done.", "word ".repeat(words));
                let (_, _, cx) = open(&source, look.clone(), cx);
                chips(cx, &look).len() == 2
            });
            assert!(found, "MiniBot's inline code never split across rows");
        }
    }
}

#[test]
fn find_marks_split_runs_at_each_match_and_color_only_the_matched_text() {
    use gpui::{TextRun, font};
    use minicode_ui::markdown::{find_ranges, mark_runs};
    let text = "Find the Word, then the word again";
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let (matched, current) = (theme.needs, theme.link);
    let ranges = find_ranges(text, " word ");
    assert_eq!(ranges, [9..13, 24..28]);
    let plain = TextRun {
        len: text.len(),
        font: font("Menlo"),
        color: theme.text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = mark_runs(
        vec![
            TextRun {
                len: 11,
                ..plain.clone()
            },
            TextRun {
                len: text.len() - 11,
                ..plain
            },
        ],
        &[(ranges[0].clone(), current), (ranges[1].clone(), matched)],
    );
    let pieces: Vec<(usize, Option<gpui::Hsla>)> = runs
        .iter()
        .map(|run| (run.len, run.background_color))
        .collect();
    assert_eq!(
        pieces,
        [
            (9, None),
            (2, Some(current)),
            (2, Some(current)),
            (11, None),
            (4, Some(matched)),
            (6, None),
        ]
    );
    assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
}

#[test]
fn only_the_first_match_of_the_current_item_takes_the_current_tint_across_its_texts() {
    use std::cell::Cell;

    use minicode_ui::markdown::FindMarks;
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let (matched, current) = (theme.needs, theme.link);
    let marks = FindMarks {
        query: "run".into(),
        matched,
        current: Some((current, Rc::new(Cell::new(true)))),
    };
    let title: Vec<_> = marks
        .colored("Run tests")
        .into_iter()
        .map(|(_, color)| color)
        .collect();
    let detail: Vec<_> = marks
        .colored("run it, then run again")
        .into_iter()
        .map(|(_, color)| color)
        .collect();
    assert_eq!(title, [current]);
    assert_eq!(detail, [matched, matched]);
}

struct Bare {
    document: Document,
}

impl Render for Bare {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(480.)).child(Markdown::new(
            "bare",
            self.document.blocks().to_vec(),
            Rc::new(minicode()),
        ))
    }
}

#[gpui::test]
fn a_view_without_handlers_still_opens_web_links_and_copies_code(cx: &mut TestAppContext) {
    let document =
        Document::new("[the docs](https://docs.example/a) here\n\n```\nfn main() {}\n```\n");
    let (_, cx) = cx.add_window_view(move |_, _| Bare { document });
    cx.run_until_parked();
    let block = bounds(cx, "markdown-block-0");
    cx.simulate_click(
        point(block.left() + px(8.), block.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://docs.example/a"));
    let copy = bounds(cx, "markdown-code-copy");
    cx.simulate_click(copy.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("fn main() {}")
    );
}

struct MeasuredMarkdown {
    document: Document,
    look: Rc<MarkdownLook>,
    count: minicode_ui::measure_probe::MeasureCount,
}

impl Render for MeasuredMarkdown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let count = self.count.clone();
        div().w(px(760.)).child(
            div().w_full().child(
                Markdown::new(
                    "measured-list",
                    self.document.blocks().to_vec(),
                    self.look.clone(),
                )
                .on_image(move |_, _| {
                    minicode_ui::markdown::ImageContent::Element(count.probe().into_any_element())
                }),
            ),
        )
    }
}

#[gpui::test]
fn nested_markdown_lists_do_not_multiply_layout_measurements(cx: &mut TestAppContext) {
    let items = (0..12)
        .map(|i| format!("- Item {i} ![p](p)\n  - Nested {i} ![c](c)"))
        .collect::<Vec<_>>()
        .join("\n");
    let count = minicode_ui::measure_probe::MeasureCount::default();
    let probe = count.clone();
    let (_, cx) = cx.add_window_view(move |_, _| MeasuredMarkdown {
        document: Document::new(&items),
        look: Rc::new(minicode()),
        count: probe,
    });
    cx.run_until_parked();
    count.take();
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let measures = count.take();
    assert!(
        measures > 0 && measures <= 24 * 4,
        "24 nested list probes should not multiply Taffy measures, got {measures}"
    );
}

struct ClippedSelectionHost {
    document: Document,
    scroll: gpui::ScrollHandle,
    selection: minicode_ui::text_selection::Selection,
}

impl Render for ClippedSelectionHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        use gpui::{InteractiveElement, StatefulInteractiveElement};
        div()
            .id("clipped-selection-scroll")
            .w(px(480.))
            .h(px(140.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                Markdown::new(
                    "clipped-selection",
                    self.document.blocks().to_vec(),
                    Rc::new(minicode()),
                )
                .selectable(self.selection.clone(), "clipped-selection"),
            )
    }
}

#[gpui::test]
fn selection_across_scrolled_blocks_includes_offscreen_paragraphs(cx: &mut TestAppContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::field::FieldColors::minicode(&theme));
        minicode_ui::text_selection::bind_keys(cx);
    });
    let body = (0..16)
        .map(|i| format!("Paragraph {i:02} carries distinct selectable prose words."))
        .collect::<Vec<_>>()
        .join("\n\n");
    let (host, cx) = cx.add_window_view(move |_, cx| ClippedSelectionHost {
        document: Document::new(&body),
        scroll: gpui::ScrollHandle::new(),
        selection: minicode_ui::text_selection::Selection::new(cx),
    });
    cx.run_until_parked();

    let first = bounds(cx, "markdown-block-0");
    cx.simulate_click(
        point(first.left() + px(4.), first.center().y),
        Modifiers::none(),
    );
    cx.run_until_parked();

    host.update(cx, |host, cx| {
        host.scroll.set_offset(gpui::point(px(0.), px(-400.)));
        cx.notify();
    });
    cx.run_until_parked();

    let later = bounds(cx, "markdown-block-10");
    cx.simulate_click(
        point(later.right() - px(4.), later.center().y),
        Modifiers {
            shift: true,
            ..Modifiers::none()
        },
    );
    cx.run_until_parked();

    let selected = host
        .read_with(cx, |host, _| host.selection.text())
        .expect("multi-paragraph selection text");
    assert!(
        selected.contains("Paragraph 00")
            && selected.contains("Paragraph 05")
            && selected.contains("Paragraph 10"),
        "selection must retain off-screen paragraphs: {selected:?}"
    );
}
