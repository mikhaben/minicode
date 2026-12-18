use gpui::{Bounds, Context, Pixels};
use minicode_ui::text_selection::{AUTOSCROLL_TICK, autoscroll_by};

use super::SessionView;

impl SessionView {
    pub(super) fn follow_selection_past_edge(
        &mut self,
        viewport: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let past_edge = self
            .selection
            .handle()
            .drag_pointer()
            .and_then(|pointer| autoscroll_by(viewport, pointer));
        if past_edge.is_none() || self.selection.autoscroll.is_some() {
            return;
        }
        self.selection.autoscroll = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_TICK).await;
                let scrolled = view.update(cx, |view, cx| view.scroll_selection_once(cx));
                if !matches!(scrolled, Ok(true)) {
                    break;
                }
            }
            let _closed = view.update(cx, |view, _| view.selection.autoscroll = None);
        }));
    }

    fn scroll_selection_once(&mut self, cx: &mut Context<Self>) -> bool {
        let state = self.transcript.feed().state().clone();
        let Some(by) = self
            .selection
            .handle()
            .drag_pointer()
            .and_then(|pointer| autoscroll_by(state.viewport_bounds(), pointer))
        else {
            return false;
        };
        self.selection.handle().drag_again();
        state.scroll_by(by);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{
        AppContext, Entity, IntoElement, Modifiers, MouseButton, ParentElement, Styled,
        TestAppContext, VisualTestContext, Window, div, point, px,
    };
    use minicode_connection::link::CommandError;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_client::Step;
    use minicode_connection::minicode_protocol::sessions::SessionTopic;
    use serde_json::json;

    use super::*;
    use crate::composer::Composer;
    use crate::drafts::DraftKey;
    use crate::listing::Clock;
    use crate::machine::Machine;

    struct Host {
        view: Entity<SessionView>,
    }

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().size_full().child(self.view.clone())
        }
    }

    fn long_reply(
        cx: &mut TestAppContext,
    ) -> (
        Entity<SessionView>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
    ) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            minicode_ui::text_selection::bind_keys(cx);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (host, cx) = cx.add_window_view(move |_, cx| {
            let machine = Machine {
                machines,
                id: MachineId("atlas".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            let key = DraftKey {
                environment_id: "atlas".into(),
                session_id: "s-1".into(),
            };
            let clock = Rc::new(Clock::system());
            let view =
                cx.new(|cx| SessionView::new(key, "row-1".into(), composer, machine, clock, cx));
            Host { view }
        });
        let view = host.read_with(cx, |host, _| host.view.clone());
        let reply: Vec<String> = (0..200).map(|line| format!("Paragraph {line}.")).collect();
        let snapshot: Result<Step<SessionTopic>, CommandError> = Ok(Step::Snapshot {
            data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                "createdAt": 0, "updatedAt": 0,
                "session": {
                    "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                    "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                    "blocks": [
                        { "id": "u", "role": "user", "text": "Go on then" },
                        { "id": "a", "role": "assistant", "text": reply.join("\n\n") }
                    ]
                }
            }}))
            .expect("a session snapshot"),
            cursor: "c1".into(),
        });
        view.update(cx, |view, cx| view.step(snapshot, cx));
        cx.run_until_parked();
        (view, cx, runtime)
    }

    fn scrolled(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> (usize, Pixels) {
        view.read_with(cx, |view, _| {
            let top = view.transcript().feed().state().logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        })
    }

    fn selected(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> usize {
        view.read_with(cx, |view, _| {
            view.selected_text().map_or(0, |text| text.len())
        })
    }

    #[gpui::test]
    fn a_selection_dragged_past_the_feeds_top_keeps_scrolling_while_the_pointer_rests(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _runtime) = long_reply(cx);
        let viewport = view.read_with(cx, |view, _| {
            view.transcript().feed().state().viewport_bounds()
        });
        let reply = cx.debug_bounds("reply-a").expect("the reply is drawn");
        let from = point(reply.left() + px(17.), viewport.bottom() - px(80.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let above = point(from.x, viewport.top() - px(30.));
        cx.simulate_mouse_move(above, Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        let (at_edge, reached) = (scrolled(&view, cx), selected(&view, cx));
        assert!(reached > 0, "the drag selects up to the feed's edge");

        for _ in 0..6 {
            cx.executor().advance_clock(AUTOSCROLL_TICK);
            cx.run_until_parked();
        }
        let after = scrolled(&view, cx);
        assert!(
            after < at_edge,
            "the feed scrolls up: {at_edge:?} to {after:?}"
        );
        assert!(
            selected(&view, cx) > reached,
            "the selection grows over what scrolled in"
        );

        cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let released = scrolled(&view, cx);
        cx.executor().advance_clock(AUTOSCROLL_TICK * 4);
        cx.run_until_parked();
        assert_eq!(
            scrolled(&view, cx),
            released,
            "releasing the button stops the scroll"
        );
    }

    fn last_paragraph(view: &Entity<SessionView>, cx: &mut VisualTestContext) -> Option<usize> {
        view.read_with(cx, |view, _| {
            view.selected_text()?
                .split("Paragraph ")
                .filter_map(|part| part.split('.').next()?.parse().ok())
                .max()
        })
    }

    fn drag_to(cx: &mut VisualTestContext, to: gpui::Point<Pixels>) {
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
    }

    fn tick(cx: &mut VisualTestContext) {
        cx.executor().advance_clock(AUTOSCROLL_TICK);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_selection_dragged_past_the_feeds_bottom_scrolls_faster_further_out_and_stops_inside(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _runtime) = long_reply(cx);
        view.update(cx, |view, cx| {
            view.transcript()
                .feed()
                .state()
                .scroll_to(gpui::ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            cx.notify();
        });
        cx.run_until_parked();
        let viewport = view.read_with(cx, |view, _| {
            view.transcript().feed().state().viewport_bounds()
        });
        let reply = cx.debug_bounds("reply-a").expect("the reply is drawn");
        let from = point(
            reply.left() + px(17.),
            reply.top().max(viewport.top()) + px(60.),
        );
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();

        drag_to(cx, point(from.x, viewport.bottom() + px(10.)));
        let shown = last_paragraph(&view, cx).expect("the drag selects to the feed's edge");
        let near = scrolled(&view, cx);
        tick(cx);
        let near_step = scrolled(&view, cx).1 - near.1;
        assert!(near_step > px(0.), "the feed scrolls down: {near:?}");

        drag_to(cx, point(from.x, viewport.bottom() + px(120.)));
        let far = scrolled(&view, cx);
        tick(cx);
        let far_step = scrolled(&view, cx).1 - far.1;
        assert!(
            far_step > near_step,
            "further past the edge scrolls faster: {near_step:?} then {far_step:?}"
        );
        for _ in 0..6 {
            tick(cx);
        }
        let reached = last_paragraph(&view, cx).expect("the selection holds");
        assert!(
            reached > shown,
            "the selection grows into paragraphs that were off screen: {shown} to {reached}"
        );

        drag_to(cx, point(from.x, viewport.bottom() - px(40.)));
        let inside = scrolled(&view, cx);
        for _ in 0..4 {
            tick(cx);
        }
        assert_eq!(scrolled(&view, cx), inside, "back inside, the scroll stops");

        drag_to(cx, point(from.x, viewport.bottom() + px(60.)));
        tick(cx);
        let out_again = scrolled(&view, cx);
        assert!(out_again > inside, "past the edge again, it scrolls again");
        cx.simulate_mouse_up(
            point(from.x, viewport.bottom() + px(60.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.run_until_parked();
        let released = scrolled(&view, cx);
        for _ in 0..4 {
            tick(cx);
        }
        assert_eq!(
            scrolled(&view, cx),
            released,
            "releasing the button stops the scroll"
        );
    }

    #[gpui::test]
    fn a_wheel_scroll_up_the_transcript_leaves_the_end_and_shows_the_reader_away(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _runtime) = long_reply(cx);
        let viewport = view.read_with(cx, |view, _| {
            view.transcript().feed().state().viewport_bounds()
        });
        let at_end = scrolled(&view, cx);
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: viewport.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(400.))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        cx.run_until_parked();
        let after = scrolled(&view, cx);
        assert!(
            after < at_end,
            "the feed scrolls up: {at_end:?} to {after:?}"
        );
        view.read_with(cx, |view, _| {
            assert!(!view.transcript().feed().is_following());
            assert!(view.position.1, "the reader is away from the end");
        });
    }
}
