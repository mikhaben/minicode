use super::*;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;

const WINDOW_PILL_PAD: f32 = 12.;
const WINDOW_LIGHTS: f32 = 60.;
const WINDOW_LIGHTS_HEIGHT: f32 = 14.;
const WINDOW_BUTTON: f32 = 28.;
const WINDOW_BUTTON_ICON: f32 = 17.;
const SPLIT_OVERHANG: f32 = 2.;
const EXPAND_RAIL: &str = "Expand the rail";
const COLLAPSE_RAIL: &str = "Collapse the rail";
const RESIZE_RAIL: &str = "Resize the rail";

impl MiniApp {
    fn set_rail(&mut self, rail: RailState, cx: &mut Context<MiniApp>) {
        self.save_device(|preferences| preferences.rail = rail, cx);
    }

    fn set_rail_width(&mut self, width: f32, cx: &mut Context<MiniApp>) {
        let width = rail_width(width);
        self.save_device(|preferences| preferences.rail_width = width, cx);
    }

    fn drag_rail(&mut self, x: f32, cx: &mut Context<MiniApp>) {
        let Some((start, width)) = self.rail_drag else {
            return;
        };
        self.preferences.rail_width = rail_width(width + x - start);
        cx.notify();
    }

    fn end_rail_drag(&mut self, cx: &mut Context<MiniApp>) {
        if self.rail_drag.take().is_some() {
            self.set_rail_width(self.preferences.rail_width, cx);
        }
    }

    pub(super) fn rail(
        &self,
        folded: bool,
        this: gpui::WeakEntity<MiniApp>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let t = minibot_tokens(cx);
        let live = self.live.read(cx);
        let home_id = live
            .profile
            .as_ref()
            .filter(|profile| profile.onboarded)
            .and_then(|_| live.home_id());
        let tabbed = self.sides.tabbed(self.preferences.side_chats);
        let active = self.sides.active().map(SideKey::key);
        let open: HashSet<String> = self.sides.views().iter().map(SideKey::key).collect();
        let side_data = self.side_data.read(cx);
        let side_rows = &side_data.rows;
        let rows = rail::rail_rows(side_data.side_chats(home_id), |session_id| {
            let key = SideView::Session(session_id.to_owned()).key();
            if tabbed {
                active.as_ref() == Some(&key)
            } else {
                open.contains(&key)
            }
        });
        let home_status = rail::home_status(side_rows, home_id);
        let profile = live.profile.as_ref();
        let home_face = mascot::live_face(
            "rail-home-face",
            mascot::shape(profile.map(|profile| profile.shape.as_str())),
            mascot::profile_color(profile.map(|profile| profile.color.as_str()), t),
            px(if folded {
                rail::FACE
            } else {
                rail::OPEN_HOME_FACE
            }),
            t,
            rail::eyes_move(home_status.as_ref()),
        );
        let notice = live.machine().is_some_and(|(machines, _)| {
            minibot_native::machines::local_notice(&machines, cx).is_some()
        });
        let machine = self.machine_entry(cx);
        let searching = this.clone();
        let settling = this.clone();
        let choosing = this.clone();
        let homing = this.clone();
        let dialog = self.new_chat.clone();
        let starting = self.new_chat.clone();
        let opening = this;
        Rail {
            folded,
            scroll: self.rail_scroll.clone(),
            width: rail_width(self.preferences.rail_width),
            name: profile
                .map_or("Mini".to_owned(), |profile| profile.name.clone())
                .into(),
            home_face,
            home_status,
            home_selected: home_id.is_some() && !(tabbed && active.is_some()),
            machine,
            on_machine: Rc::new(move |_, cx| {
                let _gone = choosing.update(cx, |app, cx| app.show_machines(cx));
            }),
            rows,
            settings_notice: notice,
            on_home: Rc::new(move |window, cx| {
                dialog.update(cx, |dialog, cx| dialog.close(window, cx));
                let _gone = homing.update(cx, |app, cx| app.select_side(None, cx));
            }),
            on_search: Rc::new(move |window, cx| {
                let _gone = searching.update(cx, |app, cx| app.open_search(window, cx));
            }),
            on_new: Rc::new(move |window, cx| {
                starting.update(cx, |dialog, cx| dialog.open(window, cx))
            }),
            on_settings: Rc::new(move |_, cx| {
                let page = if notice { Page::Machines } else { Page::Mini };
                let _gone = settling.update(cx, |app, cx| app.open_settings(page, cx));
            }),
            on_open: Rc::new(move |session_id, window, cx| {
                let _gone = opening.update(cx, |app, cx| app.open_session(session_id, window, cx));
            }),
        }
        .render(t, true)
        .px(px(GUTTER))
        .pt(px(GUTTER + HEADER_INSET + PILL_HEIGHT + RAIL_GAP))
        .pb(px(GUTTER))
    }

    pub(super) fn rail_sash(&self, cx: &mut Context<MiniApp>) -> impl IntoElement + use<> {
        let line = minibot_tokens(cx).line;
        let width = rail_width(self.preferences.rail_width);
        div().flex_none().w(px(GUTTER)).my(px(GUTTER)).child(
            div()
                .id("rail-split")
                .debug_selector(|| "rail-split".to_owned())
                .named(gpui::Role::Splitter, RESIZE_RAIL)
                .track_focus(&self.rail_focus)
                .h_full()
                .w(px(GUTTER + 2. * SPLIT_OVERHANG))
                .ml(px(-SPLIT_OVERHANG))
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|split| split.bg(line))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                        window.focus(&app.rail_focus, cx);
                        app.rail_drag = Some((f32::from(event.position.x), width));
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(|app, event: &ClickEvent, _, cx| {
                    if event.click_count() == 2 {
                        app.rail_drag = None;
                        app.set_rail_width(RAIL_RESET, cx);
                    }
                }))
                .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                    let step = match event.keystroke.key.as_str() {
                        "left" => -RAIL_STEP,
                        "right" => RAIL_STEP,
                        _ => return,
                    };
                    cx.stop_propagation();
                    app.set_rail_width(width + step, cx);
                })),
        )
    }

    pub(super) fn rail_drag_watch(
        &self,
        this: gpui::WeakEntity<MiniApp>,
    ) -> Option<impl IntoElement> {
        self.rail_drag?;
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moving = this.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let _gone = moving.update(cx, |app, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                app.drag_rail(f32::from(event.position.x), cx);
                            } else {
                                app.end_rail_drag(cx);
                            }
                        });
                    });
                    let ending = this.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _gone = ending.update(cx, |app, cx| app.end_rail_drag(cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }

    pub(super) fn window_pill(
        &self,
        folded: bool,
        this: gpui::WeakEntity<MiniApp>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let t = minibot_tokens(cx);
        glass_pill(t, px(WINDOW_PILL_HEIGHT))
            .absolute()
            .top(px(GUTTER
                + HEADER_INSET
                + (PILL_HEIGHT - WINDOW_PILL_HEIGHT) / 2.))
            .left(px(GUTTER))
            .w(px(WINDOW_PILL_WIDTH))
            .pl(px(WINDOW_PILL_PAD))
            .pr(px((WINDOW_PILL_HEIGHT - WINDOW_BUTTON) / 2.))
            .gap(px(PILL_GAP))
            .child(
                div()
                    .flex_none()
                    .w(px(WINDOW_LIGHTS))
                    .h(px(WINDOW_LIGHTS_HEIGHT)),
            )
            .child(
                div()
                    .id("rail-toggle")
                    .relative()
                    .children(minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some("rail-toggle".into()),
                        if folded { EXPAND_RAIL } else { COLLAPSE_RAIL }.into(),
                    ))
                    .debug_selector(|| "rail-toggle".to_owned())
                    .pressable(t)
                    .named(
                        gpui::Role::Button,
                        if folded { EXPAND_RAIL } else { COLLAPSE_RAIL },
                    )
                    .group("rail-toggle")
                    .flex_none()
                    .size(px(WINDOW_BUTTON))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .hover(|button| button.bg(t.sunk2))
                    .cursor_pointer()
                    .child(
                        Icon::new(LucideIcon::PanelLeft, px(WINDOW_BUTTON_ICON), t.ink2)
                            .group_hover_color("rail-toggle", t.ink),
                    )
                    .on_click(move |_, _, cx| {
                        let _gone =
                            this.update(cx, |app, cx| app.set_rail(RailState::toggled(folded), cx));
                    }),
            )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
    use minicode_minibot_logic::rules::agent_status::AgentTone;

    use super::*;
    use crate::platform::platform_state;

    fn launched<'a>(
        cx: &'a mut TestAppContext,
        root: &std::path::Path,
        startup: Option<Startup>,
    ) -> (Entity<MiniApp>, &'a mut VisualTestContext) {
        let launch = Launch {
            data_root: root.to_path_buf(),
            mock: None,
            platform_state: None,
            screenshot: None,
            drive: None,
            launch_probe: None,
        };
        let runtime = minicode_connection::runtime().expect("runtime");
        let platform = PlatformState {
            startup,
            ..platform_state(None).expect("no state")
        };
        let (app, cx) = cx.add_window_view(move |window, cx| {
            MiniApp::new(
                launch,
                None,
                ThemeMode::System,
                platform,
                runtime,
                super::super::notify_host::Effects::silent(),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        (app, cx)
    }

    pub(in crate::app) fn wide<'a>(
        cx: &'a mut TestAppContext,
        root: &std::path::Path,
    ) -> (Entity<MiniApp>, &'a mut VisualTestContext) {
        let (app, cx) = launched(cx, root, None);
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        cx.run_until_parked();
        (app, cx)
    }

    fn width_of(cx: &mut VisualTestContext, selector: &'static str) -> f32 {
        f32::from(cx.debug_bounds(selector).expect(selector).size.width)
    }

    fn saved(root: &std::path::Path) -> DevicePreferences {
        DeviceStore::new(root).read().expect("device preferences")
    }

    fn save_rail(root: &std::path::Path, rail: RailState, width: f32) {
        DeviceStore::new(root)
            .write(&DevicePreferences {
                rail,
                rail_width: width,
                ..DevicePreferences::default()
            })
            .expect("write");
    }

    pub(in crate::app) fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn summary(id: &str, title: &str, extra: serde_json::Value) -> HostSessionSummary {
        let mut row = serde_json::json!({
            "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 1,
            "updatedAt": 1, "title": title, "harness": "claude", "cwd": "/tmp/p",
            "model": "", "runtimeMode": "supervised",
        });
        if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
            row.extend(extra.clone());
        }
        serde_json::from_value(row).expect("summary")
    }

    #[gpui::test]
    fn the_window_pill_toggle_opens_the_rail_with_names_and_remembers_it(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("tempdir");
        let (_app, cx) = wide(cx, root.path());
        assert_eq!(
            width_of(cx, "rail-home"),
            rail::ITEM,
            "the rail starts folded"
        );
        assert!(cx.debug_bounds("rail-split").is_none());
        click(cx, "rail-toggle");
        assert_eq!(width_of(cx, "rail-home"), RAIL_RESET - 2. * GUTTER);
        assert!(cx.debug_bounds("rail-split").is_some());
        assert!(
            cx.debug_bounds("rail-empty").is_some(),
            "an open rail without side chats says so"
        );
        assert_eq!(saved(root.path()).rail, RailState::Open);
        click(cx, "rail-toggle");
        assert_eq!(width_of(cx, "rail-home"), rail::ITEM);
        assert_eq!(saved(root.path()).rail, RailState::Folded);
    }

    #[gpui::test]
    fn a_window_narrower_than_900_folds_an_open_rail(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("tempdir");
        save_rail(root.path(), RailState::Open, 300.);
        let (_app, cx) = wide(cx, root.path());
        assert_eq!(width_of(cx, "rail-home"), 300. - 2. * GUTTER);
        cx.simulate_resize(gpui::size(px(899.), px(800.)));
        cx.run_until_parked();
        assert_eq!(width_of(cx, "rail-home"), rail::ITEM);
        assert!(cx.debug_bounds("rail-split").is_none());
        assert_eq!(
            saved(root.path()).rail,
            RailState::Open,
            "the fold is not saved"
        );
    }

    #[gpui::test]
    fn the_rail_sash_drags_within_200_to_340_steps_by_40_and_resets(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("tempdir");
        save_rail(root.path(), RailState::Open, 248.);
        let (app, cx) = wide(cx, root.path());
        let drag = |cx: &mut VisualTestContext, by: f32| {
            let from = cx.debug_bounds("rail-split").expect("sash").center();
            let to = point(from.x + px(by), from.y);
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        };
        drag(cx, 40.);
        assert_eq!(saved(root.path()).rail_width, 288.);
        assert_eq!(width_of(cx, "rail-home"), 288. - 2. * GUTTER);
        drag(cx, 500.);
        assert_eq!(saved(root.path()).rail_width, 340.);
        drag(cx, -500.);
        assert_eq!(saved(root.path()).rail_width, 200.);
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(saved(root.path()).rail_width, 240.);
        let at = cx.debug_bounds("rail-split").expect("sash").center();
        for count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: count,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: count,
            });
        }
        cx.run_until_parked();
        assert_eq!(saved(root.path()).rail_width, RAIL_RESET);
        assert_eq!(app.read_with(cx, |app, _| app.rail_drag), None);
    }

    #[gpui::test]
    fn the_rail_lists_root_side_chats_with_their_status_and_home_fronts_mini(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("tempdir");
        save_rail(root.path(), RailState::Open, 248.);
        let (app, cx) = wide(cx, root.path());
        app.update(cx, |app, cx| {
            app.side_data.update(cx, |data, cx| {
                data.rows = vec![
                    summary(
                        "running",
                        "Plan the trip",
                        serde_json::json!({"status": "running"}),
                    ),
                    summary(
                        "asking",
                        "Pick a hotel",
                        serde_json::json!({"needsInput": true}),
                    ),
                    summary("gone", "Old chat", serde_json::json!({"archived": true})),
                    summary(
                        "child",
                        "Helper",
                        serde_json::json!({"parentSessionId": "running"}),
                    ),
                ];
                cx.notify();
            });
            app.show_side(SideView::Card(cards::CardKind::Usage), cx);
        });
        cx.run_until_parked();
        let rows = app.read_with(cx, |app, cx| {
            rail::rail_rows(app.side_data.read(cx).side_chats(None), |_| false)
        });
        let tones: Vec<(&str, AgentTone)> = rows
            .iter()
            .map(|row| (row.session_id.as_str(), row.status.tone))
            .collect();
        assert_eq!(
            tones,
            [("running", AgentTone::Run), ("asking", AgentTone::Need)]
        );
        assert_eq!(
            rows[0].label(),
            format!("Plan the trip · {}", rows[0].status.work.label)
        );
        assert!(cx.debug_bounds("rail-chat-running-status").is_some());
        assert!(cx.debug_bounds("rail-chat-asking-status").is_some());
        assert!(cx.debug_bounds("rail-chat-gone").is_none());
        assert!(cx.debug_bounds("rail-chat-child").is_none());
        assert!(cx.debug_bounds("rail-empty").is_none());
        click(cx, "rail-toggle");
        assert!(
            cx.debug_bounds("rail-chat-running-status").is_some(),
            "a folded row keeps its status badge"
        );
        assert!(app.read_with(cx, |app, _| app.sides.active().is_some()));
        click(cx, "rail-home");
        assert_eq!(
            app.read_with(cx, |app, _| app.sides.active().cloned()),
            None
        );
    }
}
