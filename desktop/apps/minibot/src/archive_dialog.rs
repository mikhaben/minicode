use std::time::Instant;

use gpui::{
    AnyWindowHandle, Context, Entity, FocusHandle, IntoElement, ParentElement, Render,
    Subscription, Task, Window, div, prelude::*,
};
use minicode_theme::MiniTokens;
use minicode_ui::minibot_tokens;
use minicode_ui::modal::{self, Modal, Motion, Phase};

use crate::live::{ARCHIVE, Live, RequestOutcome, SESSION_WORKING};
use crate::states::Click;
use minibot_native::settings::dialog;

const ARCHIVE_TITLE: &str = "Archive this conversation?";
const ARCHIVE_BODY: &str =
    "This archives the conversation and its attached descendants on this machine.";
const ARCHIVE_CHILD_BODY: &str = "This archives this attached child and its descendants.";
const ARCHIVE_YES: &str = "Archive";
const STOP_TITLE: &str = "Stop and archive?";
const STOP_BODY: &str =
    "This conversation or an agent under it is still working. It stops first, then archives.";
const STOP_YES: &str = "Stop and archive";
const CANCEL: &str = "Cancel";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Archive,
    StopToo,
}

struct Shown {
    step: Step,
    phase: Phase,
    since: Instant,
}

pub struct ArchiveDialog {
    live: Entity<Live>,
    shown: Option<Shown>,
    focus: minicode_ui::modal::ModalFocus,
    opener: Option<FocusHandle>,
    window: Option<AnyWindowHandle>,
    on_archived: Option<Click>,
    asked: bool,
    leave: Option<Task<()>>,
    _live: Subscription,
}

impl ArchiveDialog {
    pub fn new(live: Entity<Live>, cx: &mut Context<ArchiveDialog>) -> ArchiveDialog {
        let observed = cx.observe(&live, |dialog, _, cx| dialog.follow(cx));
        ArchiveDialog {
            live,
            shown: None,
            focus: minicode_ui::modal::ModalFocus::new(cx),
            opener: None,
            window: None,
            on_archived: None,
            asked: false,
            leave: None,
            _live: observed,
        }
    }

    pub fn set_on_archived(&mut self, archived: Click) {
        self.on_archived = Some(archived);
    }

    pub fn is_open(&self) -> bool {
        self.shown.is_some()
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<ArchiveDialog>) {
        self.asked = false;
        self.show(Step::Archive, window, cx);
    }

    fn show(&mut self, step: Step, window: &mut Window, cx: &mut Context<ArchiveDialog>) {
        self.leave = None;
        self.opener = window.focused(cx);
        self.window = Some(window.window_handle());
        self.shown = Some(Shown {
            step,
            phase: Phase::Entering,
            since: cx.background_executor().now(),
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<ArchiveDialog>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.phase == Phase::Leaving {
            return;
        }
        shown.phase = Phase::Leaving;
        shown.since = cx.background_executor().now();
        if let Some(opener) = self.opener.take() {
            window.focus(&opener, cx);
        }
        let leave = modal::transition(Motion::Fade, cx);
        self.leave = Some(cx.spawn(async move |dialog, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = dialog.update(cx, |dialog, cx| {
                dialog.shown = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<ArchiveDialog>) {
        let Some(shown) = &self.shown else { return };
        let stop = shown.step == Step::StopToo;
        self.asked = true;
        self.close(window, cx);
        self.live.update(cx, |live, cx| live.archive(stop, cx));
    }

    fn follow(&mut self, cx: &mut Context<ArchiveDialog>) {
        if !self.asked {
            return;
        }
        let outcome = self.live.read(cx).requests.get(ARCHIVE).cloned();
        let Some(window) = self.window else { return };
        match outcome {
            Some(RequestOutcome::Refused(reason)) if reason == SESSION_WORKING => {
                self.asked = false;
                let this = cx.entity();
                cx.defer(move |cx| {
                    let _closed = window.update(cx, |_, window, cx| {
                        this.update(cx, |dialog, cx| dialog.show(Step::StopToo, window, cx))
                    });
                });
            }
            Some(RequestOutcome::Accepted) => {
                self.asked = false;
                if let Some(archived) = self.on_archived.clone() {
                    cx.defer(move |cx| {
                        let _closed = window.update(cx, |_, window, cx| archived(window, cx));
                    });
                }
            }
            _ => {}
        }
    }

    fn card(&self, t: &MiniTokens, step: Step, cx: &mut Context<ArchiveDialog>) -> dialog::Card {
        let child = self
            .live
            .read(cx)
            .home
            .as_ref()
            .is_some_and(|home| home.session.parent_session_id.is_some());
        let (title, body, yes, danger) = match step {
            Step::Archive => (
                ARCHIVE_TITLE,
                if child {
                    ARCHIVE_CHILD_BODY
                } else {
                    ARCHIVE_BODY
                },
                ARCHIVE_YES,
                false,
            ),
            Step::StopToo => (STOP_TITLE, STOP_BODY, STOP_YES, true),
        };
        dialog::card("archive-dialog", title, t)
            .child(dialog::body(body, t))
            .child(
                dialog::acts()
                    .child(
                        dialog::act("archive-cancel", CANCEL, dialog::Act::Cancel, t).on_click(
                            cx.listener(|dialog, _, window, cx| dialog.close(window, cx)),
                        ),
                    )
                    .child(
                        dialog::act(
                            "archive-confirm",
                            yes,
                            if danger {
                                dialog::Act::Danger
                            } else {
                                dialog::Act::Yes
                            },
                            t,
                        )
                        .on_click(cx.listener(|dialog, _, window, cx| dialog.confirm(window, cx))),
                    ),
            )
    }
}

impl Render for ArchiveDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let t = minibot_tokens(cx).clone();
        let settings = Modal {
            id: "archive".into(),
            scrim: t.dialog_backdrop,
            ease: t.ease,
            motion: Motion::Fade,
            blur: None,
            phase: shown.phase,
            opening: 0,
        };
        let step = shown.step;
        let card = self.card(&t, step, cx);
        let this = cx.weak_entity();
        dialog::modal(
            card,
            dialog::Shown {
                modal: settings,
                focus: &self.focus,
                trap: "archive-trap",
            },
            window,
            cx,
            move |window, cx| {
                let _gone = this.update(cx, |dialog, cx| dialog.close(window, cx));
            },
        )
        .into_any_element()
    }
}
