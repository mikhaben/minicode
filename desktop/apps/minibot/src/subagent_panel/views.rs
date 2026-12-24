use super::*;
use minicode_ui::type_scale::TypeScaled;

fn tool_icon(kind: Option<&str>) -> LucideIcon {
    match kind {
        Some("read") => LucideIcon::FileText,
        Some("edit" | "move") => LucideIcon::Pencil,
        Some("delete") => LucideIcon::Trash2,
        Some("search") => LucideIcon::Search,
        Some("execute") => LucideIcon::Terminal,
        Some("fetch") => LucideIcon::Globe,
        Some("think") => LucideIcon::Brain,
        _ => LucideIcon::CircleHelp,
    }
}

fn steps(t: &MiniTokens, lines: Vec<StepLine>) -> Option<gpui::Div> {
    if lines.is_empty() {
        return None;
    }
    let count = lines.len();
    Some(
        div()
            .flex()
            .flex_col()
            .children(lines.into_iter().enumerate().map(|(index, line)| {
                let last = index + 1 == count;
                match line {
                    StepLine::Said { id, text, now } => {
                        let words = if now {
                            sheen(format!("sa-say-{id}"), text, t.ink3, t.ink)
                        } else {
                            text.into_any_element()
                        };
                        div()
                            .p(px(8.))
                            .text_color(if last { t.ink } else { t.ink2 })
                            .text_step(TEXT_MD)
                            .line_height(relative(BODY_LINE))
                            .child(words)
                            .into_any_element()
                    }
                    StepLine::Tool {
                        id,
                        text,
                        tool_kind,
                        failed,
                        now,
                    } => {
                        let mono = tool_kind.as_deref() == Some("execute");
                        let words = if now {
                            sheen(format!("sa-step-{id}"), text, t.ink3, t.ink)
                        } else {
                            text.into_any_element()
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_h(px(LEAD_BOX))
                            .px(px(8.))
                            .rounded(t.r_sm)
                            .text_color(if failed { t.attn } else { t.ink2 })
                            .child(Icon::new(
                                tool_icon(tool_kind.as_deref()),
                                px(SMALL_ICON),
                                t.ink3,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_step(if mono { TEXT_XS } else { TEXT_SM })
                                    .when(mono, |title| title.font_family(t.font_mono))
                                    .child(words),
                            )
                            .into_any_element()
                    }
                }
            })),
    )
}

pub(super) fn runtime_pill(
    t: &MiniTokens,
    harness: &str,
    model: Option<&str>,
    effort: Option<&str>,
    stop: Option<(bool, OnStop)>,
) -> gpui::Div {
    let dot = || div().text_color(t.ink3).child("·");
    let name = runtime_model(harness, model);
    let has_stop = stop.is_some();
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .max_w_full()
        .h(px(RUNTIME_HEIGHT))
        .pl(px(PILL_PAD))
        .pr(px(if has_stop {
            (RUNTIME_HEIGHT - STOP) / 2.
        } else {
            PILL_PAD
        }))
        .rounded_full()
        .bg(t.surface)
        .shadow(vec![card_ring(t)])
        .text_color(t.ink2)
        .text_step(TEXT_SM)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(harness_mark(
                    &minicode_connection::minicode_protocol::HarnessId::new(harness),
                    px(MARK_SIZE),
                    t.ink,
                ))
                .child(
                    div()
                        .text_color(t.ink)
                        .font_weight(FontWeight(600.))
                        .child(harness_title_text(harness)),
                )
                .children(name.map(|name| div().flex().gap(px(8.)).child(dot()).child(name)))
                .children(effort.map(|effort| {
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(dot())
                        .child(effort_word(effort))
                })),
        )
        .children(stop.map(|(enabled, on_stop)| {
            div()
                .id("subagent-stop")
                .debug_selector(|| "subagent-stop".to_owned())
                .named(gpui::Role::Button, "Stop")
                .pressable(t)
                .size(px(STOP))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(t.ink)
                .when(!enabled, |button| button.opacity(DISABLED))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .on_click(move |_, window, cx| on_stop(window, cx))
                })
                .child(
                    div()
                        .size(px(STOP_SQUARE))
                        .rounded(px(STOP_SQUARE_RADIUS))
                        .bg(t.bg_solid),
                )
        }))
}

impl Subagents {
    fn row(&self, t: &MiniTokens, row: &SubagentRow, cx: &mut Context<Subagents>) -> AnyElement {
        let id = row.id.clone();
        let group = SharedString::from(format!("sa-row-{id}"));
        div()
            .id(SharedString::from(format!("subagent-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("subagent-{id}")
            })
            .group(group.clone())
            .role(gpui::Role::Button)
            .pressable(t)
            .flex()
            .items_center()
            .gap(px(12.))
            .w_full()
            .min_h(px(60.))
            .py(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .rounded(t.r)
            .hover(|row| row.bg(t.surface))
            .cursor_pointer()
            .on_click(
                cx.listener(move |subagents, _, _, cx| subagents.open_row(Some(id.clone()), cx)),
            )
            .when_some(row.reason.clone(), |row, reason| {
                row.aria_description(reason.clone())
                    .tooltip(minibot_native::settings::ui::tooltip(reason, t))
            })
            .child(
                div()
                    .size(px(LEAD_BOX))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(subagent_face(row, ROW_FACE, t)),
            )
            .child(self.row_text(t, row, TEXT_MD.size()))
            .child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover(group, |chevron| chevron.visible())
                    .child(Icon::new(LucideIcon::ChevronRight, px(SMALL_ICON), t.ink3)),
            )
            .into_any_element()
    }

    fn row_text(&self, t: &MiniTokens, row: &SubagentRow, size: f32) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_color(t.ink)
                    .text_size(px(size))
                    .line_height(relative(1.3))
                    .font_weight(FontWeight(600.))
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .child(status_line(
                        t,
                        &row.view,
                        &format!("subagent-status-{}", row.id),
                    ))
                    .children(row.reason.as_deref().map(|reason| {
                        let selector = format!("subagent-reason-{}", row.id);
                        div()
                            .debug_selector(move || selector)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_step(TEXT_SM)
                            .text_color(t.ink3)
                            .child(reason.lines().next().unwrap_or_default().trim().to_owned())
                    })),
            )
    }

    fn group(
        &self,
        t: &MiniTokens,
        caption: &'static str,
        rows: &[SubagentRow],
        cx: &mut Context<Subagents>,
    ) -> Option<gpui::Div> {
        if rows.is_empty() {
            return None;
        }
        Some(
            div()
                .child(
                    div()
                        .pt(px(8.))
                        .px(px(12.))
                        .pb(px(4.))
                        .text_color(t.ink3)
                        .text_step(TEXT_SM)
                        .font_weight(FontWeight(600.))
                        .child(caption),
                )
                .children(rows.iter().map(|row| self.row(t, row, cx))),
        )
    }

    fn close_button(&self, t: &MiniTokens, cx: &mut Context<Subagents>) -> Stateful<gpui::Div> {
        icon_button("subagents-close", "Close sub-agents", LucideIcon::X, t)
            .on_click(cx.listener(|subagents, _, _, cx| subagents.close(cx)))
    }

    fn back_button(&self, t: &MiniTokens, cx: &mut Context<Subagents>) -> Stateful<gpui::Div> {
        icon_button(
            "subagents-back",
            "All sub-agents",
            LucideIcon::ChevronLeft,
            t,
        )
        .on_click(cx.listener(|subagents, _, _, cx| subagents.open_row(None, cx)))
    }

    pub(super) fn list(
        &self,
        t: &MiniTokens,
        panel: Option<&SubagentPanel>,
        cx: &mut Context<Subagents>,
    ) -> gpui::Div {
        let listed = panel.map_or(0, |panel| listed_rows(panel).len());
        let live = self.live.read(cx);
        let name = crate::identity::name(live);
        let title = if live.follows().is_some() {
            name.as_str()
        } else {
            TITLE
        };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .min_h(px(HEAD_MIN))
            .pt(px(12.))
            .pr(px(12.))
            .pb(px(8.))
            .pl(px(24.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.))
                    .whitespace_nowrap()
                    .text_color(t.ink)
                    .text_step(TEXT_LG)
                    .line_height(relative(1.2))
                    .font_weight(FontWeight(650.))
                    .letter_spacing(px(TEXT_LG.size() * TITLE_TRACK_EM))
                    .child(title.to_owned())
                    .when(listed > 0, |title| {
                        title.child(
                            div()
                                .flex_none()
                                .text_color(t.ink3)
                                .text_step(TEXT_MD)
                                .font_weight(FontWeight(560.))
                                .child(listed.to_string()),
                        )
                    }),
            )
            .child(self.close_button(t, cx));
        let mut body = div()
            .id("subagents-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.))
            .pb(px(16.))
            .flex()
            .flex_col()
            .children(self.error.clone().map(|error| {
                div()
                    .mx(px(12.))
                    .mb(px(8.))
                    .text_color(t.attn)
                    .text_step(TEXT_SM)
                    .child(error)
            }));
        if let Some(panel) = panel {
            let agents = self.group(t, "Agents", &panel.agents, cx);
            let builtin = self.group(t, "Built-in", &panel.builtin, cx);
            let spaced = agents.is_some();
            body = body
                .children(agents)
                .children(builtin.map(|group| group.when(spaced, |group| group.mt(px(8.)))));
            if !panel.earlier.is_empty() {
                let open = self.earlier;
                body = body.child(
                    div()
                        .mt(px(8.))
                        .child(
                            div()
                                .id("subagents-earlier")
                                .debug_selector(|| "subagents-earlier".to_owned())
                                .named(
                                    gpui::Role::Button,
                                    format!("Earlier {}", panel.earlier.len()),
                                )
                                .aria_expanded(open)
                                .pressable(t)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .w_full()
                                .h(px(44.))
                                .px(px(12.))
                                .rounded(t.r_sm)
                                .text_color(t.ink3)
                                .text_step(TEXT_SM)
                                .font_weight(FontWeight(600.))
                                .hover(|button| button.bg(t.surface).text_color(t.ink2))
                                .cursor_pointer()
                                .on_click(cx.listener(|subagents, _, _, cx| {
                                    subagents.earlier = !subagents.earlier;
                                    cx.notify();
                                }))
                                .child("Earlier")
                                .child(panel.earlier.len().to_string())
                                .child(div().flex_1())
                                .child(Icon::new(
                                    if open {
                                        LucideIcon::ChevronDown
                                    } else {
                                        LucideIcon::ChevronRight
                                    },
                                    px(SMALL_ICON),
                                    t.ink3,
                                )),
                        )
                        .when(open, |earlier| {
                            earlier.children(panel.earlier.iter().map(|row| self.row(t, row, cx)))
                        }),
                );
            }
            if panel.count == 0 {
                let helper = helper_tokens(t);
                let face = |size: f32| {
                    mascot::face(
                        mascot::shape(Some(HELPER_SHAPE)),
                        t.helper_face,
                        px(size),
                        &helper,
                    )
                };
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(56.))
                        .pb(px(56.))
                        .px(px(32.))
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(2.))
                                .mb(px(8.))
                                .child(face(EMPTY_BIG))
                                .child(face(EMPTY_SMALL)),
                        )
                        .child(
                            div()
                                .text_step(TEXT_LG)
                                .font_weight(FontWeight(620.))
                                .child(EMPTY_TITLE),
                        )
                        .child(
                            div()
                                .max_w(px(260.))
                                .text_center()
                                .text_color(t.ink3)
                                .text_step(TEXT_MD)
                                .line_height(relative(BODY_LINE))
                                .child(format!(
                                    "When {name} hands part of a job to a helper, it shows up here."
                                )),
                        ),
                );
            }
        }
        div().flex().flex_col().size_full().child(head).child(body)
    }

    pub(super) fn detail_head(
        &self,
        t: &MiniTokens,
        row: &SubagentRow,
        cx: &mut Context<Subagents>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .min_h(px(HEAD_MIN))
            .pt(px(12.))
            .pr(px(12.))
            .pb(px(8.))
            .pl(px(8.))
            .child(self.back_button(t, cx))
            .child(
                div()
                    .size(px(LEAD_BOX))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .child(subagent_face(row, ROW_FACE, t)),
            )
            .child(self.row_text(t, row, TEXT_BASE))
            .child(self.close_button(t, cx))
    }

    pub(super) fn run_view(
        &mut self,
        t: &MiniTokens,
        row: &SubagentRow,
        window: &mut Window,
        cx: &mut Context<Subagents>,
    ) -> gpui::Div {
        let live = self.live.read(cx);
        let Some(view) = live
            .home
            .as_ref()
            .and_then(|home| subagent_run_view(home, row))
        else {
            return div();
        };
        let name = crate::identity::name(live);
        let available = matches!(live.status, crate::live::Status::Open { .. });
        let asker_face = crate::identity::face(live, "subagent-asker".into(), ASKER_FACE, t, false);
        let home_id = live.home_id().map(str::to_owned);
        let agent = row.run().and_then(|run| run.native.clone());
        let stop_key = agent.as_ref().map(|agent| {
            format!(
                "stop:{}:{}",
                agent.id,
                agent
                    .execution
                    .as_ref()
                    .map_or("", |execution| execution.id.as_str())
            )
        });
        let outcome = stop_key
            .as_ref()
            .and_then(|key| self.commands.get(key))
            .cloned();
        let stopping = match &outcome {
            Some(Outcome::Pending | Outcome::Uncertain { .. }) => true,
            Some(Outcome::Accepted { command_id }) => agent
                .as_ref()
                .and_then(|agent| agent.last_operation.as_ref())
                .is_none_or(|operation| &operation.operation_id != command_id),
            _ => false,
        };
        let execution_id = view
            .controls
            .as_ref()
            .and_then(|controls| controls.stop.clone());
        let stop_call = match (&agent, &execution_id, &home_id, &stop_key) {
            (Some(agent), Some(execution_id), Some(session_id), Some(key)) => Some((
                key.clone(),
                SessionNativeStopParams {
                    session_id: session_id.clone(),
                    agent_id: agent.id.clone(),
                    execution_id: execution_id.clone(),
                    app: None,
                },
            )),
            _ => None,
        };
        let stopper = |this: gpui::WeakEntity<Subagents>| {
            let call = stop_call.clone();
            move |_: &mut Window, cx: &mut App| {
                if let Some((key, params)) = call.clone() {
                    let _gone = this.update(cx, |subagents, cx| {
                        subagents.command::<SessionsNativeAgentsStop>(key, params, cx)
                    });
                }
            }
        };
        let stop = view.actions.stop.then(|| {
            let enabled = available && execution_id.is_some() && !stopping;
            let on_stop: OnStop = Box::new(stopper(cx.weak_entity()));
            (enabled, on_stop)
        });
        let note = {
            let this = cx.weak_entity();
            let key = stop_key.clone();
            operation(
                t,
                "subagent-stop-retry",
                outcome.as_ref(),
                t.attn,
                move |_, cx| {
                    if let Some(key) = key.clone() {
                        let _gone = this.update(cx, |subagents, cx| {
                            subagents.retry::<SessionsNativeAgentsStop>(key, cx)
                        });
                    }
                },
            )
        };
        let requests: Vec<AnyElement> = match (&agent, &home_id) {
            (Some(agent), Some(session_id)) => view
                .interactions
                .iter()
                .filter_map(|interaction| {
                    self.native_request(
                        t,
                        session_id,
                        &agent.id,
                        interaction,
                        available,
                        window,
                        cx,
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        let ending = view.ending.clone().map(|ending| {
            let mut shown = row.view.clone();
            shown.work.label = ending;
            div()
                .px(px(8.))
                .text_step(TEXT_SM)
                .font_weight(FontWeight(600.))
                .child(status_line(
                    t,
                    &shown,
                    &format!("subagent-ending-{}", row.id),
                ))
        });
        let trail = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(4.))
            .px(px(8.))
            .pb(px(8.))
            .when(!view.brief.is_empty(), |trail| {
                trail.child(
                    div()
                        .py(px(12.))
                        .px(px(16.))
                        .rounded(t.r)
                        .rounded_bl(t.r_tail)
                        .bg(t.surface)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_color(t.ink3)
                                .text_step(TEXT_XS)
                                .font_weight(FontWeight(600.))
                                .child(asker_face)
                                .child(format!("{name} asked")),
                        )
                        .child(
                            div()
                                .mt(px(8.))
                                .text_step(TEXT_MD)
                                .line_height(relative(BODY_LINE))
                                .child(view.brief.clone()),
                        ),
                )
            })
            .children(steps(t, step_lines(&view.steps, row.view.work.live)))
            .children(view.result.clone().map(|result| {
                let document = Document::new(&result);
                let cwd = self
                    .live
                    .read(cx)
                    .home
                    .as_ref()
                    .map(|home| home.session.cwd.clone());
                let conversation = self.conversation.clone();
                div().text_step(TEXT_MD).child(
                    Markdown::new(
                        SharedString::from(format!("subagent-result-{}", row.id)),
                        document.blocks().to_vec(),
                        self.markdown.clone(),
                    )
                    .link_root(cwd.as_deref(), None)
                    .on_code_path(move |path, window, cx| {
                        conversation.update(cx, |conversation, cx| {
                            conversation.open_file_path(path, window, cx)
                        });
                    })
                    .on_copy(|code, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()))
                    }),
                )
            }))
            .children(requests)
            .children(ending)
            .children(view.refusal.clone().map(|refusal| {
                let selector = format!("subagent-refusal-{}", row.id);
                div()
                    .debug_selector(move || selector)
                    .px(px(8.))
                    .text_step(TEXT_MD)
                    .line_height(relative(BODY_LINE))
                    .text_color(t.attn)
                    .child(refusal)
            }));
        let foot = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_start()
            .gap(px(8.))
            .pt(px(8.))
            .px(px(16.))
            .pb(px(16.))
            .children(note)
            .child(runtime_pill(
                t,
                &view.runtime.harness,
                view.runtime.model.as_deref(),
                view.runtime.effort.as_deref(),
                stop,
            ));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.detail_head(t, row, cx))
            .child(
                div()
                    .id("subagent-run")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(16.))
                    .child(trail),
            )
            .child(foot)
    }

    pub(super) fn unavailable(
        &self,
        t: &MiniTokens,
        loaded: bool,
        cx: &mut Context<Subagents>,
    ) -> gpui::Div {
        let (text, color) = match &self.error {
            Some(error) => (error.clone(), t.attn),
            None if loaded => (GONE.to_owned(), t.attn),
            None => (LOADING.to_owned(), t.attn),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(HEAD_MIN))
                    .pt(px(12.))
                    .pr(px(12.))
                    .pb(px(8.))
                    .pl(px(24.))
                    .child(self.back_button(t, cx))
                    .child(
                        div()
                            .flex_1()
                            .text_step(TEXT_LG)
                            .font_weight(FontWeight(650.))
                            .child(if loaded { UNAVAILABLE } else { TITLE }),
                    )
                    .child(self.close_button(t, cx)),
            )
            .child(
                div()
                    .mx(px(12.))
                    .mb(px(8.))
                    .text_color(color)
                    .text_step(TEXT_SM)
                    .child(text),
            )
    }
}
