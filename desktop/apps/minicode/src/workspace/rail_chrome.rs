use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{App, canvas};

use super::*;

impl Workspace {
    pub(super) fn chrome_in_rail_list(&self, cx: &App) -> bool {
        self.layout.rail_open && self.sessions_in_rail(cx)
    }

    pub(super) fn rail_chrome_signature(&self, cx: &App) -> u64 {
        let notes = cx
            .try_global::<crate::settings::remaining::local::Local>()
            .is_none_or(|settings| settings.notes);
        let mut hasher = DefaultHasher::new();
        (
            self.chrome_in_rail_list(cx),
            notes,
            self.load_failures.lines(self.sessions.projects()).len(),
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    pub(super) fn rail_chrome(
        &mut self,
        theme: &minicode_theme::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope = self.scope_button(theme, window, cx);
        let buttons = self.header_buttons(theme, cx);
        let actions = nav::rail_actions(
            nav::RailActions {
                order: &self.layout.nav,
                new_open: matches!(self.menu, Some(Menu::New { .. })),
                notes_open: self.notes.open,
                automations_open: self.automations.is_some(),
                jobs_open: self.jobs.is_some(),
                new_anchor: &self.new_anchor,
                inbox_open: self.inbox.is_some(),
                inbox_unseen: self.inbox_unseen(cx),
                automations_dot: self.automations_dot(cx),
            },
            theme,
            window,
            cx,
        );
        let height = self.rail_chrome_height.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .child(actions)
            .child(nav::sessions_header(
                Some(self.sessions_title()),
                scope,
                buttons,
                theme,
            ))
            .children(self.load_failure_lines(theme))
            .pb(px(crate::rail::LIST_PAD_X))
            .child(
                canvas(
                    move |bounds, _, _| height.set(bounds.size.height),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}
