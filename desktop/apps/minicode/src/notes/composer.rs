use super::*;
use minicode_app_client::rules::paths::project_name;
use minicode_connection::minicode_protocol::context::Note;
use minicode_connection::minicode_protocol::sessions::{
    MessagePresentation, NoteComposerCard, SessionPresentation,
};
use minicode_display::paths::looks_like_project;
use minicode_ui::type_scale::{LEADING_SNUG, PX_11, PX_13, TypeScaled};

use crate::project_appearance::{MarkPlace, project_mark};
use crate::project_picker::plain_mark;

impl Composer {
    pub fn add_note(&mut self, note: &Note, cx: &mut Context<Self>) {
        self.note = Some(NoteComposerCard {
            id: note.id.clone(),
            slug: note.slug.clone(),
            title: note.title.clone(),
            body: note.body.clone(),
            source_cwd: note.source_cwd.clone(),
        });
        cx.notify();
    }

    pub fn note_presentation(&self) -> Option<MessagePresentation> {
        self.note.clone().map(|note_card| MessagePresentation {
            note_card: Some(note_card),
            ci_context: None,
        })
    }

    pub fn note_session_presentation(&self) -> Option<SessionPresentation> {
        let title = self.note.as_ref()?.title.trim();
        (!title.is_empty()).then(|| SessionPresentation {
            title: Some(title.to_owned()),
            inbox_ask: None,
            linked_work_item: None,
        })
    }

    pub(super) fn render_note(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let note = self.note.as_ref()?;
        let theme = *theme(cx);
        let title = if note.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            note.title.clone()
        };
        let label = if note.slug.is_empty() {
            "Note".to_owned()
        } else {
            format!("Note \u{b7} {}", note.slug)
        };
        let project = note
            .source_cwd
            .as_deref()
            .filter(|cwd| looks_like_project(cwd))
            .map(|cwd| (plain_mark(cwd), project_name(cwd).to_owned()))
            .filter(|(_, name)| !name.is_empty());
        Some(
            div().id("composer-note-card").px_3().pt_2().child(
                div()
                    .relative()
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_hover)
                    .pl(px(10.))
                    .pr(px(32.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(|| "composer-note-label".to_owned())
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .text_step(PX_11)
                            .text_color(theme.text_tertiary)
                            .child(Icon::new(HugeIcon::File, px(14.), theme.text_tertiary))
                            .child(div().min_w_0().truncate().child(label)),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .text_step(PX_13.with_leading(LEADING_SNUG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .line_clamp(1)
                            .text_ellipsis()
                            .child(title.clone()),
                    )
                    .children(project.map(|(mark, name)| {
                        div()
                            .debug_selector(|| "composer-note-project".to_owned())
                            .mt(px(4.))
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .text_step(PX_11)
                            .text_color(theme.text_tertiary)
                            .children(project_mark(&mark, px(14.), MarkPlace::Leading, cx))
                            .child(div().min_w_0().truncate().child(name))
                    }))
                    .child(
                        div()
                            .debug_selector(|| "remove-composer-note".to_owned())
                            .absolute()
                            .top(px(6.))
                            .right(px(6.))
                            .child(
                                minicode_ui::IconButton::new(
                                    "remove-composer-note",
                                    HugeIcon::X,
                                    px(12.),
                                    format!("Remove note {title}"),
                                )
                                .size(minicode_ui::IconButtonSize::Small)
                                .on_click(cx.listener(
                                    |composer, _, _, cx| {
                                        composer.note = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            ),
        )
    }
}
