use super::*;

impl Conversation {
    fn actions(
        &mut self,
        shown: &Shown,
        look: RequestLook,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) -> Entity<RequestActions> {
        let id = request_id(&shown.request).to_owned();
        if let Some((actions, _)) = self.actions.get(&id) {
            return actions.clone();
        }
        let request = shown.request.clone();
        let blocked = shown.blocked;
        let actions = cx.new(|cx| {
            let mut actions = RequestActions::new(request, look, window, cx);
            actions.set_pending(blocked, cx);
            actions
        });
        let live = self.live.clone();
        let answered = id.clone();
        let events = cx.subscribe(&actions, move |_, _, event, cx| {
            live.update(cx, |live, cx| match event {
                RequestActionsEvent::Approve(decision) => live.approve(&answered, *decision, cx),
                RequestActionsEvent::Answer(reply) => live.answer(&answered, reply.clone(), cx),
            });
        });
        self.actions.insert(id, (actions.clone(), events));
        actions
    }

    pub(super) fn follow_look(&mut self, cx: &mut Context<Conversation>) {
        let tokens = minibot_tokens(cx);
        if self.look.as_ref() == Some(tokens) {
            return;
        }
        self.look = Some(tokens.clone());
        let look = RequestLook::minibot(tokens);
        self.markdown = Rc::new(MarkdownLook::minibot(tokens));
        self.receipt_markdown = Rc::new(receipt_look(tokens));
        for (actions, _) in self.actions.values() {
            actions.update(cx, |actions, cx| actions.set_look(look, cx));
        }
    }

    pub(super) fn render_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) -> AnyElement {
        let look = RequestLook::minibot(minibot_tokens(cx));
        if let Some(Item::Request(shown)) = self.items.get(index).cloned() {
            let actions = self.actions(&shown, look, window, cx);
            let t = minibot_tokens(cx);
            let width = if self.on_close.is_some() {
                SIDE_ASK_WIDTH
            } else {
                ASK_WIDTH
            };
            return self.row_frame(
                index,
                request_card(t, &shown, actions, width, &self.live),
                cx,
            );
        }
        let sent = match self.items.get(index) {
            Some(Item::Block(block, _)) => match block.as_ref() {
                Block::User(user) => Some(
                    minicode_app_client::rules::automation_mentions::readable_text(&user.text)
                        .trim()
                        .to_owned(),
                ),
                _ => None,
            },
            Some(Item::Asked { asked, .. }) => Some(asked.text.clone()),
            _ => None,
        };
        if let Some(text) = &sent {
            self.load_link_metadata(text, cx);
        }
        let t = minibot_tokens(cx);
        let content = match self.items.get(index) {
            Some(Item::Top) => {
                let empty_thread = matches!(self.items.get(1), Some(Item::Card(_)));
                return div()
                    .h(px(FEED_TOP + if empty_thread { ROW_GAP } else { 0. }))
                    .into_any_element();
            }
            Some(Item::Skeleton) => thread_skeleton(t),
            Some(Item::ReadFailed { reason, loaded }) => {
                let machine = self.machine_name(cx);
                self.read_failed(reason, *loaded, t, machine.as_deref())
            }
            Some(Item::Archived) => div().text_color(t.ink).child(ARCHIVED).into_any_element(),
            Some(Item::Brief) => brief_box(t),
            Some(Item::Operation(key, outcome)) => match operation(t, key, outcome, &self.live) {
                Some(line) => div().text_color(t.ink).child(line).into_any_element(),
                None => return div().into_any_element(),
            },
            Some(Item::Empty) => state_panel(
                t,
                StatePanel {
                    mood: Mood::Empty,
                    title: NO_MESSAGES.to_owned(),
                    detail: None,
                    badge: Some(LucideIcon::MessageCircle),
                    action: None,
                    secondary: None,
                },
            ),
            Some(Item::Bottom) => return div().h(px(FEED_BOTTOM)).into_any_element(),
            Some(Item::Note(text) | Item::TurnNote { text, .. }) => note(t, text.clone()),
            Some(Item::Foot(shown)) => {
                let t = t.clone();
                foot::foot(&t, shown, self.copy_state.as_ref(), cx)
            }
            Some(Item::Notice { text, .. }) => error_notice(t, text.clone()),
            Some(Item::Failed(failed)) => failed_card(t, failed, &self.live),
            Some(Item::Limit {
                harness,
                limit,
                disabled,
                ..
            }) => {
                let now = self.live.read(cx).now_ms(cx);
                limit_card(t, harness, limit, *disabled, now, &self.live)
            }
            Some(Item::Card(kind)) => match &self.previews {
                Some(Ok(cards)) => {
                    let kind = *kind;
                    let expand = (!self.open_cards.contains(&kind)).then(|| {
                        let this = cx.entity().downgrade();
                        expand_button(t, kind, move |_, cx| {
                            let _gone = this.update(cx, |_, cx| cx.emit(ExpandCard(kind)));
                        })
                    });
                    card(t, cards, kind, expand)
                }
                _ => return div().into_any_element(),
            },
            Some(Item::Request(_)) => return div().into_any_element(),
            Some(Item::Reply { id, .. }) => match self.documents.get(id) {
                Some(document) => {
                    let cwd = self
                        .live
                        .read(cx)
                        .home
                        .as_ref()
                        .map(|home| home.session.cwd.clone());
                    bot_message(
                        id,
                        document,
                        self.markdown.clone(),
                        &self.selection,
                        self.links.references(),
                        cwd,
                        self.open_path.clone(),
                    )
                }
                None => return div().into_any_element(),
            },
            Some(Item::Receipts(group)) => {
                let cwd = self
                    .live
                    .read(cx)
                    .home
                    .as_ref()
                    .map(|home| home.session.cwd.clone());
                receipts::receipts(
                    t,
                    group,
                    &self.documents,
                    self.receipt_markdown.clone(),
                    &self.folds,
                    &self.toggle,
                    self.subagents.as_deref(),
                    &self.selection,
                    self.links.references(),
                    cwd,
                    self.open_path.clone(),
                )
            }
            Some(Item::Asked { id, asked }) => queue::asked(
                t,
                asked,
                self.live.read(cx).profile.as_ref(),
                links::sent_text(
                    &asked.text,
                    (&self.selection, format!("asked-{id}").into()),
                    self.markdown.clone(),
                    &self.links,
                    None,
                ),
            ),
            Some(Item::Queued {
                copy,
                files,
                discard,
                ..
            }) => queue::queued_message(
                t,
                copy,
                files,
                discard.as_ref(),
                &self.open_photo,
                &self.open_file,
                &self.live,
            ),
            Some(Item::QueuedAutomation {
                automation,
                discard,
                ..
            }) => queue::queued_automation(t, automation, discard.as_ref(), &self.live),
            Some(Item::QueuedReceipts { group, discard }) => {
                let cwd = self
                    .live
                    .read(cx)
                    .home
                    .as_ref()
                    .map(|home| home.session.cwd.clone());
                queue::queued_receipts(
                    receipts::receipts(
                        t,
                        group,
                        &self.documents,
                        self.receipt_markdown.clone(),
                        &self.folds,
                        &self.toggle,
                        self.subagents.as_deref(),
                        &self.selection,
                        self.links.references(),
                        cwd,
                        self.open_path.clone(),
                    ),
                    discard.as_ref(),
                    t,
                    &self.live,
                )
            }
            Some(Item::QueuePause(resume)) => queue::pause(t, resume, &self.live),
            Some(Item::Reported(_)) => match &self.asker {
                Some(Asker {
                    name,
                    reported: Some(reported),
                    ..
                }) => subagent_panel::reported_button(t, name, reported).into_any_element(),
                _ => return div().into_any_element(),
            },
            Some(Item::Block(block, files)) => match block.as_ref() {
                Block::User(_) => user_message(
                    t,
                    sent.as_deref().filter(|text| !text.is_empty()).map(|text| {
                        links::sent_text(
                            text,
                            (&self.selection, format!("message-{}", block.id()).into()),
                            self.markdown.clone(),
                            &self.links,
                            Some(t.user_ink),
                        )
                    }),
                    files,
                    &self.open_photo,
                    &self.open_file,
                    cx,
                ),
                _ => return div().into_any_element(),
            },
            Some(Item::Tasks(block)) => activity::tasks(t, block, &self.selection),
            Some(Item::Visual(block)) => match Visual::of(block, VisualInk::minibot(t)) {
                Some(visual) => visual.into_any_element(),
                None => return div().into_any_element(),
            },
            Some(Item::Image { file, .. }) => photos::files(
                &files::look(t),
                std::slice::from_ref(file),
                Variant::Reply,
                &self.open_photo,
            )
            .into_any_element(),
            Some(Item::Batch(batch)) => activity::batch(t, batch, &self.folds, &self.toggle),
            Some(Item::Background(row)) => activity::background(t, row, &self.show_output),
            Some(Item::Output { id, output, read }) => {
                let live = self.live.clone();
                let retry: RetryRead =
                    Rc::new(move |_, cx| live.update(cx, |live, cx| live.reopen(cx)));
                activity::output_panel(
                    t,
                    id,
                    output.as_ref(),
                    read,
                    &self.show_output,
                    &retry,
                    Some(&self.selection),
                )
            }
            Some(Item::Subagents { turn, rows }) => match &self.subagents {
                Some(feed) => div()
                    .flex()
                    .child(subagent_panel::pill(t, turn, rows, feed.open.clone()))
                    .into_any_element(),
                None => return div().into_any_element(),
            },
            Some(Item::Live { turn, view, steps }) => {
                let looks =
                    matches!(view.tone, AgentTone::Run | AgentTone::Background) && view.work.live;
                let face = crate::identity::face(
                    self.live.read(cx),
                    format!("look-{turn}"),
                    LIVE_FACE,
                    t,
                    looks,
                );
                let words = self.tickers.ticked(turn, &view.work, window, cx);
                let t = minibot_tokens(cx);
                activity::live(
                    t,
                    activity::LiveRow {
                        turn,
                        view,
                        words: &words,
                        steps,
                    },
                    face,
                    &self.folds,
                    &self.toggle,
                )
            }
            Some(Item::Alert(_)) => div()
                .my(px(8.))
                .text_color(t.ink)
                .child(SIGN_IN)
                .into_any_element(),
            None => return div().into_any_element(),
        };
        self.row_frame(index, content, cx)
    }

    fn row_frame(&self, index: usize, content: AnyElement, cx: &App) -> AnyElement {
        let last = index + 2 >= self.items.len();
        let content = match self.found_rows() {
            Some((rows, token)) if rows.contains(&index) => {
                let t = minibot_tokens(cx);
                let tint = t.accent;
                let frame = div()
                    .id(SharedString::from(format!("found-{index}")))
                    .debug_selector(move || format!("found-row-{index}"))
                    .rounded(t.r)
                    .child(content);
                if minicode_ui::motion::still(cx).is_some() {
                    frame.into_any_element()
                } else {
                    frame
                        .with_animation(
                            SharedString::from(format!("found-flash-{token}-{index}")),
                            Animation::new(FOUND_FLASH),
                            move |frame, delta| {
                                frame.bg(tint.opacity(FOUND_TINT * (1. - CSS_EASE_OUT.at(delta))))
                            },
                        )
                        .into_any_element()
                }
            }
            _ => content,
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(self.column_width))
                    .px(px(if self.on_close.is_some() {
                        20.
                    } else {
                        FEED_PAD
                    }))
                    .when(!last, |row| {
                        row.pb(px(
                            if self.tight.get(index) == Some(&true)
                                && !matches!(self.items.get(index), Some(Item::Brief))
                            {
                                TURN_GAP
                            } else {
                                ROW_GAP
                            },
                        ))
                    })
                    .child(content),
            )
            .into_any_element()
    }
}
