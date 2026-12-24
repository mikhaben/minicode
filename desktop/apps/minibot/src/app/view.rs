use super::*;
use minicode_ui::type_scale::{PX_15, TypeScaled};

impl Render for MiniApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let background = {
            let live = self.live.read(cx);
            let (connection, home) = (live.settings_connection(), live.home.clone());
            minibot_native::background::stop_bar(connection, home.as_ref(), window, cx)
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_stops(background.clone(), cx)
        });
        let name = self.machine_name(cx);
        let onboarding = onboarding(
            &self.live,
            &name,
            self.settings.read(cx).is_open(),
            window,
            cx,
        );
        self.onboarding_view = onboarding.clone();
        let preparing = preparing::screen(&self.live, &name, window, cx);
        let home = home_screen::screen(self, &this, window, cx);
        let conversation_header = onboarding.is_none() && preparing.is_none() && home.is_none();
        let t = minibot_tokens(cx);
        if let Some(startup) = &self.startup {
            let screen = match startup {
                Startup::Waiting => startup::waiting(t).into_any_element(),
                Startup::Failed { message, .. } => startup::failed(
                    t,
                    window,
                    message,
                    cx.listener(|app, _, window, cx| app.try_again(window, cx)),
                )
                .into_any_element(),
            };
            return div()
                .size_full()
                .flex()
                .p(px(GUTTER))
                .bg(t.canvas)
                .text_color(t.ink)
                .font_family(t.font_ui)
                .text_step(PX_15)
                .root_type()
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(t.r_xl)
                        .bg(t.side)
                        .shadow(vec![card_ring(t)])
                        .overflow_hidden()
                        .child(screen),
                )
                .into_any_element();
        }
        let notice = self.notice(cx);
        let t = &minibot_tokens(cx).clone();
        let live = self.live.read(cx);
        let unconfigured = matches!(live.status, Status::Unconfigured);
        let tabbed = self.sides.tabbed(self.preferences.side_chats);
        let columns = !tabbed && self.sides.is_open();
        let viewport = f32::from(window.viewport_size().width);
        let folded = rail_folded(viewport, self.preferences.rail);
        let preview = self.preview.clone().map(|label| preview_tag(t, label));
        let (preview, preview_end) = if tabbed {
            (preview, None)
        } else {
            (None, preview)
        };
        let header = div()
            .absolute()
            .top(px(HEADER_INSET))
            .left(px(if folded { HEADER_CLEAR } else { HEADER_INSET }))
            .right(px(if tabbed { HEAD_BUTTONS } else { HEADER_INSET }))
            .h(px(PILL_HEIGHT))
            .flex()
            .items_center()
            .gap(px(PILL_GAP))
            .map(|header| {
                if !conversation_header {
                    header.child(div().flex_1())
                } else if tabbed {
                    header.child(self.tab_bar(this.clone(), cx))
                } else {
                    header.child(self.header(cx)).child(div().flex_1())
                }
            })
            .children(notice.as_ref().map(|notice| {
                let app = this.clone();
                island::render(
                    notice,
                    move |button, cx| {
                        let _gone = app.update(cx, |app, cx| app.island_button(button, cx));
                    },
                    cx,
                )
            }))
            .children(preview)
            .when(!tabbed, |header| {
                header
                    .child(div().flex_1())
                    .children(
                        conversation_header
                            .then(|| self.subagents_button(cx))
                            .flatten(),
                    )
                    .children(preview_end)
            });
        let home_buttons = (tabbed && self.sides.active().is_none()).then(|| {
            div()
                .absolute()
                .top(px(HEADER_INSET))
                .right(px(HEADER_INSET))
                .flex()
                .gap(px(PILL_GAP))
                .children(self.subagents_button(cx))
        });
        let dock = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(DOCK_INSET))
            .flex()
            .justify_center()
            .child(self.composer.read(cx).lane().probe())
            .child(
                div()
                    .w_full()
                    .max_w(px(self.feed_width()))
                    .px(px(DOCK_INSET))
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(JUMP_GAP))
                    .children(crate::conversation::jump_to_latest(
                        &self.conversation,
                        "jump-to-end",
                        t,
                        cx,
                    ))
                    .children(background)
                    .child(div().w_full().child(self.composer.clone())),
            );
        let rail_outer = if folded {
            RAIL_FOLDED
        } else {
            rail_width(self.preferences.rail_width) + GUTTER
        };
        let row_width = viewport - rail_outer - GUTTER;
        let shows_main = !(tabbed && self.sides.active().is_some());
        let overlay_open = self.settings.read(cx).is_open()
            || self.new_chat.read(cx).is_open()
            || self.search.read(cx).is_open()
            || self.picker.read(cx).is_open()
            || cx.has_active_drag();
        let main_conversation_visible = shows_main
            && !self.closed
            && onboarding.is_none()
            && preparing.is_none()
            && home.is_none();
        self.conversation.update(cx, |conversation, cx| {
            conversation.set_preview_obstructed(!main_conversation_visible || overlay_open, cx);
        });
        for (session_id, chat) in &self.chats {
            let side_visible = !self.closed
                && onboarding.is_none()
                && preparing.is_none()
                && home.is_none()
                && if tabbed {
                    matches!(self.sides.active(), Some(SideView::Session(id)) if id == session_id)
                } else {
                    columns
                        && !unconfigured
                        && self
                            .sides
                            .expanded()
                            .iter()
                            .any(|view| matches!(view, SideView::Session(id) if id == session_id))
                };
            chat.conversation.update(cx, |conversation, cx| {
                conversation.set_preview_obstructed(!side_visible || overlay_open, cx);
            });
        }
        let main = div()
            .id("main-pane")
            .when(shows_main, |main| {
                main.named(gpui::Role::Main, MAIN_CONVERSATION)
            })
            .relative()
            .min_w_0()
            .when(columns, |main| main.size_full())
            .when(!columns, |main| main.flex_1().my(px(GUTTER)).mr(px(GUTTER)))
            .rounded(t.r_xl)
            .bg(t.side)
            .shadow(vec![card_ring(t)])
            .overflow_hidden()
            .when(!self.closed, |main| {
                if let Some(onboarding) = onboarding {
                    return main.child(div().absolute().inset_0().child(onboarding));
                }
                if let Some(preparing) = preparing {
                    return main.child(div().absolute().inset_0().child(preparing));
                }
                let main = main.children(minicode_ui::locator::surface(
                    cx,
                    "minibot-home",
                    "Conversation",
                ));
                if let Some(home) = home {
                    return main
                        .children(minicode_ui::locator::surface(
                            cx,
                            "minibot-home-state",
                            "Machine state",
                        ))
                        .child(home)
                        .child(dock);
                }
                let front = if tabbed {
                    self.sides.active().cloned()
                } else {
                    None
                };
                let closing = this.clone();
                let close = move |key: String| {
                    move |_: &mut Window, cx: &mut App| {
                        let _gone = closing.update(cx, |app, cx| app.close_side(&key, cx));
                    }
                };
                match (front, &self.previews) {
                    (Some(view @ SideView::Card(kind)), Some(cards)) => {
                        let body = px(row_width - 2. * BODY_PAD_X);
                        main.child(side_column::card_column(
                            t,
                            cards,
                            self.preview.clone(),
                            kind,
                            body,
                            close(view.key()),
                            cx,
                        ))
                    }
                    (Some(view @ SideView::Session(_)), _)
                        if let SideView::Session(session_id) = &view
                            && let Some(chat) = self.chats.get(session_id) =>
                    {
                        main.child(session_column(
                            t,
                            chat,
                            &self.side_data.read(cx).rows,
                            self.feed_width(),
                            true,
                            close(view.key()),
                            cx,
                        ))
                    }
                    _ => main
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(crate::conversation::pane(&self.conversation)),
                        )
                        .child(dock)
                        .child(crate::composer::drop_target(
                            &self.composer,
                            px(HEADER_INSET + PILL_HEIGHT),
                            cx,
                        )),
                }
            })
            .child(header)
            .children(home_buttons);
        let main = if columns && !unconfigured && !self.closed {
            self.columns_row(main.into_any_element(), row_width, this.clone(), cx)
                .into_any_element()
        } else {
            main.into_any_element()
        };
        let lives: Vec<Entity<Live>> = std::iter::once(self.live.clone())
            .chain(self.chats.values().map(|chat| chat.live.clone()))
            .collect();
        let opener = this.clone();
        let unconfirmed = unconfirmed::list(
            t,
            unconfirmed::collect(&lives, cx),
            Rc::new(move |session_id, window, cx| {
                let _gone = opener.update(cx, |app, cx| app.open_session(session_id, window, cx));
            }),
        );
        let main = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .child(main)
            .children(unconfirmed.map(|list| {
                div()
                    .absolute()
                    .top(px(GUTTER + HEADER_INSET + PILL_HEIGHT + NOTICES_GAP))
                    .left_0()
                    .right(px(GUTTER))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(NOTICES_WIDTH))
                            .mx(px(NOTICES_INSET))
                            .child(list),
                    )
            }));
        let window_pill = self.window_pill(folded, this.clone(), cx);
        let (canvas_bg, ink, font) = (t.canvas, t.ink, t.font_ui);
        let rail = self.rail(folded, this.clone(), cx);
        let sash = (!folded).then(|| self.rail_sash(cx));
        div()
            .size_full()
            .relative()
            .flex()
            .track_focus(&self.focus)
            .bg(canvas_bg)
            .text_color(ink)
            .font_family(font)
            .text_step(PX_15)
            .root_type()
            .child(rail)
            .children(sash)
            .child(main)
            .children(self.open_subagents(cx).map(|subagents| {
                div()
                    .flex_none()
                    .my(px(GUTTER))
                    .mr(px(GUTTER))
                    .child(subagents)
            }))
            .child(window_pill)
            .child(notify_host::layer(self, window, cx))
            .child(self.settings.clone())
            .child(self.new_chat.clone())
            .child(self.search.clone())
            .child(self.picker.clone())
            .on_action(
                cx.listener(|app, _: &crate::model_pill::OpenAccounts, _, cx| {
                    app.open_settings(Page::Accounts, cx);
                }),
            )
            .on_key_down(minicode_ui::focus::traverse)
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                if (keys.modifiers.platform || keys.modifiers.control)
                    && keys.key.eq_ignore_ascii_case("k")
                {
                    cx.stop_propagation();
                    app.toggle_search(window, cx);
                }
            }))
            .children(self.rail_drag_watch(this.clone()))
            .into_any_element()
    }
}
