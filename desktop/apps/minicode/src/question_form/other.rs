use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, AsyncApp, Context, InteractiveElement, IntoElement, ParentElement, Role, Styled,
    div, prelude::*, px,
};
use minicode_app_client::rules::questions::{
    QuestionAnswer, attach_question_files, written_answer_length,
};
use minicode_app_client::rules::skills::SlashKind;
use minicode_connection::minicode_protocol::sessions::{QuestionReply, UserQuestion};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::draft_files::{DraftFile, gallery};
use minicode_ui::field::Paste;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;

use super::{QuestionForm, QuestionFormEvent, limit_words_for};
use crate::composer::DROP_MISSED;
use crate::composer_files::{
    self, FileAction, dropped_files, pick_files, remote_folder, send_files,
};
use crate::composer_menus::token_highlights;
use crate::machine::Machine;
use minicode_files::row_drag::DraggedFile;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_14, TextStep, TypeScaled};

pub const QUESTION_OTHER_FIELD: &str = "question-other-field";
pub const QUESTION_LIMIT: &str = "question-other-limit";
pub const QUESTION_ATTACH: &str = "question-attach";
pub const ATTACH_FILES: &str = "Attach files";
const FIELD_TEXT: TextStep = PX_14;
const FIELD_PAD_X: f32 = 12.;
const FIELD_PAD_Y: f32 = 10.;
const FIELD_FILL: f32 = 0.6;
const FOOT_PAD: f32 = 6.;
const FOOT_GAP: f32 = 6.;
const ATTACH_SIZE: f32 = 24.;
const ATTACH_ICON: f32 = 14.;
const ICON_STROKE: f32 = 1.75;
const SMALL_TEXT: TextStep = PX_11;
const KEPT_GAP: f32 = 4.;
const KEPT_PAD_X: f32 = 8.;
const KEPT_PAD_LEFT: f32 = 30.;
const KEPT_PAD_BOTTOM: f32 = 6.;
pub(super) const OTHER_LINE: f32 = 22.;

pub fn reply_without_files(answer: &QuestionAnswer<DraftFile>) -> Option<QuestionReply> {
    match answer {
        QuestionAnswer::Skipped => Some(QuestionReply::Skipped),
        QuestionAnswer::Answered {
            answers,
            custom,
            files,
        } => files.is_empty().then(|| QuestionReply::Answered {
            answers: answers.clone(),
            custom: custom.clone(),
            files: BTreeMap::new(),
        }),
    }
}

pub async fn upload_answer(
    machine: Machine,
    answer: QuestionAnswer<DraftFile>,
    cx: &mut AsyncApp,
) -> Result<QuestionReply, String> {
    let QuestionAnswer::Answered {
        answers,
        custom,
        files,
    } = answer
    else {
        return Ok(QuestionReply::Skipped);
    };
    let mut sent = BTreeMap::new();
    for (question, drafts) in files {
        if let Some(refusal) = remote_folder(&machine, &drafts) {
            return Err(refusal);
        }
        sent.insert(question, send_files(machine.clone(), drafts, cx).await?);
    }
    Ok(QuestionReply::Answered {
        answers,
        custom,
        files: sent,
    })
}

impl QuestionForm {
    pub(crate) fn host_file_drops(&mut self) {
        self.file_drops_hosted = true;
    }

    pub(crate) fn takes_file_drop(&self) -> bool {
        !self.is_collapsed()
            && self.allow_files
            && !self.disabled
            && self.current().is_some_and(|question| {
                (question.options.is_empty() && question.allow_custom)
                    || self.pages.answers.get(&question.id).is_some_and(|chosen| {
                        chosen.iter().any(|id| self.is_custom_option(question, id))
                    })
            })
    }

    pub(super) fn discard_hidden_other_reads(&mut self, question: &UserQuestion) {
        let shown = self
            .pages
            .answers
            .get(&question.id)
            .is_some_and(|selected| {
                selected
                    .iter()
                    .any(|id| self.is_custom_option(question, id))
            });
        if !shown {
            self.discard_other_reads();
        }
    }

    pub(super) fn discard_other_reads(&mut self) {
        let Some(id) = self.current().map(|question| question.id.clone()) else {
            return;
        };
        if let Some(files) = self.pages.files.get_mut(&id) {
            files.retain(|file| !file.is_reading());
        }
    }

    pub(super) fn ready(&self) -> bool {
        if self.pending || self.disabled {
            return false;
        }
        let reading = self
            .pages
            .files
            .values()
            .flatten()
            .any(DraftFile::is_reading);
        if self.explicit_custom_option {
            return !reading
                && self
                    .current()
                    .is_some_and(|question| self.sticky_page_ready(question));
        }
        let page = minicode_app_client::rules::questions::question_page(
            &self.prompt.questions,
            &self.pages,
        );
        let within_limit = page.question.is_none_or(|question| {
            !self.written_selected(question)
                || self
                    .pages
                    .custom
                    .get(&question.id)
                    .map_or(0, |text| written_answer_length(text))
                    <= self.max_chars
        });
        page.ready && within_limit && !reading
    }

    fn keep_files(&mut self, question: &UserQuestion, files: Vec<DraftFile>) {
        if self.explicit_custom_option {
            self.choose_written_sticky(question);
            self.pages.files.insert(question.id.clone(), files);
        } else {
            self.pages = attach_question_files(&self.pages, question, files);
        }
    }

    pub(super) fn interact(&self, cx: &mut Context<Self>) {
        if !self.disabled && self.prompt.auto_resolve_at.is_some() {
            cx.emit(QuestionFormEvent::KeepOpen);
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.other
                .update(cx, |field, cx| field.set_disabled(disabled, cx));
            cx.notify();
        }
    }

    pub fn set_vocabulary(
        &mut self,
        slash_kinds: HashMap<String, SlashKind>,
        mention_labels: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self.slash_kinds = slash_kinds;
        self.mention_labels = mention_labels;
        self.mark_tokens(cx);
    }

    pub(super) fn mark_tokens(&mut self, cx: &mut Context<Self>) {
        let theme = *minicode_ui::theme::theme(cx);
        let text = self.other.read(cx).text().to_owned();
        let highlights = token_highlights(&text, &self.slash_kinds, &self.mention_labels, &theme);
        self.other
            .update(cx, |field, cx| field.set_highlights(highlights, cx));
    }

    pub(super) fn current_files(&self, question: &UserQuestion) -> Vec<DraftFile> {
        self.pages
            .files
            .get(&question.id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn attach(&mut self, incoming: Vec<DraftFile>, cx: &mut Context<Self>) {
        if self.disabled || !self.allow_files {
            return;
        }
        let Some(question) = self.current().cloned() else {
            return;
        };
        if incoming.is_empty() {
            return;
        }
        let mut files = self.current_files(&question);
        let id = question.id.clone();
        self.file_notice = composer_files::add_files(
            &mut files,
            incoming,
            self.local_files,
            cx,
            move |form: &mut Self| form.pages.files.entry(id.clone()).or_default(),
            |form, error| form.file_notice = Some(error),
        );
        self.keep_files(&question, files);
        self.error = None;
        self.reveal_other();
        self.interact(cx);
        cx.notify();
    }

    fn remove_file(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let Some(question) = self.current().cloned() else {
            return;
        };
        let mut files = self.current_files(&question);
        files.retain(|file| file.id != id);
        self.keep_files(&question, files);
        self.file_notice = None;
        cx.notify();
    }

    pub(crate) fn drop_paths(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let files = dropped_files(paths);
        if files.is_empty() {
            self.file_notice = Some(DROP_MISSED.to_owned());
            cx.notify();
            return;
        }
        self.attach(files, cx);
    }

    pub(crate) fn drop_row(&mut self, file: &DraggedFile, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        match composer_files::explorer_file(file, cx) {
            Some(file) => self.attach(vec![file], cx),
            None => self.file_notice = Some(DROP_MISSED.to_owned()),
        }
        cx.notify();
    }

    fn play_file(&self, cx: &mut Context<Self>) -> minicode_ui::draft_files::PlayFile {
        let form = cx.weak_entity();
        Rc::new(move |file, _, cx| {
            let Ok(disabled) = form.read_with(cx, |form, _| form.disabled) else {
                return;
            };
            if disabled {
                return;
            }
            let form = form.clone();
            let failed: crate::video::Failed = Rc::new(move |reason, cx| {
                let _ = form.update(cx, |form, cx| {
                    if !form.disabled {
                        form.file_notice = Some(reason);
                        cx.notify();
                    }
                });
            });
            crate::video::play_local_draft(file, failed, cx);
        })
    }

    pub(super) fn file_actions(&self, cx: &mut Context<Self>) -> (FileAction, FileAction) {
        let form = cx.weak_entity();
        let play = self.play_file(cx);
        let open: FileAction = Rc::new(move |file, window, cx| {
            if file.photo.is_none() {
                if file.opens_as_video() {
                    play(file, window, cx);
                }
                return;
            }
            let play = play.clone();
            let _ = form.update(cx, |form, cx| {
                if form.disabled {
                    return;
                }
                let files = form
                    .current()
                    .map(|question| form.current_files(question))
                    .unwrap_or_default();
                if let Some(gallery) = gallery(&files, &file.id, Some(&play)) {
                    cx.emit(QuestionFormEvent::OpenPhoto(gallery));
                }
            });
        });
        let form = cx.weak_entity();
        let remove: FileAction = Rc::new(move |file, _, cx| {
            let _ = form.update(cx, |form, cx| form.remove_file(&file.id, cx));
        });
        (open, remove)
    }

    pub(super) fn leave_other(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui::KeyDownEvent, &mut gpui::Window, &mut gpui::App) + 'static {
        cx.listener(move |form, event: &gpui::KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                form.highlight(index, window, cx);
            }
        })
    }

    pub(super) fn render_kept_files(
        &self,
        question: &UserQuestion,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let files = self.current_files(question);
        if files.is_empty() {
            return None;
        }
        let (open, _) = self.file_actions(cx);
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(px(KEPT_GAP))
                .px(px(KEPT_PAD_X))
                .pl(px(KEPT_PAD_LEFT))
                .pb(px(KEPT_PAD_BOTTOM))
                .children(
                    files
                        .iter()
                        .map(|file| composer_files::chip(file, theme, &open, None, !self.disabled)),
                )
                .into_any_element(),
        )
    }

    fn render_attach(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (hover, hover_ink) = (theme.fill_control, theme.text);
        div()
            .id(QUESTION_ATTACH)
            .debug_selector(|| QUESTION_ATTACH.to_owned())
            .named(Role::Button, ATTACH_FILES)
            .tooltip(tooltip(ATTACH_FILES))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(ATTACH_SIZE))
            .rounded(RADIUS_DESKTOP.sm)
            .text_color(theme.text_tertiary)
            .when(!self.disabled, |button| {
                button
                    .cursor_pointer()
                    .hover(move |button| button.bg(hover).text_color(hover_ink))
                    .on_click(cx.listener(|form, _, _, cx| {
                        if !form.disabled {
                            pick_files(cx, Self::attach);
                        }
                    }))
            })
            .child(
                Icon::new(HugeIcon::Plus, px(ATTACH_ICON), theme.text_tertiary).stroke(ICON_STROKE),
            )
    }

    pub(super) fn render_other(
        &self,
        question: &UserQuestion,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = self
            .pages
            .custom
            .get(&question.id)
            .map(String::as_str)
            .unwrap_or_default();
        let length = written_answer_length(text);
        let limit = (length > self.max_chars).then(|| {
            div()
                .id(QUESTION_LIMIT)
                .debug_selector(|| QUESTION_LIMIT.to_owned())
                .role(Role::Alert)
                .truncate()
                .text_right()
                .text_step(SMALL_TEXT)
                .text_color(theme.failed)
                .child(limit_words_for(length, self.max_chars))
        });
        let files = self.current_files(question);
        let (open, remove) = self.file_actions(cx);
        let dropping = cx.weak_entity();
        let dropping_row = dropping.clone();
        let drop = composer_files::drop_zone(
            theme,
            RADIUS_DESKTOP.md,
            px(1.),
            move |paths, _, cx| {
                let _ = dropping.update(cx, |form, cx| form.drop_paths(paths, cx));
            },
            move |file, _, cx| {
                let _ = dropping_row.update(cx, |form, cx| form.drop_row(file, cx));
            },
        );
        let scoped_field = format!("question-other-field-{}", self.card_key());
        let show_footer = self.allow_files || limit.is_some();
        div()
            .id(QUESTION_OTHER_FIELD)
            .debug_selector(|| QUESTION_OTHER_FIELD.to_owned())
            .relative()
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_strong)
            .bg(theme.bg.opacity(FIELD_FILL))
            .when(self.allow_files, |field| {
                field.capture_action(cx.listener(|form, _: &Paste, _, cx| {
                    if form.disabled {
                        cx.stop_propagation();
                        return;
                    }
                    let (files, text) = composer_files::pasted(cx);
                    if !files.is_empty() {
                        form.attach(files, cx);
                        if let Some(text) = text {
                            form.other
                                .update(cx, |field, cx| field.insert_text(&text, cx));
                        }
                        cx.stop_propagation();
                    }
                }))
            })
            .children(composer_files::chips(
                &files,
                theme,
                &open,
                &remove,
                !self.disabled,
            ))
            .children(composer_files::notice(self.file_notice.as_deref(), theme))
            .child(
                div()
                    .debug_selector(move || scoped_field.clone())
                    .px(px(FIELD_PAD_X))
                    .py(px(FIELD_PAD_Y))
                    .text_step(FIELD_TEXT)
                    .line_height(px(OTHER_LINE))
                    .text_color(theme.text)
                    .child(self.other.clone()),
            )
            .when(show_footer, |field| {
                field.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(FOOT_GAP))
                        .px(px(FOOT_PAD))
                        .pb(px(FOOT_PAD))
                        .children(self.allow_files.then(|| self.render_attach(theme, cx)))
                        .child(div().min_w_0().flex_1().children(limit)),
                )
            })
            .when(
                self.allow_files && !self.disabled && !self.file_drops_hosted,
                |field| field.child(drop),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod drop_shape_tests {
    use super::*;

    #[gpui::test]
    fn written_answer_keeps_its_medium_drop_outline_and_one_point_outset(
        cx: &mut gpui::TestAppContext,
    ) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let prompt = serde_json::from_value(serde_json::json!({
            "requestId": "q-drop", "title": "Question", "questions": [
                { "id": "answer", "prompt": "Answer", "multiSelect": false,
                  "allowCustom": true, "options": [] }
            ]
        }))
        .expect("synthetic question");
        let (form, cx) = cx.add_window_view(|_, cx| {
            QuestionForm::new(
                prompt,
                minicode_ui::AnchorSlot::default(),
                minicode_ui::AnchorSlot::default(),
                cx,
            )
        });
        form.update(cx, |form, cx| form.write("A written answer", cx));
        cx.run_until_parked();
        let field = cx
            .debug_bounds(QUESTION_OTHER_FIELD)
            .expect("written answer field");
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position: field.center(),
            paths: gpui::ExternalPaths(
                vec![std::path::PathBuf::from("/synthetic/file.txt")].into(),
            ),
        });
        cx.run_until_parked();
        let drop = cx
            .debug_bounds("composer-drop")
            .expect("written answer drop outline");
        assert_eq!(drop, field);
        cx.update(|window, _| {
            let scale = window.scale_factor();
            let quad = window
                .painted_quads()
                .into_iter()
                .find(|quad| quad.bounds == drop.scale(scale))
                .expect("active drop paint");
            assert_eq!(quad.corner_radii.top_left, RADIUS_DESKTOP.md.scale(scale));
        });
    }
}
