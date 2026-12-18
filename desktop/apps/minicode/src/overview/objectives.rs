use super::*;
use crate::objective_editor::objectives_limit_error;
use minicode_display::objectives::normalize_objective;
use minicode_ui::row_fill::row_fill;
use minicode_ui::type_scale::TypeScaled;

fn draft_objectives(texts: Vec<String>) -> Vec<SessionObjective> {
    texts
        .into_iter()
        .enumerate()
        .map(|(index, text)| SessionObjective {
            id: index.to_string(),
            text,
            created_at: 0,
            updated_at: 0,
        })
        .collect()
}

fn draft_index(id: &str) -> Option<usize> {
    id.parse().ok()
}

pub(super) struct Editing {
    objective_id: Option<String>,
    pub(super) editor: Entity<ObjectiveEditor>,
    _events: Subscription,
}

impl SessionOverview {
    pub(super) fn objectives(&self, cx: &App) -> Vec<SessionObjective> {
        if let Some(draft) = &self.draft {
            return draft_objectives(draft.read(cx).objectives(cx));
        }
        self.view
            .as_ref()
            .and_then(|view| {
                view.read(cx)
                    .live()
                    .value()
                    .map(|host| host.objectives.clone())
            })
            .unwrap_or_default()
    }

    pub fn edit_objective(
        &mut self,
        objective: Option<&SessionObjective>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let objective_id = objective.map(|objective| objective.id.clone());
        let overview = cx.weak_entity();
        let known: Known = Rc::new(move |cx| {
            overview.upgrade().map_or_else(Vec::new, |overview| {
                overview
                    .read(cx)
                    .objectives(cx)
                    .into_iter()
                    .map(|objective| KnownObjective {
                        id: Some(objective.id),
                        text: objective.text,
                    })
                    .collect()
            })
        });
        let editing = objective.map(|objective| KnownObjective {
            id: Some(objective.id.clone()),
            text: objective.text.clone(),
        });
        let editor = cx.new(|cx| ObjectiveEditor::new(editing, known, cx));
        window.focus(&editor.read(cx).field().focus_handle(cx), cx);
        let events = cx.subscribe(
            &editor,
            |overview: &mut Self, editor, event, cx| match event {
                ObjectiveEditorEvent::Save(text) => {
                    overview.save_objective(editor, text.clone(), cx)
                }
                ObjectiveEditorEvent::Cancel => {
                    overview.editor = None;
                    cx.notify();
                }
            },
        );
        self.editor = Some(Editing {
            objective_id,
            editor,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn save_objective(
        &mut self,
        editor: Entity<ObjectiveEditor>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.draft.clone() {
            self.save_draft_objective(&draft, editor, text, cx);
            return;
        }
        let (Some(view), Some(editing)) = (self.view.clone(), self.editor.as_ref()) else {
            return;
        };
        let command_id = editor.read(cx).command_id();
        let view = view.read(cx);
        let session_id = view.key().session_id.clone();
        let machine = view.machine().clone();
        let saved = match editing.objective_id.clone() {
            None => {
                let request = machine.request_as::<SessionsAddObjective>(
                    SessionAddObjectiveParams {
                        session_id,
                        text,
                        app: None,
                    },
                    command_id,
                    cx,
                );
                cx.background_spawn(async move { request.await.map(|_| ()) })
            }
            Some(objective_id) => {
                let request = machine.request_as::<SessionsUpdateObjective>(
                    SessionUpdateObjectiveParams {
                        session_id,
                        objective_id,
                        text,
                        app: None,
                    },
                    command_id,
                    cx,
                );
                cx.background_spawn(async move { request.await.map(|_| ()) })
            }
        };
        cx.spawn(async move |overview, cx| {
            let saved = saved.await;
            let _ = overview.update(cx, |overview, cx| {
                match saved {
                    Ok(()) => overview.editor = None,
                    Err(error) => {
                        editor.update(cx, |editor, cx| editor.failed(error.to_string(), cx))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_draft_objective(
        &mut self,
        draft: &Entity<NewSession>,
        editor: Entity<ObjectiveEditor>,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = self.editor.as_ref() else {
            return;
        };
        let mut texts = draft.read(cx).objectives(cx);
        let text = normalize_objective(&text);
        match editing.objective_id.as_deref().and_then(draft_index) {
            None => texts.push(text),
            Some(index) => {
                if let Some(slot) = texts.get_mut(index) {
                    *slot = text;
                }
            }
        }
        if let Some(message) = objectives_limit_error(&texts) {
            editor.update(cx, |editor, cx| editor.failed(message, cx));
            return;
        }
        draft.update(cx, |draft, cx| draft.set_objectives(texts, cx));
        self.editor = None;
        cx.notify();
    }

    pub(super) fn remove_objective(&mut self, objective_id: String, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.clone() {
            let mut texts = draft.read(cx).objectives(cx);
            if let Some(index) = draft_index(&objective_id).filter(|index| *index < texts.len()) {
                texts.remove(index);
                draft.update(cx, |draft, cx| draft.set_objectives(texts, cx));
            }
            return;
        }
        let Some(view) = &self.view else {
            return;
        };
        self.error = None;
        let view = view.read(cx);
        let request = view.machine().request::<SessionsRemoveObjective>(
            SessionRemoveObjectiveParams {
                session_id: view.key().session_id.clone(),
                objective_id,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |overview, cx| {
            if let Err(error) = request.await {
                let _ = overview.update(cx, |overview, cx| {
                    overview.error = Some(error.to_string());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_objectives(
        &self,
        objectives: &[SessionObjective],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(objectives.iter().enumerate().map(|(index, objective)| {
                let group = SharedString::from(format!("overview-objective-{index}"));
                let tools = window
                    .use_keyed_state(SharedString::from(format!("{group}-tools")), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                let revealed = tools.contains_focused(window, cx);
                let edit = objective.clone();
                let remove = objective.id.clone();
                let hover = theme.fill_subtle;
                div()
                    .id(group.clone())
                    .debug_selector({
                        let group = group.clone();
                        move || group.to_string()
                    })
                    .group(group.clone())
                    .flex()
                    .min_w_0()
                    .items_start()
                    .gap(px(8.))
                    .rounded(RADIUS_DESKTOP.sm)
                    .px(px(8.))
                    .py(px(8.))
                    .relative()
                    .child(
                        row_fill()
                            .rounded(RADIUS_DESKTOP.sm)
                            .group_hover(group.clone(), move |style| style.bg(hover)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_step(ROW_TEXT)
                            .line_height(px(ROW_LINE))
                            .text_color(theme.text_secondary)
                            .line_clamp(OBJECTIVE_CLAMP)
                            .text_ellipsis()
                            .child(objective.text.clone()),
                    )
                    .child(
                        div()
                            .track_focus(&tools)
                            .flex()
                            .flex_none()
                            .opacity(if revealed { 1. } else { 0. })
                            .group_hover(group, |style| style.opacity(1.))
                            .child(
                                tool(
                                    SharedString::from(format!("overview-objective-{index}-edit")),
                                    HugeIcon::Pencil,
                                    EDIT_OBJECTIVE,
                                )
                                .on_click(cx.listener(
                                    move |overview, _, window, cx| {
                                        overview.edit_objective(Some(&edit), window, cx)
                                    },
                                )),
                            )
                            .child(
                                tool(
                                    SharedString::from(format!(
                                        "overview-objective-{index}-delete"
                                    )),
                                    HugeIcon::Trash2,
                                    DELETE_OBJECTIVE,
                                )
                                .on_click(cx.listener(
                                    move |overview, _, _, cx| {
                                        overview.remove_objective(remove.clone(), cx)
                                    },
                                )),
                            ),
                    )
            }))
    }
}
