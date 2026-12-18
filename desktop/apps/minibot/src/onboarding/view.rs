use super::*;
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_15, PX_19, PX_22, TypeScaled};

fn cap(label: &'static str, look: &MiniTokens) -> gpui::Div {
    div()
        .px_2()
        .my_3()
        .text_color(look.ink3)
        .text_step(PX_14)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label)
}

fn cells(look: &MiniTokens, rows: Vec<AnyElement>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .rounded(look.r_lg)
        .bg(look.surface)
        .shadow(vec![ring(look.line, 1., false)])
        .overflow_hidden()
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            div()
                .relative()
                .when(index > 0, |cell| {
                    cell.child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(16.))
                            .right(px(16.))
                            .h(px(1.))
                            .bg(look.line),
                    )
                })
                .child(row)
        }))
}

fn group(label: &'static str, look: &MiniTokens, body: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(cap(label, look))
        .child(body)
}

fn radio_cell(
    id: SharedString,
    title: String,
    checked: bool,
    look: &MiniTokens,
) -> gpui::Stateful<gpui::Div> {
    let selector = id.to_string();
    let radio = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded_full()
        .map(|radio| {
            if checked {
                radio
                    .bg(look.accent)
                    .child(Icon::new(LucideIcon::Check, px(15.), look.accent_ink))
            } else {
                radio.shadow(vec![ring(look.line2, 1.5, true)])
            }
        });
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .named(Role::RadioButton, title.clone())
        .aria_toggled(if checked {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .pressable(look)
        .flex()
        .items_center()
        .gap_4()
        .w_full()
        .min_h(px(66.))
        .px_4()
        .py_2()
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_step(PX_15)
                .font_weight(gpui::FontWeight(560.))
                .child(title),
        )
        .child(radio)
}

fn button(
    id: &'static str,
    label: &'static str,
    primary: bool,
    enabled: bool,
    look: &MiniTokens,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(Role::Button, label)
        .when(enabled, |button| button.pressable(look))
        .relative()
        .children(minicode_ui::locator::locator(
            cx,
            if enabled {
                minicode_ui::locator::Target::Press
            } else {
                minicode_ui::locator::Target::Surface
            },
            Some(id.into()),
            label.into(),
        ))
        .flex()
        .items_center()
        .justify_center()
        .h(px(48.))
        .px_5()
        .rounded_full()
        .text_step(PX_14)
        .font_weight(gpui::FontWeight(620.))
        .map(|button| {
            if primary {
                button.bg(look.ink).text_color(look.bg_solid)
            } else {
                button.text_color(look.ink2)
            }
        })
        .when(!enabled, |button| button.opacity(0.4))
        .when(enabled, |button| button.cursor_pointer())
        .child(label)
}

fn small_button(
    id: &'static str,
    label: &'static str,
    look: &MiniTokens,
) -> gpui::Stateful<gpui::Div> {
    let hover = look.sunk2;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(Role::Button, label)
        .pressable(look)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px_4()
        .rounded_full()
        .bg(look.sunk)
        .text_color(look.ink)
        .text_step(PX_13)
        .font_weight(gpui::FontWeight(620.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(label)
}

fn note(message: String, look: &MiniTokens) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_3()
        .pr_3()
        .pl_4()
        .rounded(look.r_lg)
        .bg(look.surface)
        .shadow(vec![ring(look.line, 1., false)])
        .text_color(look.attn)
        .text_step(PX_14)
        .child(div().flex_1().min_w_0().child(message))
}

fn face_color(value: &str, look: &MiniTokens) -> Hsla {
    mascot::profile_color(Some(value), look)
}

fn color_hex(value: u32) -> String {
    format!("#{value:06X}")
}

impl Onboarding {
    fn agent_step(&self, look: &MiniTokens, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let open = self.open.read(cx);
        let machine = open.machine_name().to_owned();
        let home = self.open.clone();
        let sad = |title: String, detail: Option<String>, badge: Option<LucideIcon>| {
            let home = home.clone();
            shaped_state_panel(
                look,
                StatePanel {
                    mood: Mood::Sad,
                    title,
                    detail,
                    badge,
                    action: Some(StateAction {
                        id: "onboarding-retry",
                        label: "Retry",
                        on_click: std::rc::Rc::new(move |_, cx| {
                            home.update(cx, |home, cx| home.retry(cx))
                        }),
                    }),
                    secondary: None,
                },
                PanelShape {
                    compact: true,
                    surface: true,
                    ..PanelShape::default()
                },
            )
        };
        match open.agents() {
            Agents::Loading => vec![rows_skeleton(
                look,
                "onboarding-reading",
                format!("Reading agents on {machine}"),
                SKELETON_ROWS,
            )],
            Agents::Error(message) => vec![sad(message, None, None)],
            Agents::Ready(options) if self.agent(cx).is_none() => {
                use minicode_app_client::rules::model_availability::Decision;
                let detail = match minicode_minibot_logic::rules::agent_options::agent_draft(
                    &options,
                    &self.picks,
                ) {
                    Decision::Empty { failures } => catalog_failure_notes(failures),
                    _ => None,
                };
                vec![sad(
                    "No models available".to_owned(),
                    detail,
                    Some(LucideIcon::Terminal),
                )]
            }
            Agents::Ready(options) => {
                let agent = self.agent(cx);
                let chosen = options.choice.clone();
                let harnesses =
                    options
                        .harnesses
                        .iter()
                        .map(|harness| {
                            let harness = *harness;
                            let model = chosen
                                .as_ref()
                                .filter(|choice| choice.harness == harness)
                                .map(|choice| choice.model.clone());
                            radio_cell(
                                SharedString::from(format!("agent-{harness}")),
                                harness_title_text(harness.as_str()),
                                agent.as_ref().is_some_and(|agent| agent.harness == harness),
                                look,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(harness, model.clone(), cx)
                            }))
                            .into_any_element()
                        })
                        .collect();
                let mut steps =
                    vec![group("Agent", look, cells(look, harnesses)).into_any_element()];
                if let Some(agent) = agent {
                    let offered = options
                        .catalog
                        .models
                        .get(&agent.harness)
                        .filter(|_| options.harnesses.contains(&agent.harness))
                        .map_or(&[][..], Vec::as_slice);
                    if self.picks.is_empty() && !offered.iter().any(|model| model.id == agent.model)
                    {
                        steps.push(
                            div()
                                .child(format!(
                                    "{} · {}",
                                    harness_title_text(agent.harness.as_str()),
                                    minicode_app_client::rules::models::model_id_name(&agent.model)
                                ))
                                .into_any_element(),
                        );
                    }
                    let models = offered
                        .iter()
                        .map(|model| {
                            let (harness, id) = (agent.harness, model.id.clone());
                            radio_cell(
                                SharedString::from(format!("model-{}", model.id)),
                                model.name.clone(),
                                agent.model == model.id,
                                look,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick(harness, Some(id.clone()), cx)
                            }))
                            .into_any_element()
                        })
                        .collect();
                    steps.push(group("Model", look, cells(look, models)).into_any_element());
                }
                steps
            }
        }
    }

    fn name_step(&self, look: &MiniTokens) -> Vec<AnyElement> {
        vec![
            cells(
                look,
                vec![
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(66.))
                        .px_4()
                        .py_2()
                        .text_step(PX_19)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(self.name.clone())
                        .into_any_element(),
                ],
            )
            .into_any_element(),
        ]
    }

    fn look_step(&self, look: &MiniTokens, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let color = face_color(&self.color, look);
        let shapes = div()
            .grid()
            .grid_cols(5)
            .gap_2()
            .p_3()
            .children(mascot::SHAPES.iter().map(|shape| {
                let pressed = self.shape == shape.id;
                let id = shape.id;
                let hover = look.sunk2;
                div()
                    .id(SharedString::from(format!("shape-{id}")))
                    .debug_selector(move || format!("shape-{id}"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .pt_3()
                    .px_1()
                    .pb_2()
                    .rounded(look.r)
                    .text_step(PX_12)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .cursor_pointer()
                    .map(|cell| {
                        if pressed {
                            cell.bg(look.raised).text_color(look.ink).shadow(vec![ring(
                                look.accent,
                                2.,
                                true,
                            )])
                        } else {
                            cell.bg(look.sunk)
                                .text_color(look.ink2)
                                .hover(move |style| style.bg(hover))
                        }
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shape = id;
                        cx.notify();
                    }))
                    .child(mascot::face(shape, color, px(40.), look))
                    .child(shape.name)
            }));
        let swatches = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .px_4()
            .py_2()
            .min_h(px(66.))
            .items_center()
            .children(
                FACE_COLORS
                    .iter()
                    .zip(FACE_COLOR_NAMES)
                    .map(|(value, name)| {
                        let hex = color_hex(*value);
                        let pressed = self.color.eq_ignore_ascii_case(&hex);
                        let fill = face_color(&hex, look);
                        div()
                            .id(SharedString::from(format!("color-{name}")))
                            .debug_selector(move || format!("color-{name}"))
                            .pressable(look)
                            .named(Role::Button, name)
                            .size(px(44.))
                            .rounded_full()
                            .bg(fill)
                            .cursor_pointer()
                            .shadow(if pressed {
                                vec![ring(look.surface, 3., false), ring(fill, 5.5, false)]
                            } else {
                                vec![ring(look.line2, 1., true)]
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.color = hex.clone();
                                cx.notify();
                            }))
                    }),
            );
        let personas = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(TONES.iter().map(|tone| {
                let checked = self.tone == tone.id;
                let id = tone.id;
                let hover = look.raised;
                div()
                    .id(SharedString::from(format!("tone-{}", tone.name)))
                    .debug_selector(move || format!("tone-{}", tone.name))
                    .flex()
                    .flex_col()
                    .items_start()
                    .flex_1()
                    .min_w(px(180.))
                    .gap_3()
                    .p_4()
                    .rounded(look.r_lg)
                    .bg(look.surface)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .shadow(if checked {
                        vec![ring(look.accent, 2., true)]
                    } else {
                        vec![ring(look.line, 1., false)]
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tone = id;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_step(PX_15)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tone.name),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_tl(look.r)
                            .rounded_tr(look.r)
                            .rounded_br(look.r)
                            .rounded_bl(look.r_tail)
                            .bg(look.sunk)
                            .text_color(if checked { look.ink } else { look.ink2 })
                            .text_step(PX_13)
                            .line_height(gpui::relative(1.42))
                            .child(tone.detail),
                    )
            }));
        vec![
            group("Shape", look, cells(look, vec![shapes.into_any_element()])).into_any_element(),
            group(
                "Color",
                look,
                cells(look, vec![swatches.into_any_element()]),
            )
            .into_any_element(),
            group("Personality", look, personas).into_any_element(),
        ]
    }
}

impl Render for Onboarding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let typed = self.name.read(cx).text().trim().to_owned();
        let shown = if typed.is_empty() {
            self.profile.name.clone()
        } else {
            typed
        };
        let machine = self.open.read(cx).machine_name().to_owned();
        let title = match self.step {
            0 => format!("Set up {} on {machine}", self.profile.name),
            1 => "What should I be called?".to_owned(),
            _ => format!("How should {shown} look?"),
        };
        let shape = mascot::shape(Some(self.shape));
        let header = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .text_center()
            .child(mascot::face(
                shape,
                face_color(&self.color, &look),
                px(64.),
                &look,
            ))
            .child(
                div()
                    .id("onboarding-title")
                    .debug_selector(|| "onboarding-title".to_owned())
                    .font_family(look.font_display)
                    .font_weight(look.display_weight)
                    .text_step(PX_22)
                    .line_height(gpui::relative(1.25))
                    .child(title),
            )
            .child(
                div()
                    .id("onboarding-meta")
                    .debug_selector(|| "onboarding-meta".to_owned())
                    .text_color(look.ink2)
                    .text_step(PX_13)
                    .child(format!(
                        "{} of {} · {}",
                        self.step + 1,
                        STEPS.len(),
                        STEPS[self.step]
                    )),
            );
        let body = match self.step {
            0 => self.agent_step(&look, cx),
            1 => self.name_step(&look),
            _ => self.look_step(&look, cx),
        };
        let open = self.open.read(cx);
        let ensure = if self.step == 0 {
            open.ensure.clone().unwrap_or(Ensure::Pending)
        } else {
            open.ensure()
        };
        let ensure_error = match ensure {
            Ensure::Error(message) => Some(message),
            _ => None,
        };
        let home = self.open.clone();
        let named = self.named(cx);
        let ready = self.ready(cx);
        let can_next = match self.step {
            0 => self.agent(cx).is_some(),
            _ => named,
        };
        let last = self.step + 1 == STEPS.len();
        let done_label = if self.busy {
            "Setting up…"
        } else if ready {
            "Done"
        } else {
            "Preparing…"
        };
        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .px_6()
            .mx(px(-24.))
            .mb(px(-32.))
            .pt_8()
            .pb_6()
            .bg(linear_gradient(
                180.,
                linear_color_stop(Hsla { a: 0., ..look.side }, 0.),
                linear_color_stop(look.side, 0.3),
            ))
            .when(self.step > 0, |actions| {
                actions.child(
                    button("onboarding-back", "Back", false, true, &look, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
            })
            .map(|actions| {
                if last {
                    let enabled = ready && named && !self.busy;
                    actions.child(
                        button("onboarding-done", done_label, true, enabled, &look, cx)
                            .when(enabled, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| this.done(cx)))
                            }),
                    )
                } else {
                    actions.child(
                        button("onboarding-next", "Next", true, can_next, &look, cx)
                            .when(can_next, |button| {
                                button.on_click(cx.listener(|this, _, _, cx| this.next(cx)))
                            }),
                    )
                }
            });
        let overflowing = self.scroll.max_offset().y > px(0.);
        let mut actions = (!self.actions_covered).then_some(actions);
        let pinned = (overflowing && !self.actions_covered).then(|| {
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .child(actions.take().expect("one onboarding footer").mx_0().mb_0()),
                )
        });
        let scroll = self.scroll.clone();
        div()
            .id("onboarding")
            .debug_selector(|| "onboarding".to_owned())
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "onboarding",
                "Onboarding",
            ))
            .children(
                (self.step == 0 && can_next)
                    .then(|| minicode_ui::locator::surface(cx, "onboarding-agent", "Agent"))
                    .flatten(),
            )
            .children(
                (self.step == 2)
                    .then(|| minicode_ui::locator::surface(cx, "onboarding-look", "Look"))
                    .flatten(),
            )
            .size_full()
            .flex()
            .text_color(look.ink)
            .child(
                div()
                    .id("onboarding-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .w_full()
                            .max_w(px(760.))
                            .mx_auto()
                            .px_6()
                            .child(header)
                            .children(body)
                            .children(ensure_error.map(|message| {
                                note(message, &look)
                                    .id("onboarding-ensure-error")
                                    .debug_selector(|| "onboarding-ensure-error".to_owned())
                                    .child(
                                        small_button("onboarding-ensure-retry", "Retry", &look)
                                            .on_click(move |_, _, cx| {
                                                home.update(cx, |home, cx| home.retry(cx))
                                            }),
                                    )
                            }))
                            .children(self.name_problem(cx).or_else(|| self.error.clone()).map(
                                |message| {
                                    note(message, &look)
                                        .id("onboarding-error")
                                        .debug_selector(|| "onboarding-error".to_owned())
                                },
                            ))
                            .children(actions)
                            .when(overflowing || self.actions_covered, |column| {
                                column.child(div().h(px(104.)).flex_none())
                            }),
                    ),
            )
            .child(minicode_ui::scrollbar::scroll_handle_bar(
                &self.scroll,
                &self.scrollbar_drag,
                minicode_ui::scrollbar::ScrollbarColors::minibot(&look),
            ))
            .children(pinned)
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, (), window, _| {
                        if (scroll.max_offset().y > px(0.)) != overflowing {
                            minicode_ui::redraw::redraw_next_frame(window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn onboarding_uses_the_conversation_measure_and_its_agent_and_next_controls(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            let tokens = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
            cx.set_global(minicode_ui::field::FieldColors {
                placeholder: tokens.ink3,
                selection: tokens.accent,
                caret: tokens.ink,
            });
            cx.set_global(tokens);
        });
        let open = cx.new(|_| HomeOpen::new("Atlas", false));
        open.update(cx, |open, cx| {
            open.settings(Settings::default(), cx);
            open.catalog(
                Ok(serde_json::from_value(serde_json::json!({
                    "models": {
                        "claude": [{ "id": "claude:opus", "harness": "claude", "name": "Opus" }],
                        "codex": [{ "id": "codex:gpt", "harness": "codex", "name": "GPT" }],
                        "opencode": [{ "id": "opencode:model", "harness": "opencode", "name": "OpenCode model" }],
                        "pi": [{ "id": "pi:model", "harness": "pi", "name": "Pi model" }]
                    }, "errors": {}
                }))
                .expect("synthetic models")),
                cx,
            );
        });
        let profile = serde_json::from_value(serde_json::json!({
            "name": "Mini", "shape": "squircle",
            "color": format!("#{:06X}", FACE_COLORS[0]), "tone": "warm",
            "keepInMind": "", "onboarded": false, "updatedAt": 0
        }))
        .expect("synthetic profile");
        let (page, cx) = cx.add_window_view(|_, cx| Onboarding::new(open, profile, cx));
        cx.simulate_resize(gpui::size(px(1440.), px(900.)));
        cx.run_until_parked();
        let radio = cx.debug_bounds("agent-codex").expect("Codex radio");
        assert_eq!(
            radio.size.width,
            px(712.),
            "the 760 point feed has 24 point insets"
        );
        cx.simulate_click(radio.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            page.read_with(cx, |page, cx| page.agent(cx).expect("chosen agent").harness),
            HarnessId::new("codex")
        );
        for (harness, model) in [
            ("claude", "claude:opus"),
            ("opencode", "opencode:model"),
            ("pi", "pi:model"),
        ] {
            let id = Box::leak(format!("agent-{harness}").into_boxed_str());
            let radio = cx.debug_bounds(id).expect("agent radio");
            cx.simulate_click(radio.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(
                page.read_with(cx, |page, cx| page.agent(cx).expect("chosen agent").harness),
                HarnessId::new(harness)
            );
            let id = Box::leak(format!("model-{model}").into_boxed_str());
            let radio = cx.debug_bounds(id).expect("model radio");
            cx.simulate_click(radio.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(
                page.read_with(cx, |page, cx| page.agent(cx).expect("chosen model").model),
                model
            );
        }
        let next = cx.debug_bounds("onboarding-next").expect("Next");
        cx.simulate_click(next.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.step()), 1);
        assert!(cx.debug_bounds("onboarding-back").is_some());
    }
}
