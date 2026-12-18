use super::*;

impl MiniApp {
    fn conversation_of(&self, session_id: &str, cx: &App) -> Option<Entity<Conversation>> {
        if self.live.read(cx).home_id() == Some(session_id) {
            return Some(self.conversation.clone());
        }
        self.chats
            .get(session_id)
            .map(|chat| chat.conversation.clone())
    }

    pub(super) fn jump_pending(&mut self, session_id: &str, cx: &mut Context<MiniApp>) {
        if self
            .pending_jump
            .as_ref()
            .is_none_or(|(pending, _)| pending != session_id)
        {
            return;
        }
        let Some(conversation) = self.conversation_of(session_id, cx) else {
            return;
        };
        if let Some((_, block_id)) = self.pending_jump.take() {
            conversation.update(cx, |conversation, cx| conversation.jump_to(block_id, cx));
        }
    }

    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        let conversations: Vec<Entity<Conversation>> = std::iter::once(self.conversation.clone())
            .chain(self.chats.values().map(|chat| chat.conversation.clone()))
            .collect();
        for conversation in conversations {
            conversation.update(cx, |conversation, cx| conversation.clear_missed(cx));
        }
        self.search.update(cx, |search, cx| search.open(window, cx));
    }

    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<MiniApp>) {
        if self.search.read(cx).is_open() {
            self.search
                .update(cx, |search, cx| search.close(window, cx));
            return;
        }
        let settings_open = self.settings.read(cx).is_open();
        if !self.new_chat.read(cx).is_open() && !settings_open {
            self.open_search(window, cx);
        }
    }

    pub(super) fn route_search(
        &mut self,
        picked: &search::Picked,
        window: &mut Window,
        cx: &mut Context<MiniApp>,
    ) {
        self.new_chat
            .update(cx, |dialog, cx| dialog.close(window, cx));
        let environment = picked.machine.0.clone();
        match search::route(picked) {
            search::Route::Owner {
                owner,
                child,
                block_id,
            } => {
                self.pending_agent = Some((owner.clone(), child, block_id));
                self.open_banner(environment, owner, window, cx);
            }
            search::Route::Session {
                session_id,
                block_id,
            } => {
                self.pending_jump = block_id.map(|block_id| (session_id.clone(), block_id));
                self.open_banner(environment, session_id, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::rail_host::tests::{click, wide};
    use super::*;

    #[gpui::test]
    fn command_k_and_the_rail_open_search_and_command_k_closes_it(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("tempdir");
        let (app, cx) = wide(cx, root.path());
        let open = |app: &Entity<MiniApp>, cx: &mut VisualTestContext| {
            app.read_with(cx, |app, cx| app.search.read(cx).is_open())
        };
        click(cx, "rail-search");
        assert!(open(&app, cx), "the rail's Search opens it");
        assert!(cx.debug_bounds("search").is_some());
        cx.simulate_keystrokes("cmd-k");
        cx.run_until_parked();
        assert!(!open(&app, cx), "⌘K closes an open search");
        cx.simulate_keystrokes("cmd-k");
        cx.run_until_parked();
        assert!(open(&app, cx), "⌘K opens it");
    }
}
