use std::collections::HashSet;

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Entity, FontWeight, Role, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::agent_tree::chain_label;
use minicode_app_client::rules::questions::QuestionAnswer;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::{
    PendingQuestion, RequestId, UserQuestion, UserQuestionOption,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

use super::SessionView;
use super::question_turn::{QuestionTurn, Waiting};
use crate::pins::{
    NoteKind, NoteState, PinAction, PinCall, SessionNote, SessionPins, choices, follow_session,
};
use crate::question_form::{QuestionForm, QuestionFormEvent, Queue, RequestFrom};

pub const SESSION_QUESTIONS: &str = "session-questions";
pub const STICKY_QUESTIONS_ERROR: &str = "sticky-questions-error";
pub const STICKY_QUESTIONS_RETRY: &str = "sticky-questions-retry";

const STICKY_REQUEST_PREFIX: &str = "sticky-note:";
const CHOICE_PREFIX: &str = "choice-";
const ERROR_OUTER_PAD: f32 = 6.;
const ERROR_PAD_X: f32 = 12.;
const ERROR_PAD_Y: f32 = 8.;
const ERROR_GAP: f32 = 8.;
const ERROR_TEXT: TextStep = PX_12;
const RETRY_HEIGHT: f32 = 24.;
const RETRY_PAD_X: f32 = 8.;

pub(super) struct AskingAgent {
    id: String,
    pub(super) pins: Entity<SessionPins>,
    _changed: Subscription,
}

pub(super) struct StickyQuestionCard {
    owner: Option<String>,
    pins: Entity<SessionPins>,
    note_id: String,
    kind: NoteKind,
    postponed: bool,
    choices: Vec<String>,
    form: Entity<QuestionForm>,
    _events: Subscription,
    _observe: Subscription,
}

#[derive(Default)]
pub(super) struct StickyQuestionsState {
    cards: Vec<StickyQuestionCard>,
    pub(super) asking: Vec<AskingAgent>,
    answered_notes_synced: Option<(u64, bool)>,
    turn: QuestionTurn,
    shown_form: Option<Entity<QuestionForm>>,
}

pub fn sticky_request_id(note_id: &str) -> String {
    format!("{STICKY_REQUEST_PREFIX}{note_id}")
}

pub fn sticky_note_to_prompt(note: &SessionNote) -> PendingQuestion {
    let title = "Question";
    let options = choices(note)
        .iter()
        .enumerate()
        .map(|(index, choice)| UserQuestionOption {
            id: format!("{CHOICE_PREFIX}{index}"),
            label: choice.clone(),
            description: None,
        })
        .collect();
    PendingQuestion {
        request_id: RequestId(sticky_request_id(&note.id)),
        title: Some(title.to_owned()),
        questions: vec![UserQuestion {
            id: note.id.clone(),
            header: Some(title.to_owned()),
            prompt: note.text.clone(),
            multi_select: note.multi_select,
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
        QuestionAnswer::Skipped => Some(PinCall::Postpone {
            note_id: note_id.to_owned(),
        }),
        QuestionAnswer::Answered {
            answers,
            custom,
            files,
        } => {
            let has_files = files.get(note_id).is_some_and(|files| !files.is_empty());
            let custom_text = custom
                .get(note_id)
                .map(|text| text.trim())
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            match kind {
                NoteKind::Question => {
                    let picks: Vec<String> = answers
                        .get(note_id)
                        .into_iter()
                        .flatten()
                        .filter_map(|id| id.strip_prefix(CHOICE_PREFIX)?.parse::<usize>().ok())
                        .filter_map(|index| note_choices.get(index).cloned())
                        .collect();
                    (custom_text.is_some() || !picks.is_empty() || has_files).then(|| {
                        PinCall::Respond {
                            note_id: note_id.to_owned(),
                            action: PinAction::Answer,
                            text: custom_text,
                            choices: picks,
                        }
                    })
                }
                NoteKind::Unknown => None,
            }
        }
    }
}

impl SessionView {
    pub(super) fn sticky_question_forms(&self) -> Vec<Entity<QuestionForm>> {
        self.sticky_questions
            .cards
            .iter()
            .map(|card| card.form.clone())
            .collect()
    }

    pub(super) fn shown_question_form(&self) -> Option<&Entity<QuestionForm>> {
        self.sticky_questions.shown_form.as_ref()
    }

    pub(super) fn sync_sticky_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_older = self.history_has_older();
        let notes_to_sync = {
            let pins = self.pins.read(cx);
            let stamp = (pins.notes_generation(), has_older);
            let changed = self.sticky_questions.answered_notes_synced != Some(stamp);
            changed.then(|| (stamp, pins.notes().to_vec()))
        };
        if let Some((stamp, notes)) = notes_to_sync {
            self.sticky_questions.answered_notes_synced = Some(stamp);
            self.transcript.set_answered_notes(&notes, has_older);
        }
        let sources: Vec<(Option<String>, Entity<SessionPins>)> =
            std::iter::once((None, self.pins.clone()))
                .chain(
                    self.sticky_questions
                        .asking
                        .iter()
                        .map(|agent| (Some(agent.id.clone()), agent.pins.clone())),
                )
                .collect();
        let mut kept = std::mem::take(&mut self.sticky_questions.cards);
        for (owner, pins) in sources {
            if pins.read(cx).feed_error().is_some() {
                let (own, others): (Vec<_>, Vec<_>) =
                    kept.into_iter().partition(|card| card.owner == owner);
                kept = others;
                for card in own {
                    card.form.update(cx, |form, cx| form.set_disabled(true, cx));
                    self.sticky_questions.cards.push(card);
                }
                continue;
            }
            let from = owner.as_deref().map(|owner| RequestFrom {
                label: self.asking_label(owner),
            });
            for note in pins.read(cx).waiting_feed_notes() {
                let pending = pins.read(cx).is_pending(&note.id);
                let error = pins.read(cx).note_error(&note.id).map(str::to_owned);
                let at = kept
                    .iter()
                    .position(|card| card.owner == owner && card.note_id == note.id);
                let mut card = match at {
                    Some(at) => kept.remove(at),
                    None => self.new_sticky_question_card(
                        owner.clone(),
                        pins.clone(),
                        &note,
                        window,
                        cx,
                    ),
                };
                card.kind = note.kind;
                card.postponed = note.state == NoteState::Postponed;
                card.choices = choices(&note).to_vec();
                card.form.update(cx, |form, cx| {
                    form.set_prompt(sticky_note_to_prompt(&note), cx);
                    form.set_from(from.clone(), cx);
                    form.set_disabled(false, cx);
                    form.set_pending(pending, cx);
                    form.set_error(error, cx);
                });
                self.sticky_questions.cards.push(card);
            }
        }
    }

    fn asking_label(&self, owner: &str) -> String {
        chain_label(
            &self.agent_feeds.listing.job_descendants,
            &self.key.session_id,
            owner,
        )
    }

    pub(super) fn sync_asking_agents(&mut self, cx: &mut Context<Self>) {
        let mut kept = std::mem::take(&mut self.sticky_questions.asking);
        self.sticky_questions.asking = self
            .agent_feeds
            .listing
            .asking
            .iter()
            .map(|id| match kept.iter().position(|agent| agent.id == *id) {
                Some(at) => kept.remove(at),
                None => {
                    let (pins, _changed) = follow_session(&self.machine, id, cx);
                    AskingAgent {
                        id: id.clone(),
                        pins,
                        _changed,
                    }
                }
            })
            .collect();
        cx.notify();
    }

    pub(super) fn retry_asking_agents(&self, cx: &mut Context<Self>) {
        for agent in &self.sticky_questions.asking {
            agent.pins.update(cx, |pins, cx| pins.retry(cx));
        }
    }

    fn new_sticky_question_card(
        &self,
        owner: Option<String>,
        pins: Entity<SessionPins>,
        note: &SessionNote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> StickyQuestionCard {
        let prompt = sticky_note_to_prompt(note);
        let (pane, dock) = (self.pane_slot.clone(), self.dock_slot.clone());
        let (kinds, labels) = {
            let (_, kinds, labels) = self.composer.read(cx).vocabulary(cx);
            (kinds.clone(), labels.clone())
        };
        let local_files = self.machine.id == MachineId::local();
        let form = cx.new(|cx| {
            let mut form = QuestionForm::new(prompt, pane, dock, cx);
            form.configure_sticky(cx);
            form.local_files = local_files;
            form.host_file_drops();
            form.set_vocabulary(kinds, labels, cx);
            form
        });
        let (asker, note_id) = (owner.clone(), note.id.clone());
        let events = cx.subscribe_in(
            &form,
            window,
            move |view, _, event, window, cx| match event {
                QuestionFormEvent::Answer(answer) => {
                    view.answer_sticky_question(asker.as_deref(), &note_id, answer, cx)
                }
                QuestionFormEvent::OpenPhoto(gallery) => {
                    view.composer.update(cx, |composer, cx| {
                        composer.show_photo(gallery.clone(), window, cx)
                    })
                }
                QuestionFormEvent::KeepOpen => {}
            },
        );
        let observe = cx.observe(&form, |_, _, cx| cx.notify());
        StickyQuestionCard {
            owner,
            pins,
            note_id: note.id.clone(),
            kind: note.kind,
            postponed: note.state == NoteState::Postponed,
            choices: choices(note).to_vec(),
            form,
            _events: events,
            _observe: observe,
        }
    }

    fn answer_sticky_question(
        &mut self,
        owner: Option<&str>,
        note_id: &str,
        answer: &QuestionAnswer<DraftFile>,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self
            .sticky_questions
            .cards
            .iter()
            .find(|card| card.owner.as_deref() == owner && card.note_id == note_id)
        else {
            return;
        };
        if card.postponed && matches!(answer, QuestionAnswer::Skipped) {
            self.sticky_questions.turn.pass();
            cx.notify();
            return;
        }
        let Some(call) = sticky_answer_to_call(note_id, card.kind, &card.choices, answer) else {
            return;
        };
        let files = match answer {
            QuestionAnswer::Answered { files, .. } => files.get(note_id).cloned(),
            QuestionAnswer::Skipped => None,
        };
        let pins = card.pins.clone();
        pins.update(cx, |pins, cx| {
            pins.send(call, files.unwrap_or_default(), cx)
        });
    }

    pub(super) fn step_request(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.sticky_questions.turn.step(delta);
        cx.notify();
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
                            .child(format!("Async questions unavailable. {error}")),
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
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sticky_questions.shown_form = None;
        let feed_error = self.pins.read(cx).feed_error().map(str::to_owned);
        let mut seen_owners = HashSet::new();
        let waits = |key: String, postponed: bool| Waiting { key, postponed };
        let mut forms: Vec<(Waiting, Entity<QuestionForm>, Option<String>)> = self
            .requests
            .iter()
            .filter_map(|card| match &card.shown {
                super::Shown::Question(form) => {
                    let req_id = &form.read(cx).prompt().request_id.0;
                    match &card.owner {
                        None => {
                            Some((waits(format!("native:{req_id}"), false), form.clone(), None))
                        }
                        Some(owner) => {
                            let agent_selector = (!self.owner_has_approval(owner)
                                && seen_owners.insert(owner.clone()))
                            .then(|| format!("agent-request-{owner}"));
                            Some((
                                waits(format!("agent:{owner}:{req_id}"), false),
                                form.clone(),
                                agent_selector,
                            ))
                        }
                    }
                }
                super::Shown::Actions(_) => None,
            })
            .collect();
        let show_sticky_error = feed_error.is_some();
        for card in &self.sticky_questions.cards {
            if card.pins.read(cx).feed_error().is_some() {
                continue;
            }
            let (key, selector) = match &card.owner {
                None => (format!("sticky:{}", card.note_id), None),
                Some(owner) => (
                    format!("sticky:{owner}:{}", card.note_id),
                    Some(format!("agent-question-{owner}")),
                ),
            };
            forms.push((waits(key, card.postponed), card.form.clone(), selector));
        }
        if forms.is_empty() && !show_sticky_error {
            return None;
        }
        let total = forms.len();
        let waiting = forms.iter().map(|(waits, _, _)| waits.clone()).collect();
        let at = self.sticky_questions.turn.settle(waiting);
        let view = cx.weak_entity();
        let step: crate::question_form::StepRequest = Rc::new(move |delta, _, cx| {
            let _gone = view.update(cx, |view, cx| view.step_request(delta, cx));
        });
        let view = cx.weak_entity();
        let unfold = self.sticky_questions.turn.is_folded().then(|| {
            let unfold: crate::question_form::Unfold = Rc::new(move |_, cx| {
                let _gone = view.update(cx, |view, cx| {
                    view.sticky_questions.turn.unfold();
                    cx.notify();
                });
            });
            unfold
        });
        let shown = forms.into_iter().nth(at).map(|(_, form, selector)| {
            self.sticky_questions.shown_form = Some(form.clone());
            form.update(cx, |form, cx| {
                form.set_queue(
                    Some(Queue {
                        index: at,
                        total,
                        step: step.clone(),
                        unfold: unfold.clone(),
                    }),
                    cx,
                )
            });
            match selector {
                Some(selector) => div()
                    .debug_selector(move || selector.clone())
                    .child(form)
                    .into_any_element(),
                None => form.into_any_element(),
            }
        });
        let error_banner = show_sticky_error.then(|| {
            self.render_sticky_feed_error(feed_error.as_deref().unwrap_or_default(), theme, cx)
        });
        Some(
            div()
                .debug_selector(|| SESSION_QUESTIONS.to_owned())
                .relative()
                .flex()
                .flex_col()
                .children(error_banner)
                .children(shown)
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
    fn sticky_answer_maps_choices_free_text_and_later_to_pin_calls() {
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
                text: None,
                choices: vec!["Drop it".into()],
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
                choices: Vec::new(),
            })
        );

        assert_eq!(
            sticky_answer_to_call(
                "q1",
                NoteKind::Question,
                choices(&q),
                &QuestionAnswer::Skipped
            ),
            Some(PinCall::Postpone {
                note_id: "q1".into()
            })
        );
    }

    #[test]
    fn a_multi_select_sticky_question_shows_checkboxes_and_sends_every_pick_with_its_own_words() {
        let mut q = note("q2", "question", Some(vec!["CSV", "PDF", "JSON"]));
        q.multi_select = true;
        assert!(sticky_note_to_prompt(&q).questions[0].multi_select);
        assert!(
            !sticky_note_to_prompt(&note("q3", "question", Some(vec!["a", "b"]))).questions[0]
                .multi_select
        );

        let answer = QuestionAnswer::Answered {
            answers: BTreeMap::from([(
                "q2".into(),
                vec!["choice-2".into(), "choice-0".into(), "__custom__".into()],
            )]),
            custom: BTreeMap::from([("q2".into(), " Drop PDF later ".into())]),
            files: BTreeMap::new(),
        };
        assert_eq!(
            sticky_answer_to_call("q2", NoteKind::Question, choices(&q), &answer),
            Some(PinCall::Respond {
                note_id: "q2".into(),
                action: PinAction::Answer,
                text: Some("Drop PDF later".into()),
                choices: vec!["JSON".into(), "CSV".into()],
            })
        );
    }
}
