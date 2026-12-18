use super::*;

#[derive(PartialEq)]
enum Scope<'a> {
    Reply(&'a str),
    Message(&'a str),
    Tasks(&'a str),
    Asked(&'a str),
    Receipts(&'a Group),
    Output(&'a str),
}

impl<'a> Scope<'a> {
    fn of(item: &'a Item) -> Option<Self> {
        match item {
            Item::Reply { id, .. } => Some(Self::Reply(id)),
            Item::Block(block, _) => Some(Self::Message(block.id())),
            Item::Tasks(block) => Some(Self::Tasks(block.id())),
            Item::Asked { id, .. } => Some(Self::Asked(id)),
            Item::Receipts(group) | Item::QueuedReceipts { group, .. } => {
                Some(Self::Receipts(group))
            }
            Item::Output { id, .. } => Some(Self::Output(id)),
            _ => None,
        }
    }

    fn names(self) -> Vec<SharedString> {
        match self {
            Self::Reply(id) => vec![format!("reply-{id}").into()],
            Self::Message(id) => vec![format!("message-{id}").into()],
            Self::Tasks(id) => vec![format!("tasks-{id}").into()],
            Self::Asked(id) => vec![format!("asked-{id}").into()],
            Self::Receipts(group) => group
                .receipts
                .iter()
                .map(|receipt| {
                    format!("{}-markdown", receipts::body_key(&group.id, receipt)).into()
                })
                .collect(),
            Self::Output(id) => vec![format!("output-{id}").into()],
        }
    }
}

pub(super) fn same_scopes(previous: &[Item], next: &[Item]) -> bool {
    previous
        .iter()
        .filter_map(Scope::of)
        .eq(next.iter().filter_map(Scope::of))
}

impl Conversation {
    pub(super) fn selection_scopes(&self) -> Vec<SharedString> {
        self.items
            .iter()
            .filter_map(Scope::of)
            .flat_map(Scope::names)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, MouseButton, point};

    #[test]
    fn scope_order_changes_only_with_selectable_sources_not_reply_text_or_chrome() {
        let replies = |ids: &[&str]| {
            ids.iter()
                .map(|id| Item::Reply {
                    id: (*id).into(),
                    text: "Before".into(),
                })
                .collect::<Vec<_>>()
        };
        let original = replies(&["a", "b"]);
        let mut changed = replies(&["a", "b"]);
        let Item::Reply { text, .. } = &mut changed[0] else {
            unreachable!()
        };
        *text = "After café 🦀".into();
        changed.insert(1, Item::Note("A service notice".into()));
        assert!(same_scopes(&original, &changed));
        assert!(!same_scopes(&original, &replies(&["b", "a"])));
        assert!(!same_scopes(&original, &replies(&["a", "b", "c"])));
        assert!(!same_scopes(&original, &replies(&["a"])));
        let mut tasks = replies(&["a", "b"]);
        tasks.insert(
            1,
            Item::Tasks(Arc::new(
                serde_json::from_value(
                    serde_json::json!({"role":"tasks","id":"plan","text":"Plan","items":[]}),
                )
                .expect("synthetic checklist"),
            )),
        );
        assert!(!same_scopes(&original, &tasks));
    }

    #[gpui::test]
    fn dragging_through_a_minibot_checklist_copies_it_between_replies(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(minicode_ui::text_selection::bind_keys);
        let mut session = super::super::tests::quiet_session(false);
        session.session.blocks = serde_json::from_value(serde_json::json!([
            {"role":"user","id":"u1","text":"go","turn":{"runId":"r1","state":"settled"}},
            {"role":"assistant","id":"a1","text":"First reply."},
            {"role":"tasks","id":"plan","text":"Plan","explanation":"A small plan","items":[{"text":"Build","status":"pending"}]},
            {"role":"assistant","id":"a2","text":"Second reply."}
        ])).expect("synthetic checklist");
        let (_, cx) = super::super::tests::drawn(cx, session);
        let first = cx.debug_bounds("selectable-reply-a1").expect("first reply");
        let second = cx
            .debug_bounds("selectable-reply-a2")
            .expect("second reply");
        assert!(cx.debug_bounds("tasks-plan").is_some());
        cx.simulate_mouse_down(
            point(first.left() + px(1.), first.top() + px(6.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.run_until_parked();
        let to = point(second.right(), second.bottom() - px(1.));
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
                .as_deref(),
            Some("First reply.\nPlan\nA small plan\n• Build\n · Pending\nSecond reply.")
        );
    }

    #[gpui::test]
    fn dragging_between_minibot_replies_copies_the_conversation_in_order(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(minicode_ui::text_selection::bind_keys);
        let mut session = super::super::tests::quiet_session(false);
        session.session.blocks = serde_json::from_value(serde_json::json!([
            {"role":"user","id":"u1","text":"go","turn":{"runId":"r1","state":"settled"}},
            {"role":"assistant","id":"a1","text":"First reply."},
            {"role":"user","id":"u2","text":"again","turn":{"runId":"r2","state":"settled"}},
            {"role":"assistant","id":"a2","text":"Second reply."}
        ]))
        .expect("synthetic turns");
        let (live, cx) = super::super::tests::drawn(cx, session);
        live.update(cx, |live, cx| {
            let home = live.home.as_mut().expect("loaded conversation");
            home.revision += 1;
            home.session.blocks.extend(
                serde_json::from_value::<Vec<Arc<Block>>>(serde_json::json!([
                    {"role":"user","id":"u3","text":"last","turn":{"runId":"r3","state":"settled"}},
                    {"role":"assistant","id":"a3","text":"Third reply."}
                ]))
                .expect("new conversation turn"),
            );
            cx.notify();
        });
        cx.run_until_parked();
        let first = cx.debug_bounds("selectable-reply-a1").expect("first reply");
        let second = cx.debug_bounds("selectable-reply-a3").expect("new reply");
        let from = point(first.left() + px(1.), first.top() + px(6.));
        let to = point(second.right(), second.bottom() - px(1.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
                .as_deref(),
            Some("First reply.\nagain\nSecond reply.\nlast\nThird reply.")
        );
    }
}
