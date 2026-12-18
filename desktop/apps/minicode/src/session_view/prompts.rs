use super::*;
use minicode_connection::minicode_protocol::sessions::Block;
use minicode_ui::glide::GlideTarget;
use std::sync::Arc;

pub(super) struct Inputs {
    topology: u64,
    sources: Vec<Arc<Block>>,
}

impl SessionView {
    pub(super) fn sync_prompts(&mut self, same_prompts: bool) {
        let Some(host) = self.live.value() else {
            return;
        };
        let topology = self.transcript.feed().topology_revision();
        if same_prompts
            && self
                .prompt_inputs
                .as_ref()
                .is_some_and(|inputs| inputs.topology == topology)
        {
            return;
        }
        let sources = host
            .session
            .blocks
            .iter()
            .filter(|block| matches!(block.as_ref(), Block::User(_)));
        if self.prompt_inputs.as_ref().is_some_and(|inputs| {
            inputs.topology == topology
                && sources
                    .clone()
                    .map(Arc::as_ptr)
                    .eq(inputs.sources.iter().map(Arc::as_ptr))
        }) {
            return;
        }
        self.prompts = prompt_blocks(&host.session.blocks)
            .into_iter()
            .map(|block| Prompt {
                id: block.id.clone(),
                label: prompt_label(block),
                row: self.transcript.row_of_block(&block.id),
            })
            .collect();
        self.prompt_rows = self
            .prompts
            .iter()
            .enumerate()
            .filter_map(|(index, prompt)| prompt.row.map(|row| (row, index)))
            .collect();
        self.history.follow_newest(&self.prompts);
        self.prompt_inputs = Some(Inputs {
            topology,
            sources: sources.cloned().collect(),
        });
        #[cfg(test)]
        gpui::frame_stats::add("prompt row queries", self.prompts.len() as u32);
    }

    fn reading_position(&self) -> (usize, bool) {
        let feed = self.transcript.feed();
        let state = feed.state();
        let active = active_index(
            &self.prompt_rows,
            self.prompts.len(),
            feed.is_following(),
            state.logical_scroll_top().item_ix,
            state.viewport_bounds(),
            |row| state.bounds_for_item(row),
        );
        (
            self.history.shown_index(&self.prompts, active),
            feed.is_away(),
        )
    }

    pub(super) fn scrolled(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_navigation();
        self.transcript.feed().glide().stop();
        let released = self.history.pinned.take().is_some();
        if released || self.reading_position() != self.position {
            cx.notify();
        }
    }

    pub fn jump_to_prompt(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pending_navigation();
        self.history.open = false;
        self.history.pinned = Some(id.to_owned());
        let target = match self.transcript.row_of_block(id) {
            Some(row) if row > 0 => GlideTarget::Row {
                row,
                inset: SCROLL_INSET,
            },
            _ => GlideTarget::Row {
                row: 0,
                inset: px(0.),
            },
        };
        self.glide(target, window, cx);
    }

    pub fn jump_to_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pending_navigation();
        self.history.pinned = None;
        self.glide(GlideTarget::End, window, cx);
    }

    fn glide(&mut self, target: GlideTarget, window: &mut Window, cx: &mut Context<Self>) {
        let feed = self.transcript.feed();
        feed.glide()
            .start(feed.state(), target, cx.entity_id(), window, cx);
        cx.notify();
    }

    pub(super) fn render_reading_controls(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Option<gpui::AnyElement>, Option<gpui::AnyElement>) {
        self.position = self.reading_position();
        if self.history.reveal_needs_a_frame() {
            minicode_ui::redraw::redraw_next_frame(window);
        }
        let (at, away) = self.position;
        let view = cx.entity().downgrade();
        let pick = view.clone();
        let toggle = view.clone();
        let pill = prompt_pill(
            theme,
            &self.history,
            &self.prompts,
            at,
            Rc::new(move |id, window, cx| {
                let _ = pick.update(cx, |view, cx| view.jump_to_prompt(id, window, cx));
            }),
            Rc::new(move |open, _, cx| {
                let _ = toggle.update(cx, |view, cx| {
                    match open {
                        true => view.history.open_on(view.position.0),
                        false => view.history.open = false,
                    }
                    cx.notify();
                });
            }),
            cx,
        );
        let jump = away.then(|| {
            jump_to_latest(
                theme,
                Rc::new(move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.jump_to_latest(window, cx));
                }),
                cx,
            )
        });
        (pill, jump)
    }
}
