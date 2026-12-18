use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    TestAppContext, VisualTestContext, Window, div,
};
use minicode_theme::{MiniMode, minibot_tokens};
use minicode_ui::a11y::{Control, Tree};
use minicode_ui::controls::{SettingsLook, SettingsNav, SettingsNavGroup, SettingsNavItem};

const PAGES: [&str; 3] = ["Mini", "Memory", "Appearance"];

struct Nav {
    root: FocusHandle,
    look: SettingsLook,
    picked: Rc<RefCell<Vec<SharedString>>>,
}

impl Render for Nav {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picked = self.picked.clone();
        let items = PAGES
            .iter()
            .map(|label| SettingsNavItem {
                id: label.to_lowercase().into(),
                label: (*label).into(),
                icon: None,
                lead: None,
                trailing: None,
            })
            .collect();
        div()
            .track_focus(&self.root)
            .on_key_down(minicode_ui::focus::traverse)
            .child(
                SettingsNav::new(
                    "nav",
                    vec![SettingsNavGroup {
                        heading: None,
                        items,
                    }],
                    "memory",
                    self.look,
                )
                .on_select(move |id, _, _| picked.borrow_mut().push(id.clone())),
            )
    }
}

fn open(
    cx: &mut TestAppContext,
) -> (
    Rc<RefCell<Vec<SharedString>>>,
    SettingsLook,
    &mut VisualTestContext,
) {
    open_with(cx, SettingsLook::minibot(&minibot_tokens(MiniMode::Night)))
}

fn open_with(
    cx: &mut TestAppContext,
    look: SettingsLook,
) -> (
    Rc<RefCell<Vec<SharedString>>>,
    SettingsLook,
    &mut VisualTestContext,
) {
    let picked = Rc::new(RefCell::new(Vec::new()));
    let log = picked.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let root = cx.focus_handle();
        window.focus(&root, cx);
        Nav {
            root,
            look,
            picked: log,
        }
    });
    cx.run_until_parked();
    cx.simulate_a11y_activation();
    (picked, look, cx)
}

fn tree(cx: &mut VisualTestContext) -> Tree {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .expect("a tree once a reader connects")
}

fn outlines(look: SettingsLook, cx: &mut VisualTestContext) -> usize {
    let ring = look.nav_focus;
    let mut bounds = Vec::new();
    for quad in cx.update(|window, _| window.painted_quads()) {
        if quad.border_color == ring.color && !bounds.contains(&quad.bounds) {
            bounds.push(quad.bounds);
        }
    }
    bounds.len()
}

#[gpui::test]
fn each_page_is_a_named_button_like_react_draws(cx: &mut TestAppContext) {
    let (_, _, cx) = open(cx);
    let controls = tree(cx).controls();
    for label in PAGES {
        assert!(
            controls.contains(&Control::new("Button", label)),
            "{label} is a button in {controls:?}"
        );
    }
    assert!(
        !controls.iter().any(|control| control.role == "Tab"),
        "no page is a tab: {controls:?}"
    );
}

#[gpui::test]
fn tab_walks_the_pages_with_the_looks_outline_and_enter_opens_one(cx: &mut TestAppContext) {
    let (picked, look, cx) = open(cx);
    assert_eq!(outlines(look, cx), 0, "nothing is focused yet");
    let mut visited = Vec::new();
    for _ in PAGES {
        cx.simulate_keystrokes("tab");
        visited.push(tree(cx).focused().map(|control| control.name));
        assert_eq!(outlines(look, cx), 1, "one outline, on the focused page");
    }
    assert_eq!(visited, PAGES.map(|label| Some(label.to_owned())).to_vec());
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("enter parses"),
    });
    cx.run_until_parked();
    assert_eq!(*picked.borrow(), [SharedString::from("appearance")]);
}

fn fill_over(
    cx: &mut VisualTestContext,
    fill: gpui::Hsla,
    row: gpui::Bounds<gpui::Pixels>,
) -> (gpui::Pixels, gpui::Pixels) {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background.as_solid() == Some(fill))
            .map(|quad| {
                (
                    gpui::px(quad.bounds.origin.y.0 / scale),
                    gpui::px((quad.bounds.origin.y.0 + quad.bounds.size.height.0) / scale),
                )
            })
            .find(|(top, bottom)| *top < row.bottom() && *bottom > row.top())
            .unwrap_or_else(|| panic!("a fill over {row:?}"))
    })
}

fn current_and_hovered_fills(
    cx: &mut TestAppContext,
    look: SettingsLook,
) -> [((gpui::Pixels, gpui::Pixels), gpui::Bounds<gpui::Pixels>); 2] {
    let (_, look, cx) = open_with(cx, look);
    let current = cx.debug_bounds("nav-memory").expect("the current row");
    let below = cx.debug_bounds("nav-appearance").expect("the row below");
    cx.simulate_mouse_move(below.center(), None, gpui::Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    [
        (fill_over(cx, look.nav_active_fill, current), current),
        (fill_over(cx, look.nav_hover_fill, below), below),
    ]
}

#[gpui::test]
fn minicodes_current_and_hovered_rows_keep_their_fills_one_point_inside(cx: &mut TestAppContext) {
    let look = SettingsLook::minicode(&minicode_theme::derive_theme(
        &minicode_theme::DEFAULT_APPEARANCE,
    ));
    let inset = minicode_ui::row_fill::ROW_FILL_INSET;
    let [(current, row), (hovered, below)] = current_and_hovered_fills(cx, look);
    assert_eq!(current, (row.top() + inset, row.bottom() - inset));
    assert_eq!(hovered, (below.top() + inset, below.bottom() - inset));
    assert!(
        hovered.0 - current.1 >= gpui::px(2.),
        "the fills keep at least 2 pt apart: {current:?} then {hovered:?}"
    );
}

#[gpui::test]
fn minibots_rows_keep_their_fills_edge_to_edge(cx: &mut TestAppContext) {
    let look = SettingsLook::minibot(&minibot_tokens(MiniMode::Night));
    let [(current, row), (hovered, below)] = current_and_hovered_fills(cx, look);
    assert_eq!(current, (row.top(), row.bottom()));
    assert_eq!(hovered, (below.top(), below.bottom()));
}
