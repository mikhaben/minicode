use super::*;
use crate::settings::cells::{Size, Tone, button};
use minicode_ui::controls::{Segmented, SegmentedLook};

pub const SETTINGS_TAB: &str = "Settings";
pub const HISTORY_TAB: &str = "Run history";
pub const RUN_NOW: &str = "Run now";
pub const PAUSE: &str = "Pause";
pub const RESUME: &str = "Resume";
const SMALL: (Tone, Size) = (Tone::Quiet, Size::Small);

impl Routines {
    fn when_group(&self, editor: &Editor, look: &MiniTokens, cx: &mut Context<Self>) -> Div {
        let draft = &editor.draft;
        let custom = is_custom_schedule(&draft.triggers);
        let mut when = Vec::new();
        let repeats = if custom {
            CUSTOM_SCHEDULE.to_owned()
        } else {
            repeat_label(draft.schedule_kind).to_owned()
        };
        when.push(
            cell("routine-repeats-row", look)
                .child(cell_text("Repeats", None, look))
                .child(
                    choice(
                        "routine-repeats",
                        format!("Repeats: {repeats}"),
                        repeats.clone(),
                        true,
                        look,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.choose(Choosing::Repeats, cx))),
                ),
        );
        if custom {
            for condition in routine_conditions(&draft.triggers, CLOCK, self.text.as_ref()) {
                when.push(
                    cell(
                        SharedString::from(format!("routine-condition-{}", when.len())),
                        look,
                    )
                    .child(cell_text(condition.label, None, look))
                    .child(end(look).child(condition.details.join(" · "))),
                );
            }
        } else {
            if draft.schedule_kind == AutomationScheduleKind::Weekly {
                let day = AUTOMATION_WEEKDAYS
                    .get(draft.day_of_week as usize)
                    .copied()
                    .unwrap_or_default();
                when.push(
                    cell("routine-day-row", look)
                        .child(cell_text("Day", None, look))
                        .child(
                            choice("routine-day", format!("Day: {day}"), day, true, look).on_click(
                                cx.listener(|this, _, _, cx| this.choose(Choosing::Day, cx)),
                            ),
                        ),
                );
            }
            if draft.schedule_kind != AutomationScheduleKind::Hourly {
                let time = draft.time.clone();
                when.push(
                    cell("routine-time-row", look)
                        .child(cell_text("Time", None, look))
                        .child(
                            value_pill(
                                "routine-time",
                                format!("Time: {}", draft.time),
                                draft.time.clone(),
                                true,
                                look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(editor) = &mut this.editor {
                                        let (hour, minute) = wheel_of(&time);
                                        editor
                                            .hours
                                            .set_offset(point(px(0.), -WHEEL_ROW * hour as f32));
                                        editor.minutes.set_offset(point(
                                            px(0.),
                                            -WHEEL_ROW * (minute / 5) as f32,
                                        ));
                                        editor.wheel = Some((hour, minute));
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
            }
        }
        group(Some("When".into()), when, look)
    }

    fn header_actions(&self, editor: &Editor, look: &MiniTokens, cx: &mut Context<Self>) -> Div {
        let draft = &editor.draft;
        let valid = !draft.name.trim().is_empty() && !draft.prompt.trim().is_empty();
        let row = div().flex().flex_none().items_center().gap_2();
        let Some(routine) = self.opened(editor) else {
            return row.child(
                button(
                    "create-routine",
                    "Create routine",
                    None,
                    SMALL,
                    valid && !editor.busy,
                    look,
                )
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );
        };
        let (icon, label) = if editor.copied.is_some() {
            (LucideIcon::Check, "Copied")
        } else {
            (LucideIcon::Copy, "Copy routine ID")
        };
        let row = row
            .child(
                icon_button("copy-routine-id", icon, label, look)
                    .tooltip(crate::settings::ui::tooltip(label, look))
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                icon_button("delete-routine", LucideIcon::Trash2, "Delete routine", look)
                    .tooltip(crate::settings::ui::tooltip("Delete routine", look))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(editor) = &mut this.editor {
                            editor.confirm_delete = true;
                        }
                        cx.notify();
                    })),
            );
        if editor.dirty {
            return row
                .child(
                    button(
                        "save-routine",
                        "Save changes",
                        None,
                        SMALL,
                        valid && !editor.busy,
                        look,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
                .child(
                    button(
                        "reset-routine",
                        "Reset",
                        None,
                        (Tone::Ghost, Size::Small),
                        !editor.busy,
                        look,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                );
        }
        let status = self.status_look(routine);
        let id = routine.definition.id.clone();
        let enabled = routine.definition.enabled;
        let waiting = matches!(
            self.run_now(&id),
            Some(RunNow::Pending | RunNow::Uncertain(_))
        );
        let run = id.clone();
        row.child(
            button(
                "run-routine",
                RUN_NOW,
                Some(LucideIcon::Play),
                SMALL,
                !waiting && !status.broken,
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.start_run(run.clone(), cx))),
        )
        .child(
            button(
                "pause-routine",
                if enabled { PAUSE } else { RESUME },
                Some(if enabled {
                    LucideIcon::Pause
                } else {
                    LucideIcon::Play
                }),
                SMALL,
                enabled || !status.broken,
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&id, !enabled, cx))),
        )
    }

    fn run_note(&self, id: &str, look: &MiniTokens, cx: &mut Context<Self>) -> Option<Div> {
        let run = self.run_now(id)?;
        let (text, retry) = match run {
            RunNow::Pending => (WAITING_FOR_MACHINE.to_owned(), false),
            RunNow::Uncertain(_) => (MAY_HAVE_COMPLETED.to_owned(), true),
            RunNow::Refused(error) => (error.clone(), false),
        };
        let retried = id.to_owned();
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_color(if retry || matches!(run, RunNow::Refused(_)) {
                    look.attn
                } else {
                    look.ink3
                })
                .child(text)
                .when(retry, |line| {
                    line.child(action("retry-run-routine", "Retry action", look).on_click(
                        cx.listener(move |this, _, _, cx| this.retry_run(retried.clone(), cx)),
                    ))
                }),
        )
    }

    fn settings_tab(&self, editor: &Editor, look: &MiniTokens, cx: &mut Context<Self>) -> Div {
        let draft = &editor.draft;
        let banner = self
            .opened(editor)
            .and_then(|routine| self.banner(routine, look, cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .children(banner)
            .child(
                div()
                    .debug_selector(|| "routine-name-field".to_owned())
                    .child(editor.name.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "routine-prompt-field".to_owned())
                    .child(editor.prompt.clone()),
            )
            .when(draft.runtime_mode == RuntimeMode::FullAccess, |page| {
                page.child(
                    crate::settings::cells::hint(UNATTENDED_FULL_ACCESS, look)
                        .debug_selector(|| "routine-full-access".to_owned()),
                )
            })
            .child(self.when_group(editor, look, cx))
    }

    pub(super) fn page(
        &self,
        editor: &Editor,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let opened = self.opened(editor);
        let title = opened.map_or_else(
            || "New routine".to_owned(),
            |routine| routine.definition.name.clone(),
        );
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                round_back("routines-back", "Back to routines", look)
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(heading(title, look)),
            )
            .child(self.header_actions(editor, look, cx));
        let tabs = opened.map(|_| {
            let entity = cx.entity();
            div().flex().child(
                Segmented::new(
                    "routine-tabs",
                    "Routine view",
                    vec![
                        (RoutineTab::Settings, SETTINGS_TAB.into()),
                        (RoutineTab::History, HISTORY_TAB.into()),
                    ],
                    editor.tab,
                    SegmentedLook::minibot(look),
                )
                .on_change(move |tab, _, cx| {
                    let tab = *tab;
                    entity.update(cx, |this, cx| this.set_tab(tab, cx))
                }),
            )
        });
        let note = editor
            .routine_id
            .as_deref()
            .and_then(|id| self.run_note(id, look, cx));
        let body = match opened.filter(|_| editor.tab == RoutineTab::History) {
            Some(routine) => self.history(editor, routine, look, cx),
            None => self.settings_tab(editor, look, cx).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .children(tabs)
            .children(note)
            .children(
                editor
                    .error
                    .as_ref()
                    .map(|error| div().text_color(look.attn).child(error.clone())),
            )
            .child(body)
            .into_any_element()
    }
}
