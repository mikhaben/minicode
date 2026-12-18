use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Pixels, Render,
    ScrollDelta, ScrollWheelEvent, Styled, TestAppContext, VisualTestContext, Window, div, point,
    px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::menu::picker::{CARD_INSET, MENU_INSET, picker_card, picker_popover};
use minicode_ui::menu::{self, ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Anchor, AnchorSlot};

const ROW_PADDING_X: Pixels = px(8.);
const MARK_COLUMN: Pixels = px(26.);

#[derive(Clone, Copy)]
enum Shape {
    Plain,
    Sectioned,
    Mixed,
    Filter,
    Card,
}

struct Host {
    shape: Shape,
    slot: AnchorSlot,
}

fn plain(label: &'static str) -> MenuEntry {
    MenuItem::new(label, |_, _| {}).into()
}

fn marked(label: &'static str) -> MenuEntry {
    MenuItem::new(label, |_, _| {})
        .icon(minicode_ui::HugeIcon::Lock)
        .into()
}

fn entries(shape: Shape) -> Vec<MenuEntry> {
    match shape {
        Shape::Plain => vec![
            plain("Pin"),
            plain("Rename"),
            plain("Copy session ID"),
            MenuEntry::Separator,
            plain("Archive"),
        ],
        Shape::Sectioned => vec![
            MenuEntry::Heading("Status".into()),
            plain("Working"),
            plain("Done"),
            MenuEntry::Heading("Provider".into()),
            marked("Claude Code"),
            marked("Codex"),
        ],
        Shape::Mixed => vec![marked("Pin"), plain("Rename")],
        Shape::Filter => {
            let mut rows = vec![plain("Archived"), MenuEntry::Heading("Status".into())];
            rows.extend(["Working", "Needs approval", "Done"].map(plain));
            rows.push(MenuEntry::Heading("Time".into()));
            rows.extend(["All time", "Today", "Last 7 days", "Last 30 days"].map(plain));
            rows.push(MenuEntry::Heading("Provider".into()));
            rows.extend(["Claude Code", "Codex", "Pi", "OpenCode"].map(marked));
            rows.push(MenuEntry::Separator);
            rows.push(plain("Clear filters"));
            rows
        }
        Shape::Card => Vec::new(),
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let anchor = div()
            .absolute()
            .left(px(40.))
            .top(px(10.))
            .w(px(80.))
            .h(px(20.))
            .child(self.slot.probe());
        let surface = match self.shape {
            Shape::Card => picker_popover("card", Anchor::Slot(self.slot.clone()))
                .child(
                    picker_card()
                        .debug_selector(|| "card".into())
                        .child(div().debug_selector(|| "card-body".into()).h(px(40.))),
                )
                .into_any_element(),
            shape => ActionMenu::new(
                "inset",
                Anchor::Slot(self.slot.clone()),
                "Inset",
                |_, _, _| {},
            )
            .entries(entries(shape))
            .into_any_element(),
        };
        div().size_full().child(anchor).child(surface)
    }
}

fn open(shape: Shape, height: f32, cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
        menu::bind_keys(cx);
    });
    let (_, cx) = cx.add_window_view(move |_, _| Host {
        shape,
        slot: AnchorSlot::default(),
    });
    cx.simulate_resize(size(px(400.), px(height)));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    cx.run_until_parked();
    cx
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn wheel(cx: &mut VisualTestContext, delta: f32) {
    for _ in 0..4 {
        let position = bounds(cx, "inset-items").center();
        cx.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            ..Default::default()
        });
        cx.run_until_parked();
    }
}

fn assert_inset(outer: Bounds<Pixels>, first: Bounds<Pixels>, last: Bounds<Pixels>, inset: Pixels) {
    let sides = [
        ("top", first.top() - outer.top()),
        ("left", first.left() - outer.left()),
        ("right", outer.right() - first.right()),
        ("bottom", outer.bottom() - last.bottom()),
    ];
    for (side, measured) in sides {
        assert!(
            (measured - inset).abs() < px(0.5),
            "{side} inset is {measured:?}, not {inset:?}: {outer:?} around {first:?}..{last:?}"
        );
    }
}

mod menu_insets {
    use super::*;

    #[gpui::test]
    fn a_list_menu_insets_its_rows_equally_and_icon_less_labels_start_at_the_row_padding(
        cx: &mut TestAppContext,
    ) {
        let cx = open(Shape::Plain, 400., cx);
        let panel = bounds(cx, "inset-items");
        let first = bounds(cx, "inset-item-0");
        let last = bounds(cx, "inset-item-4");
        assert_inset(panel, first, last, MENU_INSET);
        let label = bounds(cx, "inset-item-0-label");
        assert_eq!(
            label.left() - panel.left(),
            MENU_INSET + ROW_PADDING_X,
            "no empty icon column in a menu without icons"
        );
    }

    #[gpui::test]
    fn a_heading_lines_up_with_its_rows_and_only_a_marked_section_reserves_the_icon_column(
        cx: &mut TestAppContext,
    ) {
        let cx = open(Shape::Sectioned, 400., cx);
        let status = bounds(cx, "inset-heading-0");
        let working = bounds(cx, "inset-item-1");
        let working_label = bounds(cx, "inset-item-1-label");
        assert_eq!(status.left(), working.left());
        assert_eq!(working_label.left(), working.left() + ROW_PADDING_X);
        let provider = bounds(cx, "inset-heading-3");
        let codex = bounds(cx, "inset-item-5-label");
        assert_eq!(provider.left(), working.left());
        assert_eq!(
            codex.left(),
            working.left() + ROW_PADDING_X + MARK_COLUMN,
            "a marked section's labels follow the icon column"
        );
        assert!(
            cx.debug_bounds("inset-item-1-tick").is_none(),
            "a section without choices reserves no check column"
        );
    }

    #[gpui::test]
    fn a_sectioned_menu_taller_than_the_window_scrolls_as_one_panel_without_clipping(
        cx: &mut TestAppContext,
    ) {
        let cx = open(Shape::Filter, 300., cx);
        let first_inset = |cx: &mut VisualTestContext| {
            bounds(cx, "inset-item-0").top() - bounds(cx, "inset-items").top()
        };
        assert_eq!(first_inset(cx), MENU_INSET, "on open");
        let needs = cx
            .debug_bounds("inset-item-3")
            .expect("a section's second row is laid out");
        assert_eq!(
            needs.size.height,
            px(30.),
            "a section's rows keep their height"
        );
        cx.simulate_mouse_move(needs.center(), None, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(first_inset(cx), MENU_INSET, "after hovering a row");
        wheel(cx, -400.);
        let panel = bounds(cx, "inset-items");
        let clear = bounds(cx, "inset-item-16");
        assert!(
            (panel.bottom() - clear.bottom() - MENU_INSET).abs() < px(0.5),
            "the panel scrolls as one to its last row: {clear:?} in {panel:?}"
        );
        wheel(cx, 400.);
        assert_eq!(first_inset(cx), MENU_INSET, "scrolled back to the top");
    }

    #[gpui::test]
    fn arrow_keys_keep_the_selected_row_of_a_long_sectioned_menu_in_view(cx: &mut TestAppContext) {
        let cx = open(Shape::Filter, 300., cx);
        let panel = bounds(cx, "inset-items");
        let last = bounds(cx, "inset-item-16");
        assert!(
            last.bottom() > panel.bottom(),
            "the last row starts below the fold: {last:?} {panel:?}"
        );
        for _ in 0..13 {
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        let panel = bounds(cx, "inset-items");
        let selected = bounds(cx, "inset-item-16");
        assert!(
            selected.top() >= panel.top() && selected.bottom() <= panel.bottom(),
            "Down to Clear filters scrolls it into view: {selected:?} in {panel:?}"
        );
        for _ in 0..12 {
            cx.simulate_keystrokes("up");
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        let panel = bounds(cx, "inset-items");
        let first = bounds(cx, "inset-item-0");
        assert!(
            first.top() >= panel.top(),
            "Up to the first row scrolls back to it: {first:?} in {panel:?}"
        );
    }

    #[gpui::test]
    #[should_panic(expected = "gives every row an icon or none")]
    fn a_section_that_mixes_icon_and_icon_less_rows_fails(cx: &mut TestAppContext) {
        open(Shape::Mixed, 400., cx);
    }

    #[gpui::test]
    fn a_card_insets_its_content_by_the_card_inset_on_every_side(cx: &mut TestAppContext) {
        let cx = open(Shape::Card, 400., cx);
        let card = bounds(cx, "card");
        let body = bounds(cx, "card-body");
        assert_inset(card, body, body, CARD_INSET);
    }
}
