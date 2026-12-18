use super::*;
use minicode_ui::type_scale::TypeScaled;
use minicode_ui::{InputLook, TextInput};

pub(super) fn operation(
    t: &MiniTokens,
    retry_id: &'static str,
    outcome: Option<&Outcome>,
    color: Hsla,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Option<AnyElement> {
    let (text, retrying) = match outcome? {
        Outcome::Pending => (WAITING.to_owned(), false),
        Outcome::Uncertain { .. } => (MAY_HAVE_STOPPED.to_owned(), true),
        Outcome::Refused(message) => (message.clone(), false),
        Outcome::Accepted { .. } | Outcome::Gone => return None,
    };
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_color(color)
            .text_step(TEXT_SM)
            .child(text)
            .when(retrying, |line| {
                line.child(
                    div()
                        .id(retry_id)
                        .debug_selector(move || retry_id.to_owned())
                        .named(gpui::Role::Button, "Retry action")
                        .pressable(t)
                        .px(px(12.))
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(t.sunk)
                        .text_color(t.ink2)
                        .text_step(TEXT_XS)
                        .font_weight(FontWeight(550.))
                        .cursor_pointer()
                        .on_click(move |_, window, cx| retry(window, cx))
                        .child("Retry action"),
                )
            })
            .into_any_element(),
    )
}

fn quiet_button(
    t: &MiniTokens,
    id: SharedString,
    label: String,
    pressed: bool,
    enabled: bool,
) -> Stateful<gpui::Div> {
    let mut ring = t.ask_ink;
    ring.a *= QUIET_SHARE;
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .named(gpui::Role::Button, label.clone())
        .pressable(t)
        .flex()
        .items_center()
        .h(px(OPTION_HEIGHT))
        .px(px(16.))
        .rounded_full()
        .when(pressed, |button| {
            button.border(px(PRESSED_RING)).border_color(t.ask_ink)
        })
        .when(!pressed, |button| {
            button.border(px(QUIET_RING)).border_color(ring)
        })
        .text_step(TEXT_MD)
        .font_weight(FontWeight(620.))
        .when(!enabled, |button| button.opacity(OPTION_DISABLED))
        .when(enabled, |button| button.cursor_pointer())
        .child(label)
}

impl Subagents {
    #[expect(
        clippy::too_many_arguments,
        reason = "a native request card draws from its session, agent, interaction and availability"
    )]
    pub(super) fn native_request(
        &mut self,
        t: &MiniTokens,
        session_id: &str,
        agent_id: &str,
        interaction: &NativeInteraction,
        available: bool,
        window: &mut Window,
        cx: &mut Context<Subagents>,
    ) -> Option<AnyElement> {
        let key = format!("native:{agent_id}:{}", interaction.request_id.0);
        let outcome = self.commands.get(&key).cloned();
        if outcome == Some(Outcome::Gone) {
            return None;
        }
        let pending = !available || outcome.as_ref().is_some_and(Outcome::holds);
        let question = interaction.kind == NativeInteractionKind::Question;
        let answer = NativeTarget {
            session_id: session_id.to_owned(),
            agent_id: agent_id.to_owned(),
            execution_id: interaction.execution_id.clone(),
            request_id: interaction.request_id.clone(),
        };
        let actions = if question {
            self.question_actions(t, &key, interaction, pending, answer.clone(), cx)
        } else {
            self.approval_actions(&key, interaction, pending, answer, window, cx)
        };
        let this = cx.weak_entity();
        let retry_key = key.clone();
        let retry = move |_: &mut Window, cx: &mut App| {
            let key = retry_key.clone();
            let _gone = this.update(cx, |subagents, cx| {
                if question {
                    subagents.retry::<SessionsNativeAgentsAnswer>(key, cx)
                } else {
                    subagents.retry::<SessionsNativeAgentsApprove>(key, cx)
                }
            });
        };
        Some(
            div()
                .w_full()
                .p(px(CARD_PAD))
                .rounded(t.r_lg)
                .bg(t.ask)
                .text_color(t.ask_ink)
                .shadow(t.shadow.clone())
                .child(
                    div().flex().mb(px(8.)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(TAG_HEIGHT))
                            .px(px(12.))
                            .rounded_full()
                            .bg(t.ask2)
                            .text_step(TEXT_XS)
                            .font_weight(FontWeight(600.))
                            .child(Icon::new(
                                if question {
                                    LucideIcon::CircleHelp
                                } else {
                                    LucideIcon::ShieldCheck
                                },
                                px(TAG_ICON),
                                t.ask_ink,
                            ))
                            .child(if question { "Question" } else { "Approval" }),
                    ),
                )
                .child(
                    div()
                        .mb(px(8.))
                        .font_family(t.font_display)
                        .font_weight(t.display_weight)
                        .text_step(TEXT_LG)
                        .line_height(relative(1.2))
                        .letter_spacing(px(TEXT_LG.size() * t.display_track_em))
                        .child(native_interaction_label(interaction).to_owned()),
                )
                .when(!available, |card| card.child(UNAVAILABLE_REQUEST))
                .child(actions)
                .children(operation(
                    t,
                    "native-request-retry",
                    outcome.as_ref(),
                    t.ask_ink,
                    retry,
                ))
                .into_any_element(),
        )
    }

    fn approval_actions(
        &mut self,
        key: &str,
        interaction: &NativeInteraction,
        pending: bool,
        answer: NativeTarget,
        window: &mut Window,
        cx: &mut Context<Subagents>,
    ) -> AnyElement {
        if !self.approvals.contains_key(key)
            && let Some(request) = native_interaction_request(interaction)
        {
            let look = RequestLook::minibot(minibot_tokens(cx));
            let actions = cx.new(|cx| {
                let mut actions = RequestActions::new(request, look, window, cx);
                actions.set_pending(pending, cx);
                actions
            });
            let decided = key.to_owned();
            let events = cx.subscribe(&actions, move |subagents, _, event, cx| {
                if let RequestActionsEvent::Approve(decision) = event {
                    subagents.command::<SessionsNativeAgentsApprove>(
                        decided.clone(),
                        SessionNativeApproveParams {
                            session_id: answer.session_id.clone(),
                            agent_id: answer.agent_id.clone(),
                            execution_id: answer.execution_id.clone(),
                            request_id: answer.request_id.clone(),
                            decision: *decision,
                            app: None,
                        },
                        cx,
                    );
                }
            });
            self.approvals.insert(
                key.to_owned(),
                Approval {
                    actions,
                    pending,
                    _events: events,
                },
            );
        }
        div()
            .mt(px(16.))
            .children(
                self.approvals
                    .get(key)
                    .map(|approval| approval.actions.clone()),
            )
            .into_any_element()
    }

    fn question_actions(
        &mut self,
        t: &MiniTokens,
        key: &str,
        interaction: &NativeInteraction,
        pending: bool,
        answer: NativeTarget,
        cx: &mut Context<Subagents>,
    ) -> AnyElement {
        let questions = interaction.questions.clone();
        let pages = self.pages.get(key).cloned().unwrap_or_default();
        let page = question_page(&questions, &pages);
        let Some(question) = page.question.cloned() else {
            return div().child(QUESTION_UNAVAILABLE).into_any_element();
        };
        let instant = !question.multi_select && !question.allow_custom;
        let show_prompt = page.total > 1 || question.prompt.trim() != interaction.title.trim();
        let weak = cx.weak_entity();
        let mover = |next: QuestionPageMove<Attachment>| {
            let this = weak.clone();
            let key = key.to_owned();
            let questions = questions.clone();
            let answer = answer.clone();
            move || {
                let next = next.clone();
                let key = key.clone();
                let questions = questions.clone();
                let answer = answer.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    let _gone = this.update(cx, |subagents, cx| {
                        subagents.move_question(&key, &questions, next.clone(), answer.clone(), cx)
                    });
                }
            }
        };
        let options = question.options.iter().map(|option| {
            let chosen = choose_question_option(&pages, &question, &option.id);
            let next = if instant {
                continue_question_page(&questions, &chosen)
            } else {
                QuestionPageMove::Pages(chosen)
            };
            let pressed = !instant
                && pages
                    .answers
                    .get(&question.id)
                    .is_some_and(|ids| ids.contains(&option.id));
            quiet_button(
                t,
                SharedString::from(format!("{key}-option-{}", option.id)),
                option.label.clone(),
                pressed,
                !pending,
            )
            .when(!pending, |button| button.on_click(mover(next)()))
        });
        let other = question.allow_custom.then(|| {
            let field = self.other_field(key, &questions, &pages, cx);
            div()
                .when(pending, |input| input.opacity(OPTION_DISABLED))
                .child(TextInput::new(
                    "subagent-question-other",
                    field,
                    InputLook {
                        ink: t.ask_ink,
                        ..InputLook::minibot(t)
                            .height(px(OPTION_HEIGHT))
                            .padding_x(px(16.))
                            .radius(t.r_sm)
                            .fill(t.ask2)
                            .text(TEXT_MD.with_leading(crate::INTER_NORMAL_LEADING))
                    },
                ))
        });
        let next_row = (!instant).then(|| {
            let mut ghost = t.ask_ink;
            ghost.a *= GHOST_SHARE;
            let ready = page.ready;
            div()
                .flex()
                .gap(px(8.))
                .mt(px(2.))
                .child(
                    div()
                        .id(SharedString::from(format!("{key}-continue")))
                        .named(gpui::Role::Button, "Continue")
                        .pressable(t)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(BUTTON_HEIGHT))
                        .px(px(16.))
                        .rounded_full()
                        .bg(t.ask_btn)
                        .text_color(t.ask_btn_ink)
                        .text_step(TEXT_MD)
                        .font_weight(FontWeight(620.))
                        .when(pending || !ready, |button| button.opacity(DISABLED))
                        .when(!pending && ready, |button| {
                            button
                                .cursor_pointer()
                                .on_click(mover(continue_question_page(&questions, &pages))())
                        })
                        .child("Continue"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("{key}-skip")))
                        .named(gpui::Role::Button, "Skip")
                        .pressable(t)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(BUTTON_HEIGHT))
                        .px(px(12.))
                        .rounded_full()
                        .text_color(ghost)
                        .text_step(TEXT_MD)
                        .font_weight(FontWeight(620.))
                        .when(pending, |button| button.opacity(DISABLED))
                        .when(!pending, |button| {
                            button
                                .cursor_pointer()
                                .on_click(mover(skip_question_page(&questions, &pages))())
                        })
                        .child("Skip"),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(show_prompt, |column| {
                column.child(
                    div()
                        .text_step(TEXT_MD)
                        .line_height(relative(1.45))
                        .child(question.prompt.clone()),
                )
            })
            .children(options)
            .children(other)
            .children(next_row)
            .into_any_element()
    }

    fn other_field(
        &mut self,
        key: &str,
        questions: &[UserQuestion],
        pages: &QuestionPages<Attachment>,
        cx: &mut Context<Subagents>,
    ) -> Entity<Field> {
        if let Some((field, _)) = self.others.get(key) {
            return field.clone();
        }
        let custom = question_page(questions, pages)
            .question
            .and_then(|question| pages.custom.get(&question.id).cloned())
            .unwrap_or_default();
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(OTHER_ANSWER, cx);
            field.set_label(OTHER_ANSWER);
            field.set_text(custom, cx);
            field
        });
        let written = key.to_owned();
        let questions = questions.to_vec();
        let events = cx.subscribe(&field, move |subagents, field, event, cx| {
            if *event != FieldEvent::Changed {
                return;
            }
            let text = field.read(cx).text().to_owned();
            let pages = subagents.pages.get(&written).cloned().unwrap_or_default();
            let Some(question) = question_page(&questions, &pages).question else {
                return;
            };
            let next = write_question_answer(&pages, question, &text);
            subagents.pages.insert(written.clone(), next);
            cx.notify();
        });
        self.others.insert(key.to_owned(), (field.clone(), events));
        field
    }
}
