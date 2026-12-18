use std::collections::BTreeMap;

use minicode_protocol::sessions::{Attachment, QuestionReply, UserQuestion, UserQuestionOption};

use minicode_kernel::js_trim;

pub const CUSTOM_OPTION_ID: &str = "__custom__";

pub const WRITTEN_ANSWER_MAX_CHARS: usize = 10_000;
pub const OTHER_OPTION_LABEL: &str = "Other";

pub fn written_answer_length(text: &str) -> usize {
    js_trim(text).chars().count()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionAnswer<F> {
    Answered {
        answers: BTreeMap<String, Vec<String>>,
        custom: BTreeMap<String, String>,
        files: BTreeMap<String, Vec<F>>,
    },
    Skipped,
}

impl From<QuestionAnswer<Attachment>> for QuestionReply {
    fn from(answer: QuestionAnswer<Attachment>) -> Self {
        match answer {
            QuestionAnswer::Skipped => QuestionReply::Skipped,
            QuestionAnswer::Answered {
                answers,
                custom,
                files,
            } => QuestionReply::Answered {
                answers,
                custom,
                files,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionPages<F> {
    pub step: usize,
    pub answers: BTreeMap<String, Vec<String>>,
    pub custom: BTreeMap<String, String>,
    pub files: BTreeMap<String, Vec<F>>,
}

impl<F> Default for QuestionPages<F> {
    fn default() -> Self {
        QuestionPages {
            step: 0,
            answers: BTreeMap::new(),
            custom: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionPageMove<F> {
    Pages(QuestionPages<F>),
    Reply(QuestionAnswer<F>),
}

fn selected<'a>(
    answers: &'a BTreeMap<String, Vec<String>>,
    question: &UserQuestion,
) -> &'a [String] {
    answers.get(&question.id).map_or(&[], Vec::as_slice)
}

pub fn is_custom_selection(question: &UserQuestion, option_id: &str) -> bool {
    if !question.allow_custom {
        return false;
    }
    if option_id == CUSTOM_OPTION_ID {
        return true;
    }
    question
        .options
        .iter()
        .find(|option| option.id == option_id)
        .is_some_and(|option| js_trim(&option.label).eq_ignore_ascii_case("other"))
}

pub fn display_options(question: &UserQuestion) -> Vec<UserQuestionOption> {
    let mut options = question.options.clone();
    let has_other = options
        .iter()
        .any(|option| is_custom_selection(question, &option.id));
    if !options.is_empty() && question.allow_custom && !has_other {
        options.push(UserQuestionOption {
            id: CUSTOM_OPTION_ID.to_owned(),
            label: OTHER_OPTION_LABEL.to_owned(),
            description: None,
        });
    }
    options
}

pub fn custom_option_id(question: &UserQuestion) -> &str {
    question
        .options
        .iter()
        .find(|option| is_custom_selection(question, &option.id))
        .map_or(CUSTOM_OPTION_ID, |option| option.id.as_str())
}

pub fn written_answer_chosen(
    question: &UserQuestion,
    answers: &BTreeMap<String, Vec<String>>,
) -> bool {
    let chosen = selected(answers, question);
    if chosen.is_empty() {
        question.allow_custom
    } else {
        chosen.iter().any(|id| is_custom_selection(question, id))
    }
}

fn written_answer_ready<F>(text: Option<&String>, files: Option<&Vec<F>>) -> bool {
    let length = written_answer_length(text.map_or("", String::as_str));
    (length > 0 || files.is_some_and(|files| !files.is_empty()))
        && length <= WRITTEN_ANSWER_MAX_CHARS
}

pub fn question_is_complete<F>(
    question: &UserQuestion,
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
    files: &BTreeMap<String, Vec<F>>,
) -> bool {
    let chosen = selected(answers, question);
    let written = || written_answer_ready(custom.get(&question.id), files.get(&question.id));
    if chosen.is_empty() {
        return question.allow_custom && written();
    }
    if !question.multi_select && chosen.len() != 1 {
        return false;
    }
    chosen
        .iter()
        .all(|id| !is_custom_selection(question, id) || written())
}

pub fn build_question_reply<F: Clone>(
    questions: &[UserQuestion],
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
    files: &BTreeMap<String, Vec<F>>,
) -> QuestionAnswer<F> {
    let answered: Vec<&UserQuestion> = questions
        .iter()
        .filter(|question| question_is_complete(question, answers, custom, files))
        .collect();
    if answered.is_empty() {
        return QuestionAnswer::Skipped;
    }
    let mut next_answers = BTreeMap::new();
    let mut next_custom = BTreeMap::new();
    let mut next_files = BTreeMap::new();
    for question in answered {
        let chosen = selected(answers, question);
        if !chosen.is_empty() {
            next_answers.insert(question.id.clone(), chosen.to_vec());
        }
        if !written_answer_chosen(question, answers) {
            continue;
        }
        let text = custom.get(&question.id).map_or("", |text| js_trim(text));
        if !text.is_empty() {
            next_custom.insert(question.id.clone(), text.to_owned());
        }
        if let Some(attached) = files.get(&question.id).filter(|files| !files.is_empty()) {
            next_files.insert(question.id.clone(), attached.clone());
        }
    }
    QuestionAnswer::Answered {
        answers: next_answers,
        custom: next_custom,
        files: next_files,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestionPage<'a> {
    pub index: usize,
    pub total: usize,
    pub question: Option<&'a UserQuestion>,
    pub last: bool,
    pub ready: bool,
}

pub fn question_page<'a, F>(
    questions: &'a [UserQuestion],
    pages: &QuestionPages<F>,
) -> QuestionPage<'a> {
    let total = questions.len();
    let index = pages.step.min(total.saturating_sub(1));
    let question = questions.get(index);
    QuestionPage {
        index,
        total,
        question,
        last: index + 1 >= total,
        ready: question.is_some_and(|question| {
            question_is_complete(question, &pages.answers, &pages.custom, &pages.files)
        }),
    }
}

pub fn choose_question_option<F: Clone>(
    pages: &QuestionPages<F>,
    question: &UserQuestion,
    option_id: &str,
) -> QuestionPages<F> {
    let current = selected(&pages.answers, question);
    let next: Vec<String> = if !question.multi_select {
        vec![option_id.to_owned()]
    } else if current.iter().any(|id| id == option_id) {
        current
            .iter()
            .filter(|id| *id != option_id)
            .cloned()
            .collect()
    } else if is_custom_selection(question, option_id) {
        current
            .iter()
            .filter(|id| !is_custom_selection(question, id))
            .cloned()
            .chain([option_id.to_owned()])
            .collect()
    } else {
        current
            .iter()
            .cloned()
            .chain([option_id.to_owned()])
            .collect()
    };
    let mut chosen = pages.clone();
    chosen.answers.insert(question.id.clone(), next);
    chosen
}

fn choose_written<F: Clone>(pages: &QuestionPages<F>, question: &UserQuestion) -> QuestionPages<F> {
    let custom_id = custom_option_id(question).to_owned();
    let next: Vec<String> = if question.multi_select {
        selected(&pages.answers, question)
            .iter()
            .filter(|id| !is_custom_selection(question, id))
            .cloned()
            .chain([custom_id])
            .collect()
    } else {
        vec![custom_id]
    };
    let mut chosen = pages.clone();
    chosen.answers.insert(question.id.clone(), next);
    chosen
}

pub fn write_question_answer<F: Clone>(
    pages: &QuestionPages<F>,
    question: &UserQuestion,
    text: &str,
) -> QuestionPages<F> {
    let mut chosen = choose_written(pages, question);
    chosen.custom.insert(question.id.clone(), text.to_owned());
    chosen
}

pub fn attach_question_files<F: Clone>(
    pages: &QuestionPages<F>,
    question: &UserQuestion,
    files: Vec<F>,
) -> QuestionPages<F> {
    let mut chosen = choose_written(pages, question);
    chosen.files.insert(question.id.clone(), files);
    chosen
}

pub fn continue_question_page<F: Clone>(
    questions: &[UserQuestion],
    pages: &QuestionPages<F>,
) -> QuestionPageMove<F> {
    let page = question_page(questions, pages);
    if page.question.is_none() || !page.ready {
        return QuestionPageMove::Pages(pages.clone());
    }
    if page.last {
        return QuestionPageMove::Reply(build_question_reply(
            questions,
            &pages.answers,
            &pages.custom,
            &pages.files,
        ));
    }
    QuestionPageMove::Pages(QuestionPages {
        step: page.index + 1,
        ..pages.clone()
    })
}

pub fn skip_question_page<F: Clone>(
    questions: &[UserQuestion],
    pages: &QuestionPages<F>,
) -> QuestionPageMove<F> {
    let page = question_page(questions, pages);
    let Some(question) = page.question else {
        return QuestionPageMove::Reply(build_question_reply(
            questions,
            &pages.answers,
            &pages.custom,
            &pages.files,
        ));
    };
    let mut rest = pages.clone();
    rest.answers.remove(&question.id);
    rest.custom.remove(&question.id);
    rest.files.remove(&question.id);
    if page.last {
        return QuestionPageMove::Reply(build_question_reply(
            questions,
            &rest.answers,
            &rest.custom,
            &rest.files,
        ));
    }
    rest.step = page.index + 1;
    QuestionPageMove::Pages(rest)
}

pub fn previous_question_page<F: Clone>(
    questions: &[UserQuestion],
    pages: &QuestionPages<F>,
) -> QuestionPages<F> {
    let page = question_page(questions, pages);
    QuestionPages {
        step: page.index.saturating_sub(1),
        ..pages.clone()
    }
}
