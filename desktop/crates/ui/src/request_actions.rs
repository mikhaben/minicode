use crate::type_scale::{PX_11, PX_14, TextStep, TypeScaled};
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, EventEmitter, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::questions::{
    QuestionPageMove, QuestionPages, choose_question_option, continue_question_page, question_page,
    skip_question_page, write_question_answer,
};
use minicode_app_client::rules::requests::{TurnRequest, decided_word};
use minicode_protocol::sessions::{ApprovalDecision, Attachment, QuestionReply};
use minicode_theme::{MiniTokens, OPACITY, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::field::{Field, FieldEvent, FieldKind};
use crate::focus::{RING_WIDTH, Reachable};
use crate::locator::{Target, locator};

pub const OTHER_ANSWER_LABEL: &str = "Other answer";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionLook {
    pub fill: Hsla,
    pub hover: Option<Hsla>,
    pub ink: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionShape {
    pub min_height: Option<Pixels>,
    pub padding_x: Pixels,
    pub padding_y: Pixels,
    pub radius: Pixels,
    pub text_size: Option<TextStep>,
    pub weight: Option<FontWeight>,
    pub stretch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldLook {
    pub fill: Option<Hsla>,
    pub border: Option<Hsla>,
    pub radius: Pixels,
    pub padding_x: Pixels,
    pub padding_y: Pixels,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RequestLook {
    pub allow: ActionLook,
    pub deny: ActionLook,
    pub option: ActionLook,
    pub chosen: ActionLook,
    pub skip: ActionLook,
    pub next: ActionLook,
    pub shape: ActionShape,
    pub ink: Hsla,
    pub gap: Pixels,
    pub form_text_size: Option<TextStep>,
    pub form_stacked: bool,
    pub field: FieldLook,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestVariant {
    #[default]
    Compact,
    Toast,
}

impl RequestLook {
    pub fn minicode(theme: &Theme, variant: RequestVariant) -> Self {
        let accent = ActionLook {
            fill: theme.accent,
            hover: Some(theme.accent_hover),
            ink: theme.on_accent,
        };
        let control = ActionLook {
            fill: theme.fill_control,
            hover: Some(theme.fill_strong),
            ink: theme.text,
        };
        let toast = variant == RequestVariant::Toast;
        Self {
            allow: accent,
            deny: control,
            option: control,
            chosen: accent,
            skip: control,
            next: accent,
            shape: ActionShape {
                min_height: None,
                padding_x: px(10.),
                padding_y: if toast { px(4.) } else { px(2.) },
                radius: RADIUS_DESKTOP.sm,
                text_size: Some(PX_11),
                weight: toast.then_some(FontWeight::MEDIUM),
                stretch: toast,
            },
            ink: theme.text,
            gap: px(6.),
            form_text_size: None,
            form_stacked: false,
            field: FieldLook {
                fill: None,
                border: Some(theme.stroke_control),
                radius: RADIUS_DESKTOP.sm,
                padding_x: px(8.),
                padding_y: px(4.),
            },
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        let pill = ActionLook {
            fill: tokens.ask2,
            hover: None,
            ink: tokens.ask_ink,
        };
        Self {
            allow: ActionLook {
                fill: tokens.ask_ink,
                hover: None,
                ink: tokens.ask,
            },
            deny: pill,
            option: pill,
            chosen: pill,
            skip: pill,
            next: pill,
            shape: ActionShape {
                min_height: Some(px(36.)),
                padding_x: px(16.),
                padding_y: px(8.),
                radius: px(999.),
                text_size: None,
                weight: None,
                stretch: false,
            },
            ink: tokens.ask_ink,
            gap: px(8.),
            form_text_size: Some(PX_14),
            form_stacked: true,
            field: FieldLook {
                fill: Some(tokens.ask2),
                border: None,
                radius: tokens.r_sm,
                padding_x: px(12.),
                padding_y: px(8.),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RequestActionsEvent {
    Approve(ApprovalDecision),
    Answer(QuestionReply),
}

pub struct RequestActions {
    request: TurnRequest,
    pending: bool,
    look: RequestLook,
    pages: QuestionPages<Attachment>,
    other: Entity<Field>,
    _other_events: Subscription,
}

impl EventEmitter<RequestActionsEvent> for RequestActions {}

#[derive(PartialEq)]
enum Identity<'a> {
    Approval(&'a str),
    Question(Option<&'a str>, &'a str),
}

fn identity(request: &TurnRequest) -> Identity<'_> {
    match request {
        TurnRequest::Approval(approval) => Identity::Approval(&approval.request_id.0),
        TurnRequest::Question { run_id, question } => {
            Identity::Question(run_id.as_deref(), &question.request_id.0)
        }
    }
}

impl RequestActions {
    pub fn new(
        request: TurnRequest,
        look: RequestLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let other = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label(OTHER_ANSWER_LABEL);
            field
        });
        let other_events =
            cx.subscribe_in(&other, window, |this, field, event, _, cx| match event {
                FieldEvent::Changed => {
                    let text = field.read(cx).text().to_owned();
                    this.write(&text, cx);
                }
                FieldEvent::Submit => this.advance(true, cx),
                FieldEvent::SubmitSecondary => {}
            });
        Self {
            request,
            pending: false,
            look,
            pages: QuestionPages::default(),
            other,
            _other_events: other_events,
        }
    }

    pub fn request(&self) -> &TurnRequest {
        &self.request
    }

    pub fn pages(&self) -> &QuestionPages<Attachment> {
        &self.pages
    }

    pub fn set_request(&mut self, request: TurnRequest, cx: &mut Context<Self>) {
        if identity(&request) != identity(&self.request) {
            self.pages = QuestionPages::default();
            self.other.update(cx, |field, cx| field.set_text("", cx));
        }
        self.request = request;
        cx.notify();
    }

    pub fn set_pending(&mut self, pending: bool, cx: &mut Context<Self>) {
        self.pending = pending;
        cx.notify();
    }

    pub fn set_look(&mut self, look: RequestLook, cx: &mut Context<Self>) {
        self.look = look;
        cx.notify();
    }

    fn write(&mut self, text: &str, cx: &mut Context<Self>) {
        let TurnRequest::Question { question, .. } = &self.request else {
            return;
        };
        let Some(current) = question_page(&question.questions, &self.pages).question else {
            return;
        };
        self.pages = write_question_answer(&self.pages, current, text);
        cx.notify();
    }

    fn choose(&mut self, option_id: &str, cx: &mut Context<Self>) {
        let TurnRequest::Question { question, .. } = &self.request else {
            return;
        };
        let Some(current) = question_page(&question.questions, &self.pages).question else {
            return;
        };
        self.pages = choose_question_option(&self.pages, current, option_id);
        cx.notify();
    }

    fn advance(&mut self, answered: bool, cx: &mut Context<Self>) {
        let TurnRequest::Question { question, .. } = &self.request else {
            return;
        };
        if self.pending {
            return;
        }
        let questions = &question.questions;
        let moved = if answered {
            continue_question_page(questions, &self.pages)
        } else {
            skip_question_page(questions, &self.pages)
        };
        match moved {
            QuestionPageMove::Reply(reply) => {
                cx.emit(RequestActionsEvent::Answer(reply.into()));
            }
            QuestionPageMove::Pages(next) => {
                let text = question_page(questions, &next)
                    .question
                    .and_then(|current| next.custom.get(&current.id))
                    .cloned()
                    .unwrap_or_default();
                self.pages = next;
                self.other.update(cx, |field, cx| field.set_text(text, cx));
            }
        }
        cx.notify();
    }

    fn control_id(&self, control: &str) -> SharedString {
        let id = match identity(&self.request) {
            Identity::Approval(id) | Identity::Question(_, id) => id,
        };
        format!("{id}-{control}").into()
    }

    fn action_button(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        look: ActionLook,
        disabled: bool,
        cx: &App,
    ) -> gpui::Stateful<gpui::Div> {
        let (id, label) = (id.into(), label.into());
        let id = self.control_id(&id);
        let selector = id.to_string();
        let locator = locator(
            cx,
            if disabled {
                Target::Surface
            } else {
                Target::Press
            },
            Some(id.clone()),
            label.clone(),
        );
        let shape = self.look.shape;
        let button = div()
            .id(ElementId::Name(id))
            .debug_selector(move || selector)
            .named(Role::Button, label.clone())
            .when(!disabled, |button| {
                button.cursor_pointer().reachable(gpui::Outline {
                    width: RING_WIDTH,
                    offset: px(0.),
                    color: self.look.chosen.fill,
                })
            })
            .relative()
            .children(locator)
            .flex()
            .items_center()
            .justify_center()
            .rounded(shape.radius)
            .px(shape.padding_x)
            .py(shape.padding_y)
            .whitespace_nowrap()
            .bg(look.fill)
            .text_color(look.ink)
            .when_some(shape.min_height, |button, height| button.min_h(height))
            .when_some(shape.text_size, |button, size| button.text_step(size))
            .when_some(shape.weight, |button, weight| button.font_weight(weight))
            .when(shape.stretch, |button| button.flex_1())
            .child(label);
        match (disabled, look.hover) {
            (true, _) => button.opacity(OPACITY.disabled),
            (false, Some(hover)) => button.hover(move |style| style.bg(hover)),
            (false, None) => button,
        }
    }

    fn approval_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        [
            (
                "request-allow",
                "Allow",
                self.look.allow,
                ApprovalDecision::Allow,
            ),
            (
                "request-deny",
                "Deny",
                self.look.deny,
                ApprovalDecision::Deny,
            ),
        ]
        .into_iter()
        .map(|(id, label, look, decision)| {
            self.action_button(id, label, look, self.pending, cx)
                .when(!self.pending, |button| {
                    button.on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(RequestActionsEvent::Approve(decision));
                    }))
                })
                .into_any_element()
        })
        .collect()
    }

    fn question_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let TurnRequest::Question { question, .. } = &self.request else {
            return None;
        };
        let page = question_page(&question.questions, &self.pages);
        let current = page.question?;
        let look = self.look;
        let chosen = self
            .pages
            .answers
            .get(&current.id)
            .cloned()
            .unwrap_or_default();
        let options: Vec<AnyElement> = current
            .options
            .iter()
            .map(|option| {
                let pressed = chosen.contains(&option.id);
                let id = option.id.clone();
                self.action_button(
                    format!("request-option-{}", option.id),
                    option.label.clone(),
                    if pressed { look.chosen } else { look.option },
                    self.pending,
                    cx,
                )
                .aria_toggled(if pressed {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                })
                .when(!self.pending, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| this.choose(&id, cx)))
                })
                .into_any_element()
            })
            .collect();
        let other = current.allow_custom.then(|| {
            let selector = self.control_id("request-other").to_string();
            div()
                .flex()
                .items_center()
                .child(OTHER_ANSWER_LABEL)
                .child(
                    div()
                        .debug_selector(move || selector)
                        .flex_1()
                        .min_w_0()
                        .rounded(look.field.radius)
                        .px(look.field.padding_x)
                        .py(look.field.padding_y)
                        .when_some(look.field.fill, |field, fill| field.bg(fill))
                        .when_some(look.field.border, |field, border| {
                            field.border_1().border_color(border)
                        })
                        .when(self.pending, |field| field.opacity(OPACITY.disabled))
                        .child(self.other.clone()),
                )
                .into_any_element()
        });
        let skip = self
            .action_button("request-skip", "Skip", look.skip, self.pending, cx)
            .when(!self.pending, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.advance(false, cx)))
            })
            .into_any_element();
        let blocked = self.pending || !page.ready;
        let next = self
            .action_button("request-continue", "Continue", look.next, blocked, cx)
            .when(!blocked, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.advance(true, cx)))
            })
            .into_any_element();
        let prompt = div().child(current.prompt.clone()).into_any_element();
        let form = div()
            .flex()
            .flex_col()
            .gap(look.gap)
            .text_color(look.ink)
            .when_some(look.form_text_size, |form, size| form.text_step(size));
        let form = if look.form_stacked {
            form.w_full()
                .child(prompt)
                .children(options)
                .children(other)
                .child(skip)
                .child(next)
        } else {
            form.child(prompt)
                .child(div().flex().flex_wrap().gap(look.gap).children(options))
                .children(other)
                .child(div().flex().gap(look.gap).child(skip).child(next))
        };
        Some(form.into_any_element())
    }
}

impl Render for RequestActions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("request-actions");
        match &self.request {
            TurnRequest::Approval(approval) => match approval.decided {
                Some(decision) => root.child(decided_word(decision)),
                None => root
                    .flex()
                    .gap(self.look.gap)
                    .when(self.look.shape.stretch, |row| row.w_full())
                    .children(self.approval_buttons(cx)),
            },
            TurnRequest::Question { .. } => root.children(self.question_form(cx)),
        }
    }
}
