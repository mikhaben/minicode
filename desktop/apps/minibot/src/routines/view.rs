use super::*;

impl Routines {
    pub(super) fn dialog(
        &self,
        editor: &Editor,
        look: &MiniTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = if let Some(choosing) = editor.choosing {
            self.choice_dialog(editor, choosing, look, cx)
        } else if editor.confirm_delete {
            let name = self.opened(editor)?.definition.name.clone();
            let id = editor.routine_id.clone()?;
            dialog::confirm(
                dialog::Ids {
                    card: "routine-delete-dialog",
                    cancel: "cancel-delete",
                    yes: "confirm-delete",
                },
                &dialog::Confirm {
                    title: format!("Delete \u{201c}{name}\u{201d} and its run history?"),
                    body: format!(
                        "{} stops running it and forgets its schedule. Past results stay in the thread.",
                        self.bot_name()
                    ),
                    yes: "Delete".into(),
                    danger: true,
                    error: None,
                },
                look,
                cx.listener(|this, _, _, cx| {
                    if let Some(editor) = &mut this.editor {
                        editor.confirm_delete = false;
                    }
                    cx.notify();
                }),
                cx.listener(move |this, _, _, cx| {
                    if let Some(editor) = &mut this.editor {
                        editor.confirm_delete = false;
                    }
                    this.call(RoutineCall::Delete(id.clone()), cx);
                    cx.notify();
                }),
            )
        } else {
            let (hour, minute) = editor.wheel?;
            let ring = focus::minibot_outline(look);
            let column = |name: &'static str,
                          label: &'static str,
                          held: ButtonFocus,
                          count: u32,
                          step: u32,
                          value: u32,
                          scroll: &ScrollHandle,
                          cx: &mut Context<Self>| {
                let mut column = div()
                    .id(name)
                    .debug_selector(move || name.to_owned())
                    .named(Role::SpinButton, label)
                    .track_button(&held)
                    .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
                    .track_scroll(scroll)
                    .h(WHEEL_ROW * WHEEL_ROWS)
                    .w(px(72.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .on_scroll_wheel(cx.listener(move |_, _, window, cx| {
                        cx.defer_in(window, move |this, _, cx| {
                            this.wheel_scrolled(name, step, cx)
                        });
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        let delta = match event.keystroke.key.as_str() {
                            "down" => 1,
                            "up" => -1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        let index = (value / step) as i64 + delta;
                        let index = index.clamp(0, i64::from(count) - 1) as u32;
                        this.pick_wheel(name, index * step, step, cx);
                    }));
                for index in 0..count {
                    let item = index * step;
                    let chosen = item == value;
                    let held = held.clone();
                    column = column.child(
                        div()
                            .id(SharedString::from(format!("{name}-{}", pad(item))))
                            .debug_selector(move || format!("{name}-{}", pad(item)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .h(WHEEL_ROW)
                            .rounded(look.r_sm)
                            .cursor_pointer()
                            .child(pad(item))
                            .when(chosen, |cell| cell.bg(look.raised).text_color(look.ink))
                            .when(!chosen, |cell| cell.text_color(look.ink3))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                held.focus(window, cx);
                                this.pick_wheel(name, item, step, cx)
                            })),
                    );
                }
                column
            };
            dialog::card("routine-time-dialog", "Time", look)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(column(
                            "hours",
                            "Hours",
                            editor.hours_focus.clone(),
                            24,
                            1,
                            hour,
                            &editor.hours,
                            cx,
                        ))
                        .child(":")
                        .child(column(
                            "minutes",
                            "Minutes",
                            editor.minutes_focus.clone(),
                            12,
                            5,
                            minute,
                            &editor.minutes,
                            cx,
                        )),
                )
                .child(
                    dialog::acts()
                        .child(
                            dialog::act("cancel-time", "Cancel", dialog::Act::Cancel, look)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(editor) = &mut this.editor {
                                        editor.wheel = None;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            dialog::act("done-time", "Done", dialog::Act::Yes, look).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let Some((hour, minute)) =
                                        this.editor.as_mut().and_then(|editor| editor.wheel.take())
                                    else {
                                        return;
                                    };
                                    this.schedule(
                                        ScheduleChange {
                                            time: Some(format!("{}:{}", pad(hour), pad(minute))),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                }),
                            ),
                        ),
                )
        };
        let entity = cx.entity();
        Some(dialog::layer(card, look, window, cx, move |_, cx| {
            entity.update(cx, |this, cx| {
                this.dismiss_dialog(cx);
            })
        }))
    }
}

impl Routines {
    fn pick_wheel(&mut self, name: &str, item: u32, step: u32, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((hour, minute)) = editor.wheel.as_mut() else {
            return;
        };
        let (slot, scroll) = if name == "hours" {
            (hour, &editor.hours)
        } else {
            (minute, &editor.minutes)
        };
        *slot = item;
        scroll.set_offset(point(px(0.), -WHEEL_ROW * (item / step) as f32));
        cx.notify();
    }

    fn wheel_scrolled(&mut self, name: &str, step: u32, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some((hour, minute)) = editor.wheel.as_mut() else {
            return;
        };
        let (slot, scroll) = if name == "hours" {
            (hour, &editor.hours)
        } else {
            (minute, &editor.minutes)
        };
        let item = (-scroll.offset().y / WHEEL_ROW).round().max(0.) as u32 * step;
        if *slot != item {
            *slot = item;
            cx.notify();
        }
    }
}

impl Routines {
    pub(super) fn choose(&mut self, choosing: Choosing, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.choosing = Some(choosing);
        }
        cx.notify();
    }

    fn choice_dialog(
        &self,
        editor: &Editor,
        choosing: Choosing,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> dialog::Card {
        let draft = &editor.draft;
        let custom = is_custom_schedule(&draft.triggers);
        let (id, title, picks, changes): (_, _, Vec<dialog::Pick>, Vec<ScheduleChange>) =
            match choosing {
                Choosing::Repeats => {
                    let mut picks = Vec::new();
                    let mut changes = Vec::new();
                    if custom {
                        picks.push(dialog::Pick {
                            id: "repeats-custom".into(),
                            label: CUSTOM_SCHEDULE.into(),
                            note: None,
                            selected: true,
                        });
                        changes.push(ScheduleChange::default());
                    }
                    for (kind, label) in REPEATS {
                        picks.push(dialog::Pick {
                            id: format!("repeats-{}", label.to_lowercase()).into(),
                            label: label.into(),
                            note: None,
                            selected: !custom && draft.schedule_kind == kind,
                        });
                        changes.push(ScheduleChange {
                            kind: Some(kind),
                            ..Default::default()
                        });
                    }
                    ("routine-repeats-dialog", "Repeats", picks, changes)
                }
                Choosing::Day => {
                    let picks = AUTOMATION_WEEKDAYS
                        .iter()
                        .enumerate()
                        .map(|(index, day)| dialog::Pick {
                            id: format!("day-{}", day.to_lowercase()).into(),
                            label: (*day).into(),
                            note: None,
                            selected: draft.day_of_week == index as i64,
                        })
                        .collect();
                    let changes = (0..AUTOMATION_WEEKDAYS.len())
                        .map(|index| ScheduleChange {
                            day_of_week: Some(index as i64),
                            ..Default::default()
                        })
                        .collect();
                    ("routine-day-dialog", "Day", picks, changes)
                }
            };
        let entity = cx.entity();
        dialog::choice(
            id,
            title,
            picks,
            look,
            std::rc::Rc::new(move |index, _, cx| {
                let change = changes[index].clone();
                entity.update(cx, |this, cx| {
                    if let Some(editor) = &mut this.editor {
                        editor.choosing = None;
                    }
                    if change != ScheduleChange::default() {
                        this.schedule(change, cx);
                    }
                    cx.notify();
                });
            }),
            cx.listener(|this, _, _, cx| {
                this.dismiss_dialog(cx);
            }),
        )
    }
}
