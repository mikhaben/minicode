use gpui::{
    AnyElement, ClickEvent, Context, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use minicode_app_client::rules::notes::note_title;
use minicode_connection::minicode_protocol::context::{NoteUpsert, NotesUpsert, NotesUpsertParams};
use minicode_ui::a11y::Named;
use minicode_ui::focus::Reachable;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::picker::PickerRowState;
use minicode_ui::popover::{Align, Anchor, PopoverOptions, Side};
use minicode_ui::text_selection::Selection;
use minicode_ui::theme::theme;
use uuid::Uuid;

use super::SessionView;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const ADD_TO_CHAT: &str = "Add to chat";
pub const ADD_TO_NOTES: &str = "Add to notes";
pub const SELECTION_ACTIONS: &str = "Selected text actions";
const MENU_MIN_WIDTH: f32 = 144.;
const BUTTON_PAD_X: f32 = 10.;
const BUTTON_STROKE: f32 = 1.75;
const ERROR_MAX_WIDTH: f32 = 320.;
const ERROR_PAD_Y: f32 = 4.;
const ERROR_TEXT: TextStep = PX_12;

pub fn selection_quote(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct TranscriptSelection {
    handle: Selection,
    saving: bool,
    failed: Option<(u64, String)>,
    pub(super) autoscroll: Option<gpui::Task<()>>,
}

impl TranscriptSelection {
    pub fn new(cx: &mut Context<SessionView>) -> Self {
        Self {
            handle: Selection::new(cx),
            saving: false,
            failed: None,
            autoscroll: None,
        }
    }

    pub fn handle(&self) -> Selection {
        self.handle.clone()
    }
}

impl SessionView {
    pub fn selected_text(&self) -> Option<String> {
        self.selection.handle.text()
    }

    pub fn selection_error(&self) -> Option<&str> {
        self.selection.handle.text()?;
        let generation = self.selection.handle.generation();
        self.selection
            .failed
            .as_ref()
            .filter(|(failed, _)| *failed == generation)
            .map(|(_, error)| error.as_str())
    }

    pub fn add_selection_to_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.selection.handle.text() else {
            return;
        };
        let quote = selection_quote(&text);
        self.composer
            .update(cx, |composer, cx| composer.append_insert(&quote, cx));
        window.focus(&self.composer.focus_handle(cx), cx);
        self.dismiss_selection(cx);
    }

    pub fn add_selection_to_notes(&mut self, cx: &mut Context<Self>) {
        if self.selection.saving {
            return;
        }
        let (Some(text), Some(host)) = (self.selection.handle.text(), self.live.value()) else {
            return;
        };
        let session = &host.session;
        let generation = self.selection.handle.generation();
        let saved = self.machine.request::<NotesUpsert>(
            NotesUpsertParams {
                note: NoteUpsert {
                    id: Uuid::new_v4().to_string(),
                    title: note_title(&text),
                    body: text,
                    source_session_id: Some(session.id.clone()),
                    source_block_id: None,
                    source_cwd: Some(session.cwd.clone()),
                    scope: None,
                    finalize_slug: false,
                },
            },
            cx,
        );
        self.selection.saving = true;
        self.selection.failed = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let answer = saved.await;
            let _ = view.update(cx, |view, cx| {
                view.selection.saving = false;
                match answer {
                    Ok(_) => view.dismiss_selection(cx),
                    Err(error) => {
                        view.selection.failed = Some((generation, error.to_string()));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn dismiss_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.failed = None;
        self.selection.handle.clear(cx);
    }

    pub(super) fn selection_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let anchor = self.selection.handle.menu_anchor()?;
        let theme = *theme(cx);
        let button = |id: &'static str, label: &'static str, glyph: HugeIcon| {
            minicode_ui::menu::picker::picker_line(
                id,
                gpui::Role::Button,
                Icon::new(glyph, px(16.), theme.text).stroke(BUTTON_STROKE),
                label,
                false,
                PickerRowState::Idle,
                &theme,
            )
            .debug_selector(move || id.to_owned())
            .reachable(minicode_ui::focus::minicode_outline(&theme))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        };
        let view = cx.entity().downgrade();
        Some(
            minicode_ui::menu::picker::picker_popover(
                "transcript-selection",
                Anchor::Point(anchor),
            )
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Center,
                ..PopoverOptions::default()
            })
            .on_dismiss(move |_, _, cx| {
                let _ = view.update(cx, |view, cx| view.dismiss_selection(cx));
            })
            .child(
                minicode_ui::menu::picker::picker_panel()
                    .id("transcript-selection-actions")
                    .named(gpui::Role::Toolbar, SELECTION_ACTIONS)
                    .items_stretch()
                    .min_w(px(MENU_MIN_WIDTH))
                    .child(
                        button(
                            "transcript-selection-chat",
                            ADD_TO_CHAT,
                            HugeIcon::MessageSquarePlus,
                        )
                        .on_click(cx.listener(
                            |view, _: &ClickEvent, window, cx| {
                                view.add_selection_to_chat(window, cx)
                            },
                        )),
                    )
                    .children(super::reply_actions::notes_enabled(cx).then(|| {
                        button(
                            "transcript-selection-note",
                            ADD_TO_NOTES,
                            HugeIcon::FilePlusCorner,
                        )
                        .on_click(cx.listener(
                            |view, _: &ClickEvent, _, cx| view.add_selection_to_notes(cx),
                        ))
                    }))
                    .children(self.selection_error().map(|error| {
                        div()
                            .max_w(px(ERROR_MAX_WIDTH))
                            .px(px(BUTTON_PAD_X))
                            .py(px(ERROR_PAD_Y))
                            .text_step(ERROR_TEXT)
                            .text_color(theme.text_secondary)
                            .child(SharedString::from(format!("Could not save note. {error}")))
                    })),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, point};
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
        history: Entity<super::super::TurnHistory>,
    }

    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .size_full()
                .child(div().flex().flex_1().min_w_0().child(self.view.clone()))
                .child(self.history.clone())
        }
    }

    const REPLY: &str = "Hello café world.\n\nSecond paragraph.";

    fn replied(
        cx: &mut TestAppContext,
    ) -> (
        Entity<SessionView>,
        &mut VisualTestContext,
        tokio::runtime::Runtime,
    ) {
        replied_with(
            cx,
            json!([
                { "id": "u", "role": "user", "text": "Go on then" },
                { "id": "a", "role": "assistant", "text": REPLY }
            ]),
        )
    }

    fn replied_with(
        cx: &mut TestAppContext,
        blocks: serde_json::Value,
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
            let history = cx.new(super::super::TurnHistory::new);
            history.update(cx, |history, cx| history.show(&view, cx));
            Host { view, history }
        });
        let view = host.read_with(cx, |host, _| host.view.clone());
        let snapshot: Result<Step<SessionTopic>, CommandError> = Ok(Step::Snapshot {
            data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
                "createdAt": 0, "updatedAt": 0,
                "session": {
                    "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                    "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                    "blocks": blocks
                }
            }}))
            .expect("a session snapshot"),
            cursor: "c1".into(),
        });
        view.update(cx, |view, cx| view.step(snapshot, cx));
        cx.run_until_parked();
        (view, cx, runtime)
    }

    fn select_reply(cx: &mut VisualTestContext) {
        let reply = cx.debug_bounds("reply-a").expect("the reply is drawn");
        let from = point(reply.left() + px(17.), reply.top() + px(18.));
        let to = point(reply.right() - px(2.), reply.bottom() - px(8.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn add_to_chat_quotes_the_selected_reply_text_into_the_composer(cx: &mut TestAppContext) {
        let (view, cx, _runtime) = replied(cx);
        select_reply(cx);
        let selected = view.read_with(cx, |view, _| view.selected_text());
        assert_eq!(
            selected.as_deref(),
            Some("Hello café world.\nSecond paragraph.")
        );
        click(cx, "transcript-selection-chat");
        let draft = view.read_with(cx, |view, cx| view.composer.read(cx).draft(cx));
        assert_eq!(
            draft.map(|draft| draft.text).as_deref(),
            Some("> Hello café world.\n> Second paragraph.\n\n")
        );
        assert!(view.read_with(cx, |view, _| view.selected_text()).is_none());
        assert!(cx.debug_bounds("transcript-selection-chat").is_none());
    }

    #[gpui::test]
    fn a_file_reference_menu_opens_the_resolved_file_and_copies_both_paths(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _runtime) = replied_with(
            cx,
            json!([
                { "id": "u", "role": "user", "text": "Go on then" },
                { "id": "a", "role": "assistant", "text": "[source](src/main.rs#L3)" }
            ]),
        );
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::super::SessionEvent, _| {
                heard.borrow_mut().push(event.clone());
            })
            .detach();
        });
        for (item, expected) in [
            (4, Some("/work/atlas/src/main.rs")),
            (5, Some("src/main.rs")),
            (0, None),
        ] {
            let reply = cx.debug_bounds("reply-a").expect("reply");
            cx.simulate_mouse_down(
                point(reply.left() + px(20.), reply.top() + px(18.)),
                MouseButton::Right,
                Modifiers::none(),
            );
            cx.run_until_parked();
            assert!(
                cx.debug_bounds("transcript-file-menu-item-6").is_none(),
                "the transcript menu has no Copy File Name action"
            );
            click(
                cx,
                Box::leak(format!("transcript-file-menu-item-{item}").into_boxed_str()),
            );
            if let Some(expected) = expected {
                assert_eq!(
                    cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
                        .as_deref(),
                    Some(expected)
                );
            }
        }
        assert!(events.borrow().iter().any(|event| matches!(event, super::super::SessionEvent::OpenFile(path) if path.path == "/work/atlas/src/main.rs" && path.line == Some(3))));
    }

    #[gpui::test]
    fn a_worktree_file_reference_opens_the_checkout_path(cx: &mut TestAppContext) {
        let (view, cx, _runtime) = replied_with(
            cx,
            json!([
                {"id":"u", "role":"user", "text":"Go on then"},
                {"id":"a", "role":"assistant", "text":"[source](src/main.rs#L3)\n\n```3:3:src/main.rs\nfn main() {}\n```"}
            ]),
        );
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &super::super::SessionEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        view.update(cx, |view, cx| {
            let mut host = view.live.value().expect("session").clone();
            host.session.worktree_cwd = Some("/work/atlas-checkout".into());
            view.seed(host, cx);
        });
        cx.run_until_parked();
        let reply = cx.debug_bounds("reply-a").expect("reply");
        cx.simulate_mouse_down(
            point(reply.left() + px(20.), reply.top() + px(18.)),
            MouseButton::Right,
            Modifiers::none(),
        );
        cx.run_until_parked();
        click(cx, "transcript-file-menu-item-0");
        click(cx, "markdown-code-path");
        assert_eq!(
            events.borrow().len(),
            2,
            "the file menu and code fence both open"
        );
        assert!(events.borrow().iter().all(|event| matches!(event, super::super::SessionEvent::OpenFile(path) if path.path == "/work/atlas-checkout/src/main.rs" && path.line == Some(3))), "file references resolve against the execution checkout: {:?}", events.borrow());
    }

    #[gpui::test]
    fn replies_draw_embedded_images_but_never_fetch_remote_images(cx: &mut TestAppContext) {
        let (_, cx, _runtime) = replied_with(
            cx,
            json!([
                { "id": "u", "role": "user", "text": "Go on then" },
                { "id": "a", "role": "assistant", "text": "![local](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/l5sAAAAASUVORK5CYII=)\n\n![remote](https://example.test/image.png)" }
            ]),
        );
        assert!(cx.debug_bounds("reply-inline-image").is_some());
        let remote = gpui::Resource::Uri(gpui::SharedUri::from("https://example.test/image.png"));
        cx.update(|_, cx| assert!(!cx.has_asset::<minicode_ui::photos::ImageResource>(&remote)));
    }

    #[gpui::test]
    fn a_streaming_reply_can_be_selected_and_quoted(cx: &mut TestAppContext) {
        let (view, cx, _runtime) = replied_with(
            cx,
            json!([
                { "id": "u", "role": "user", "text": "Go on then", "turn": { "runId": "run", "state": "running", "dispatchedAt": 1 } },
                { "id": "a", "role": "assistant", "text": "Hello café world.\n\nSecond paragraph.", "streaming": true }
            ]),
        );
        select_reply(cx);
        assert_eq!(
            view.read_with(cx, |view, _| view.selected_text())
                .as_deref(),
            Some("Hello café world.\nSecond paragraph.")
        );
        view.update(cx, |view, cx| {
            let mut host = view.live.value().expect("streaming snapshot").clone();
            if let super::super::Block::Assistant(reply) =
                std::sync::Arc::make_mut(host.session.blocks.last_mut().expect("reply"))
            {
                reply.text.push_str("\n\nMore words arriving later.");
            }
            view.seed(host, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view.selected_text())
                .as_deref(),
            Some("Hello café world.\nSecond paragraph."),
            "streaming relayout keeps the selected range"
        );
        click(cx, "transcript-selection-chat");
        assert_eq!(
            view.read_with(cx, |view, cx| view.composer.read(cx).draft(cx))
                .map(|draft| draft.text)
                .as_deref(),
            Some("> Hello café world.\n> Second paragraph.\n\n")
        );
    }

    #[gpui::test]
    fn an_opened_thoughts_text_can_be_selected(cx: &mut TestAppContext) {
        let (view, cx, _runtime) = replied_with(
            cx,
            json!([
                { "id": "u", "role": "user", "text": "Go on then", "durationMs": 9000,
                  "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
                { "id": "r", "role": "reasoning", "text": "Checking the tokens.\n\nThe dark palette has no accent yet." },
                { "id": "t", "role": "tool", "title": "Read", "kind": "read", "status": "completed",
                  "preview": { "kind": "read", "path": "/work/atlas/theme.ts" } },
                { "id": "a", "role": "assistant", "text": "Done." }
            ]),
        );
        cx.run_until_parked();
        click(cx, "worked-for-agent:u");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        click(cx, "phase-r");
        click(cx, "row-r");
        let opened = cx.debug_bounds("row-r-open").expect("the thought opens");
        let from = point(opened.left() + px(1.), opened.top() + px(10.));
        let to = point(opened.right() - px(2.), opened.bottom() - px(20.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let selected = view.read_with(cx, |view, _| view.selected_text());
        assert!(
            selected
                .as_deref()
                .is_some_and(|text| text.contains("Checking the tokens.")
                    && text.contains("palette has no accent")),
            "{selected:?}"
        );
    }

    #[gpui::test]
    fn a_prompt_can_be_selected_and_quoted_like_a_reply(cx: &mut TestAppContext) {
        let (view, cx, _runtime) = replied(cx);
        let prompt = cx.debug_bounds("user-u").expect("the prompt text is drawn");
        let from = point(prompt.left() + px(1.), prompt.center().y);
        let to = point(prompt.right() + px(20.), prompt.center().y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view.selected_text())
                .as_deref(),
            Some("Go on then")
        );
        click(cx, "transcript-selection-chat");
        let draft = view.read_with(cx, |view, cx| view.composer.read(cx).draft(cx));
        assert_eq!(
            draft.map(|draft| draft.text).as_deref(),
            Some("> Go on then\n\n")
        );
    }

    #[gpui::test]
    fn a_note_that_fails_to_save_keeps_the_menu_and_says_why(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx, _runtime) = replied(cx);
        select_reply(cx);
        click(cx, "transcript-selection-note");
        let error = view.read_with(cx, |view, _| view.selection_error().map(str::to_owned));
        assert!(error.is_some(), "the refusal is kept for the menu");
        assert!(cx.debug_bounds("transcript-selection-note").is_some());
        assert!(view.read_with(cx, |view, _| view.selected_text()).is_some());
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |view, _| view.selected_text()).is_none());
        select_reply(cx);
        assert!(
            view.read_with(cx, |view, _| view.selection_error().is_none()),
            "a new selection starts without the last refusal"
        );
    }

    #[test]
    fn a_selection_reaches_the_composer_as_a_quote() {
        assert_eq!(
            selection_quote("  first\r\n\nsecond  "),
            "> first\n>\n> second"
        );
    }
}
