use gpui::{AnyElement, FontWeight, SharedString, div, prelude::*, px};
use minicode_connection::minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, QuestionAnswer,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::text_selection::selectable_text;
use minicode_ui::type_scale::{PX_11, PX_13, TextStep, TypeScaled};

use super::Paint;
use super::status_card::{CARD_ICON, CardTone, StatusCard, card_line};
use crate::pins::{NoteKind, NoteState, SessionNote, choices};

pub const STICKY_DELIVERY_PREFIX: &str = "sticky:";
pub const QA_STICKY_PREFIX: &str = "qa:sticky:";
pub const QA_SYSTEM_PREFIX: &str = "qa:system:";

const HEADER_GAP: f32 = 8.;
const PREFIX_MAX_W: f32 = 150.;
const BODY_GAP: f32 = 12.;
const PAIR_GAP: f32 = 6.;
const SECTION_GAP: f32 = 3.;
const ANSWER_INDENT: f32 = 10.;
const ANSWER_ACCENT_ALPHA: f32 = 0.45;
const CHIP_GAP: f32 = 4.;
const CHIP_PAD_X: f32 = 6.;
const CHIP_PAD_Y: f32 = 2.;
const FILE_ICON: f32 = 12.;
const LABEL_TEXT: TextStep = PX_11;
const BODY_TEXT: TextStep = PX_13;
const BODY_LINE: f32 = 19.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsweredKind {
    Question,
    Decision,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsweredPair {
    pub header: Option<String>,
    pub prompt: String,
    pub selected: Vec<String>,
    pub custom: Option<String>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnsweredQuestion {
    pub key: String,
    pub kind: AnsweredKind,
    pub title: Option<String>,
    pub from: Option<String>,
    pub pairs: Vec<AnsweredPair>,
}

pub fn sticky_note_delivery_id(message: &AgentMessage) -> Option<&str> {
    (message.kind == AgentMessageKind::Notice
        && message.from == message.to
        && message.automation.is_none()
        && message.job.is_none())
    .then(|| {
        message
            .delivery_id
            .as_deref()?
            .strip_prefix(STICKY_DELIVERY_PREFIX)
    })
    .flatten()
}

pub fn answered_from_sticky_note(note: &SessionNote) -> Option<AnsweredQuestion> {
    let kind = match note.kind {
        NoteKind::Question => AnsweredKind::Question,
        NoteKind::Decision => AnsweredKind::Decision,
        NoteKind::Note | NoteKind::Unknown => return None,
    };
    let response = note
        .response
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let (selected, custom) = match note.state {
        NoteState::Answered => {
            let response = response?;
            let offered = choices(note);
            let lines: Vec<&str> = response.lines().collect();
            let picked = lines
                .iter()
                .take_while(|line| offered.iter().any(|choice| choice == *line))
                .count();
            let words = lines[picked..].join("\n");
            (
                lines[..picked]
                    .iter()
                    .map(|line| (*line).to_owned())
                    .collect(),
                (!words.is_empty()).then_some(words),
            )
        }
        NoteState::Approved => (vec!["Approved".to_owned()], response),
        NoteState::Changed => (vec!["Changed".to_owned()], response),
        NoteState::Open | NoteState::Dismissed | NoteState::Resolved | NoteState::Unknown => {
            return None;
        }
    };
    Some(AnsweredQuestion {
        key: format!("{QA_STICKY_PREFIX}{}", note.id),
        kind,
        title: None,
        from: None,
        pairs: vec![AnsweredPair {
            header: None,
            prompt: note.text.clone(),
            selected,
            custom,
            files: Vec::new(),
        }],
    })
}

pub fn answered_from_system_block(
    block_id: &str,
    answer: &QuestionAnswer,
) -> Option<AnsweredQuestion> {
    let pairs: Vec<AnsweredPair> = answer
        .items
        .iter()
        .filter_map(|item| {
            let custom = item
                .custom
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let selected: Vec<String> = item
                .selected
                .iter()
                .map(|label| label.trim())
                .filter(|label| !label.is_empty())
                .map(str::to_owned)
                .collect();
            let files: Vec<String> = item
                .files
                .iter()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            if selected.is_empty() && custom.is_none() && files.is_empty() {
                return None;
            }
            Some(AnsweredPair {
                header: item
                    .header
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                prompt: item.prompt.clone(),
                selected,
                custom,
                files,
            })
        })
        .collect();
    if pairs.is_empty() {
        return None;
    }
    Some(AnsweredQuestion {
        key: format!("{QA_SYSTEM_PREFIX}{block_id}"),
        kind: AnsweredKind::Question,
        title: answer
            .title
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        from: answer
            .agent_name
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        pairs,
    })
}

fn compact_line(text: &str) -> String {
    let mut out = String::new();
    for part in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(part);
    }
    out
}

fn pair_answer_summary(pair: &AnsweredPair) -> String {
    let mut parts = Vec::new();
    if !pair.selected.is_empty() {
        parts.push(pair.selected.join(", "));
    }
    if let Some(custom) = &pair.custom {
        let compact = compact_line(custom);
        if !compact.is_empty() {
            parts.push(compact);
        }
    }
    if parts.is_empty() && !pair.files.is_empty() {
        if pair.files.len() == 1 {
            parts.push(pair.files[0].clone());
        } else {
            parts.push(format!("{} files", pair.files.len()));
        }
    } else if !pair.files.is_empty() {
        let noun = if pair.files.len() == 1 {
            "file"
        } else {
            "files"
        };
        parts.push(format!("+{} {noun}", pair.files.len()));
    }
    parts.join(": ")
}

fn expanded_header_parts<'a>(
    item: &'a AnsweredQuestion,
    question_summary: &str,
) -> (Option<&'a str>, &'a str) {
    let fallback = match item.kind {
        AnsweredKind::Decision => "Decision",
        AnsweredKind::Question => "Answered question",
    };
    let title = item
        .title
        .as_deref()
        .filter(|title| !title.eq_ignore_ascii_case(question_summary));
    match (item.from.as_deref(), title) {
        (Some(from), Some(title)) if !title.eq_ignore_ascii_case(from) => (Some(from), title),
        (Some(from), Some(_)) | (Some(from), None) => (None, from),
        (None, Some(title)) => (None, title),
        (None, None) => (None, fallback),
    }
}

fn render_pair(
    item: &AnsweredQuestion,
    pair: &AnsweredPair,
    index: usize,
    expanded_title: &str,
    paint: &Paint,
) -> AnyElement {
    let theme = paint.theme;
    let answer_label = match item.kind {
        AnsweredKind::Decision => "Your response",
        AnsweredKind::Question => "Your answer",
    };
    let pair_header = pair
        .header
        .as_deref()
        .filter(|header| !(item.pairs.len() == 1 && header.eq_ignore_ascii_case(expanded_title)));
    let q_selector = if index == 0 {
        format!("qa-question-{}", item.key)
    } else {
        format!("qa-question-{}-{index}", item.key)
    };
    let a_selector = if index == 0 {
        format!("qa-answer-{}", item.key)
    } else {
        format!("qa-answer-{}-{index}", item.key)
    };
    let q_text_id = SharedString::from(format!("{q_selector}-text"));
    let a_custom_id = SharedString::from(format!("{a_selector}-custom"));
    let a_selected_id = SharedString::from(format!("{a_selector}-selected"));

    let mut answer_children: Vec<AnyElement> = Vec::new();
    if !pair.selected.is_empty() {
        let selected_text = pair.selected.join(", ");
        answer_children.push(
            div()
                .min_w_0()
                .text_step(BODY_TEXT)
                .line_height(px(BODY_LINE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(selectable_text(
                    paint.actions.selection.as_ref(),
                    a_selected_id,
                    selected_text.clone().into(),
                    gpui::StyledText::new(selected_text),
                ))
                .into_any_element(),
        );
    }
    if let Some(custom) = &pair.custom {
        answer_children.push(
            div()
                .min_w_0()
                .text_step(BODY_TEXT)
                .line_height(px(BODY_LINE))
                .text_color(theme.text)
                .child(selectable_text(
                    paint.actions.selection.as_ref(),
                    a_custom_id,
                    custom.clone().into(),
                    gpui::StyledText::new(custom.clone()),
                ))
                .into_any_element(),
        );
    }
    if !pair.files.is_empty() {
        let chips = pair.files.iter().map(|name| {
            div()
                .flex()
                .items_center()
                .gap(px(CHIP_GAP))
                .px(px(CHIP_PAD_X))
                .py(px(CHIP_PAD_Y))
                .rounded(RADIUS_DESKTOP.xs)
                .border_1()
                .border_color(theme.stroke_control)
                .bg(theme.fill_hover)
                .text_step(LABEL_TEXT)
                .text_color(theme.text_secondary)
                .child(Icon::new(
                    HugeIcon::File,
                    px(FILE_ICON),
                    theme.text_tertiary,
                ))
                .child(name.clone())
        });
        answer_children.push(
            div()
                .flex()
                .flex_wrap()
                .gap(px(CHIP_GAP))
                .children(chips)
                .into_any_element(),
        );
    }

    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(PAIR_GAP))
        .when(index > 0, |section| {
            section
                .pt(px(BODY_GAP))
                .border_t_1()
                .border_color(theme.stroke_separator)
        })
        .children(pair_header.map(|header| {
            div()
                .text_step(LABEL_TEXT)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .child(header.to_owned())
        }))
        .children((!pair.prompt.trim().is_empty()).then(|| {
            div()
                .debug_selector(move || q_selector.clone())
                .min_w_0()
                .text_step(BODY_TEXT)
                .line_height(px(BODY_LINE))
                .text_color(theme.text_secondary)
                .child(selectable_text(
                    paint.actions.selection.as_ref(),
                    q_text_id,
                    pair.prompt.clone().into(),
                    gpui::StyledText::new(pair.prompt.clone()),
                ))
        }))
        .child(
            div()
                .debug_selector(move || a_selector.clone())
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(SECTION_GAP))
                .child(
                    div()
                        .text_step(LABEL_TEXT)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .child(answer_label),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(px(SECTION_GAP))
                        .pl(px(ANSWER_INDENT))
                        .border_l_2()
                        .border_color(theme.accent.opacity(ANSWER_ACCENT_ALPHA))
                        .children(answer_children),
                ),
        )
        .into_any_element()
}

pub fn render_answered_question(
    item: &AnsweredQuestion,
    expanded: bool,
    paint: &Paint,
) -> AnyElement {
    let theme: &Theme = paint.theme;
    let first = &item.pairs[0];
    let question_summary = {
        let prompt = compact_line(&first.prompt);
        if prompt.is_empty() {
            item.title
                .clone()
                .or_else(|| first.header.clone())
                .unwrap_or_else(|| "Question".to_owned())
        } else {
            prompt
        }
    };
    let answer_summary = if item.pairs.len() == 1 {
        pair_answer_summary(first)
    } else {
        format!("{} answers", item.pairs.len())
    };
    let kind_word = match item.kind {
        AnsweredKind::Decision => "Decision",
        AnsweredKind::Question => "Question",
    };
    let accessible = match (&item.from, answer_summary.is_empty()) {
        (Some(from), false) => {
            format!("{kind_word} from {from}: {question_summary} — {answer_summary}")
        }
        (Some(from), true) => format!("{kind_word} from {from}: {question_summary}"),
        (None, false) => format!("{kind_word}: {question_summary} — {answer_summary}"),
        (None, true) => format!("{kind_word}: {question_summary}"),
    };
    let body_selector = format!("qa-body-{}", item.key);
    let toggle_key = item.key.clone();
    let toggle = paint.actions.toggle_row.clone();
    let tone = CardTone::Past;
    let icon = match item.kind {
        AnsweredKind::Decision => HugeIcon::CheckCircle,
        AnsweredKind::Question => HugeIcon::MessageSquare,
    };

    let (expanded_prefix, expanded_title) = expanded_header_parts(item, &question_summary);
    let prefix = if expanded {
        expanded_prefix
    } else {
        item.from.as_deref()
    };
    let title = if expanded {
        expanded_title.to_owned()
    } else {
        question_summary
    };
    let title = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(HEADER_GAP))
        .children(prefix.map(|from| {
            div()
                .flex_none()
                .max_w(px(PREFIX_MAX_W))
                .truncate()
                .text_step(LABEL_TEXT)
                .text_color(theme.text_tertiary)
                .child(from.to_owned())
        }))
        .child(div().min_w_0().truncate().child(title))
        .into_any_element();
    let body = div()
        .debug_selector(move || body_selector.clone())
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(BODY_GAP))
        .children(
            item.pairs
                .iter()
                .enumerate()
                .map(|(index, pair)| render_pair(item, pair, index, expanded_title, paint)),
        )
        .into_any_element();

    StatusCard {
        selector: format!("qa-card-{}", item.key),
        toggle: format!("qa-toggle-{}", item.key),
        name: accessible.into(),
        tone,
        mark: Icon::new(icon, px(CARD_ICON), tone.ink(theme)).into_any_element(),
        title,
        summary: (!answer_summary.is_empty()).then(|| card_line(None, answer_summary)),
        body: Some(body),
        open: expanded,
    }
    .draw(theme, move |open, window, cx| {
        toggle(&toggle_key, open, window, cx);
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_connection::minicode_protocol::sessions::QuestionAnswerItem;
    use serde_json::json;

    fn note(id: &str, kind: &str, state: &str, response: Option<&str>) -> SessionNote {
        serde_json::from_value(json!({
            "id": id,
            "sessionId": "s-1",
            "kind": kind,
            "text": "Keep CSV export?\nDetails",
            "state": state,
            "response": response,
            "createdAt": 1
        }))
        .expect("synthetic note")
    }

    #[test]
    fn sticky_note_conversion_keeps_answered_and_excludes_dismissed_open_resolved_and_plain_notes()
    {
        let answered = answered_from_sticky_note(&note("q1", "question", "answered", Some("Yes")))
            .expect("answered question");
        assert_eq!(answered.key, "qa:sticky:q1");
        assert_eq!(answered.kind, AnsweredKind::Question);
        assert_eq!(answered.pairs[0].custom.as_deref(), Some("Yes"));

        let approved = answered_from_sticky_note(&note("d1", "decision", "approved", None))
            .expect("approved decision");
        assert_eq!(approved.kind, AnsweredKind::Decision);
        assert_eq!(approved.pairs[0].selected, vec!["Approved"]);
        assert!(approved.pairs[0].custom.is_none());

        let reasoned =
            answered_from_sticky_note(&note("d3", "decision", "approved", Some("QA passed")))
                .expect("approved with a reason");
        assert_eq!(reasoned.pairs[0].custom.as_deref(), Some("QA passed"));

        let changed =
            answered_from_sticky_note(&note("d2", "decision", "changed", Some("Use 15s")))
                .expect("changed decision");
        assert_eq!(changed.pairs[0].selected, vec!["Changed"]);
        assert_eq!(changed.pairs[0].custom.as_deref(), Some("Use 15s"));

        assert!(answered_from_sticky_note(&note("q2", "question", "dismissed", None)).is_none());
        assert!(answered_from_sticky_note(&note("q3", "question", "open", None)).is_none());
        assert!(
            answered_from_sticky_note(&note("q4", "question", "resolved", Some("Done"))).is_none()
        );
        assert!(answered_from_sticky_note(&note("n1", "note", "answered", Some("Yes"))).is_none());
    }

    #[test]
    fn an_answered_sticky_question_shows_its_picked_choices_apart_from_its_own_words() {
        let mut picked = note(
            "q5",
            "question",
            "answered",
            Some("CSV\nJSON\nDrop PDF later"),
        );
        picked.choices = Some(vec!["CSV".into(), "PDF".into(), "JSON".into()]);
        let answered = answered_from_sticky_note(&picked).expect("answered question");
        assert_eq!(answered.pairs[0].selected, vec!["CSV", "JSON"]);
        assert_eq!(answered.pairs[0].custom.as_deref(), Some("Drop PDF later"));

        picked.response = Some("PDF".into());
        let answered = answered_from_sticky_note(&picked).expect("answered question");
        assert_eq!(answered.pairs[0].selected, vec!["PDF"]);
        assert!(answered.pairs[0].custom.is_none());
    }

    #[test]
    fn system_block_conversion_preserves_multi_item_selection_custom_files_and_agent_name() {
        let qa = QuestionAnswer {
            title: Some("Deploy target".into()),
            agent_id: Some("sub-1".into()),
            agent_name: Some("Worker Alpha".into()),
            answered_at: 42_000,
            items: vec![
                QuestionAnswerItem {
                    header: None,
                    prompt: "Skipped prompt".into(),
                    selected: Vec::new(),
                    custom: None,
                    files: Vec::new(),
                },
                QuestionAnswerItem {
                    header: Some("Environment".into()),
                    prompt: "Where should this deploy?".into(),
                    selected: vec!["Staging".into(), "Canary".into()],
                    custom: Some("Start with 10% traffic".into()),
                    files: vec!["rollout.yaml".into()],
                },
                QuestionAnswerItem {
                    header: None,
                    prompt: "Keep metrics?".into(),
                    selected: vec!["Yes".into()],
                    custom: None,
                    files: Vec::new(),
                },
            ],
        };
        let converted = answered_from_system_block("sys-42", &qa).expect("blocking answer");
        assert_eq!(converted.key, "qa:system:sys-42");
        assert_eq!(converted.from.as_deref(), Some("Worker Alpha"));
        assert_eq!(converted.pairs.len(), 2);
        assert_eq!(
            pair_answer_summary(&converted.pairs[0]),
            "Staging, Canary: Start with 10% traffic: +1 file"
        );
    }

    #[test]
    fn sticky_delivery_matcher_requires_self_notice_with_sticky_prefix() {
        let self_notice: AgentMessage = serde_json::from_value(json!({
            "version": 1,
            "kind": "notice",
            "from": "s-1",
            "to": "s-1",
            "deliveryId": "sticky:q1",
            "body": "raw body"
        }))
        .expect("self notice");
        assert_eq!(sticky_note_delivery_id(&self_notice), Some("q1"));

        let other_sender: AgentMessage = serde_json::from_value(json!({
            "version": 1,
            "kind": "notice",
            "from": "worker-1",
            "to": "s-1",
            "deliveryId": "sticky:q1",
            "body": "raw body"
        }))
        .expect("other sender notice");
        assert_eq!(sticky_note_delivery_id(&other_sender), None);
    }

    #[test]
    fn expanded_header_uses_title_or_agent_or_kind_without_repeating_prompt() {
        let prompt = "Keep CSV export in v2?";
        let mut item = AnsweredQuestion {
            key: "qa:sticky:q1".into(),
            kind: AnsweredKind::Question,
            title: None,
            from: None,
            pairs: vec![AnsweredPair {
                header: None,
                prompt: prompt.into(),
                selected: Vec::new(),
                custom: Some("Yes".into()),
                files: Vec::new(),
            }],
        };
        assert_eq!(
            expanded_header_parts(&item, prompt),
            (None, "Answered question")
        );

        item.kind = AnsweredKind::Decision;
        assert_eq!(expanded_header_parts(&item, prompt), (None, "Decision"));

        item.kind = AnsweredKind::Question;
        item.title = Some("Deployment target".into());
        assert_eq!(
            expanded_header_parts(&item, prompt),
            (None, "Deployment target")
        );

        item.from = Some("Worker Alpha".into());
        assert_eq!(
            expanded_header_parts(&item, prompt),
            (Some("Worker Alpha"), "Deployment target")
        );

        item.title = None;
        assert_eq!(expanded_header_parts(&item, prompt), (None, "Worker Alpha"));

        item.title = Some("Worker Alpha".into());
        assert_eq!(expanded_header_parts(&item, prompt), (None, "Worker Alpha"));

        item.from = None;
        item.title = Some(prompt.into());
        assert_eq!(
            expanded_header_parts(&item, prompt),
            (None, "Answered question")
        );
    }
}
