use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement,
    Styled, Subscription, Window, div, px,
};
use minicode_connection::minicode_protocol::sessions::LinkedWorkItem;
use minicode_display::github::parse_github_work_item_url;
use minicode_theme::{MOTION, Theme};
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::theme::theme;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, Field, FieldEvent, FieldKind};
use minicode_ui::{InputLook, TextInput};

pub const LINK_TITLE: &str = "Link GitHub issue or PR";
pub const EDIT_TITLE: &str = "Edit GitHub link";
pub const INVALID_URL: &str = "Enter a valid GitHub issue or pull request URL.";
pub const URL_HINT: &str =
    "Paste the full github.com URL. The linked item will appear on the session card.";
pub const URL_PLACEHOLDER: &str = "https://github.com/owner/repo/pull/123";

pub fn menu_label(linked: bool) -> &'static str {
    if linked {
        "Edit GitHub issue or PR link…"
    } else {
        "Link GitHub issue or PR…"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkDialogEvent {
    Save(Option<LinkedWorkItem>),
    Close,
}

pub struct LinkDialog {
    session_id: String,
    session_title: String,
    initial: Option<LinkedWorkItem>,
    url: Entity<Field>,
    error: Option<&'static str>,
    focus: ModalFocus,
    _url: Subscription,
}

impl EventEmitter<LinkDialogEvent> for LinkDialog {}

impl LinkDialog {
    pub fn new(
        session_id: String,
        session_title: String,
        initial: Option<LinkedWorkItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("GitHub issue or pull request URL");
            field.set_placeholder(URL_PLACEHOLDER, cx);
            if let Some(initial) = &initial {
                field.set_text(initial.url.clone(), cx);
            }
            field
        });
        let events = cx.subscribe(&url, |dialog, _, event: &FieldEvent, cx| match event {
            FieldEvent::Submit | FieldEvent::SubmitSecondary => dialog.submit(cx),
            FieldEvent::Changed => {
                if dialog.error.take().is_some() {
                    cx.notify();
                }
            }
        });
        window.focus(&url.read(cx).focus_handle(cx), cx);
        Self {
            session_id,
            session_title,
            initial,
            url,
            error: None,
            focus: ModalFocus::new(cx),
            _url: events,
        }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn url_field(&self) -> &Entity<Field> {
        &self.url
    }

    pub fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        match parse_github_work_item_url(self.url.read(cx).text().trim()) {
            Some(item) => cx.emit(LinkDialogEvent::Save(Some(item))),
            None => {
                self.error = Some(INVALID_URL);
                cx.notify();
            }
        }
    }

    fn render_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let modal = Modal {
            id: "link-work-item".into(),
            scrim: theme.scrim,
            ease: MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        };
        let entity = cx.weak_entity();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _ = entity.update(cx, |_, cx| cx.emit(LinkDialogEvent::Close));
        };
        let editing = self.initial.is_some();
        let invalid = self.error.is_some();
        let remove = editing.then(|| {
            Button::ghost("link-work-item-remove", "Remove link")
                .danger(true)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(LinkDialogEvent::Save(None))))
        });
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                Button::ghost("link-work-item-cancel", "Cancel")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LinkDialogEvent::Close))),
            )
            .child(
                Button::primary(
                    "link-work-item-save",
                    if editing { "Update link" } else { "Link" },
                )
                .on_click(cx.listener(|dialog, _, _, cx| dialog.submit(cx))),
            );
        let mut dialog = StepDialog::new(
            "link-work-item",
            if editing { EDIT_TITLE } else { LINK_TITLE },
            Vec::new(),
            0,
            DialogLook::minicode(theme, 1.),
            modal,
            &self.focus,
            dismiss,
        )
        .next(actions)
        .child(
            div()
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .truncate()
                .child(self.session_title.clone()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_step(PX_12)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child("Issue or pull request URL"),
                )
                .child(
                    TextInput::new(
                        "link-work-item-url",
                        self.url.clone(),
                        InputLook::minicode(theme)
                            .height(px(36.))
                            .padding_x(px(10.))
                            .fill(theme.fill_subtle)
                            .text(PX_13),
                    )
                    .invalid(invalid),
                )
                .child(match self.error {
                    Some(error) => div()
                        .id("link-work-item-error")
                        .role(Role::Alert)
                        .text_step(PX_11)
                        .text_color(theme.failed)
                        .child(error)
                        .into_any_element(),
                    None => div()
                        .text_step(PX_11)
                        .text_color(theme.text_tertiary)
                        .child(URL_HINT)
                        .into_any_element(),
                }),
        );
        if let Some(remove) = remove {
            dialog = dialog.back(remove);
        }
        dialog.into_any_element()
    }
}

impl Render for LinkDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        self.render_dialog(&theme, cx)
    }
}
