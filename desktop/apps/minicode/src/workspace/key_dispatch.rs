use std::time::{Duration, Instant};

use gpui::{Context, KeyDownEvent, Window};

use super::Workspace;
use super::tabs::ComposerKeys;
use crate::shortcuts::Invoke;

const ARCHIVE: &str = "Session: Archive";
const FOCUS_CHAT: &str = crate::shortcuts::FOCUS_CHAT_COMMAND;
const REPEAT_WINDOW: Duration = Duration::from_millis(80);
const LIST_NAVIGATION: [&str; 4] = [
    "Session: Previous in Current Tab",
    "Session: Next in Current Tab",
    "Project: Previous",
    "Project: Next",
];
const FOCUS_CHAT_BLOCKED_CONTEXTS: [&str; 7] = [
    "Terminal",
    "CodeEditor",
    "ActionMenu",
    "Palette",
    "Settings",
    "FileTreeName",
    "QuickComposer",
];

#[derive(Default)]
pub(super) struct KeyDispatch {
    archive_pending: bool,
    last: Option<(&'static str, Instant)>,
}

fn repeat_name(command: &str) -> Option<&'static str> {
    Some(match command {
        "Session: New" | "App: New Session" => "new",
        "Tab: Close Others" => "close-others",
        "Tab: Close All" => "close-all",
        "Tab: Close" => "close",
        "Tab: Next" | "Tab: Cycle Next" => "next",
        "Tab: Previous" | "Tab: Cycle Previous" => "prev",
        "Tab: Back" => "back",
        "Tab: Forward" => "forward",
        "Terminal: New" => "new-terminal",
        "Terminal: New Tab" => "new-terminal-tab",
        "Terminal: Toggle Dock" => "toggle-terminal",
        "Session: Previous in Current Tab" => "prev-session-in-tab",
        "Session: Next in Current Tab" => "next-session-in-tab",
        "Project: Previous" => "prev-project",
        "Project: Next" => "next-project",
        _ => return None,
    })
}

impl KeyDispatch {
    fn repeats(&mut self, command: &str, now: Instant) -> bool {
        let Some(name) = repeat_name(command) else {
            return false;
        };
        if self
            .last
            .is_some_and(|(last, at)| last == name && now.duration_since(at) < REPEAT_WINDOW)
        {
            return true;
        }
        self.last = Some((name, now));
        false
    }
}

impl Workspace {
    pub(super) fn dispatched(
        &mut self,
        action: &Invoke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action.command == ARCHIVE && self.workspace_keys_free(ComposerKeys::Always, window, cx) {
            self.key_dispatch.archive_pending = true;
            cx.propagate();
            return;
        }
        if action.command == FOCUS_CHAT && !self.can_focus_chat(window, cx) {
            cx.propagate();
            return;
        }
        if LIST_NAVIGATION.contains(&action.command.as_str())
            && !self.workspace_keys_free(ComposerKeys::WhenEmpty, window, cx)
        {
            cx.propagate();
            return;
        }
        let now = cx.background_executor().now();
        if self.key_dispatch.repeats(&action.command, now) {
            return;
        }
        self.invoke(action, window, cx);
    }

    fn active_chat_composer(
        &self,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<gpui::Entity<crate::composer::Composer>> {
        if !self.deck_shown()
            || self.settings_view.is_some()
            || !self.overlays.read(cx).layers().is_empty()
            || self.overview.read(cx).blocks_focus_chat(window, cx)
        {
            return None;
        }
        if let Some(draft) = self.new_session_draft() {
            let composer = draft.read(cx).composer().clone();
            return (!composer.read(cx).blocks_focus_chat(cx)).then_some(composer);
        }
        let view = self.decks.active_session().and(self.open.as_ref())?;
        if view.read(cx).blocks_focus_chat(cx) {
            return None;
        }
        Some(view.read(cx).composer().clone())
    }

    fn can_focus_chat(&self, window: &Window, cx: &gpui::App) -> bool {
        let Some(composer) = self.active_chat_composer(window, cx) else {
            return false;
        };
        let stack = window.context_stack();
        let within = |name: &str| stack.iter().any(|context| context.contains(name));
        if FOCUS_CHAT_BLOCKED_CONTEXTS.into_iter().any(within) {
            return false;
        }
        if !within(minicode_ui::field::KEY_CONTEXT) {
            return true;
        }
        let held = composer.read(cx);
        gpui::Focusable::focus_handle(held, cx).is_focused(window) && held.trigger().is_none()
    }

    pub(super) fn focus_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(composer) = self.active_chat_composer(window, cx) else {
            return;
        };
        let handle = gpui::Focusable::focus_handle(composer.read(cx), cx);
        if !handle.is_focused(window) {
            window.focus(&handle, cx);
        }
    }

    pub(super) fn archive_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.key_dispatch.archive_pending) {
            return;
        }
        cx.stop_propagation();
        if !event.is_held {
            self.invoke(
                &Invoke {
                    command: ARCHIVE.into(),
                },
                window,
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::KeyDispatch;

    #[test]
    fn a_tab_command_repeated_within_80_ms_runs_once_as_reacts_run_debounce_does() {
        let mut keys = KeyDispatch::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        assert!(!keys.repeats("Tab: Next", at(0)));
        assert!(keys.repeats("Tab: Cycle Next", at(79)));
        assert!(!keys.repeats("Tab: Previous", at(90)));
        assert!(!keys.repeats("Tab: Next", at(100)));
        assert!(!keys.repeats("Tab: Next", at(180)));
        assert!(!keys.repeats("App: Toggle Sidebar", at(181)));
        assert!(!keys.repeats("App: Toggle Sidebar", at(182)));
    }
}
