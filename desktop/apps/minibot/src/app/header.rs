use super::*;
use minicode_ui::type_scale::TypeScaled;

impl MiniApp {
    pub(super) fn mascot(&self, size: f32, cx: &App) -> impl IntoElement {
        let t = minibot_tokens(cx);
        let profile = self.live.read(cx).profile.as_ref();
        mascot::face(
            mascot::shape(profile.map(|profile| profile.shape.as_str())),
            mascot::profile_color(profile.map(|profile| profile.color.as_str()), t),
            px(size),
            t,
        )
    }

    pub(super) fn home_head_status(&self, cx: &App) -> crate::chat_head::HeadStatus {
        let live = self.live.read(cx);
        let row = live.home_id().and_then(|home| {
            self.side_data
                .read(cx)
                .rows
                .iter()
                .find(|row| row.id == home)
        });
        crate::chat_head::head_status(live, row, self.conversation.read(cx).turns())
    }

    pub(super) fn header(&self, cx: &App) -> impl IntoElement {
        let t = minibot_tokens(cx);
        let live = self.live.read(cx);
        let status = self.home_head_status(cx);
        let name = live
            .profile
            .as_ref()
            .map_or("Mini".to_owned(), |profile| profile.name.clone());
        glass_pill(t, px(PILL_HEIGHT))
            .flex_initial()
            .max_w_full()
            .min_w_0()
            .overflow_hidden()
            .gap(px(8.))
            .pl(px((PILL_HEIGHT - PILL_LEAD) / 2.))
            .pr(px(PILL_PAD))
            .child(div().flex_none().child(self.mascot(PILL_LEAD, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_step(NAME_SIZE)
                            .letter_spacing(px(NAME_SIZE.size() * NAME_TRACK_EM))
                            .line_height(px(18.))
                            .font_weight(FontWeight(600.))
                            .text_color(t.ink)
                            .truncate()
                            .child(name),
                    )
                    .child(crate::chat_head::status_line(t, &status, "home-head")),
            )
    }

    pub(super) fn open_subagents(&self, cx: &App) -> Option<Entity<Subagents>> {
        std::iter::once(&self.subagents)
            .chain(self.chats.values().map(|chat| &chat.subagents))
            .find(|subagents| subagents.read(cx).is_open())
            .cloned()
    }

    pub(super) fn watch_subagents(
        &self,
        subagents: &Entity<Subagents>,
        cx: &mut Context<MiniApp>,
    ) -> gpui::Subscription {
        cx.observe(subagents, |app, opened, cx| {
            if !opened.read(cx).is_open() {
                return;
            }
            let others: Vec<Entity<Subagents>> = std::iter::once(&app.subagents)
                .chain(app.chats.values().map(|chat| &chat.subagents))
                .filter(|other| *other != &opened && other.read(cx).is_open())
                .cloned()
                .collect();
            for other in others {
                other.update(cx, |other, cx| other.close(cx));
            }
            cx.notify();
        })
    }

    pub(super) fn subagents_button(&self, cx: &App) -> Option<gpui::AnyElement> {
        let subagents = self.subagents.read(cx);
        let panel = subagents.panel(cx)?;
        let entity = self.subagents.clone();
        subagent_panel::header_button(
            "subagents-button".into(),
            minibot_tokens(cx),
            &panel,
            subagents.is_open(),
            move |_, cx| entity.update(cx, |subagents, cx| subagents.toggle(cx)),
        )
    }
}
