use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use minicode_theme::{MiniMode, minibot_tokens};
use minicode_ui::split::{
    Edge, MIN_SIZE, PaneTree, SashLook, SplitDir, edge_from_point, split_view,
};

fn total(tree: &PaneTree) -> f32 {
    match tree {
        PaneTree::Split { sizes, .. } => sizes.iter().sum(),
        PaneTree::Leaf(_) => 1.,
    }
}

struct Panes {
    tree: PaneTree,
    resizes: Rc<RefCell<usize>>,
}

impl Render for Panes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let resizes = self.resizes.clone();
        let look = SashLook::minibot(&minibot_tokens(MiniMode::Night));
        div().w(px(800.)).h(px(400.)).child(
            split_view("panes", &self.tree, look, |id| {
                div()
                    .size_full()
                    .child(format!("pane {id}"))
                    .into_any_element()
            })
            .on_resize(move |path, index, boundary, _, cx| {
                *resizes.borrow_mut() += 1;
                let path = path.to_vec();
                entity.update(cx, |host, cx| {
                    host.tree.resize(&path, index, boundary, MIN_SIZE);
                    cx.notify();
                });
            }),
        )
    }
}

mod ui {
    mod split {
        use super::super::*;

        #[gpui::test]
        fn the_keyboard_resizes_a_sash_and_double_click_equalizes_its_neighbours(
            cx: &mut TestAppContext,
        ) {
            let (view, cx) = cx.add_window_view(|_, _| Panes {
                tree: PaneTree::Leaf(1).split(1, Edge::Right, 2),
                resizes: Rc::new(RefCell::new(0)),
            });
            cx.update(|window, cx| {
                window.activate_window();
                window.focus_next(cx);
            });
            cx.simulate_keystrokes("right");
            cx.run_until_parked();
            let boundary = |cx: &mut VisualTestContext| {
                view.read_with(cx, |host, _| host.tree.sashes()[0].boundary)
            };
            assert!((boundary(cx) - 0.55).abs() < 0.001);
            cx.simulate_keystrokes("left");
            cx.run_until_parked();
            assert!((boundary(cx) - 0.5).abs() < 0.001);
            cx.simulate_keystrokes("right");
            cx.run_until_parked();
            let sash = cx.debug_bounds("panes-sash-0").expect("sash").center();
            cx.update(|window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: MouseButton::Left,
                        position: sash,
                        click_count: 2,
                        ..Default::default()
                    }),
                    cx,
                );
            });
            cx.run_until_parked();
            assert!((boundary(cx) - 0.5).abs() < 0.001);
        }

        #[gpui::test]
        fn both_sash_orientations_name_the_resize_direction(cx: &mut TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Panes {
                tree: PaneTree::Leaf(1)
                    .split(1, Edge::Right, 2)
                    .split(2, Edge::Bottom, 3),
                resizes: Rc::new(RefCell::new(0)),
            });
            cx.simulate_a11y_activation();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let controls = cx.update(|window, _| {
                minicode_ui::a11y::Tree::read(window)
                    .expect("split tree")
                    .controls()
            });
            for name in ["Resize panes horizontally", "Resize panes vertically"] {
                assert!(
                    controls.contains(&minicode_ui::a11y::Control::new("Splitter", name)),
                    "{controls:?}"
                );
            }
        }

        #[test]
        fn splitting_a_leaf_then_removing_the_new_leaf_restores_the_tree() {
            let original = PaneTree::Split {
                dir: SplitDir::Down,
                children: vec![PaneTree::Leaf(1), PaneTree::Leaf(2)],
                sizes: vec![0.5, 0.5],
            };
            let split = original.split(2, Edge::Right, 3);
            assert_eq!(split.leaf_ids(), vec![1, 2, 3]);
            assert_eq!(split.remove(3), Some(original));
            assert_eq!(
                PaneTree::Leaf(1).split(1, Edge::Left, 2).leaf_ids(),
                vec![2, 1]
            );
        }

        #[test]
        fn a_resize_below_the_minimum_clamps_both_neighbours_and_keeps_the_sum() {
            let mut tree = PaneTree::Leaf(1)
                .split(1, Edge::Right, 2)
                .split(2, Edge::Right, 3);
            tree.resize(&[], 0, 0.01, MIN_SIZE);
            let PaneTree::Split { sizes, .. } = &tree else {
                panic!("a split");
            };
            assert!((sizes[0] - MIN_SIZE).abs() < 1e-4, "{sizes:?}");
            assert!((total(&tree) - 1.).abs() < 1e-4, "{sizes:?}");
            tree.resize(&[], 1, 2., MIN_SIZE);
            assert!((total(&tree) - 1.).abs() < 1e-4);
        }

        #[test]
        fn a_point_at_a_tenth_of_the_width_is_the_left_edge() {
            let bounds = Bounds::new(point(px(100.), px(50.)), size(px(200.), px(100.)));
            assert_eq!(
                edge_from_point(bounds, point(px(120.), px(100.))),
                Some(Edge::Left)
            );
            assert_eq!(
                edge_from_point(bounds, point(px(290.), px(100.))),
                Some(Edge::Right)
            );
            assert_eq!(
                edge_from_point(bounds, point(px(200.), px(55.))),
                Some(Edge::Top)
            );
            assert_eq!(edge_from_point(bounds, point(px(10.), px(10.))), None);
        }

        #[gpui::test]
        fn dragging_a_sash_resizes_its_neighbours_and_stops_on_release(cx: &mut TestAppContext) {
            let resizes = Rc::new(RefCell::new(0));
            let count = resizes.clone();
            let (view, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |_, _| Panes {
                tree: PaneTree::Leaf(1).split(1, Edge::Right, 2),
                resizes: count,
            });
            cx.run_until_parked();
            let sash = cx.debug_bounds("panes-sash-0").expect("sash").center();
            assert!((sash.x - px(400.)).abs() < px(1.), "{sash:?}");
            cx.simulate_mouse_down(sash, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(
                point(px(600.), sash.y),
                MouseButton::Left,
                Modifiers::none(),
            );
            cx.simulate_mouse_up(
                point(px(600.), sash.y),
                MouseButton::Left,
                Modifiers::none(),
            );
            cx.run_until_parked();
            let moved = *resizes.borrow();
            cx.simulate_mouse_move(point(px(200.), sash.y), None, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(*resizes.borrow(), moved, "a released sash stops resizing");
            let sizes = view.read_with(cx, |host, _| match &host.tree {
                PaneTree::Split { sizes, .. } => sizes.clone(),
                PaneTree::Leaf(_) => Vec::new(),
            });
            assert!((sizes[0] - 0.75).abs() < 1e-3, "{sizes:?}");
        }
    }
}
