use super::*;
use minicode_ui::type_scale::TypeScaled;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_editor_preview_obstruction(cx);
        self.sync_machine_presentation(cx);
        self.sync_window_title(window, cx);
        if let Some(surface) = &self.capture_surface {
            return div().relative().size_full().child(surface.clone());
        }
        if let Some(settings) = self.settings_view.clone() {
            let notices = self.render_notice_stack(cx);
            return div()
                .relative()
                .flex()
                .size_full()
                .key_context("Minicode")
                .track_focus(&self.focus)
                .on_action(cx.listener(Self::dispatched))
                .on_action(cx.listener(Self::menu_command))
                .child(settings)
                .child(notices)
                .child(self.overlays.clone())
                .children(crate::settings::runtime::prompts(cx));
        }
        if let Restore::Failed(message) = &self.restore {
            let theme = *theme(cx);
            let message = message.clone();
            return div()
                .relative()
                .flex()
                .size_full()
                .key_context("Minicode")
                .child(self.render_restore_failed(&message, &theme, cx))
                .child(self.overlays.clone());
        }
        self.adopt_created_session(window, cx);
        self.settle_shifts(cx);
        self.project_drag.settle(cx);
        self.reconcile_restore(window, cx);
        self.mount_arrived_session(window, cx);
        self.remount_active_local_session(window, cx);
        self.mount_restored_session(window, cx);
        self.sync_startup_updates(cx);
        self.reconcile_reservations(window, cx);
        self.capture_when_ready(window, cx);
        if self.sessions.is_loaded()
            && let Some(workload) = self.drive.take()
        {
            self.start_drive(workload, window, cx);
        }
        let theme = *theme(cx);
        let nav = self.render_nav(&theme, window, cx);
        self.follow_diff_stats(cx);
        self.sync_sidebar_mode(window, cx);
        self.sync_page_title_inset(cx);
        let problems = self
            .problems
            .iter()
            .map(|problem| {
                div()
                    .px(px(14.))
                    .py(px(4.))
                    .text_step(STATUS_TEXT)
                    .text_color(theme.failed)
                    .child(SharedString::from(problem.clone()))
            })
            .collect();
        let title_above = self.title_bar_above(cx);
        self.sync_cached_parts(title_above, cx);
        let strip = self.deck_shown().then(|| self.render_strip(cx)).flatten();
        let lone_end = if strip.is_none() {
            self.strip_end_without_tabs(cx)
        } else {
            Default::default()
        };
        let (above, strip) = if title_above {
            (strip, None)
        } else {
            (None, strip)
        };
        let column = self.render_column(problems, &theme, window, cx);
        let panel = self.render_side_panel(&theme, window, cx);
        let menu = self.render_menu(cx);
        let tab_menu = self.render_tab_menu(cx);
        let main = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(crate::glass::body_fill(&theme, self.glass, cx))
            .children(
                self.deck_shown()
                    .then(|| self.render_menu_bar(cx))
                    .flatten(),
            )
            .children(strip)
            .children(lone_end.header)
            .child(self.render_content(window, cx))
            .children(lone_end.floating);
        let notices = self
            .render_notice_stack(cx)
            .right_inset(px(if panel.is_some() {
                self.layout.panel_width
            } else {
                0.
            }));
        let narrow_menu = self.narrow_menu(cx);
        let menu_bar_menu = self.menu_bar_menu(cx);
        let project_rail_menu = self.project_rail_menu(cx);
        let project_mute_popover = self.project_mute_popover(cx);
        let session_menu = self.session_menu(cx);
        let inbox_menu = self.inbox_menu(cx);
        let inbox_mute_popover = self.inbox_mute_popover(cx);
        let link_dialog = self.link_dialog().cloned();
        let automation_confirm = self.automation_confirm_dialog(cx);
        let prompts = crate::settings::runtime::prompts(cx);
        let unobstructed = self.editor_preview_unobstructed(cx)
            && menu.is_none()
            && tab_menu.is_none()
            && narrow_menu.is_none()
            && menu_bar_menu.is_none()
            && project_rail_menu.is_none()
            && project_mute_popover.is_none()
            && session_menu.is_none()
            && inbox_menu.is_none()
            && inbox_mute_popover.is_none()
            && link_dialog.is_none()
            && automation_confirm.is_none()
            && notices.is_empty()
            && !prompts
                .as_ref()
                .is_some_and(|prompts| prompts.read(cx).has_prompt());
        self.set_editor_preview_unobstructed(unobstructed, cx);
        let shell = div()
            .relative()
            .children(minicode_ui::locator::surface(cx, "workspace", "Workspace"))
            .flex()
            .size_full()
            .bg(crate::glass::pane_fill(&theme, self.glass))
            .text_color(theme.text)
            .key_context("Minicode")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::dispatched))
            .on_action(cx.listener(Self::menu_command))
            .on_modifiers_changed(cx.listener(Self::menu_bar_modifiers))
            .capture_key_down(cx.listener(Self::archive_key_down))
            .capture_key_down(
                cx.listener(|workspace, event, _, cx| workspace.clear_picks_on_escape(event, cx)),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|workspace, _, _, cx| workspace.clear_picks_off_the_cards(cx)),
            )
            .capture_key_down(cx.listener(Self::menu_bar_key))
            .capture_any_mouse_up(cx.listener(|workspace, _, _, cx| workspace.release_list(cx)))
            .capture_key_down(cx.listener(Self::cancel_drag))
            .capture_key_down(cx.listener(|workspace, event: &gpui::KeyDownEvent, _, _| {
                workspace.note_key_down(event)
            }))
            .capture_any_mouse_up(
                cx.listener(|workspace, _, _, cx| workspace.end_column_resize(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(above)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(nav)
                            .child(column)
                            .child(main),
                    ),
            )
            .children(panel)
            .children(menu)
            .children(narrow_menu)
            .children(menu_bar_menu)
            .children(project_rail_menu)
            .children(project_mute_popover)
            .children(session_menu)
            .children(inbox_menu)
            .children(inbox_mute_popover)
            .children(link_dialog)
            .children(automation_confirm)
            .children(tab_menu)
            .child(notices)
            .child(self.overlays.clone())
            .children(prompts);
        #[cfg(test)]
        let shell = shell.children(self.cached_parts_stay_fresh(cx));
        shell
    }
}
