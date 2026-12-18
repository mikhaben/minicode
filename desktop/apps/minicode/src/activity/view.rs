use super::*;
use minicode_ui::type_scale::TypeScaled;

impl Activity<'_> {
    pub fn phases(&self, blocks: &[Arc<Block>], done: bool) -> impl IntoElement + use<> {
        self.phases_in(blocks, done).px(px(PHASES_PAD_X))
    }

    pub(super) fn phases_in(&self, blocks: &[Arc<Block>], done: bool) -> gpui::Div {
        let phases = build_activity_phases(blocks);
        let last = phases.len().saturating_sub(1);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(PHASES_GAP))
            .children(
                phases
                    .iter()
                    .enumerate()
                    .map(|(index, phase)| self.phase(phase, !done && index == last)),
            )
    }

    pub(super) fn phase(&self, phase: &ActivityPhase, active: bool) -> AnyElement {
        let theme = self.theme;
        if phase.headline.is_none() && phase.steps.len() == 1 {
            return div()
                .flex()
                .min_w_0()
                .items_start()
                .gap(px(ROW_GAP))
                .children(phase_icon(phase.kind, theme).map(|icon| icon.mt(px(LONE_ICON_TOP))))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(self.row(&phase.steps[0], active)),
                )
                .into_any_element();
        }
        let title = activity_phase_title(phase, active);
        let spoken = title.to_string();
        let id = format!("phase-{}", phase.id);
        let label = if active {
            shimmer(format!("{id}-shimmer"), title, theme).into_any_element()
        } else {
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(theme.text_tertiary)
                .group_hover(id.clone(), |style| style.text_color(theme.text_secondary))
                .child(title)
                .into_any_element()
        };
        let inert = phase.steps.is_empty() && !headline_has_more(phase.headline.as_deref());
        if inert {
            return row_frame()
                .children(phase_icon(phase.kind, theme))
                .child(label)
                .into_any_element();
        }
        let waiting = phase.steps.iter().any(|step| needs_approval(step));
        let open = waiting || self.open.get(&phase.id).copied().unwrap_or(active);
        let toggle = self.actions.toggle_phase.clone();
        let phase_id = phase.id.clone();
        let selector = id.clone();
        let header = row_frame()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .group(id.clone())
            .w_full()
            .named(
                gpui::Role::Button,
                if open {
                    format!("Hide the steps for {spoken}")
                } else {
                    format!("Show the steps for {spoken}")
                },
            )
            .aria_expanded(open)
            .cursor_pointer()
            .reachable(minicode_outline(theme))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                toggle(&phase_id, !open, window, cx);
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_shrink_0()
                    .size(px(ICON))
                    .items_center()
                    .justify_center()
                    .children(
                        phase_icon(phase.kind, theme)
                            .map(|icon| icon.group_hover(id.clone(), |style| style.opacity(0.))),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .opacity(0.)
                            .group_hover(id.clone(), |style| style.opacity(1.))
                            .child(Icon::new(
                                if open {
                                    HugeIcon::ChevronDown
                                } else {
                                    HugeIcon::ChevronRight
                                },
                                px(ICON),
                                theme.text_tertiary,
                            )),
                    ),
            )
            .child(label);
        let read_headline =
            self.open.get(&phase.id) == Some(&true) && headline_has_more(phase.headline.as_deref());
        let arrivals = self
            .arrivals
            .borrow_mut()
            .arrive(phase, active && open, self.now);
        let steps = open.then(|| {
            let count = phase.steps.len();
            let selector = format!("{id}-steps");
            let headline = phase
                .headline
                .as_ref()
                .filter(|_| read_headline)
                .map(|headline| {
                    let body = self.markdown(
                        headline.id(),
                        block_text(headline),
                        self.look_for(headline),
                        self.marks(headline),
                    );
                    rail_step(
                        self.spot(
                            headline.id(),
                            div()
                                .debug_selector({
                                    let selector = format!("{id}-headline");
                                    move || selector.clone()
                                })
                                .py(px(ROW_PAD_Y))
                                .child(body)
                                .into_any_element(),
                        ),
                        count == 0,
                        theme,
                    )
                });
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .min_w_0()
                .children(headline)
                .children(phase.steps.iter().enumerate().map(|(index, step)| {
                    let last = index + 1 == count;
                    let row = self.row(step, active);
                    let own = arrivals[index].clone();
                    let next = arrivals.get(index + 1).cloned().flatten();
                    if own.is_none() && next.is_none() {
                        return rail_step(row, last, theme).into_any_element();
                    }
                    let theme = *theme;
                    Reveal::new(Entering::new(own, next), move |beat| {
                        let row = div()
                            .relative()
                            .top(px(beat.rise))
                            .child(bottom_up(
                                div().opacity(beat.opacity).child(row),
                                beat.opacity,
                            ))
                            .into_any_element();
                        rail_step_at(row, last, beat.rail, &theme).into_any_element()
                    })
                    .into_any_element()
                }))
        });
        let steps = steps.map(|steps| {
            if active {
                self.live_window(&id, &phase.id, steps.into_any_element())
            } else {
                steps.into_any_element()
            }
        });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(header)
            .children(steps)
            .into_any_element()
    }

    fn live_window(&self, selector: &str, phase_id: &str, steps: AnyElement) -> AnyElement {
        let scroll = self
            .live
            .borrow_mut()
            .entry(phase_id.to_owned())
            .or_default()
            .clone();
        scroll.enable();
        let handle = scroll.handle.clone();
        let following = scroll.following.clone();
        let keys = scroll.clone();
        let owner = self.owner;
        let selector = format!("{selector}-live");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .w_full()
            .min_w_0()
            .max_h(self.live_height)
            .overflow_y_scroll()
            .track_scroll(&scroll.handle)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .on_key_down(move |event, window, cx| {
                        if scrolling::live_key(&keys, event, window.line_height()) {
                            cx.notify(owner);
                            cx.stop_propagation();
                        }
                    })
                    .on_scroll_wheel(move |event, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height()).y;
                        if live_wheel(&handle, &following, delta) {
                            cx.notify(owner);
                            cx.stop_propagation();
                        }
                    })
                    .child(steps),
            )
            .into_any_element()
    }

    pub fn subagents(&self, blocks: &[Arc<Block>], live: bool) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .items_start()
            .px(px(PHASES_PAD_X))
            .children(blocks.iter().map(|block| self.subagent(block, live)))
    }

    fn subagent(&self, block: &Block, live: bool) -> AnyElement {
        let Block::Tool(tool) = block else {
            return div().into_any_element();
        };
        let linked = tool
            .call_id
            .as_deref()
            .map(|call| native_agents_for_call(self.native_agents, call))
            .unwrap_or_default();
        if linked.is_empty() {
            return self.subagent_line(block, tool, None, live);
        }
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .children(
                linked
                    .into_iter()
                    .map(|native| self.subagent_line(block, tool, Some(native), live)),
            )
            .into_any_element()
    }

    pub(crate) fn native_status(
        &self,
        id: &str,
        native: &NativeAgent,
        status: NativeAgentStatus,
        steps: &[AgentStep],
    ) -> AnyElement {
        let theme = self.theme;
        let tone = if status.failed {
            theme.failed
        } else if status.kind == NativeStatusKind::Waiting {
            theme.needs
        } else {
            theme.text_tertiary
        };
        let words = if status.kind == NativeStatusKind::Running {
            let ticked = self
                .native_ticked
                .get(id)
                .cloned()
                .unwrap_or_else(|| Ticked::still(&native_work(steps)));
            let label = ticker(
                &ticked,
                px(TICKER_HEIGHT),
                LINE / TEXT.size(),
                &format!("{id}-work"),
                |work, which| {
                    let label = if work.wave {
                        shimmer(format!("{id}-work-{which}"), work.label.clone(), theme)
                            .into_any_element()
                    } else {
                        div()
                            .min_w_0()
                            .truncate()
                            .child(work.label.clone())
                            .into_any_element()
                    };
                    div()
                        .flex()
                        .h_full()
                        .min_w_0()
                        .items_center()
                        .child(label)
                        .into_any_element()
                },
            );
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(ROW_GAP))
                .children(status.words.map(|tag| {
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(format!("{tag} \u{b7}"))
                }))
                .child(label)
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .child(status.words.unwrap_or_default())
                .into_any_element()
        };
        let selector = format!("{id}-native");
        let frame = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .min_w_0()
            .items_center()
            .text_color(tone)
            .child(words);
        match native
            .last_operation
            .as_ref()
            .and_then(|operation| operation.reason.clone())
        {
            Some(reason) => frame.tooltip(tooltip(reason)).into_any_element(),
            None => frame.into_any_element(),
        }
    }

    fn marks(&self, block: &Block) -> Option<FindMarks> {
        self.find.map(|find| find.marks(block.id()))
    }

    fn row(&self, block: &Block, live: bool) -> AnyElement {
        self.spot(block.id(), self.drawn_row(block, live))
    }

    fn drawn_row(&self, block: &Block, live: bool) -> AnyElement {
        let theme = self.theme;
        if is_subagent_block(block) {
            return self.subagent(block, live);
        }
        if is_thinking_block(block) {
            let text = prose_summary(block_text(block));
            let open = self.expanded.contains(block.id());
            let text = if text.is_empty() || open {
                THINKING.to_owned()
            } else {
                text
            };
            return self
                .opening_row(block, text, theme.text_tertiary, theme.text_secondary)
                .into_any_element();
        }
        if let Block::System(system) = block {
            if let Some(meta) = &system.interjection {
                return self.interjection_row(&system.id, meta, &system.text);
            }
            return line_row(
                system.text.trim().to_owned(),
                theme.text_tertiary,
                self.marks(block).as_ref(),
            )
            .into_any_element();
        }
        if is_prose_block(block) {
            return self
                .opening_row(
                    block,
                    prose_summary(block_text(block)),
                    theme.text_secondary,
                    theme.text,
                )
                .into_any_element();
        }
        self.tool_row(block).into_any_element()
    }

    fn tool_row(&self, block: &Block) -> impl IntoElement {
        let theme = self.theme;
        let marks = self.marks(block);
        let marks = marks.as_ref();
        let label = tool_call_label(block, self.cwd);
        let state = tool_call_state(block);
        let failed = state == CallState::Rejected;
        let spoken = label.clone();
        let display = resolve_tool_call_display(&label, tool_preview(block), self.cwd, self.home);
        let selector = format!("tool-{}", block.id());
        let summary = match (display.action, display.target) {
            (Some(action), Some(target)) => {
                let target_tone = if failed {
                    theme.failed
                } else {
                    theme.text_secondary
                };
                let target = if display.is_file {
                    let mut chip = mono(self.look)
                        .flex()
                        .min_w_0()
                        .max_w_full()
                        .items_center()
                        .gap(px(CHIP_GAP))
                        .rounded(RADIUS_DESKTOP.xs)
                        .px(px(CHIP_PAD_X))
                        .bg(theme.fill_hover)
                        .text_color(target_tone)
                        .child(if action == LIST_ACTION {
                            folder_type_icon(&display.file_name, px(FILE_ICON))
                        } else {
                            file_type_icon(&display.file_name, px(FILE_ICON))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(find_marked(target.clone(), marks)),
                        );
                    if let Some(path) = display.file_path {
                        let open = if matches!(action.as_str(), "Edit" | "Write") {
                            self.actions
                                .open_diff
                                .as_ref()
                                .unwrap_or(&self.actions.open_path)
                                .clone()
                        } else {
                            self.actions.open_path.clone()
                        };
                        let (control, link) = (theme.fill_control, theme.link);
                        let chip_id = format!("{selector}-file");
                        chip = chip
                            .py(px(CHIP_PAD_Y))
                            .my(px(-CHIP_PAD_Y))
                            .hover(move |style| style.bg(control).text_color(link));
                        let preview = tool_preview(block).filter(|preview| preview.kind == minicode_connection::minicode_protocol::sessions::PreviewKind::Write
                            && display.preview_matches_file
                            && (preview.content_only || preview.lines.as_ref().is_some_and(|lines| lines.iter().any(|line| line.kind != minicode_connection::minicode_protocol::sessions::PreviewLineKind::Context))));
                        tool_diff::ToolDiff {
                            id: chip_id,
                            tool_id: block.id().to_owned(),
                            label: target.to_owned(),
                            path: CodePath { path, line: None },
                            preview: preview.cloned(),
                            cwd: self.cwd.unwrap_or_default().to_owned(),
                            theme: *theme,
                            mono: self.look.mono_family.clone(),
                            open,
                            child: chip.into_any_element(),
                        }
                        .into_any_element()
                    } else {
                        chip.into_any_element()
                    }
                } else {
                    mono(self.look)
                        .flex()
                        .min_w_0()
                        .flex_1()
                        .pl(px(TARGET_PAD_LEFT))
                        .text_color(target_tone)
                        .child(div().min_w_0().truncate().child(find_marked(target, marks)))
                        .into_any_element()
                };
                div()
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(if failed {
                                theme.failed
                            } else {
                                theme.text_tertiary
                            })
                            .child(find_marked(action, marks)),
                    )
                    .child(target)
                    .into_any_element()
            }
            _ => mono(self.look)
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(if failed {
                    theme.failed
                } else {
                    theme.text_tertiary
                })
                .child(find_marked(label, marks))
                .into_any_element(),
        };
        let pending = needs_approval(block);
        let mark = (failed && !pending).then(|| Icon::new(HugeIcon::X, px(ICON), theme.failed));
        let detail = match block {
            Block::Tool(tool) if failed && !pending => tool
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|detail| !detail.is_empty()),
            _ => None,
        };
        let Some(detail) = detail else {
            let row = row_frame()
                .debug_selector(move || selector.clone())
                .child(summary)
                .children(mark);
            let output = tool_preview(block)
                .filter(|_| self.expanded.contains(block.id()))
                .and_then(|preview| preview.output.as_deref())
                .map(str::trim)
                .filter(|output| !output.is_empty());
            return match output {
                Some(output) => div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(row)
                    .child(self.report(
                        format!("tool-{}-output", block.id()),
                        output,
                        theme.text_secondary,
                        marks,
                    ))
                    .into_any_element(),
                None => row.into_any_element(),
            };
        };
        let open = self.expanded.contains(block.id());
        let toggle = self.actions.toggle_row.clone();
        let id = block.id().to_owned();
        let header = row_frame()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .named(
                gpui::Role::Button,
                format!(
                    "{} error details for {spoken}",
                    if open { "Hide" } else { "Show" }
                ),
            )
            .aria_expanded(open)
            .cursor_pointer()
            .reachable(minicode_outline(theme))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                toggle(&id, !open, window, cx);
            })
            .child(summary)
            .children(mark)
            .child(Icon::new(
                if open {
                    HugeIcon::ChevronDown
                } else {
                    HugeIcon::ChevronRight
                },
                px(ICON),
                theme.failed.opacity(ERROR_CHEVRON_ALPHA),
            ));
        let body = open.then(|| {
            self.report(
                format!("tool-{}-error", block.id()),
                detail,
                theme.failed.opacity(REPORT_FAILED_ALPHA),
                marks,
            )
        });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(header)
            .children(body)
            .into_any_element()
    }

    fn report(
        &self,
        selector: String,
        text: &str,
        color: Hsla,
        marks: Option<&FindMarks>,
    ) -> gpui::Div {
        div()
            .debug_selector(move || selector.clone())
            .min_w_0()
            .py(px(ROW_PAD_Y))
            .font_family(self.look.mono_family.clone())
            .text_step(REPORT_TEXT)
            .line_height(px(LINE))
            .text_color(color)
            .child(find_marked(text.to_owned(), marks))
    }

    fn look_for(&self, block: &Block) -> Rc<MarkdownLook> {
        if matches!(block, Block::Reasoning(_)) {
            let mut look = (**self.look).clone();
            look.ink = self.theme.text_tertiary;
            Rc::new(look)
        } else {
            self.look.clone()
        }
    }

    pub(super) fn linked(
        &self,
        id: SharedString,
        blocks: Vec<Arc<minicode_markdown::TopBlock>>,
        look: Rc<MarkdownLook>,
    ) -> Markdown {
        let (copy, open) = (self.actions.copy.clone(), self.actions.open_path.clone());
        Markdown::new(id.clone(), blocks, look)
            .when_some(self.actions.path_menu.clone(), |markdown, menu| {
                markdown.on_path_menu(move |path, position, window, cx| {
                    menu(path, position, window, cx)
                })
            })
            .when_some(self.actions.open_inline_path.clone(), |markdown, open| {
                markdown.on_inline_code_path(move |path, window, cx| open(path, window, cx))
            })
            .when_some(self.actions.image.clone(), |markdown, image| {
                markdown.on_image(move |inline, size| image(inline, size))
            })
            .when_some(self.actions.selection.clone(), |markdown, selection| {
                markdown.selectable(selection, id)
            })
            .on_copy(move |text, window, cx| copy(text, window, cx))
            .on_code_path(move |path, window, cx| open(path, window, cx))
            .link_root(self.cwd, self.home)
    }

    fn markdown(
        &self,
        id: &str,
        text: &str,
        look: Rc<MarkdownLook>,
        marks: Option<FindMarks>,
    ) -> AnyElement {
        match self.documents.get(id) {
            Some(document) => self
                .linked(
                    SharedString::from(format!("opened-{id}")),
                    document.blocks().to_vec(),
                    look,
                )
                .find(marks)
                .into_any_element(),
            None => div()
                .text_color(look.ink)
                .child(find_marked(text.to_owned(), marks.as_ref()))
                .into_any_element(),
        }
    }

    fn opening_row(
        &self,
        block: &Block,
        label: String,
        color: Hsla,
        hover: Hsla,
    ) -> impl IntoElement {
        let id = block.id().to_owned();
        let selector = format!("row-{id}");
        let open = self.expanded.contains(&id);
        let toggle = self.actions.toggle_row.clone();
        let group = selector.clone();
        let thinking = matches!(block, Block::Reasoning(_));
        let spoken = match (open, thinking) {
            (true, true) => "Hide thinking".to_owned(),
            (true, false) => "Hide the full note".to_owned(),
            (false, true) => format!("Show thinking: {label}"),
            (false, false) => format!("Agent said: {label}"),
        };
        let header = row_frame()
            .id(SharedString::from(selector.clone()))
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .group(group.clone())
            .named(gpui::Role::Button, spoken)
            .aria_expanded(open)
            .cursor_pointer()
            .reachable(minicode_outline(self.theme))
            .on_click({
                let id = id.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(&id, !open, window, cx);
                }
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(color)
                    .group_hover(group, move |style| style.text_color(hover))
                    .child(find_marked(label, self.marks(block).as_ref())),
            );
        let body = open.then(|| {
            let selector = format!("{selector}-open");
            div()
                .debug_selector(move || selector.clone())
                .min_w_0()
                .pb(px(OPENED_PAD_BOTTOM))
                .child(self.markdown(
                    &id,
                    block_text(block),
                    self.look_for(block),
                    self.marks(block),
                ))
        });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(header)
            .children(body)
    }
}
