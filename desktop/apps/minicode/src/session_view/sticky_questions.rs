use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Entity, FontWeight, ListSizingBehavior, Pixels, Role, Subscription,
    Window, div, list, prelude::*, px,
};
use minicode_app_client::rules::questions::QuestionAnswer;
use minicode_connection::minicode_protocol::sessions::{
    PendingQuestion, RequestId, UserQuestion, UserQuestionOption,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::list::{Row, RowList};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::redraw::redraw_next_frame;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

use super::SessionView;
use crate::pins::{NoteKind, PinAction, PinCall, SessionNote, choices};
use crate::question_form::{QuestionForm, QuestionFormEvent};

pub const SESSION_QUESTIONS: &str = "session-questions";
pub const STICKY_QUESTIONS_ERROR: &str = "sticky-questions-error";
pub const STICKY_QUESTIONS_RETRY: &str = "sticky-questions-retry";

const STICKY_REQUEST_PREFIX: &str = "sticky-note:";
const DECISION_APPROVE_ID: &str = "approve";
const DECISION_APPROVE_LABEL: &str = "Approve";
const CHOICE_PREFIX: &str = "choice-";
const STACK_OVERDRAW: f32 = 120.;
const STACK_SHARE: f32 = 0.65;
const MIN_FEED_ROOM: f32 = 84.;
const MIN_STACK_CAP: f32 = 56.;
const ERROR_OUTER_PAD: f32 = 6.;
const ERROR_PAD_X: f32 = 12.;
const ERROR_PAD_Y: f32 = 8.;
const ERROR_GAP: f32 = 8.;
const ERROR_TEXT: TextStep = PX_12;
const RETRY_HEIGHT: f32 = 24.;
const RETRY_PAD_X: f32 = 8.;

pub(super) struct StickyQuestionCard {
    note_id: String,
    kind: NoteKind,
    choices: Vec<String>,
    form: Entity<QuestionForm>,
    _events: Subscription,
    _observe: Subscription,
}

pub(super) struct StickyQuestionsState {
    cards: Vec<StickyQuestionCard>,
    answered_notes_synced: Option<(u64, bool)>,
    list: RowList<String>,
    slot: AnchorSlot,
    cap: Option<Pixels>,
}

impl Default for StickyQuestionsState {
    fn default() -> Self {
        Self {
            cards: Vec::new(),
            answered_notes_synced: None,
            list: RowList::new(px(STACK_OVERDRAW)),
            slot: AnchorSlot::default(),
            cap: None,
        }
    }
}

pub fn sticky_request_id(note_id: &str) -> String {
    format!("{STICKY_REQUEST_PREFIX}{note_id}")
}

pub fn sticky_note_to_prompt(note: &SessionNote) -> PendingQuestion {
    let (title, options) = match note.kind {
        NoteKind::Decision => (
            "Decision",
            vec![UserQuestionOption {
                id: DECISION_APPROVE_ID.to_owned(),
                label: DECISION_APPROVE_LABEL.to_owned(),
                description: None,
            }],
        ),
        _ => (
            "Question",
            choices(note)
                .iter()
                .enumerate()
                .map(|(index, choice)| UserQuestionOption {
                    id: format!("{CHOICE_PREFIX}{index}"),
                    label: choice.clone(),
                    description: None,
                })
                .collect(),
        ),
    };
    PendingQuestion {
        request_id: RequestId(sticky_request_id(&note.id)),
        title: Some(title.to_owned()),
        questions: vec![UserQuestion {
            id: note.id.clone(),
            header: Some(title.to_owned()),
            prompt: note.text.clone(),
            multi_select: false,
            allow_custom: true,
            options,
        }],
        auto_resolve_at: None,
    }
}

pub fn sticky_answer_to_call(
    note_id: &str,
    kind: NoteKind,
    note_choices: &[String],
    answer: &QuestionAnswer<DraftFile>,
) -> Option<PinCall> {
    match answer {
        QuestionAnswer::Skipped => Some(PinCall::Dismiss {
            note_id: note_id.to_owned(),
        }),
        QuestionAnswer::Answered {
            answers, custom, ..
        } => {
            let custom_text = custom
                .get(note_id)
                .map(|text| text.trim())
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            match kind {
                NoteKind::Question => {
                    if let Some(text) = custom_text {
                        return Some(PinCall::Respond {
                            note_id: note_id.to_owned(),
                            action: PinAction::Answer,
                            text: Some(text),
                        });
                    }
                    let chosen = answers.get(note_id)?.first()?;
                    let index = chosen.strip_prefix(CHOICE_PREFIX)?.parse::<usize>().ok()?;
                    let text = note_choices.get(index)?.clone();
                    Some(PinCall::Respond {
                        note_id: note_id.to_owned(),
                        action: PinAction::Answer,
                        text: Some(text),
                    })
                }
                NoteKind::Decision => {
                    if let Some(text) = custom_text {
                        return Some(PinCall::Respond {
                            note_id: note_id.to_owned(),
                            action: PinAction::Change,
                            text: Some(text),
                        });
                    }
                    let approved = answers
                        .get(note_id)
                        .is_some_and(|ids| ids.iter().any(|id| id == DECISION_APPROVE_ID));
                    approved.then(|| PinCall::Respond {
                        note_id: note_id.to_owned(),
                        action: PinAction::Approve,
                        text: None,
                    })
                }
                NoteKind::Note | NoteKind::Unknown => None,
            }
        }
    }
}

pub(crate) fn sticky_questions_cap(pane_h: f32, other_dock_h: f32) -> Option<f32> {
    let available = pane_h - other_dock_h;
    if available <= 0. {
        return None;
    }
    let feed_safe = (available - MIN_FEED_ROOM).max(available * 0.5);
    let share = (available * STACK_SHARE).min(feed_safe).floor();
    Some(share.max(MIN_STACK_CAP.min(available)).min(available))
}

pub(crate) fn stacked_card_cap(outer_cap: Pixels) -> Pixels {
    outer_cap.max(px(crate::question_form::MIN_CAP))
}

impl SessionView {
    pub(super) fn sticky_question_forms(&self) -> Vec<Entity<QuestionForm>> {
        self.sticky_questions
            .cards
            .iter()
            .map(|card| card.form.clone())
            .collect()
    }

    pub(super) fn sync_sticky_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_older = self.history_has_older();
        let (feed_error, open_notes, notes_to_sync) = {
            let pins = self.pins.read(cx);
            let stamp = (pins.notes_generation(), has_older);
            let changed = self.sticky_questions.answered_notes_synced != Some(stamp);
            (
                pins.feed_error().is_some(),
                pins.open_feed_notes(),
                changed.then(|| (stamp, pins.notes().to_vec())),
            )
        };
        if let Some((stamp, notes)) = notes_to_sync {
            self.sticky_questions.answered_notes_synced = Some(stamp);
            self.transcript.set_answered_notes(&notes, has_older);
        }
        if feed_error {
            for card in &self.sticky_questions.cards {
                card.form.update(cx, |form, cx| form.set_disabled(true, cx));
            }
            return;
        }
        let mut kept = std::mem::take(&mut self.sticky_questions.cards);
        for note in open_notes {
            let prompt = sticky_note_to_prompt(&note);
            let note_choices = choices(&note).to_vec();
            let pending = self.pins.read(cx).is_pending(&note.id);
            let error = self.pins.read(cx).note_error(&note.id).map(str::to_owned);
            let card = match kept.iter().position(|card| card.note_id == note.id) {
                Some(at) => {
                    let mut card = kept.remove(at);
                    card.kind = note.kind;
                    card.choices = note_choices;
                    card.form.update(cx, |form, cx| {
                        form.set_prompt(prompt, cx);
                        form.set_disabled(false, cx);
                        form.set_pending(pending, cx);
                        form.set_error(error, cx);
                    });
                    card
                }
                None => self.new_sticky_question_card(note, pending, error, window, cx),
            };
            self.sticky_questions.cards.push(card);
        }
    }

    fn new_sticky_question_card(
        &self,
        note: SessionNote,
        pending: bool,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> StickyQuestionCard {
        let prompt = sticky_note_to_prompt(&note);
        let note_choices = choices(&note).to_vec();
        let (pane, dock) = (self.pane_slot.clone(), self.dock_slot.clone());
        let (kinds, labels) = {
            let (_, kinds, labels) = self.composer.read(cx).vocabulary(cx);
            (kinds.clone(), labels.clone())
        };
        let is_decision = note.kind == NoteKind::Decision;
        let form = cx.new(|cx| {
            let mut form = QuestionForm::new(prompt, pane, dock, cx);
            form.configure_sticky(is_decision, cx);
            form.set_vocabulary(kinds, labels, cx);
            form.set_pending(pending, cx);
            form.set_error(error, cx);
            form
        });
        let note_id = note.id.clone();
        let events = cx.subscribe_in(&form, window, move |view, _, event, _, cx| {
            if let QuestionFormEvent::Answer(answer) = event {
                view.answer_sticky_question(&note_id, answer, cx);
            }
        });
        let observe = cx.observe(&form, |_, _, cx| cx.notify());
        StickyQuestionCard {
            note_id: note.id,
            kind: note.kind,
            choices: note_choices,
            form,
            _events: events,
            _observe: observe,
        }
    }

    fn answer_sticky_question(
        &mut self,
        note_id: &str,
        answer: &QuestionAnswer<DraftFile>,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self
            .sticky_questions
            .cards
            .iter()
            .find(|card| card.note_id == note_id)
        else {
            return;
        };
        let Some(call) = sticky_answer_to_call(note_id, card.kind, &card.choices, answer) else {
            return;
        };
        self.pins.update(cx, |pins, cx| pins.send(call, cx));
    }

    fn follow_questions_cap(&mut self, window: &Window) -> Option<Pixels> {
        let pane = self.pane_slot.bounds()?;
        let dock = self.dock_slot.bounds()?;
        let slot_h = self
            .sticky_questions
            .slot
            .bounds()
            .map_or(px(0.), |bounds| bounds.size.height);
        let other_dock_h = (dock.size.height - slot_h).max(px(0.));
        if let Some(cap) =
            sticky_questions_cap(f32::from(pane.size.height), f32::from(other_dock_h)).map(px)
            && self.sticky_questions.cap != Some(cap)
        {
            self.sticky_questions.cap = Some(cap);
            redraw_next_frame(window);
        }
        self.sticky_questions.cap
    }

    fn render_sticky_feed_error(
        &self,
        error: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (bg, hover, ink) = (theme.fill_hover, theme.fill_selected, theme.text_secondary);
        div()
            .px(px(ERROR_OUTER_PAD))
            .pb(px(ERROR_OUTER_PAD))
            .child(
                div()
                    .id(STICKY_QUESTIONS_ERROR)
                    .debug_selector(|| STICKY_QUESTIONS_ERROR.to_owned())
                    .role(Role::Alert)
                    .flex()
                    .items_center()
                    .gap(px(ERROR_GAP))
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.needs_line)
                    .bg(theme.fill_subtle)
                    .px(px(ERROR_PAD_X))
                    .py(px(ERROR_PAD_Y))
                    .text_step(ERROR_TEXT)
                    .text_color(theme.failed)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(format!("Sticky notes unavailable. {error}")),
                    )
                    .child(
                        div()
                            .id(STICKY_QUESTIONS_RETRY)
                            .debug_selector(|| STICKY_QUESTIONS_RETRY.to_owned())
                            .named(Role::Button, "Retry")
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(RETRY_HEIGHT))
                            .px(px(RETRY_PAD_X))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(bg)
                            .text_step(ERROR_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink)
                            .reachable(minicode_outline(theme))
                            .cursor_pointer()
                            .hover(move |button| button.bg(hover))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.pins.update(cx, |pins, cx| pins.retry(cx));
                            }))
                            .child("Retry"),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_sticky_questions(
        &mut self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let feed_error = self.pins.read(cx).feed_error().map(str::to_owned);
        let mut seen_owners = HashSet::new();
        let mut forms: Vec<(String, Entity<QuestionForm>, Option<String>)> = self
            .requests
            .iter()
            .filter_map(|card| match &card.shown {
                super::Shown::Question(form) => {
                    let req_id = &form.read(cx).prompt().request_id.0;
                    match &card.owner {
                        None => Some((format!("native:{req_id}"), form.clone(), None)),
                        Some(owner) => {
                            let agent_selector = (!self.owner_has_approval(owner)
                                && seen_owners.insert(owner.clone()))
                            .then(|| format!("agent-request-{owner}"));
                            Some((
                                format!("agent:{owner}:{req_id}"),
                                form.clone(),
                                agent_selector,
                            ))
                        }
                    }
                }
                super::Shown::Actions(_) => None,
            })
            .collect();
        let show_sticky_error = feed_error.is_some() && !self.sticky_questions.cards.is_empty();
        if feed_error.is_none() {
            for card in &self.sticky_questions.cards {
                forms.push((format!("sticky:{}", card.note_id), card.form.clone(), None));
            }
        }
        if forms.is_empty() && !show_sticky_error {
            return None;
        }
        let multi = forms.len() > 1 || (show_sticky_error && !forms.is_empty());
        let cap = if multi {
            self.follow_questions_cap(window)
        } else {
            None
        };
        let card_cap = cap.map(stacked_card_cap);
        for (_, form, _) in &forms {
            form.update(cx, |form, cx| form.set_max_height(card_cap, cx));
        }
        let wrap_form = |form: Entity<QuestionForm>, selector: Option<String>| match selector {
            Some(selector) => div()
                .debug_selector(move || selector.clone())
                .child(form)
                .into_any_element(),
            None => form.into_any_element(),
        };
        if !multi {
            let content = if let Some((_, form, selector)) = forms.into_iter().next() {
                wrap_form(form, selector)
            } else {
                self.render_sticky_feed_error(feed_error.as_deref().unwrap_or_default(), theme, cx)
            };
            return Some(
                div()
                    .debug_selector(|| SESSION_QUESTIONS.to_owned())
                    .relative()
                    .flex()
                    .flex_col()
                    .child(self.sticky_questions.slot.probe())
                    .child(content)
                    .into_any_element(),
            );
        }
        let rows: Vec<Row<String>> = forms
            .iter()
            .map(|(key, form, _)| Row {
                key: key.clone(),
                signature: form.read(cx).layout_signature(cx),
            })
            .collect();
        self.sticky_questions.list.sync(rows);
        let cards: Vec<(Entity<QuestionForm>, Option<String>)> = forms
            .into_iter()
            .map(|(_, form, selector)| (form, selector))
            .collect();
        let error_banner = show_sticky_error.then(|| {
            self.render_sticky_feed_error(feed_error.as_deref().unwrap_or_default(), theme, cx)
        });
        let stacked = div()
            .relative()
            .w_full()
            .child(
                list(
                    self.sticky_questions.list.state().clone(),
                    move |index, _, _| {
                        let (form, selector) = &cards[index];
                        wrap_form(form.clone(), selector.clone())
                    },
                )
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .w_full()
                .when_some(cap, |list, cap| list.max_h(cap)),
            )
            .child(self.sticky_questions.list.scrollbar());
        Some(
            div()
                .debug_selector(|| SESSION_QUESTIONS.to_owned())
                .relative()
                .flex()
                .flex_col()
                .child(self.sticky_questions.slot.probe())
                .children(error_banner)
                .child(stacked)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn note(id: &str, kind: &str, choices: Option<Vec<&str>>) -> SessionNote {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "sessionId": "s-1",
            "kind": kind,
            "text": "Keep CSV export?",
            "choices": choices,
            "state": "open",
            "createdAt": 1
        }))
        .expect("synthetic note")
    }

    #[test]
    fn sticky_questions_cap_keeps_composer_and_feed_room_in_short_windows() {
        assert_eq!(sticky_questions_cap(900., 120.), Some(506.));
        assert_eq!(sticky_questions_cap(440., 120.), Some(208.));
        assert_eq!(sticky_questions_cap(120., 120.), None);
        assert_eq!(
            stacked_card_cap(px(80.)),
            px(crate::question_form::MIN_CAP),
            "tight outer scroll viewport still grants each card QuestionForm's floor"
        );
        assert_eq!(
            stacked_card_cap(px(320.)),
            px(320.),
            "roomy outer viewport passes through to individual cards"
        );
    }

    #[test]
    fn sticky_answer_maps_choices_free_text_decisions_and_dismiss_to_pin_calls() {
        let q = note("q1", "question", Some(vec!["Keep it", "Drop it"]));
        let prompt = sticky_note_to_prompt(&q);
        assert_eq!(prompt.questions[0].options.len(), 2);
        assert!(prompt.questions[0].allow_custom);

        let choice_answer = QuestionAnswer::Answered {
            answers: BTreeMap::from([("q1".into(), vec!["choice-1".into()])]),
            custom: BTreeMap::new(),
            files: BTreeMap::new(),
        };
        assert_eq!(
            sticky_answer_to_call("q1", NoteKind::Question, choices(&q), &choice_answer),
            Some(PinCall::Respond {
                note_id: "q1".into(),
                action: PinAction::Answer,
                text: Some("Drop it".into()),
            })
        );

        let free_answer = QuestionAnswer::Answered {
            answers: BTreeMap::from([("q1".into(), vec!["__custom__".into()])]),
            custom: BTreeMap::from([("q1".into(), "  Keep for v2 ".into())]),
            files: BTreeMap::new(),
        };
        assert_eq!(
            sticky_answer_to_call("q1", NoteKind::Question, choices(&q), &free_answer),
            Some(PinCall::Respond {
                note_id: "q1".into(),
                action: PinAction::Answer,
                text: Some("Keep for v2".into()),
            })
        );

        assert_eq!(
            sticky_answer_to_call(
                "q1",
                NoteKind::Question,
                choices(&q),
                &QuestionAnswer::Skipped
            ),
            Some(PinCall::Dismiss {
                note_id: "q1".into()
            })
        );

        let approve_answer = QuestionAnswer::Answered {
            answers: BTreeMap::from([("d1".into(), vec!["approve".into()])]),
            custom: BTreeMap::new(),
            files: BTreeMap::new(),
        };
        assert_eq!(
            sticky_answer_to_call("d1", NoteKind::Decision, &[], &approve_answer),
            Some(PinCall::Respond {
                note_id: "d1".into(),
                action: PinAction::Approve,
                text: None,
            })
        );

        let change_answer = QuestionAnswer::Answered {
            answers: BTreeMap::from([("d1".into(), vec!["__custom__".into()])]),
            custom: BTreeMap::from([("d1".into(), "Split into three".into())]),
            files: BTreeMap::new(),
        };
        assert_eq!(
            sticky_answer_to_call("d1", NoteKind::Decision, &[], &change_answer),
            Some(PinCall::Respond {
                note_id: "d1".into(),
                action: PinAction::Change,
                text: Some("Split into three".into()),
            })
        );
    }
}
