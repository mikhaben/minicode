use std::rc::Rc;

use gpui::{
    App, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement, Render,
    Role, Styled, Subscription, Window, div, prelude::*, px,
};
use minicode_display::objectives::{normalize_objective, objectives_limit};
use minicode_theme::MOTION;
use minicode_ui::Button;
use minicode_ui::field::{Field, FieldEvent, FieldKind, Highlight};
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::theme::theme;

use minicode_source_control::changes::spinner;
use minicode_ui::type_scale::{PX_11, PX_13, TypeScaled};
use minicode_ui::{InputLook, TextInput};

pub const NEW_OBJECTIVE: &str = "New objective";
pub const EDIT_OBJECTIVE: &str = "Edit objective";
const EDITOR_MIN_HEIGHT: f32 = 240.;
const EDITOR_WIDTH: f32 = 880.;
const EDITOR_MARGIN: f32 = 24.;
const EDITOR_TOP: f32 = 0.08;
const EDITOR_FROST: f32 = 0.85;
const EDITOR_MAX_SHARE: f32 = 0.6;
const ICON: f32 = 14.;

pub fn objectives_limit_error(texts: &[String]) -> Option<String> {
    let normalized: Vec<String> = texts.iter().map(|text| normalize_objective(text)).collect();
    if normalized.iter().any(String::is_empty) {
        return Some("objective text is empty".to_owned());
    }
    let normalized: Vec<&str> = normalized.iter().map(String::as_str).collect();
    objectives_limit(&normalized).map(|limit| limit.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownObjective {
    pub id: Option<String>,
    pub text: String,
}

pub type Known = Rc<dyn Fn(&App) -> Vec<KnownObjective>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObjectiveEditorEvent {
    Save(String),
    Cancel,
}

pub struct ObjectiveEditor {
    editing: Option<String>,
    command_id: String,
    field: Entity<Field>,
    known: Known,
    saving: bool,
    error: Option<String>,
    focus: ModalFocus,
    _events: Subscription,
}

impl EventEmitter<ObjectiveEditorEvent> for ObjectiveEditor {}

impl ObjectiveEditor {
    pub fn new(editing: Option<KnownObjective>, known: Known, cx: &mut Context<Self>) -> Self {
        let text = editing.as_ref().map(|objective| objective.text.clone());
        let editing = editing.map(|objective| objective.id.unwrap_or_default());
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label(if editing.is_some() {
                EDIT_OBJECTIVE
            } else {
                NEW_OBJECTIVE
            });
            field.set_text(text.unwrap_or_default(), cx);
            field
        });
        let events = cx.subscribe(&field, |editor: &mut Self, _, event, cx| match event {
            FieldEvent::Changed => {
                editor.error = None;
                editor.highlight(cx);
                cx.notify();
            }
            FieldEvent::SubmitSecondary => editor.save(cx),
            FieldEvent::Submit => {}
        });
        let mut editor = Self {
            editing,
            command_id: uuid::Uuid::new_v4().to_string(),
            field,
            known,
            saving: false,
            error: None,
            focus: ModalFocus::new(cx),
            _events: events,
        };
        editor.highlight(cx);
        editor
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        let color = theme(cx).heading;
        let highlights =
            minicode_app_client::rules::markdown_source::heading_ranges(self.field.read(cx).text())
                .into_iter()
                .map(|range| Highlight { range, color })
                .collect();
        self.field
            .update(cx, |field, cx| field.set_highlights(highlights, cx));
    }

    pub fn command_id(&self) -> String {
        self.command_id.clone()
    }

    fn asked(&self, text: &str, cx: &App) -> Vec<String> {
        let known = (self.known)(cx);
        let delivered = format!("obj-{}", self.command_id);
        let landed = known
            .iter()
            .any(|objective| objective.id.as_deref() == Some(delivered.as_str()));
        let mut texts: Vec<String> = known
            .into_iter()
            .map(|objective| match (&self.editing, &objective.id) {
                (Some(editing), Some(id)) if editing == id => text.to_owned(),
                _ => objective.text,
            })
            .collect();
        if self.editing.is_none() && !landed {
            texts.push(text.to_owned());
        }
        texts
    }

    pub fn field(&self) -> Entity<Field> {
        self.field.clone()
    }

    pub fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.saving = false;
        self.error = Some(error);
        cx.notify();
    }

    fn problem(&self, cx: &App) -> (bool, Option<String>) {
        let text = self.field.read(cx).text().to_owned();
        if normalize_objective(&text).is_empty() {
            return (false, self.error.clone());
        }
        let invalid = objectives_limit_error(&self.asked(&text, cx));
        let ready = invalid.is_none() && !self.saving;
        (ready, invalid.or_else(|| self.error.clone()))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.problem(cx).0 {
            return;
        }
        self.saving = true;
        self.error = None;
        cx.emit(ObjectiveEditorEvent::Save(normalize_objective(
            self.field.read(cx).text(),
        )));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            cx.emit(ObjectiveEditorEvent::Cancel);
        }
    }
}

impl Render for ObjectiveEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let (ready, problem) = self.problem(cx);
        let title = if self.editing.is_some() {
            EDIT_OBJECTIVE
        } else {
            NEW_OBJECTIVE
        };
        let viewport = window.viewport_size();
        let mut look = DialogLook::minicode(&theme, EDITOR_FROST);
        look.width = px(EDITOR_WIDTH).min(viewport.width - px(EDITOR_MARGIN));
        look.top = Some(EDITOR_TOP);
        let weak = cx.weak_entity();
        let dialog = StepDialog::new(
            "objective-editor",
            title,
            Vec::new(),
            0,
            look,
            Modal {
                id: "objective-editor".into(),
                scrim: theme.scrim,
                ease: MOTION.ease,
                blur: None,
                motion: Motion::Lift,
                phase: Phase::Entering,
                opening: 0,
            },
            &self.focus,
            move |_, cx| {
                let _ = weak.update(cx, |editor, cx| editor.cancel(cx));
            },
        )
        .child(
            TextInput::new(
                "objective-editor-text",
                self.field.clone(),
                InputLook::minicode(&theme)
                    .padded(px(12.), px(10.))
                    .fill(theme.fill_subtle)
                    .text(PX_13),
            )
            .height_range(px(EDITOR_MIN_HEIGHT), viewport.height * EDITOR_MAX_SHARE),
        )
        .children(problem.map(|problem| {
            div()
                .id("objective-editor-error")
                .debug_selector(|| "objective-editor-error".to_owned())
                .role(Role::Alert)
                .text_step(PX_11)
                .line_height(px(16.))
                .text_color(theme.failed)
                .child(problem)
        }))
        .back(
            Button::secondary("objective-editor-cancel", "Cancel")
                .disabled(self.saving)
                .on_click(cx.listener(|editor, _, _, cx| editor.cancel(cx))),
        )
        .next(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .children(
                    self.saving
                        .then(|| spinner("objective-editor-saving", ICON, theme.text_tertiary)),
                )
                .child(
                    Button::primary("objective-editor-save", "Save")
                        .disabled(!ready)
                        .on_click(cx.listener(|editor, _, _, cx| editor.save(cx))),
                ),
        );
        gpui::deferred(dialog).with_priority(1)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use minicode_display::objectives::{OBJECTIVES_CHARS, OBJECTIVES_COUNT};

    pub(crate) fn panel_alpha(cx: &mut gpui::VisualTestContext, selector: &'static str) -> f32 {
        let panel = cx.debug_bounds(selector).expect("the modal panel");
        cx.update(|window, _| {
            let scale = window.scale_factor();
            window
                .painted_quads()
                .iter()
                .filter(|quad| {
                    (quad.bounds.origin.x.0 / scale - panel.left().as_f32()).abs() < 3.
                        && (quad.bounds.origin.y.0 / scale - panel.top().as_f32()).abs() < 3.
                        && (quad.bounds.size.width.0 / scale - panel.size.width.as_f32()).abs() < 3.
                        && (quad.bounds.size.height.0 / scale - panel.size.height.as_f32()).abs()
                            < 3.
                })
                .filter_map(|quad| quad.background.as_solid())
                .map(|fill| fill.a)
                .fold(0., f32::max)
        })
    }

    pub(crate) fn assert_owner_lift<V: Render + 'static>(
        owner: Entity<V>,
        selector: &'static str,
        alpha: f32,
        cx: &mut gpui::TestAppContext,
    ) {
        struct Host<V: Render> {
            owner: Entity<V>,
            visible: bool,
        }
        impl<V: Render + 'static> Render for Host<V> {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .children(self.visible.then(|| self.owner.clone()))
            }
        }
        cx.update(|cx| cx.set_reduce_motion(false));
        let (host, cx) = cx.add_window_view(|_, _| Host {
            owner,
            visible: true,
        });
        cx.simulate_resize(gpui::size(px(1440.), px(900.)));
        for _ in 0..2 {
            minicode_launch::testing::render_frame(cx);
            assert_eq!(
                panel_alpha(cx, selector),
                0.,
                "{selector} starts transparent"
            );
            cx.executor().advance_clock(minicode_ui::modal::LIFT);
            minicode_launch::testing::render_frame(cx);
            assert!(
                (panel_alpha(cx, selector) - alpha).abs() < 0.01,
                "{selector} settles at opacity 1, alpha {} != {alpha}",
                panel_alpha(cx, selector)
            );
            minicode_launch::testing::render_frame(cx);
            assert!((panel_alpha(cx, selector) - alpha).abs() < 0.01);
            host.update(cx, |host, cx| {
                host.visible = false;
                cx.notify();
            });
            minicode_launch::testing::render_frame(cx);
            assert!(cx.debug_bounds(selector).is_none());
            host.update(cx, |host, cx| {
                host.visible = true;
                cx.notify();
            });
        }
    }

    #[gpui::test]
    fn the_objective_modal_lift_settles_and_restarts(cx: &mut gpui::TestAppContext) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            cx.set_global(theme);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        });
        let editor = cx.new(|cx| ObjectiveEditor::new(None, Rc::new(|_| Vec::new()), cx));
        assert_owner_lift(editor, "objective-editor", 0.85, cx);
    }

    #[gpui::test]
    fn objective_headings_are_highlighted_initially_and_after_typing(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::Focusable;
        let look = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.update(|cx| {
            cx.set_global(look);
            cx.set_global(minicode_ui::FieldColors::minicode(&look));
            minicode_ui::field::bind_keys(cx);
        });
        let (editor, cx) = cx.add_window_view(|_, cx| {
            ObjectiveEditor::new(
                Some(KnownObjective {
                    id: Some("o1".into()),
                    text: "# Title\nBody".into(),
                }),
                Rc::new(|_| Vec::new()),
                cx,
            )
        });
        cx.run_until_parked();
        let headings = |cx: &mut gpui::VisualTestContext| {
            editor.read_with(cx, |editor, cx| {
                editor
                    .field
                    .read(cx)
                    .highlights()
                    .iter()
                    .map(|highlight| (highlight.range.clone(), highlight.color))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(headings(cx), [(0..7, look.heading)]);
        editor.update_in(cx, |editor, window, cx| {
            editor
                .field
                .update(cx, |field, cx| field.select_range(0..12, cx));
            window.focus(&editor.field.focus_handle(cx), cx);
        });
        cx.simulate_input("ordinary\n## Next");
        cx.run_until_parked();
        assert_eq!(headings(cx), [(9..16, look.heading)]);
    }

    #[test]
    fn the_limits_name_the_cap_and_what_was_asked() {
        assert_eq!(
            objectives_limit_error(&["a".into(), " ".into()]).as_deref(),
            Some("objective text is empty")
        );
        let many = vec!["x".to_owned(); OBJECTIVES_COUNT + 1];
        assert_eq!(
            objectives_limit_error(&many).as_deref(),
            Some("objectives_count=20, asked for 21")
        );
        let long = vec![
            "é".repeat(OBJECTIVES_CHARS / 2 + 1),
            "é".repeat(OBJECTIVES_CHARS / 2),
        ];
        assert_eq!(
            objectives_limit_error(&long).as_deref(),
            Some("objectives_chars=8000, asked for 8001")
        );
        assert!(objectives_limit_error(&["fine".into()]).is_none());
    }
}
