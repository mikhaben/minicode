use crate::mascot;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div, prelude::*, px,
};
use minibot_native::pressable::Pressable;
use minibot_native::settings::action;
use minibot_native::settings::{cells, ui};
use minicode_connection::minicode_protocol::minibot::{
    MinibotProfile, MinibotProfileUpdateParams, MinibotTone,
};
use minicode_kernel::js_trim;
use minicode_minibot_logic::rules::home::{
    KEEP_IN_MIND_CHARS, keep_in_mind_chars, minibot_name_problem,
};
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::type_scale::{PX_12, PX_13, PX_15, PX_44, TypeScaled};

pub struct Profile {
    pub profile: Option<MinibotProfile>,
    pub error: Option<String>,
    pub busy: bool,
    name: Entity<Field>,
    mind: Entity<Field>,
    name_dirty: bool,
    mind_dirty: bool,
    _changes: Vec<Subscription>,
}

pub struct SaveProfile(pub MinibotProfileUpdateParams);
impl EventEmitter<SaveProfile> for Profile {}

impl Profile {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Name");
            field
        });
        let mind = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Always keep in mind");
            let height = PX_15.with_leading(1.5).line_height(1.5) * 3.;
            field.set_height_range(height, height, cx);
            field
        });
        let changes = vec![
            cx.subscribe(&name, |this, _, event: &FieldEvent, cx| {
                this.name_dirty = this
                    .profile
                    .as_ref()
                    .is_some_and(|profile| js_trim(this.name.read(cx).text()) != profile.name);
                if *event == FieldEvent::Submit {
                    this.save_name(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&mind, |this, _, _: &FieldEvent, cx| {
                this.mind_dirty = this
                    .profile
                    .as_ref()
                    .is_some_and(|profile| this.mind.read(cx).text() != profile.keep_in_mind);
                cx.notify();
            }),
        ];
        Self {
            profile: None,
            error: None,
            busy: false,
            name,
            mind,
            name_dirty: false,
            mind_dirty: false,
            _changes: changes,
        }
    }

    pub fn receive(&mut self, profile: MinibotProfile, cx: &mut Context<Self>) {
        if !self.name_dirty {
            self.name
                .update(cx, |field, cx| field.set_text(profile.name.clone(), cx));
        }
        if !self.mind_dirty {
            self.mind.update(cx, |field, cx| {
                field.set_text(profile.keep_in_mind.clone(), cx)
            });
        }
        self.profile = Some(profile);
        cx.notify();
    }

    pub fn saved(
        &mut self,
        patch: &MinibotProfileUpdateParams,
        profile: MinibotProfile,
        cx: &mut Context<Self>,
    ) {
        if patch.name.as_deref() == Some(js_trim(self.name.read(cx).text())) {
            self.name_dirty = false;
        }
        if patch.keep_in_mind.as_deref() == Some(self.mind.read(cx).text()) {
            self.mind_dirty = false;
        }
        self.busy = false;
        self.error = None;
        self.receive(profile, cx);
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = js_trim(self.name.read(cx).text()).to_owned();
        if self.busy || !self.name_dirty || name.is_empty() || self.name_problem(cx).is_some() {
            return;
        }
        self.emit(
            MinibotProfileUpdateParams {
                name: Some(name),
                ..Default::default()
            },
            cx,
        );
    }

    fn name_problem(&self, cx: &gpui::App) -> Option<String> {
        minibot_name_problem(self.name.read(cx).text())
    }

    fn emit(&mut self, patch: MinibotProfileUpdateParams, cx: &mut Context<Self>) {
        if !self.busy {
            self.busy = true;
            self.error = None;
            cx.emit(SaveProfile(patch));
            cx.notify();
        }
    }
}

impl Render for Profile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let Some(profile) = &self.profile else {
            return div().child(match &self.error {
                Some(error) => minibot_native::settings::ui::state(
                    "profile-read-error",
                    error.clone(),
                    None,
                    &look,
                ),
                None => minibot_native::settings::ui::reading(
                    "profile-reading",
                    "Reading Mini".into(),
                    &look,
                ),
            });
        };
        let color = mascot::profile_color(Some(&profile.color), &look);
        let name_problem = self.name_problem(cx);
        let mut hero = div()
            .flex()
            .items_center()
            .gap_6()
            .pt_2()
            .px_1()
            .pb_1()
            .child(mascot::face(
                mascot::shape(Some(&profile.shape)),
                color,
                px(104.),
                &look,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(64.))
                    .flex()
                    .items_center()
                    .text_step(PX_44.with_leading(1.))
                    .font_family(look.font_display)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .letter_spacing(PX_44.tracking(-0.04))
                    .child(div().flex_1().min_w_0().child(self.name.clone())),
            );
        if self.name_dirty && !js_trim(self.name.read(cx).text()).is_empty() {
            hero = hero.child(
                action("save-profile-name", "Save", &look)
                    .when(self.busy || name_problem.is_some(), |button| {
                        button.opacity(0.4)
                    })
                    .when(!self.busy && name_problem.is_none(), |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.save_name(cx)))
                    }),
            );
        }
        let mut colors = div().flex().gap_3();
        for (index, label) in ["Mint", "Lime", "Sky", "Coral", "Pearl"]
            .into_iter()
            .enumerate()
        {
            let value = format!("#{:06X}", minicode_theme::FACE_COLORS[index]);
            let selected = profile.color.eq_ignore_ascii_case(&value);
            colors = colors.child(
                div()
                    .id(format!("profile-color-{index}"))
                    .named(gpui::Role::Button, label)
                    .pressable(&look)
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .size(px(44.))
                    .relative()
                    .flex_none()
                    .rounded_full()
                    .bg(minicode_theme::face_color(index))
                    .border_1()
                    .border_color(look.line2)
                    .when(selected, |swatch| {
                        swatch.child(
                            div()
                                .absolute()
                                .inset(px(-5.5))
                                .rounded_full()
                                .border(px(2.5))
                                .border_color(minicode_theme::face_color(index)),
                        )
                    })
                    .cursor_pointer()
                    .when(!selected, |swatch| {
                        swatch.on_click(cx.listener(move |this, _, _, cx| {
                            this.emit(
                                MinibotProfileUpdateParams {
                                    color: Some(value.clone()),
                                    ..Default::default()
                                },
                                cx,
                            )
                        }))
                    }),
            );
        }
        let mut shapes = div()
            .grid()
            .grid_cols(5)
            .gap_2()
            .p_3()
            .rounded(look.r_lg)
            .bg(look.surface)
            .border_1()
            .border_color(look.line);
        let selected_shape = mascot::shape(Some(&profile.shape)).id;
        for shape in mascot::SHAPES.iter() {
            let id = shape.id;
            let selected = selected_shape == id;
            shapes = shapes.child(
                div()
                    .id(format!("profile-shape-{id}"))
                    .named(gpui::Role::Button, shape.name)
                    .pressable(&look)
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .pt_3()
                    .pb_2()
                    .rounded(look.r)
                    .bg(if selected { look.raised } else { look.sunk })
                    .text_step(PX_12)
                    .font_weight(gpui::FontWeight(560.))
                    .text_color(if selected { look.ink } else { look.ink2 })
                    .cursor_pointer()
                    .hover(|style| style.bg(look.sunk2))
                    .child(mascot::face(shape, color, px(40.), &look))
                    .child(shape.name)
                    .when(selected, |card| {
                        card.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(look.r)
                                .border_2()
                                .border_color(look.accent),
                        )
                    })
                    .when(!selected, |card| {
                        card.on_click(cx.listener(move |this, _, _, cx| {
                            this.emit(
                                MinibotProfileUpdateParams {
                                    shape: Some(id.into()),
                                    ..Default::default()
                                },
                                cx,
                            )
                        }))
                    }),
            );
        }
        let mut tones = div()
            .id("profile-tones")
            .grid()
            .grid_cols(3)
            .gap_2()
            .named(gpui::Role::RadioGroup, "Personality");
        for (tone, name, detail) in [
            (MinibotTone::Brief, "Brief", "Short, direct replies."),
            (
                MinibotTone::Warm,
                "Warm",
                "Friendly replies with the important details.",
            ),
            (
                MinibotTone::Thorough,
                "Thorough",
                "Detailed replies that explain the work and its outcome.",
            ),
        ] {
            tones = tones.child(
                div()
                    .id(format!("profile-tone-{name}"))
                    .named(gpui::Role::RadioButton, name)
                    .pressable(&look)
                    .aria_toggled(if profile.tone == tone {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .relative()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .items_start()
                    .p_4()
                    .rounded(look.r_lg)
                    .bg(look.surface)
                    .shadow(vec![minibot_native::states::ring(look.line, 1., false)])
                    .cursor_pointer()
                    .hover(|style| style.bg(look.raised))
                    .child(
                        div()
                            .text_step(PX_15)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(look.r)
                            .rounded_bl(look.r_tail)
                            .bg(look.sunk)
                            .text_step(PX_13.with_leading(1.42))
                            .text_color(if profile.tone == tone {
                                look.ink
                            } else {
                                look.ink2
                            })
                            .child(detail),
                    )
                    .when(profile.tone == tone, |card| {
                        card.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(look.r_lg)
                                .border_2()
                                .border_color(look.accent),
                        )
                    })
                    .when(profile.tone != tone, |card| {
                        card.on_click(cx.listener(move |this, _, _, cx| {
                            this.emit(
                                MinibotProfileUpdateParams {
                                    tone: Some(tone),
                                    ..Default::default()
                                },
                                cx,
                            )
                        }))
                    }),
            );
        }
        let english_count = |count: usize| {
            count
                .to_string()
                .as_bytes()
                .rchunks(3)
                .rev()
                .map(|digits| std::str::from_utf8(digits).expect("decimal digits"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let mut footer = div()
            .flex()
            .items_center()
            .gap_2()
            .text_step(PX_13)
            .text_color(look.ink3)
            .child(format!(
                "{} / {}",
                english_count(keep_in_mind_chars(self.mind.read(cx).text())),
                english_count(KEEP_IN_MIND_CHARS)
            ));
        if self.mind_dirty {
            footer = footer.child(
                action("save-profile-mind", "Save", &look)
                    .named(gpui::Role::Button, "Save Always keep in mind")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.emit(
                            MinibotProfileUpdateParams {
                                keep_in_mind: Some(this.mind.read(cx).text().into()),
                                ..Default::default()
                            },
                            cx,
                        )
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(hero)
            .children(name_problem.map(|problem| div().text_color(look.attn).child(problem)))
            .child(cells::group(
                Some("Color".into()),
                [cells::cell("profile-colors", &look).child(colors)],
                &look,
            ))
            .child(ui::group("Shape", shapes, &look))
            .child(ui::group("Personality", tones, &look))
            .child(cells::group(
                Some("Always keep in mind".into()),
                [cells::cell("profile-mind", &look)
                    .items_stretch()
                    .child(div().flex_1().child(self.mind.clone()))],
                &look,
            ))
            .child(footer)
            .children(
                self.error
                    .as_ref()
                    .map(|error| div().text_color(look.attn).child(error.clone())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    fn stored() -> MinibotProfile {
        MinibotProfile {
            name: "Mini".into(),
            shape: "squircle".into(),
            color: format!("#{:06X}", minicode_theme::FACE_COLORS[0]),
            tone: MinibotTone::Warm,
            keep_in_mind: "saved instructions".into(),
            side_chat_agent: None,
            onboarded: true,
            home: None,
            updated_at: 0,
        }
    }

    #[gpui::test]
    fn a_name_past_the_daemons_limit_is_preserved_and_cannot_save(cx: &mut TestAppContext) {
        let page = cx.new(Profile::new);
        page.update(cx, |page, cx| page.receive(stored(), cx));
        let name = page.read_with(cx, |page, _| page.name.clone());
        name.update(cx, |field, cx| {
            field.set_text("😀".repeat(65), cx);
            cx.emit(FieldEvent::Changed);
        });
        cx.run_until_parked();
        assert_eq!(
            name.read_with(cx, |field, _| field.text().to_owned()),
            "😀".repeat(65)
        );
        let captured = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let output = captured.clone();
        cx.update(|cx| {
            cx.subscribe(&page, move |_, event: &SaveProfile, _| {
                output.borrow_mut().push(event.0.clone())
            })
            .detach()
        });
        page.update(cx, |page, cx| {
            assert_eq!(
                page.name_problem(cx).as_deref(),
                Some("The MiniBot name is too long: minibot_name_chars=64, asked for 65")
            );
            page.save_name(cx);
        });
        assert!(captured.borrow().is_empty());
        name.update(cx, |field, cx| {
            field.set_text(format!(" \u{feff}{}\u{feff} ", "😀".repeat(64)), cx);
            cx.emit(FieldEvent::Changed);
        });
        page.update(cx, |page, cx| {
            assert!(page.name_problem(cx).is_none());
            page.save_name(cx);
        });
        assert_eq!(captured.borrow()[0].name, Some("😀".repeat(64)));
    }

    #[gpui::test]
    fn a_profile_snapshot_and_an_older_save_ack_do_not_replace_newer_drafts(
        cx: &mut TestAppContext,
    ) {
        let page = cx.new(Profile::new);
        page.update(cx, |page, cx| page.receive(stored(), cx));
        let name = page.read_with(cx, |page, _| page.name.clone());
        name.update(cx, |field, cx| {
            field.set_text("New name", cx);
            cx.emit(FieldEvent::Changed);
        });
        page.update(cx, |page, cx| {
            page.receive(
                MinibotProfile {
                    name: "Server name".into(),
                    ..stored()
                },
                cx,
            )
        });
        assert_eq!(
            name.read_with(cx, |field, _| field.text().to_owned()),
            "New name"
        );
        let captured = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let output = captured.clone();
        cx.update(|cx| {
            cx.subscribe(&page, move |_, event: &SaveProfile, _| {
                output.borrow_mut().push(event.0.clone())
            })
            .detach()
        });
        page.update(cx, |page, cx| page.save_name(cx));
        assert_eq!(captured.borrow()[0].name.as_deref(), Some("New name"));
        name.update(cx, |field, cx| {
            field.set_text("Even newer name", cx);
            cx.emit(FieldEvent::Changed);
        });
        page.update(cx, |page, cx| {
            page.saved(
                &captured.borrow()[0],
                MinibotProfile {
                    name: "New name".into(),
                    ..stored()
                },
                cx,
            )
        });
        assert_eq!(
            name.read_with(cx, |field, _| field.text().to_owned()),
            "Even newer name"
        );
        page.read_with(cx, |page, _| assert!(page.name_dirty));
        let mind = page.read_with(cx, |page, _| page.mind.clone());
        mind.update(cx, |field, cx| {
            field.set_text("New instructions", cx);
            cx.emit(FieldEvent::Changed);
        });
        page.update(cx, |page, cx| page.receive(stored(), cx));
        assert_eq!(
            mind.read_with(cx, |field, _| field.text().to_owned()),
            "New instructions"
        );
        page.update(cx, |page, cx| {
            page.saved(
                &MinibotProfileUpdateParams {
                    keep_in_mind: Some("New instructions".into()),
                    ..Default::default()
                },
                MinibotProfile {
                    keep_in_mind: "New instructions".into(),
                    ..stored()
                },
                cx,
            )
        });
        page.read_with(cx, |page, _| assert!(!page.mind_dirty));
    }

    #[gpui::test]
    fn an_initial_profile_error_does_not_keep_showing_a_reading_skeleton(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::minibot_tokens(
                minicode_theme::MiniMode::Night,
            ))
        });
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut page = Profile::new(cx);
            page.error = Some("Synthetic profile read failed".into());
            page
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("profile-read-error").is_some());
        assert!(cx.debug_bounds("profile-reading").is_none());
    }

    #[gpui::test]
    fn color_selection_is_keyboard_reachable_and_sends_the_chosen_color(cx: &mut TestAppContext) {
        struct Root(Entity<Profile>, gpui::FocusHandle);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .track_focus(&self.1)
                    .on_key_down(minicode_ui::focus::traverse)
                    .child(self.0.clone())
            }
        }
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let (root, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let page = cx.new(|cx| {
                let mut page = Profile::new(cx);
                page.receive(stored(), cx);
                page
            });
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            Root(page, focus)
        });
        let page = root.read_with(cx, |root, _| root.0.clone());
        let colors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = colors.clone();
        cx.update(|_, cx| {
            cx.subscribe(&page, move |_, event: &SaveProfile, _| {
                if let Some(color) = &event.0.color {
                    received.borrow_mut().push(color.clone());
                }
            })
            .detach();
        });
        cx.simulate_a11y_activation();
        let mut reached = false;
        for _ in 0..25 {
            cx.simulate_keystrokes("tab");
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let name = cx
                .update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused())
                .map(|control| control.name);
            if name.as_deref() == Some("Lime") {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab must reach the Lime swatch");
        let keystroke = gpui::Keystroke::parse("enter").expect("Enter");
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
        assert_eq!(
            *colors.borrow(),
            vec![format!("#{:06X}", minicode_theme::FACE_COLORS[1])]
        );
    }

    #[gpui::test]
    fn control_audit_name_every_color_shape_and_personality_send_the_clicked_value(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
            minicode_ui::field::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let mut page = Profile::new(cx);
            let mut profile = stored();
            profile.color = "custom".into();
            page.receive(profile, cx);
            page
        });
        cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
        cx.simulate_a11y_activation();
        let patches = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = patches.clone();
        cx.update(|_, cx| {
            cx.subscribe(&page, move |_, event: &SaveProfile, _| {
                received.borrow_mut().push(event.0.clone());
            })
            .detach()
        });
        let click = |cx: &mut gpui::VisualTestContext, name: &str| {
            cx.run_until_parked();
            let controls = cx.update(|window, _| {
                minicode_ui::a11y::Tree::read(window)
                    .expect("accessibility tree")
                    .measurements()
            });
            let matched: Vec<_> = controls
                .iter()
                .filter(|control| control.visible() && control.control.name == name)
                .collect();
            assert_eq!(matched.len(), 1, "one visible {name}");
            let [x, y, w, h] = matched[0].bounds;
            cx.simulate_click(
                gpui::point(px((x + w / 2.) as f32), px((y + h / 2.) as f32)),
                gpui::Modifiers::none(),
            );
            cx.run_until_parked();
        };
        let acknowledge = |cx: &mut gpui::VisualTestContext, patch: &MinibotProfileUpdateParams| {
            page.update(cx, |page, cx| {
                let mut value = page.profile.clone().expect("profile");
                if let Some(color) = &patch.color {
                    value.color = color.clone();
                }
                if let Some(shape) = &patch.shape {
                    value.shape = shape.clone();
                }
                if let Some(tone) = patch.tone {
                    value.tone = tone;
                }
                if let Some(name) = &patch.name {
                    value.name = name.clone();
                }
                page.saved(patch, value, cx);
            });
        };
        click(cx, "Name");
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("Pip");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let patch = patches.borrow_mut().pop().expect("name was submitted");
        assert_eq!(patch.name.as_deref(), Some("Pip"));
        acknowledge(cx, &patch);
        for (index, name) in ["Mint", "Lime", "Sky", "Coral", "Pearl"]
            .into_iter()
            .enumerate()
        {
            click(cx, name);
            let patch = patches.borrow_mut().pop().expect("color was submitted");
            assert_eq!(
                patch.color,
                Some(format!("#{:06X}", minicode_theme::FACE_COLORS[index]))
            );
            acknowledge(cx, &patch);
        }
        for shape in mascot::SHAPES.iter() {
            click(cx, shape.name);
            let patch = patches.borrow_mut().pop().expect("shape was submitted");
            assert_eq!(patch.shape.as_deref(), Some(shape.id));
            acknowledge(cx, &patch);
        }
        for (name, tone) in [
            ("Brief", MinibotTone::Brief),
            ("Warm", MinibotTone::Warm),
            ("Thorough", MinibotTone::Thorough),
        ] {
            click(cx, name);
            let patch = patches
                .borrow_mut()
                .pop()
                .expect("personality was submitted");
            assert_eq!(patch.tone, Some(tone));
            acknowledge(cx, &patch);
        }
        assert!(patches.borrow().is_empty());
    }
}
