use std::cell::Cell;

use gpui::{
    AnyElement, KeyDownEvent, ListOffset, ListState, Pixels, Role, StyleRefinement, WeakEntity,
};
use minicode_ui::a11y::Named;
use minicode_ui::focus::ButtonFocus;

use super::*;
use crate::overview::side_panel::{self, Sash, SidePanel};
use crate::overview::tool;
use crate::transcript::CLOSE_HISTORY;

pub const TURN_HISTORY: &str = "turn-history";
const RESIZE: Sash = Sash {
    id: "turn-history-resize",
    label: "Resize turn history",
};

pub(super) fn wire(transcript: &mut Transcript, cx: &mut Context<SessionView>) {
    let view = cx.weak_entity();
    transcript.set_open_history(Rc::new(move |turn_id, opener, _, cx| {
        let _ = view.update(cx, |view, cx| view.toggle_history(turn_id, opener, cx));
    }));
}

impl SessionView {
    pub(super) fn toggle_history(
        &mut self,
        turn_id: &str,
        opener: ButtonFocus,
        cx: &mut Context<Self>,
    ) {
        let open = self.transcript.toggle_history(turn_id, opener);
        if open {
            self.follow_history(cx);
        }
        cx.emit(SessionEvent::TurnHistory { open, focus: open });
        cx.notify();
    }

    fn follow_history(&self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        minicode_ui::list::after_scroll(self.transcript.history_feed().state(), move |cx| {
            let _ = view.update(cx, |view, _| view.transcript.history_feed().resume_at_end());
        });
    }

    pub(super) fn find_in_history(&mut self, block_id: &str, cx: &mut Context<Self>) -> bool {
        let shown = self.transcript.history_turn().map(str::to_owned);
        let Some(row) = self.transcript.find_in_history(block_id) else {
            return false;
        };
        if self.transcript.history_turn() != shown.as_deref() {
            self.follow_history(cx);
            cx.emit(SessionEvent::TurnHistory {
                open: true,
                focus: false,
            });
        }
        let state = self.transcript.history_feed().state();
        state.pause_following_tail();
        state.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
        true
    }

    pub fn history_open(&self) -> bool {
        self.transcript.history_turn().is_some()
    }

    pub fn close_history(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.transcript.close_history() {
            return false;
        }
        cx.emit(SessionEvent::TurnHistory {
            open: false,
            focus: false,
        });
        cx.notify();
        true
    }

    pub fn dismiss_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opener = self.transcript.history_opener();
        if !self.close_history(cx) {
            return;
        }
        match opener {
            Some(opener) => opener.focus(window, cx),
            None if self.find.open => window.focus(&self.find.field.focus_handle(cx), cx),
            None => window.focus(&self.composer.focus_handle(cx), cx),
        }
    }

    pub(super) fn history_synced(&mut self, cx: &mut Context<Self>) {
        if self.history_open() && !self.transcript.sync_history() {
            self.close_history(cx);
        }
    }

    fn render_history(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let index = self.transcript.history_index()?;
        if let Some(top) = self.transcript.take_found_scroll() {
            scroll_to_found(self.transcript.history_feed().state().clone(), top, window);
        }
        let ticked = self.ticked(index, window, cx);
        let reconnecting = matches!(
            self.machine.status(cx),
            Some(minicode_connection::link::MachineStatus::Reconnecting { .. })
        );
        let now = cx.background_executor().now();
        let title = self
            .transcript
            .history_title(ticked.as_ref(), theme, now, reconnecting);
        let theme = *theme;
        let look = reply_look(&theme, cx);
        let find = self.find.paint(&theme, &self.find_query(cx));
        let shown_tasks = self.pins.read(cx).shown_tasks().map(str::to_owned);
        let actions = self.reply_actions(cx);
        let rows = list(
            self.transcript.history_feed().state().clone(),
            cx.processor(move |view, row, window, cx| {
                let native_ticked = view
                    .transcript
                    .history_row_turn(row)
                    .map(|index| view.native_ticked(index, window, cx))
                    .unwrap_or_default();
                let photos = files_look(&theme, photo_box(window.viewport_size()));
                view.transcript.render_history_row(
                    row,
                    &Paint {
                        live_height: live_window_height(window.viewport_size().height),
                        owner: cx.entity_id(),
                        now: cx.background_executor().now(),
                        theme: &theme,
                        look: &look,
                        actions: &actions,
                        clock: &view.clock,
                        ticked: None,
                        native_ticked: &native_ticked,
                        photos: &photos,
                        editing: false,
                        find: find.as_ref(),
                        layout: view.chat.layout,
                        anchor: None,
                        rise: None,
                        user_accent: false,
                        reconnecting: false,
                        history: true,
                        appear: false,
                        shown_tasks: shown_tasks.as_deref(),
                    },
                )
            }),
        );
        let body = div()
            .debug_selector(|| format!("{TURN_HISTORY}-body"))
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .child(rows.flex_1().min_w_0().h_full())
            .child(self.transcript.history_feed().scrollbar())
            .into_any_element();
        Some((title, body))
    }
}

fn scroll_to_found(state: ListState, top: Rc<Cell<Option<Pixels>>>, window: &Window) {
    window.on_next_frame(move |window, _| {
        if let Some(top) = top.get() {
            state.scroll_by(top - state.viewport_bounds().top() - FIND_INSET);
            window.refresh();
        }
    });
}

pub struct TurnHistory {
    view: Option<WeakEntity<SessionView>>,
    panel: SidePanel,
    focus: FocusHandle,
}

impl TurnHistory {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            view: None,
            panel: SidePanel::default(),
            focus: cx.focus_handle(),
        }
    }

    pub fn show(&mut self, view: &Entity<SessionView>, cx: &mut Context<Self>) {
        self.view = Some(view.downgrade());
        cx.notify();
    }

    pub fn shows(&self, view: &Entity<SessionView>) -> bool {
        self.view
            .as_ref()
            .is_some_and(|shown| shown.entity_id() == view.entity_id())
    }

    pub fn share_room(&mut self, room: side_panel::PaneRoom) {
        self.panel.share_room(room);
    }

    pub fn slot(&self, window: &Window) -> StyleRefinement {
        let placement = self.panel.placement(window);
        let slot = StyleRefinement::default()
            .w(placement.width)
            .h_full()
            .flex_none();
        if placement.overlay {
            slot.absolute().top_0().bottom_0().right_0()
        } else {
            slot.relative()
        }
    }
}

impl Focusable for TurnHistory {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn panel_of(history: &mut TurnHistory) -> &mut SidePanel {
    &mut history.panel
}

impl Render for TurnHistory {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let Some(view) = self.view.as_ref().and_then(WeakEntity::upgrade) else {
            return div().into_any_element();
        };
        let Some((title, body)) =
            view.update(cx, |view, cx| view.render_history(&theme, window, cx))
        else {
            return div().into_any_element();
        };
        let closer = view.downgrade();
        let close = tool("turn-history-close", HugeIcon::X, CLOSE_HISTORY).on_click(
            move |_, window, cx| {
                let _ = closer.update(cx, |view, cx| view.dismiss_history(window, cx));
            },
        );
        let escaper = view.downgrade();
        let panel = self
            .panel
            .frame(RESIZE, &theme, window, cx, panel_of)
            .id(TURN_HISTORY)
            .debug_selector(|| TURN_HISTORY.to_owned())
            .named(Role::Group, "Turn history")
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    let _ = escaper.update(cx, |view, cx| view.dismiss_history(window, cx));
                }
            })
            .child(side_panel::header(
                title,
                side_panel::actions().child(close),
                &theme,
            ))
            .child(body);
        minicode_ui::orb::layer_root(panel).into_any_element()
    }
}
