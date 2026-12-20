use super::*;
use minicode_ui::type_scale::TypeScaled;

impl Transcript {
    pub fn set_vocabulary(
        &mut self,
        kinds: HashMap<String, minicode_app_client::rules::skills::SlashKind>,
        labels: HashSet<String>,
    ) {
        self.slash_kinds = kinds;
        self.mention_labels = labels;
    }

    pub(super) fn user_highlights(
        &self,
        text: &str,
        marks: Option<&FindMarks>,
        theme: &Theme,
    ) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
        let tokens = crate::composer_menus::token_highlights(
            text,
            &self.slash_kinds,
            &self.mention_labels,
            theme,
        )
        .into_iter()
        .map(|highlight| {
            (
                highlight.range,
                gpui::HighlightStyle {
                    color: Some(highlight.color),
                    ..Default::default()
                },
            )
        });
        let found = marks
            .map(|marks| marks.colored(text))
            .unwrap_or_default()
            .into_iter()
            .map(|(range, color)| {
                (
                    range,
                    gpui::HighlightStyle {
                        background_color: Some(color),
                        ..Default::default()
                    },
                )
            });
        gpui::combine_highlights(tokens, found).collect()
    }

    pub(super) fn user_bubble(
        &self,
        turn: &UserTurnView,
        paint: &Paint,
        incoming: Option<&AgentMessage>,
        id: &str,
        ghost: bool,
    ) -> AnyElement {
        let block = &turn.block;
        let (text, foot) = match incoming {
            Some(message) => (
                message.body.clone(),
                minicode_app_client::rules::message_foot::UserFoot {
                    copy: !message.body.trim().is_empty() || !block.attachments.is_empty(),
                    sent_at: (!ghost)
                        .then(|| minicode_app_client::rules::session_turns::sent_at(block))
                        .flatten(),
                },
            ),
            None => {
                let Some(foot) = user_foot(turn) else {
                    return div().into_any_element();
                };
                (
                    turn.envelope
                        .as_ref()
                        .map_or_else(|| block.text.clone(), |envelope| envelope.body.clone()),
                    foot,
                )
            }
        };
        let theme = paint.theme;
        let id = id.to_owned();
        let text_id: SharedString = if incoming.is_some() {
            format!("{id}-text").into()
        } else {
            format!("user-{}", block.id).into()
        };
        let lines = self.wrapped_lines(&id);
        let expanded = self.expanded.contains(&id);
        let counted = lines.get();
        let chat = paint.layout == TranscriptLayout::Chat;
        let single = chat
            && counted == 1
            && !block.draft
            && block.attachments.is_empty()
            && block.note_card.is_none();
        let handoff = self.handoff_line(&id, block, theme);
        let mentioned = super::automation_mentions::mentioned(&text);
        let measured = mentioned
            .as_ref()
            .map_or_else(|| text.clone(), |mentioned| mentioned.display.clone());
        let linked = mentioned
            .is_none()
            .then(|| parse_user_message_link(&text))
            .flatten();
        let marks = paint.find.map(|find| find.marks(&block.id));
        let found = paint
            .find
            .is_some_and(|find| find.current_block.as_deref() == Some(block.id.as_str()));
        let clampable = linked.is_none() && !found;
        let body = (!text.is_empty()).then(|| {
            let clamp = match (&linked, mentioned) {
                (_, Some(mentioned)) => div()
                    .min_w_0()
                    .child(super::automation_mentions::MentionedText {
                        id: text_id.clone(),
                        highlights: self.user_highlights(&mentioned.display, marks.as_ref(), theme),
                        mentioned,
                        known: self.automation_ids.clone(),
                        theme: *theme,
                        open: paint.actions.open_automation.clone(),
                        selection: paint.actions.selection.clone(),
                    })
                    .when(!expanded && !found, |body| {
                        body.line_clamp(USER_CLAMP).text_ellipsis()
                    })
                    .into_any_element(),
                (Some(message), None) => LinkedText {
                    id: SharedString::from(format!("{id}-text")),
                    message: message.clone(),
                    metadata: crate::link_preview::parse_user_message_links(&text)
                        .into_iter()
                        .filter_map(|(_, link)| {
                            self.links
                                .get(&link.url)
                                .map(|meta| (link.url, meta.clone()))
                        })
                        .collect(),
                    look: crate::link_preview::LinkTextLook::Minicode(Rc::new(*theme)),
                    open: Rc::new(|url, _, cx| cx.open_url(url)),
                    marks: marks.clone(),
                    highlights: [
                        self.user_highlights(&message.before, None, theme),
                        self.user_highlights(&message.after, None, theme),
                    ],
                }
                .into_any_element(),
                (None, None) => {
                    div()
                        .min_w_0()
                        .child(minicode_ui::text_selection::selectable_text(
                            paint.actions.selection.as_ref(),
                            text_id,
                            text.clone().into(),
                            gpui::StyledText::new(text.clone()).with_highlights(
                                self.user_highlights(&text, marks.as_ref(), theme),
                            ),
                        ))
                        .when(clampable && !expanded, |body| {
                            body.line_clamp(USER_CLAMP).text_ellipsis()
                        })
                        .into_any_element()
                }
            };
            div()
                .min_w_0()
                .on_children_prepainted(count_lines(measured, USER_TEXT.px(), lines))
                .child(clamp)
        });
        let editable = self.editable.as_deref() == Some(block.id.as_str());
        let editing = editable && paint.editing;
        let radius = match (chat, single) {
            (false, _) => RADIUS_DESKTOP.md,
            (true, true) => RADIUS_FULL,
            (true, false) => RADIUS_DESKTOP.lg,
        };
        let squared = chat && !block.draft;
        let outline = editing.then(|| {
            let reach = px(EDIT_OUTLINE_REACH);
            let selector = format!("bubble-{id}-editing");
            div()
                .debug_selector(move || selector.clone())
                .absolute()
                .top(-reach)
                .left(-reach)
                .right(-reach)
                .bottom(-reach)
                .rounded(radius + reach)
                .when(squared, |outline| {
                    outline.rounded_br(RADIUS_DESKTOP.xs + reach)
                })
                .border_1()
                .border_dashed()
                .border_color(theme.accent.opacity(EDIT_OUTLINE_ALPHA))
        });
        let sender_id = incoming
            .map(|message| message.from.as_str())
            .or_else(|| {
                turn.envelope
                    .as_ref()
                    .map(|envelope| envelope.from.as_str())
            })
            .or_else(|| {
                block
                    .actor
                    .as_ref()
                    .filter(|actor| actor.kind == ActorKind::Agent)
                    .and_then(|actor| actor.session_id.as_deref())
            });
        let from_agent = sender_id.is_some();
        let left = from_agent;
        let automation = match incoming {
            Some(message) => message
                .automation
                .as_ref()
                .map(|automation| (automation, message.from == message.to)),
            None => turn.envelope.as_ref().and_then(|envelope| {
                envelope
                    .automation
                    .as_ref()
                    .map(|automation| (automation, envelope.from == envelope.to))
            }),
        };
        let sender = sender_id.map(|sender_id| self.sender_line(&id, sender_id, automation, paint));
        let more = (clampable && (expanded || counted > USER_CLAMP)).then(|| {
            let toggle = paint.actions.toggle_row.clone();
            let row = id.clone();
            let selector = format!("{id}-more");
            let hover = theme.fill_hover;
            let strong = theme.text;
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(MORE_TEXT)
                .line_height(px(MESSAGE_ICON))
                .text_color(theme.text_faint)
                .hover(move |style| style.bg(hover).text_color(strong))
                .named(Role::Button, if expanded { SHOW_LESS } else { SHOW_MORE })
                .aria_expanded(expanded)
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(&row, !expanded, window, cx);
                })
                .child(if expanded { SHOW_LESS } else { SHOW_MORE })
        });
        let draft = block.draft.then(|| draft_footer(&id, &turn.block, paint));
        let files = (!block.attachments.is_empty()).then(|| {
            self.sent_files(
                &id,
                &block.attachments,
                !text.is_empty() || block.note_card.is_some(),
                paint,
            )
        });
        let note_card = block.note_card.as_ref().map(|card| {
            note_mini_card(card, theme).when(!text.is_empty(), |card| card.mb(px(NOTE_CARD_GAP)))
        });
        let tinted = paint.user_accent && !from_agent;
        let pending = if ghost {
            1.
        } else if block.draft || from_agent {
            0.
        } else {
            self.pending_look(&id, paint.now)
        };
        let stroke = if tinted {
            theme.accent_line
        } else {
            theme.stroke_control
        };
        let fill = if from_agent {
            theme.link_tint
        } else if tinted {
            theme.accent_soft
        } else {
            theme.fill_control
        }
        .opacity(1. - pending);
        let pending_outline = (chat && pending > 0.).then(|| {
            let selector = format!("bubble-{id}-pending");
            div()
                .debug_selector(move || selector.clone())
                .absolute()
                .inset_0()
                .rounded(radius)
                .when(squared && from_agent, |outline| {
                    outline.rounded_tl(RADIUS_DESKTOP.xs)
                })
                .when(squared && !from_agent, |outline| {
                    outline.rounded_br(RADIUS_DESKTOP.xs)
                })
                .border_1()
                .border_color(stroke.opacity(pending))
        });
        let bubble_selector = format!("bubble-{id}");
        let bubble = div()
            .debug_selector(move || bubble_selector.clone())
            .relative()
            .min_w_0()
            .when(chat, |bubble| bubble.max_w(px(BUBBLE_MAX)))
            .when(!chat, |bubble| {
                bubble.w_full().border_1().border_color(stroke)
            })
            .px(px(BUBBLE_PAD_X))
            .py(px(BUBBLE_PAD_Y))
            .rounded(radius)
            .when(squared && from_agent, |bubble| {
                bubble.rounded_tl(RADIUS_DESKTOP.xs)
            })
            .when(squared && !from_agent, |bubble| {
                bubble.rounded_br(RADIUS_DESKTOP.xs)
            })
            .when(!block.draft, |bubble| bubble.bg(fill))
            .when(block.draft, |bubble| {
                bubble
                    .border_1()
                    .border_dashed()
                    .border_color(if tinted {
                        theme.accent.opacity(ACCENT_DRAFT_LINE)
                    } else {
                        theme.stroke_strong
                    })
                    .bg(if tinted {
                        theme.accent.opacity(ACCENT_DRAFT_FILL)
                    } else {
                        theme.fill_subtle
                    })
            })
            .text_step(USER_TEXT)
            .line_height(px(USER_LINE))
            .text_color(theme.text)
            .children(files)
            .children(note_card)
            .children(body)
            .children(draft)
            .children(pending_outline)
            .children(outline);
        let copy = foot.copy.then(|| {
            let words = with_folder_paths(
                incoming.map_or(turn.copy_text.as_str(), |message| message.body.as_str()),
                &block.attachments,
            );
            let copy = paint.actions.copy_turn.clone();
            let copied = self.copied.as_deref() == Some(id.as_str());
            let attachments = block.attachments.clone();
            let row = id.clone();
            let selector = format!("{id}-copy");
            let group = SharedString::from(selector.clone());
            let hover = theme.fill_hover;
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .hover(move |style| style.bg(hover))
                .tooltip(tooltip(if copied { "Copied" } else { "Copy message" }))
                .named(Role::Button, if copied { "Copied" } else { "Copy message" })
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    copy(&row, &words, &attachments, window, cx);
                })
                .child(
                    Icon::new(
                        if copied {
                            HugeIcon::Check
                        } else {
                            HugeIcon::Copy
                        },
                        px(MESSAGE_ICON),
                        theme.text_faint,
                    )
                    .group_hover_color(group, theme.text_secondary),
                )
        });
        let edit = editable.then(|| {
            let edit = paint.actions.edit_last_turn.clone();
            let selector = format!("{id}-edit");
            let group = SharedString::from(selector.clone());
            let hover = theme.fill_hover;
            let (ink, hover_ink) = if editing {
                (theme.accent, theme.accent)
            } else {
                (theme.text_faint, theme.text_secondary)
            };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .when(editing, |button| {
                    button.bg(theme.accent.opacity(EDIT_BUTTON_ALPHA))
                })
                .when(!editing, |button| {
                    button.hover(move |style| style.bg(hover))
                })
                .tooltip(tooltip(if editing { CANCEL_EDIT } else { EDIT_LAST_TURN }))
                .named(
                    Role::Button,
                    if editing { CANCEL_EDIT } else { EDIT_LAST_TURN },
                )
                .aria_toggled(if editing {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                })
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    edit(window, cx);
                })
                .child(
                    Icon::new(HugeIcon::Pencil, px(MESSAGE_ICON), ink)
                        .group_hover_color(group, hover_ink),
                )
        });
        let note = paint
            .actions
            .toggle_note
            .clone()
            .filter(|_| !text.is_empty() && !ghost)
            .map(|toggle| {
                self.note_button(
                    format!("{id}-note"),
                    turn.note_block_id.clone(),
                    text.clone(),
                    theme,
                    toggle,
                )
            });
        let clock = paint.clock;
        let time = foot.sent_at.map(|at| {
            let full = minicode_app_client::rules::time::format_locale_date_time(
                at,
                &clock.tz,
                clock.text.as_ref(),
            );
            let selector = format!("{id}-time");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tooltip(tooltip(full))
                .ml(px(MESSAGE_TIME_GAP))
                .whitespace_nowrap()
                .text_step(MESSAGE_TIME_TEXT)
                .text_color(theme.text_faint)
                .child(format_clock(
                    at,
                    clock.format,
                    &clock.tz,
                    clock.text.as_ref(),
                ))
        });
        let row_selector = format!("{id}-actions");
        let (more_first, more_last) = if left { (None, more) } else { (more, None) };
        let ends_with_more = more_first.is_some() || more_last.is_some();
        let actions_row = (ends_with_more || copy.is_some() || edit.is_some() || time.is_some())
            .then(|| {
                div()
                    .debug_selector(move || row_selector.clone())
                    .absolute()
                    .top_full()
                    .when(left, |row| row.left_0())
                    .when(!left, |row| row.right_0())
                    .flex()
                    .when(ends_with_more, |row| row.min_w(gpui::relative(1.)))
                    .items_center()
                    .justify_between()
                    .whitespace_nowrap()
                    .gap(px(MESSAGE_ACTIONS_GAP))
                    .px(px(MESSAGE_ACTIONS_PAD_X))
                    .pt(px(MESSAGE_ACTIONS_PAD_TOP))
                    .children(more_first)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(MESSAGE_ACTIONS_GAP))
                            .children(copy)
                            .children(edit)
                            .children(note)
                            .children(time),
                    )
                    .children(more_last)
            });
        let selector = format!("user-turn-{id}");
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .children(handoff)
            .child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .flex_col()
                    .when(chat && left, |row| {
                        row.items_start()
                            .pr(px(USER_PAD_LEFT))
                            .pl(px(USER_PAD_RIGHT))
                    })
                    .when(chat && !left, |row| {
                        row.items_end().pr(px(USER_PAD_RIGHT)).pl(px(USER_PAD_LEFT))
                    })
                    .when(chat, |row| row.pt(px(USER_PAD_TOP)).pb(px(USER_PAD_BOTTOM)))
                    .when(!chat, |row| row.p(px(FULL_PAD)).pb(px(FULL_PAD_BOTTOM)))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .when(chat && left, |zone| zone.items_start())
                            .when(chat && !left, |zone| zone.items_end())
                            .when(!chat, |zone| zone.w_full().items_start())
                            .max_w_full()
                            .when(chat, |zone| zone.max_w(px(BUBBLE_MAX)))
                            .min_w_0()
                            .children(sender.map(|sender| div().pb(px(SENDER_BELOW)).child(sender)))
                            .child(
                                self.appearance
                                    .appear(&id, paint, bubble.into_any_element()),
                            )
                            .children(actions_row),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn drawn_of(&self, turn: &AgentTurnView) -> Rc<Drawn> {
        self.drawn
            .get(&turn.id)
            .cloned()
            .unwrap_or_else(|| Rc::new(Drawn::of(turn, 0)))
    }

    pub fn set_automation_ids(&mut self, ids: HashSet<String>) {
        self.automation_ids = ids;
    }

    pub fn metrics_open(&self) -> Option<&str> {
        self.metrics_open.as_deref()
    }

    pub fn hover_metrics(&mut self, turn_id: &str, hovered: bool) {
        if hovered {
            self.metrics_open = Some(turn_id.to_owned());
        } else if self.metrics_open.as_deref() == Some(turn_id) {
            self.metrics_open = None;
        }
    }

    pub fn turns(&self) -> &[Turn] {
        self.turns
            .as_ref()
            .map_or(&[], |turns| turns.list().as_slice())
    }

    pub(super) fn note_button(
        &self,
        selector: String,
        block_id: String,
        words: String,
        theme: &Theme,
        toggle: NoteAction,
    ) -> gpui::Stateful<gpui::Div> {
        let saved = self.notes.contains_key(&block_id);
        let pending = self.notes_pending.contains(&block_id);
        let group = SharedString::from(selector.clone());
        let hover = theme.fill_hover;
        let label = if saved { REMOVE_NOTE } else { SAVE_NOTE };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .p(px(MESSAGE_BUTTON_PAD))
            .rounded(RADIUS_DESKTOP.sm)
            .named(Role::Button, label)
            .tooltip(tooltip(label))
            .hover(move |style| style.bg(hover))
            .when(!pending, |button| {
                button
                    .cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        toggle(&block_id, &words, window, cx);
                    })
            })
            .child(
                Icon::new(
                    if saved {
                        HugeIcon::FileMinusCorner
                    } else {
                        HugeIcon::FilePlusCorner
                    },
                    px(MESSAGE_ICON),
                    theme.text_faint,
                )
                .group_hover_color(group, theme.text_secondary),
            )
    }

    pub(super) fn rising(&self, index: usize, paint: &Paint) -> Option<(Pixels, f32)> {
        let rise = paint.rise?;
        let prompt = self
            .turns()
            .iter()
            .position(|turn| matches!(turn, Turn::User(user) if user.block.id == rise.prompt))?;
        let frame = rise.frame;
        if index == prompt {
            Some((rise.from * frame.travel, frame.prompt_opacity))
        } else {
            (index > prompt).then_some((px(frame.rest_lift), frame.rest_opacity))
        }
    }

    pub fn ticking_statuses(&self) -> Vec<(String, WorkStatus)> {
        (0..self.turns().len())
            .filter_map(|index| self.ticking_status(index))
            .chain((0..self.turns().len()).flat_map(|index| self.native_ticking(index)))
            .collect()
    }

    pub fn native_ticking(&self, index: usize) -> Vec<(String, WorkStatus)> {
        match self.turns().get(index) {
            Some(Turn::Agent(agent)) => native_ticking(&agent.blocks, &self.native_agents),
            _ => Vec::new(),
        }
    }

    pub fn ticking_status(&self, index: usize) -> Option<(String, WorkStatus)> {
        let last = index + 1 == self.turns().len();
        match self.turns().get(index)? {
            Turn::Agent(agent)
                if !agent.continues && (last || agent.state == TurnViewState::Running) =>
            {
                let drawn = self.drawn_of(agent);
                let waiting = self.waiting_work(agent, last);
                Some((
                    agent.id.clone(),
                    work_status_of(agent, waiting.as_ref(), &drawn),
                ))
            }
            _ => None,
        }
    }

    pub(super) fn waiting_work(&self, turn: &AgentTurnView, last: bool) -> Option<BackgroundWork> {
        if !last || turn.state == TurnViewState::Running {
            return None;
        }
        turn.background.clone().or_else(|| {
            let agents = self
                .head_agents
                .iter()
                .filter(|agent| agent.is_child_session_at_work())
                .count();
            background_work_of(BackgroundTasks::Count(agents), Some(agents as u32))
        })
    }

    pub(super) fn agent_turn(
        &self,
        turn: &AgentTurnView,
        (last, tail): (bool, bool),
        paint: &Paint,
        accessory: impl IntoIterator<Item = AnyElement>,
        before_status: impl IntoIterator<Item = AnyElement>,
        (part, mut feed_row): (Part, Option<usize>),
    ) -> AnyElement {
        let Paint {
            live_height,
            owner,
            now,
            theme,
            look,
            actions,
            clock,
            ticked,
            find,
            history,
            ..
        } = *paint;
        let settled = turn.state != TurnViewState::Running;
        let live = !settled;
        let drawn = self.drawn_of(turn);
        let items = &drawn.items;
        let drawn_items = match part {
            Part::Whole => 0..items.len(),
            Part::Item(at) => at.min(items.len())..(at + 1).min(items.len()),
            Part::Tail => items.len()..items.len(),
        };
        let pick = (!history).then(|| simple::pick(turn, items));
        let image_runs = super::image_runs::ImageRuns::drawn(pick.as_ref(), items);
        let first_row = (0..items.len()).find(|at| {
            pick.as_ref()
                .is_none_or(|pick| pick.shows(*at, &items[*at]))
        });
        let opens = match part {
            Part::Whole => true,
            Part::Item(at) => Some(at) == first_row,
            Part::Tail => first_row.is_none(),
        };
        let closes = !matches!(part, Part::Item(_));
        let last_activity = last_activity_index(items);
        let initial_thinking = initial_thinking_index(items);
        let answering = last_activity.is_some_and(|at| {
            items[at + 1..]
                .iter()
                .any(|item| matches!(item, TurnItem::Block(block) if is_prose_block(block)))
        });
        let work_still_running = activity_still_running(&turn.blocks);
        let activity = Activity {
            cwd: self.cwd.as_deref(),
            home: self.home.as_deref(),
            theme,
            look,
            open: &self.phase_open,
            subagents_open: &self.subagents_open,
            documents: &self.documents,
            expanded: &self.expanded,
            live: &self.live,
            live_height,
            owner,
            arrivals: &self.arrivals,
            now,
            native_agents: &self.native_agents,
            native_ticked: paint.native_ticked,
            actions,
            find,
            found: history.then(|| self.history_found()).flatten(),
        };
        let mut notice_index = items[..drawn_items.start]
            .iter()
            .enumerate()
            .filter(|(at, item)| {
                plain_notice(item) && pick.as_ref().is_none_or(|pick| pick.shows(*at, item))
            })
            .count();
        let mut draw = |index: usize, item: &TurnItem, under_work: bool| -> Option<AnyElement> {
            match item {
                TurnItem::Activity(_) if Some(index) == initial_thinking && !history => {
                    settled.then(|| initial_thinking_row(theme).into_any_element())
                }
                TurnItem::Activity(blocks) => {
                    let done = settled
                        || (turn.continues && !activity_still_running(blocks))
                        || last_activity.is_some_and(|at| index < at)
                        || (answering && !work_still_running);
                    Some(activity.phases(blocks, done).into_any_element())
                }
                TurnItem::Subagents(blocks) => {
                    Some(activity.subagents(blocks, live).into_any_element())
                }
                TurnItem::Block(block) => match block.as_ref() {
                    Block::Assistant(assistant) => {
                        let build = |document: &Document| {
                            reply_row(
                                &assistant.id,
                                document,
                                under_work,
                                find.map(|find| find.marks(&assistant.id)),
                                theme,
                                look,
                                actions,
                                (self.cwd.as_deref(), self.home.as_deref()),
                                self.reply_links(),
                                self.code_scrolls.clone(),
                                (paint.appear && !history)
                                    .then(|| self.appearance.reply(&assistant.id, now))
                                    .flatten(),
                            )
                            .into_any_element()
                        };
                        if let Some(document) = self.documents.get(&assistant.id) {
                            return Some(build(document));
                        }
                        let text = self.pending_documents.get(&assistant.id)?.text();
                        let mut on_demand = self.on_demand_documents.borrow_mut();
                        let document = on_demand.entry(assistant.id.clone()).or_default();
                        if document.text() != text {
                            document.set_text(text);
                        }
                        Some(build(document))
                    }
                    Block::Tasks(tasks)
                        if paint.shown_tasks == Some(tasks.id.as_str())
                            && find.and_then(|find| find.current_block.as_deref())
                                != Some(tasks.id.as_str()) =>
                    {
                        None
                    }
                    Block::Tasks(tasks) => task_card(
                        tasks,
                        theme,
                        find.map(|find| find.marks(&tasks.id)).as_ref(),
                        look.mono_family.clone(),
                    ),
                    Block::Image(_) if image_runs.folds(index, item) => None,
                    Block::Image(_) => Some(generated_images(
                        &image_runs.images(index, items),
                        &self.images,
                        paint.photos,
                        &actions.open_photo,
                    )),
                    Block::Visual(_) => visuals::visual_row(block, theme),
                    Block::System(system) if system.question_answer.is_some() => {
                        let qa = system.question_answer.as_ref()?;
                        let item = answered_question::answered_from_system_block(&system.id, qa)?;
                        let expanded = self.expanded.contains(&item.key);
                        Some(answered_question::render_answered_question(
                            &item, expanded, paint,
                        ))
                    }
                    Block::System(system) if system.interjection.is_some() => {
                        let meta = system.interjection.as_ref()?;
                        let lines = self.wrapped_lines(&system.id);
                        Some(interjection_divider(
                            Divider {
                                id: &system.id,
                                meta,
                                text: &system.text,
                                open: self.expanded.contains(&system.id),
                                lines,
                            },
                            theme,
                            actions,
                        ))
                    }
                    Block::System(system) => {
                        let selector = format!("notice-{}-{notice_index}", turn.id);
                        notice_index += 1;
                        Some(
                            notice_row(selector, &system.text, theme, look.mono_family.clone())
                                .into_any_element(),
                        )
                    }
                    _ => None,
                },
            }
        };
        let under_work =
            |index: usize| index > 0 && !matches!(items[index - 1], TurnItem::Block(_));
        let mut rows = Vec::new();
        for (index, item) in items
            .iter()
            .enumerate()
            .take(drawn_items.end)
            .skip(drawn_items.start)
        {
            if pick.as_ref().is_some_and(|pick| !pick.shows(index, item)) {
                continue;
            }
            if let Some(row) = &mut feed_row {
                rows.extend(self.sticky_answers_before(*row, paint));
                *row += 1;
            }
            rows.extend(draw(index, item, under_work(index)).map(|row| {
                match feed_rows::item_block_ids(item).next() {
                    Some(key) => self.appearance.appear(key, paint, row),
                    None => row,
                }
            }));
        }
        let simple = if history || !closes || turn.continues || !tail {
            simple::SimpleHead::default()
        } else {
            let waiting = self.waiting_work(turn, last);
            let ticked = if paint.reconnecting && live {
                Ticked::still(&WorkStatus {
                    key: "reconnecting".to_owned(),
                    label: simple::RECONNECTING_WORD.to_owned(),
                    live: true,
                    wave: false,
                })
            } else {
                ticked.cloned().unwrap_or_else(|| {
                    Ticked::still(&work_status_of(turn, waiting.as_ref(), &drawn))
                })
            };
            let head = self.head_of(turn, &ticked.current, waiting.is_some(), now);
            self.simple_head(
                simple::HeadParts {
                    turn,
                    head: Some(head),
                    ticked: &ticked,
                    waiting: waiting.is_some(),
                    last,
                },
                paint,
            )
        };
        let wake = turn
            .wake
            .as_ref()
            .filter(|_| history && opens && !turn.continuation)
            .map(|wake| {
                let selector = format!("wake-{}", turn.id);
                div()
                    .debug_selector(move || selector.clone())
                    .min_w_0()
                    .truncate()
                    .px(px(CONVERSATION_PAD_X))
                    .pt(px(CONVERSATION_PAD_TOP))
                    .text_step(CONVERSATION_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(wake_line(wake))
            });
        let compaction = turn
            .user
            .as_ref()
            .filter(|user| opens && !turn.continuation && is_compaction_turn(user))
            .and_then(|user| minicode_app_client::rules::session_turns::compaction_line(user, live))
            .map(|line| {
                conversation_line(
                    format!("compaction-{}", turn.id),
                    None,
                    line.to_owned(),
                    theme,
                )
            });
        let column = div()
            .w_full()
            .min_w_0()
            .children(compaction)
            .children(wake)
            .children(rows);
        if !closes || turn.continues {
            return column.into_any_element();
        }
        let simple::SimpleHead {
            live: live_line,
            after,
            lead,
            end,
            failure,
        } = simple;
        let failure = (!history)
            .then(|| self.failure_card(turn, failure, last, paint))
            .flatten()
            .map(|card| {
                self.appearance
                    .appear(&appearance::failure_key(&turn.id), paint, card)
            });
        let limit = (!history)
            .then(|| self.limit_card(turn, last, paint))
            .flatten()
            .map(|card| {
                self.appearance
                    .appear(&appearance::limit_key(&turn.id), paint, card)
            });
        column
            .children(
                no_reply(turn)
                    .filter(|_| end.is_none() && limit.is_none())
                    .map(|line| {
                        no_reply_line(&turn.id, line, resume(turn, line, last, actions), theme)
                    }),
            )
            .children(limit)
            .children(accessory)
            .children(
                turn_foot(turn, clock.format, &clock.tz, clock.text.as_ref())
                    .map(|foot| self.turn_footer(turn, foot, lead, paint)),
            )
            .children(failure)
            .children(end)
            .children(before_status)
            .children(live_line)
            .children(after)
            .into_any_element()
    }
}

fn plain_notice(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::Block(block)
            if matches!(
                block.as_ref(),
                Block::System(system)
                    if system.interjection.is_none() && system.question_answer.is_none()
            )
    )
}
