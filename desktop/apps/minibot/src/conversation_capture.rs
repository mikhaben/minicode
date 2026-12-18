use gpui::{Context, ListOffset, px};
use minicode_connection::minicode_protocol::sessions::Block;

use super::{Conversation, Item};

impl Conversation {
    pub(crate) fn reveal_capture_prompt(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.items.iter().position(|item| matches!(item, Item::Block(block, _) if matches!(block.as_ref(), Block::User(user) if user.id == id))) else {
            return;
        };
        self.feed.state().scroll_to(ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AppContext, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div,
    };
    use minicode_ui::locator::{self, Find};

    struct Host(gpui::Entity<Conversation>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            locator::begin_frame(cx);
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn a_prompt_above_preview_cards_is_drawn_after_the_capture_reveals_it(cx: &mut TestAppContext) {
        let runtime = minicode_connection::runtime().expect("runtime");
        cx.update(|cx| {
            crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
            locator::start_locating(cx);
        });
        let live = cx.new(|cx| crate::live::Live::new(None, runtime.handle(), cx));
        live.update(cx, |live, _| {
            live.home = Some(serde_json::from_value(serde_json::json!({
                "projectId": "p", "app": "minibot", "revision": 1, "status": "idle", "createdAt": 1, "updatedAt": 2,
                "session": { "id": "home", "harness": "claude", "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "cwd": "/synthetic", "title": "Mini", "busy": false,
                    "blocks": [{"id": "u", "role": "user", "text": "A real prompt", "turn": {"runId": "r", "state": "settled"}}, {"id": "a", "role": "assistant", "text": "Done"}] }
            })).expect("synthetic home"));
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| {
                Conversation::new(
                    live,
                    Some(Ok(std::rc::Rc::new(
                        crate::cards::load("populated").expect("cards"),
                    ))),
                    cx,
                )
            }))
        });
        cx.run_until_parked();
        let conversation = host.read_with(cx, |host, _| host.0.clone());
        conversation.update(cx, |conversation, cx| {
            conversation.reveal_capture_prompt("u", cx)
        });
        cx.run_until_parked();
        assert!(
            cx.read(|cx| locator::find(
                locator::located(cx),
                &Find::Id("conversation-bubble".into()),
                None
            )
            .is_some()),
            "the actual user bubble must be drawn, not a synthetic reach marker"
        );
    }
}
