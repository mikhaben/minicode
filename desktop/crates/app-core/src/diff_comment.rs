use gpui::{
    Context, Entity, EventEmitter, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::git_rules::diff_comment::{
    DiffCommentTarget, diff_comment_location, format_diff_comment,
};
use minicode_app_client::rules::unified_line::UnifiedLine;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::font::mono_family;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Anchor, Dismiss, Popover, PopoverOptions, Side};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, TextStep, TypeScaled};
use minicode_ui::{InputLook, TextInput};

const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};
const HEADER_PAD_X: f32 = 12.;
const GAP: f32 = 8.;
const TOOL_ICON: f32 = 14.;
const STROKE: f32 = 1.75;
const DISABLED: f32 = 0.4;
const COMMENT_WIDTH: f32 = 320.;
const COMMENT_GAP: f32 = 6.;
const COMMENT_PAD: f32 = 8.;
const LOCATION_TEXT: TextStep = PX_11;
const CLOSE_BUTTON: f32 = 20.;
const CLOSE_ICON: f32 = 12.;
const BOX_MIN: f32 = 72.;
const BOX_MAX: f32 = 160.;
const BOX_PAD_X: f32 = 10.;
const BOX_PAD_Y: f32 = 8.;
const BOX_TEXT: TextStep = PX_13;
const BOX_LINE: f32 = 20.;
const BOX_FILL: f32 = 0.7;
const HINT_TEXT: TextStep = PX_10;
const ADD_HEIGHT: f32 = 28.;
const ADD_PAD_X: f32 = 10.;
const ADD_TEXT: TextStep = PX_12;
pub const ADD_HOVER: f32 = 0.8;

pub fn comment_location(path: &str, line: &UnifiedLine) -> String {
    diff_comment_location(&DiffCommentTarget { path, line })
}

pub fn comment_text(path: &str, line: &UnifiedLine, comment: &str) -> String {
    format_diff_comment(&DiffCommentTarget { path, line }, comment)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommentEvent {
    AddToChat(String),
    Dismissed,
}

pub struct DiffComment {
    path: String,
    line: UnifiedLine,
    field: Entity<Field>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CommentEvent> for DiffComment {}

impl DiffComment {
    pub fn new(
        path: String,
        line: UnifiedLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(COMMENT_PLACEHOLDER, cx);
            field.set_label(COMMENT_PLACEHOLDER);
            field.set_height_range(
                px(BOX_MIN - 2. * BOX_PAD_Y),
                px(BOX_MAX - 2. * BOX_PAD_Y),
                cx,
            );
            field
        });
        let focus = field.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let subscriptions = vec![cx.subscribe_in(&field, window, Self::field_event)];
        Self {
            path,
            line,
            field,
            _subscriptions: subscriptions,
        }
    }

    pub fn location(&self) -> String {
        comment_location(&self.path, &self.line)
    }

    fn field_event(
        &mut self,
        field: &Entity<Field>,
        event: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submit => field.update(cx, |field, cx| {
                let range = field.selection().range.clone();
                let mut text = field.text().to_owned();
                text.replace_range(range.clone(), "\n");
                field.set_text(text, cx);
                field.select_range(range.start + 1..range.start + 1, cx);
            }),
            FieldEvent::SubmitSecondary => self.add(cx),
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let text = comment_text(&self.path, &self.line, self.field.read(cx).text());
        if !text.is_empty() {
            cx.emit(CommentEvent::AddToChat(text));
        }
    }

    pub fn popover(entity: &Entity<Self>, anchor: Anchor) -> Popover {
        let dismiss = entity.downgrade();
        minicode_ui::menu::picker::picker_popover("diff-comment", anchor)
            .options(PopoverOptions {
                side: Side::Right,
                align: Align::Start,
                gap: px(COMMENT_GAP),
                viewport_margin: px(COMMENT_PAD),
                width: Some(px(COMMENT_WIDTH)),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |_: Dismiss, _, cx| {
                let _ = dismiss.update(cx, |_, cx| cx.emit(CommentEvent::Dismissed));
            })
            .child(entity.clone())
    }
}

impl Render for DiffComment {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let location = self.location();
        let can_add = !self.field.read(cx).text().trim().is_empty();
        let close_hover = theme.fill_control;
        minicode_ui::menu::picker::picker_card()
            .id("diff-comment")
            .named(gpui::Role::Dialog, format!("Comment on {location}"))
            .child(
                div()
                    .mb(px(COMMENT_GAP))
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .child(
                        div()
                            .id("diff-comment-location")
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_family(mono_family(cx))
                            .text_step(LOCATION_TEXT)
                            .text_color(theme.text_tertiary)
                            .tooltip(tooltip(location.clone()))
                            .child(location),
                    )
                    .child(
                        div()
                            .id("diff-comment-cancel")
                            .named(gpui::Role::Button, "Cancel comment")
                            .reachable(minicode_outline(&theme))
                            .group("diff-comment-cancel")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(CLOSE_BUTTON))
                            .rounded(RADIUS_DESKTOP.xs)
                            .tooltip(tooltip("Cancel comment"))
                            .hover(move |style| style.bg(close_hover))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CommentEvent::Dismissed)))
                            .child(
                                Icon::new(HugeIcon::X, px(CLOSE_ICON), theme.text_tertiary)
                                    .stroke(STROKE)
                                    .group_hover_color("diff-comment-cancel", theme.text),
                            ),
                    ),
            )
            .child(
                div().line_height(px(BOX_LINE)).child(
                    TextInput::new(
                        "diff-comment-text",
                        self.field.clone(),
                        InputLook::minicode(&theme)
                            .padded(px(BOX_PAD_X), px(BOX_PAD_Y))
                            .radius(RADIUS_DESKTOP.md)
                            .fill(theme.bg.opacity(BOX_FILL))
                            .text(BOX_TEXT),
                    )
                    .height_range(px(BOX_MIN), px(f32::MAX)),
                ),
            )
            .child(
                div()
                    .mt(px(GAP))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(HEADER_PAD_X))
                    .child(
                        div()
                            .text_step(HINT_TEXT)
                            .text_color(theme.text_faint)
                            .child(format!("{MOD}↩ to add")),
                    )
                    .child(
                        div()
                            .id("diff-comment-add")
                            .named(gpui::Role::Button, "Add to chat")
                            .flex()
                            .h(px(ADD_HEIGHT))
                            .items_center()
                            .gap(px(COMMENT_GAP))
                            .px(px(ADD_PAD_X))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(theme.accent)
                            .text_color(theme.on_accent)
                            .text_step(ADD_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .when(!can_add, |button| button.opacity(DISABLED))
                            .when(can_add, |button| {
                                button
                                    .hover(|style| style.opacity(ADD_HOVER))
                                    .reachable(minicode_outline(&theme))
                                    .on_click(cx.listener(|comment, _, _, cx| comment.add(cx)))
                            })
                            .child(
                                Icon::new(
                                    HugeIcon::MessageSquarePlus,
                                    px(TOOL_ICON),
                                    theme.on_accent,
                                )
                                .stroke(STROKE),
                            )
                            .child("Add to chat"),
                    ),
            )
    }
}

const COMMENT_PLACEHOLDER: &str = "Leave a comment…";
