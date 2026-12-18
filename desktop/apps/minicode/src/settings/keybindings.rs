use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::PreferencesStore;
use super::remaining::local::{self, Local};
use crate::quick_composer::panel;
use crate::shortcuts::{ACTIONS, Shortcuts};
use gpui::{
    Context, Entity, EventEmitter, Render, SharedString, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::app_shortcuts::QUICK_COMPOSER_COMMAND;
use minicode_app_client::rules::quick_shortcut;
use minicode_ui::controls::{ListDensity, SettingsGroup, SettingsListRow};
use minicode_ui::shortcut_field::{Reject, ShortcutEvent, ShortcutField, ShortcutLook};
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, TypeScaled};
use minicode_ui::{Field, FieldEvent, FieldKind, HugeIcon, IconButton, theme};

#[path = "session_click.rs"]
pub(crate) mod session_click;

pub struct KeybindingsPage {
    pub shortcuts: Shortcuts,
    checks: Rc<RefCell<Shortcuts>>,
    settings: PreferencesStore,
    pub filter: Entity<Field>,
    fields: BTreeMap<String, Entity<ShortcutField>>,
    bindings: Vec<Subscription>,
    pub error: Option<String>,
    pub(crate) reveal: super::search::Reveal,
    _filter_changed: Subscription,
}

pub struct Changed(pub Shortcuts);
impl EventEmitter<Changed> for KeybindingsPage {}

impl KeybindingsPage {
    pub fn new(shortcuts: Shortcuts, settings: PreferencesStore, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Filter keybindings");
            field.set_placeholder("Filter", cx);
            field.set_search();
            field
        });
        let changed = cx.subscribe(&filter, |_, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                cx.notify();
            }
        });
        Self {
            checks: Rc::new(RefCell::new(shortcuts.clone())),
            shortcuts,
            settings,
            filter,
            fields: BTreeMap::new(),
            bindings: Vec::new(),
            error: None,
            reveal: Default::default(),
            _filter_changed: changed,
        }
    }

    pub fn rebind(&mut self, command: &str, chord: Option<String>, cx: &mut Context<Self>) {
        if command == QUICK_COMPOSER_COMMAND
            && chord.is_none()
            && let Err(error) = Local::write(&self.settings, local::QUICK_COMPOSER, "0", cx)
        {
            self.error = Some(error);
            return cx.notify();
        }
        if command != QUICK_COMPOSER_COMMAND
            && chord.as_ref().is_some_and(|chord| {
                gpui::Keystroke::parse(chord)
                    .ok()
                    .is_some_and(|chord| quick_chord(&self.settings) == Some(chord))
            })
        {
            self.error = Some("Shortcut belongs to App: Quick Composer".into());
            return cx.notify();
        }
        if let (QUICK_COMPOSER_COMMAND, Some(chord)) = (command, &chord)
            && let Err(error) = panel::record_shortcut(&self.shortcuts, chord, &self.settings, cx)
        {
            self.error = Some(error);
            return cx.notify();
        }
        self.error = if command == QUICK_COMPOSER_COMMAND {
            self.shortcuts
                .reset(command, &mut self.settings.borrow_mut())
                .err()
        } else {
            self.shortcuts
                .rebind(command, chord, &mut self.settings.borrow_mut())
                .err()
        };
        if self.error.is_none() {
            *self.checks.borrow_mut() = self.shortcuts.clone();
            self.sync_fields(cx);
            cx.emit(Changed(self.shortcuts.clone()));
        }
        cx.notify();
    }

    pub fn reassign(&mut self, command: &str, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        if command != QUICK_COMPOSER_COMMAND
            && quick_chord(&self.settings).as_ref() == Some(keystroke)
            && let Err(error) = Local::write(&self.settings, local::QUICK_COMPOSER, "0", cx)
        {
            self.error = Some(error);
            return cx.notify();
        }
        if command == QUICK_COMPOSER_COMMAND {
            return self.rebind(command, Some(keystroke.unparse()), cx);
        }
        self.error = self
            .shortcuts
            .reassign(command, keystroke, &mut self.settings.borrow_mut())
            .err();
        if self.error.is_none() {
            *self.checks.borrow_mut() = self.shortcuts.clone();
            self.sync_fields(cx);
            cx.emit(Changed(self.shortcuts.clone()));
        }
        cx.notify();
    }

    fn reset(&mut self, command: &str, cx: &mut Context<Self>) {
        if command == QUICK_COMPOSER_COMMAND
            && let Err(error) = panel::reset_shortcut(&self.settings, cx)
        {
            self.error = Some(error);
            return cx.notify();
        }
        if command == QUICK_COMPOSER_COMMAND
            && let Err(error) = Local::write(&self.settings, local::QUICK_COMPOSER, "1", cx)
        {
            self.error = Some(error);
            return cx.notify();
        }
        self.error = self
            .shortcuts
            .reset(command, &mut self.settings.borrow_mut())
            .err();
        if self.error.is_none() {
            *self.checks.borrow_mut() = self.shortcuts.clone();
            self.sync_fields(cx);
            cx.emit(Changed(self.shortcuts.clone()));
        }
        cx.notify();
    }

    fn recorder(&mut self, command: &'static str, cx: &mut Context<Self>) -> Entity<ShortcutField> {
        if let Some(field) = self.fields.get(command) {
            return field.clone();
        }
        let checks = self.checks.clone();
        let store = self.settings.clone();
        let current = if command == QUICK_COMPOSER_COMMAND {
            quick_chord(&store)
        } else {
            self.shortcuts
                .chord(command)
                .and_then(|value| gpui::Keystroke::parse(value).ok())
        };
        let mut look = ShortcutLook::minicode(theme(cx), minicode_ui::font::mono_family(cx));
        look.height = px(24.);
        look.padding_x = px(6.);
        look.fill = gpui::transparent_black();
        look.border = theme(cx).stroke_strong;
        look.text_size = PX_11;
        look.keycap.fill = gpui::transparent_black();
        look.keycap.border = None;
        look.keycap.padding_x = px(0.);
        look.keycap.padding_y = px(0.);
        look.keycap.text_size = PX_11;
        let field = cx.new(|cx| {
            let mut field = ShortcutField::new(
                command,
                current,
                look,
                move |keystroke| {
                    if reserved(keystroke) {
                        return Err(Reject::Reserved);
                    }
                    if command != QUICK_COMPOSER_COMMAND
                        && quick_chord(&store).as_ref() == Some(keystroke)
                    {
                        return Err(Reject::Conflict(QUICK_COMPOSER_COMMAND.into()));
                    }
                    let owners = checks.borrow().conflicts(command, keystroke);
                    if !owners.is_empty() {
                        return Err(Reject::Conflict(owner_names(&owners).into()));
                    }
                    Ok(())
                },
                cx,
            );
            field.set_label(if command == QUICK_COMPOSER_COMMAND {
                "Change quick composer shortcut".to_owned()
            } else {
                format!("Change {command} shortcut")
            });
            field.set_display(self.display(command).map(Into::into), cx);
            field
        });
        self.bindings.push(
            cx.subscribe(
                &field,
                move |page, _, event: &ShortcutEvent, cx| match event {
                    ShortcutEvent::Record(keystroke) => {
                        page.rebind(command, Some(keystroke.unparse()), cx)
                    }
                    ShortcutEvent::Disable => page.rebind(command, None, cx),
                    ShortcutEvent::Reassign(keystroke) => page.reassign(command, keystroke, cx),
                    ShortcutEvent::Reject(_) => {}
                },
            ),
        );
        self.bindings
            .push(cx.observe(&field, |_, _, cx| cx.notify()));
        self.fields.insert(command.into(), field.clone());
        field
    }

    fn display(&self, command: &str) -> Option<String> {
        let chord = if command == QUICK_COMPOSER_COMMAND {
            quick_chord(&self.settings).map(|key| key.unparse())
        } else {
            self.shortcuts.chord(command).map(str::to_owned)
        }?;
        if command == QUICK_COMPOSER_COMMAND {
            return Some(crate::shortcuts::shortcut_label(&chord));
        }
        let modified = self
            .settings
            .borrow()
            .get(crate::shortcuts::STORAGE_KEY)
            .and_then(|value| serde_json::from_str::<BTreeMap<String, Option<String>>>(value).ok())
            .is_some_and(|map| map.contains_key(command));
        if modified {
            let key = gpui::Keystroke::parse(&chord).ok()?;
            let chords = minicode_app_client::rules::app_shortcuts::override_chords(
                command,
                &crate::shortcuts::core_chord(&key),
            );
            let labels: Vec<_> = chords
                .iter()
                .map(|chord| {
                    crate::shortcuts::shortcut_label(&crate::shortcuts::native_chord(chord))
                })
                .collect();
            return Some(if labels.len() > 1 {
                format!("{} … {}", labels.first()?, labels.last()?)
            } else {
                labels.first()?.clone()
            });
        }
        let defaults = minicode_app_client::rules::app_shortcuts::default_chords_for(command);
        let (foreign, primary) = if cfg!(target_os = "macos") {
            ("Control+", "Command+")
        } else {
            ("Command+", "Control+")
        };
        let labels: Vec<_> = defaults
            .iter()
            .filter(|chord| {
                !chord.starts_with(foreign)
                    || !defaults.contains(&chord.replacen(foreign, primary, 1))
            })
            .map(|chord| crate::shortcuts::shortcut_label(&crate::shortcuts::native_chord(chord)))
            .collect();
        Some(match command {
            "Tab: Activate 1–8" => format!("{} … {}", labels.first()?, labels.last()?),
            "View: Zoom In" => crate::shortcuts::shortcut_label(&chord).replace('=', "+"),
            "View: Zoom Out" | "View: Reset Zoom" => labels.first()?.clone(),
            _ => labels.join(", "),
        })
    }

    fn sync_fields(&mut self, cx: &mut Context<Self>) {
        for (command, field) in &self.fields {
            let current = if command == QUICK_COMPOSER_COMMAND {
                quick_chord(&self.settings)
            } else {
                self.shortcuts
                    .chord(command)
                    .and_then(|chord| gpui::Keystroke::parse(chord).ok())
            };
            let display = self.display(command).map(Into::into);
            field.update(cx, |field, cx| {
                field.set_current(current, cx);
                field.set_display(display, cx);
            });
        }
    }
}

fn when(command: &str) -> &str {
    if command == QUICK_COMPOSER_COMMAND {
        return "Anywhere";
    }
    minicode_app_client::rules::app_shortcuts::app_keybindings()
        .iter()
        .find(|row| row.command == command)
        .map_or("Always", |row| row.when.as_str())
}

fn owner_names(owners: &[&str]) -> String {
    match owners {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn quick_chord(store: &PreferencesStore) -> Option<gpui::Keystroke> {
    if !Local::load(store).quick_composer {
        return None;
    }
    let shortcut = quick_shortcut::stored_quick_shortcut(
        store
            .borrow()
            .get(quick_shortcut::QUICK_COMPOSER_SHORTCUT_KEY),
    );
    gpui::Keystroke::parse(&crate::shortcuts::native_chord(&shortcut)).ok()
}

fn reserved(keystroke: &gpui::Keystroke) -> bool {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    ["q", "h", "alt-h", "z", "shift-z", "x", "c", "v", "a", "m"]
        .iter()
        .any(|key| {
            gpui::Keystroke::parse(&format!("{primary}-{key}"))
                .is_ok_and(|reserved| reserved == *keystroke)
        })
}

impl Render for KeybindingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let commands: Vec<_> = ACTIONS
            .iter()
            .copied()
            .filter(|command| {
                (cfg!(target_os = "macos") || *command != QUICK_COMPOSER_COMMAND)
                    && (command.to_lowercase().contains(&query)
                        || when(command).to_lowercase().contains(&query)
                        || self
                            .display(command)
                            .is_some_and(|label| label.to_lowercase().contains(&query)))
            })
            .collect();
        let modified: BTreeMap<String, Option<String>> = self
            .settings
            .borrow()
            .get(crate::shortcuts::STORAGE_KEY)
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default();
        let actions = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .text_step(PX_12)
                    .text_color(look.text_faint)
                    .child(format!(
                        "{} {}",
                        commands.len(),
                        if commands.len() == 1 {
                            "binding"
                        } else {
                            "bindings"
                        }
                    )),
            )
            .child(
                minicode_ui::TextInput::new(
                    "keybindings-filter",
                    self.filter.clone(),
                    minicode_ui::InputLook::minicode(&look),
                )
                .width(px(176.))
                .icon(HugeIcon::Search),
            );
        let mut group = SettingsGroup::new(super::remaining::look(cx))
            .title("Shortcuts")
            .description(
                "Click a shortcut to record new keys. Press Delete while recording to disable it.",
            )
            .action(actions)
            .child(minicode_ui::controls::table_head(
                [
                    ("Command", None),
                    ("Keybinding", Some(px(160.))),
                    ("When", Some(px(112.))),
                ],
                &look,
            ));
        if commands.is_empty() {
            group = group.empty("No matching bindings");
        }
        for command in commands {
            let field = self.recorder(command, cx);
            let recording = field.read(cx).is_recording();
            let taken = field.read(cx).taken().is_some();
            group = group.list_row(
                SettingsListRow::new()
                    .density(ListDensity::Table)
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(PX_12)
                            .text_color(look.text)
                            .child(command),
                    )
                    .child(
                        div()
                            .relative()
                            .w(px(160.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .when(recording && !taken, |editor| {
                                editor.child(
                                    div()
                                        .absolute()
                                        .right_full()
                                        .mr(px(12.))
                                        .whitespace_nowrap()
                                        .text_step(PX_10)
                                        .text_color(look.text_tertiary)
                                        .child(minicode_ui::shortcut_field::RECORDING_HINT),
                                )
                            })
                            .when(taken, |editor| {
                                let field = field.clone();
                                editor.child(
                                    div()
                                        .absolute()
                                        .right_full()
                                        .mr(px(8.))
                                        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                                            window.prevent_default()
                                        })
                                        .child(
                                            minicode_ui::Button::secondary(
                                                SharedString::from(format!("reassign-{command}")),
                                                minicode_ui::shortcut_field::REASSIGN,
                                            )
                                            .size(minicode_ui::ButtonSize::Compact)
                                            .on_click(
                                                move |_, _, cx| {
                                                    field.update(cx, |field, cx| field.reassign(cx))
                                                },
                                            ),
                                        ),
                                )
                            })
                            .child(div().w(px(112.)).min_w_0().child(field))
                            .when(
                                if command == QUICK_COMPOSER_COMMAND {
                                    !Local::load(&self.settings).quick_composer
                                        || quick_shortcut::stored_quick_shortcut(
                                            self.settings
                                                .borrow()
                                                .get(quick_shortcut::QUICK_COMPOSER_SHORTCUT_KEY),
                                        ) != quick_shortcut::QUICK_COMPOSER_DEFAULT_SHORTCUT
                                } else {
                                    modified.contains_key(command)
                                },
                                |row| {
                                    row.child(
                                        IconButton::new(
                                            SharedString::from(format!("reset-{command}")),
                                            HugeIcon::RotateCcw,
                                            px(14.),
                                            format!("Reset {command} shortcut"),
                                        )
                                        .size(minicode_ui::IconButtonSize::Small)
                                        .on_click(
                                            cx.listener(move |page, _, _, cx| {
                                                page.reset(command, cx)
                                            }),
                                        ),
                                    )
                                },
                            ),
                    )
                    .child(
                        div()
                            .w(px(112.))
                            .flex_none()
                            .font_family(minicode_ui::font::mono_family(cx))
                            .text_step(PX_11)
                            .text_color(look.text_faint)
                            .child(when(command)),
                    ),
            );
        }
        let modifier = session_click::Modifier::load(&self.settings.borrow());
        let new_tabs = session_click::new_tabs(&self.settings.borrow());
        let shows_new_tabs = session_click::NEW_TABS_LABEL
            .to_lowercase()
            .contains(&query);
        let shows_modifier = session_click::LABEL.to_lowercase().contains(&query)
            || session_click::REPLACE_LABEL.to_lowercase().contains(&query)
            || session_click::modifier_label(new_tabs)
                .to_lowercase()
                .contains(&query);
        let modifier_label = session_click::modifier_label(new_tabs);
        let page = cx.entity().downgrade();
        let new_tabs_toggle = minicode_ui::controls::Toggle::new(
            session_click::NEW_TABS_KEY,
            session_click::NEW_TABS_LABEL,
            new_tabs,
            minicode_ui::controls::ToggleLook::minicode(&look),
        )
        .on_change(super::with_switch_sound(move |on, _, cx| {
            let _ = page.update(cx, |page, cx| {
                page.error = page
                    .settings
                    .borrow_mut()
                    .set(session_click::NEW_TABS_KEY, if on { "1" } else { "0" })
                    .err()
                    .map(String::from);
                cx.notify();
            });
        }));
        let modifier_select = minicode_ui::controls::Select::new(
            "session-new-tab-modifier",
            modifier_label,
            vec![
                (session_click::Modifier::Option, "Option / Alt".into()),
                (session_click::Modifier::Command, "Command / Super".into()),
                (session_click::Modifier::Shift, "Shift".into()),
                (session_click::Modifier::Control, "Control".into()),
            ],
            modifier,
            minicode_ui::controls::SelectLook::minicode(&look),
        )
        .on_change(
            cx.listener(|page, modifier: &session_click::Modifier, _, cx| {
                page.error = page
                    .settings
                    .borrow_mut()
                    .set(session_click::KEY, modifier.value())
                    .err()
                    .map(String::from);
                cx.notify();
            }),
        );
        let click_group = SettingsGroup::new(super::remaining::look(cx))
            .title("Sessions")
            .when(shows_new_tabs, |group| {
                group.row(self.reveal.row(
                    session_click::NEW_TABS_KEY,
                    minicode_ui::controls::SettingsRow::new(session_click::NEW_TABS_LABEL),
                    new_tabs_toggle,
                    cx,
                ))
            })
            .when(shows_modifier, |group| {
                group.row(self.reveal.row(
                    session_click::KEY,
                    minicode_ui::controls::SettingsRow::new(modifier_label),
                    modifier_select,
                    cx,
                ))
            });
        div()
            .flex()
            .flex_col()
            .gap(super::remaining::look(cx).group_gap)
            .when(shows_new_tabs || shows_modifier, |page| {
                page.child(click_group)
            })
            .child(group)
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_color(look.failed).child(error)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn each_initially_visible_shortcut_recorder_accepts_keys_and_its_reset_restores_the_default(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::view::control_tests::click;
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            KeybindingsPage::new(runtime.shortcuts, runtime.store, cx)
        });
        cx.simulate_resize(gpui::size(px(960.), px(900.)));
        cx.simulate_a11y_activation();
        for &command in ACTIONS.iter().take(15) {
            let label = if command == QUICK_COMPOSER_COMMAND {
                "Change quick composer shortcut".to_owned()
            } else {
                format!("Change {command} shortcut")
            };
            let before = page.read_with(cx, |page, _| page.display(command));
            click(cx, &label);
            cx.simulate_keystrokes("cmd-alt-y");
            assert_ne!(
                page.read_with(cx, |page, _| page.display(command)),
                before,
                "{command} records a chord"
            );
            click(cx, &format!("Reset {command} shortcut"));
            assert_eq!(
                page.read_with(cx, |page, _| page.display(command)),
                before,
                "{command} resets its chord"
            );
        }
        click(cx, "Filter keybindings");
        cx.simulate_input("no matching keybindings");
        assert!(page.read_with(cx, |page, cx| {
            page.filter.read(cx).text().contains("no matching")
        }));
        assert!(cx.debug_bounds("App: New Session").is_none());
    }

    #[gpui::test]
    fn recorded_chords_are_saved_as_native_syntax_not_their_display_label(
        cx: &mut gpui::TestAppContext,
    ) {
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let (page, cx) =
            cx.add_window_view(|_, cx| KeybindingsPage::new(runtime.shortcuts, runtime.store, cx));
        page.update(cx, |page, cx| {
            page.filter
                .update(cx, |field, cx| field.set_text("Find Next", cx))
        });
        cx.run_until_parked();
        let recorder = cx
            .debug_bounds("Editor: Find Next")
            .expect("recorder")
            .center();
        cx.simulate_click(recorder, gpui::Modifiers::none());
        cx.simulate_keystrokes("cmd-alt-y");
        page.read_with(cx, |page, _| {
            let stored = page
                .shortcuts
                .chord("Editor: Find Next")
                .expect("saved chord");
            assert_eq!(
                gpui::Keystroke::parse(stored).ok(),
                gpui::Keystroke::parse("cmd-alt-y").ok()
            );
            assert!(page.error.is_none(), "{:?}", page.error);
        });
    }

    #[gpui::test]
    fn shortcut_aliases_are_searchable_and_delete_updates_the_focused_recorder(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::Focusable;
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let (page, cx) =
            cx.add_window_view(|_, cx| KeybindingsPage::new(runtime.shortcuts, runtime.store, cx));
        page.read_with(cx, |page, _| {
            if cfg!(target_os = "macos") {
                assert_eq!(page.display("App: New Session").as_deref(), Some("⌘N"));
                assert_eq!(
                    page.display("App: Quick Composer").as_deref(),
                    Some("⌘⇧Space")
                );
                assert_eq!(page.display("Editor: Find Next").as_deref(), Some("⌘G, F3"));
            }
        });
        page.update(cx, |page, cx| {
            page.filter.update(cx, |field, cx| field.set_text("F3", cx))
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Editor: Find Next").is_some());
        page.update(cx, |page, cx| {
            page.filter
                .update(cx, |field, cx| field.set_text("Find Next", cx))
        });
        cx.run_until_parked();
        let field = page.read_with(cx, |page, _| {
            page.fields
                .get("Editor: Find Next")
                .expect("recorder")
                .clone()
        });
        assert!(field.read_with(cx, |field, _| field.display_value().contains("F3")));
        let recorder = cx
            .debug_bounds("Editor: Find Next")
            .expect("recorder")
            .center();
        cx.simulate_click(recorder, gpui::Modifiers::none());
        cx.simulate_keystrokes("backspace");
        page.read_with(cx, |page, _| {
            assert!(page.shortcuts.chord("Editor: Find Next").is_none());
            assert_eq!(page.fields.get("Editor: Find Next"), Some(&field));
        });
        assert_eq!(
            field.read_with(cx, |field, _| field.display_value().to_string()),
            "Disabled"
        );
        assert!(cx.update(|window, cx| field.focus_handle(cx).is_focused(window)));
    }

    #[gpui::test]
    fn quick_composer_disable_and_reset_change_the_global_flag_without_an_in_app_binding(
        cx: &mut gpui::TestAppContext,
    ) {
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let store = runtime.store.clone();
        let page = cx.new(|cx| KeybindingsPage::new(runtime.shortcuts, runtime.store, cx));
        page.update(cx, |page, cx| page.rebind(QUICK_COMPOSER_COMMAND, None, cx));
        assert!(
            !super::super::remaining::local::Local::load(&store).quick_composer,
            "Disable must release the global shortcut, not only an in-app chord"
        );
        page.update(cx, |page, cx| {
            page.rebind(
                QUICK_COMPOSER_COMMAND,
                Some("cmd-shift-alt-space".into()),
                cx,
            )
        });
        assert!(
            !super::super::remaining::local::Local::load(&store).quick_composer,
            "recording while off must leave the feature off"
        );
        assert!(
            page.read_with(cx, |page, _| page
                .shortcuts
                .chord(QUICK_COMPOSER_COMMAND)
                .is_none()),
            "the OS shortcut must not also bind an in-app action"
        );
        page.update(cx, |page, cx| page.reset(QUICK_COMPOSER_COMMAND, cx));
        assert!(super::super::remaining::local::Local::load(&store).quick_composer);
        assert!(page.read_with(cx, |page, _| page.error.is_none()));
        page.update(cx, |page, cx| {
            page.rebind("App: Settings", Some("cmd-shift-space".into()), cx)
        });
        assert_eq!(
            page.read_with(cx, |page, _| page.error.clone()).as_deref(),
            Some("Shortcut belongs to App: Quick Composer")
        );
    }

    #[gpui::test]
    fn keybindings_filter_matches_context_and_rebinding_controls_stay_in_the_shortcut_column(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let (page, cx) =
            cx.add_window_view(|_, cx| KeybindingsPage::new(runtime.shortcuts, runtime.store, cx));
        page.update(cx, |page, cx| {
            page.filter
                .update(cx, |field, cx| field.set_text("sessionFocus", cx))
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("Session: Archive").is_some(),
            "filter must match the When column, not just command names"
        );
        assert!(cx.debug_bounds("App: Settings").is_none());
        page.update(cx, |page, cx| page.rebind("Session: Archive", None, cx));
        cx.run_until_parked();
        let reset = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("reset-Session: Archive".into()),
            None,
        )
        .expect("disabled binding can be reset")
        .bounds;
        let recorder = cx
            .debug_bounds("Session: Archive")
            .expect("binding recorder");
        assert!(
            reset.left() >= recorder.right(),
            "Reset stays beside the recorder"
        );
        page.update(cx, |page, cx| page.reset("Session: Archive", cx));
        cx.run_until_parked();
        assert!(
            minicode_launch::testing::locate(
                cx,
                &minicode_ui::locator::Find::Id("reset-Session: Archive".into()),
                None
            )
            .is_none(),
            "default bindings need no Reset button"
        );
        drop(fixture);
    }

    fn recording_page(
        cx: &mut gpui::TestAppContext,
    ) -> (
        crate::settings::flow_tests::Fixture,
        Entity<KeybindingsPage>,
        &mut gpui::VisualTestContext,
    ) {
        let fixture = crate::settings::flow_tests::Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let runtime = cx.read(|cx| {
            cx.global::<super::super::runtime::SettingsRuntime>()
                .clone()
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            KeybindingsPage::new(runtime.shortcuts, runtime.store, cx)
        });
        (fixture, page, cx)
    }

    fn record(
        page: &Entity<KeybindingsPage>,
        cx: &mut gpui::VisualTestContext,
        command: &'static str,
        keys: &'static str,
    ) -> Entity<ShortcutField> {
        page.update(cx, |page, cx| {
            page.filter
                .update(cx, |field, cx| field.set_text(command, cx))
        });
        cx.run_until_parked();
        let recorder = cx.debug_bounds(command).expect("recorder").center();
        cx.simulate_click(recorder, gpui::Modifiers::none());
        cx.simulate_keystrokes(keys);
        page.read_with(cx, |page, _| page.fields[command].clone())
    }

    fn reassign_button(cx: &mut gpui::VisualTestContext) -> Option<gpui::Bounds<gpui::Pixels>> {
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("reassign-Tab: Previous".into()),
            Some(minicode_ui::locator::Target::Press),
        )
        .map(|located| located.bounds)
    }

    fn shown(field: &Entity<ShortcutField>, cx: &mut gpui::VisualTestContext) -> String {
        field.read_with(cx, |field, _| field.display_value().to_string())
    }

    fn chord(
        page: &Entity<KeybindingsPage>,
        cx: &mut gpui::VisualTestContext,
        command: &str,
    ) -> Option<gpui::Keystroke> {
        page.read_with(cx, |page, _| {
            page.shortcuts
                .chord(command)
                .and_then(|chord| gpui::Keystroke::parse(chord).ok())
        })
    }

    #[gpui::test]
    fn a_refused_shortcut_names_every_action_holding_it_and_a_disabled_one_is_not_among_them(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fixture, page, cx) = recording_page(cx);
        let field = record(&page, cx, "Tab: Previous", "cmd-1");
        assert_eq!(
            shown(&field, cx),
            "Already used by Tab: Activate 1–8 and Search: All"
        );
        cx.simulate_keystrokes("escape");
        page.update(cx, |page, cx| page.rebind("Tab: Activate 1–8", None, cx));
        let field = record(&page, cx, "Tab: Previous", "cmd-1");
        assert_eq!(shown(&field, cx), "Already used by Search: All");
    }

    #[gpui::test]
    fn enter_reassigns_a_taken_shortcut_and_each_holder_keeps_one_of_its_other_chords(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fixture, page, cx) = recording_page(cx);
        let field = record(&page, cx, "Tab: Previous", "cmd-1");
        assert!(field.read_with(cx, |field, _| field.taken().is_some()));
        assert!(reassign_button(cx).is_some());
        cx.simulate_keystrokes("enter");
        assert_eq!(
            chord(&page, cx, "Tab: Previous"),
            gpui::Keystroke::parse("cmd-1").ok()
        );
        assert_eq!(
            chord(&page, cx, "Tab: Activate 1–8"),
            gpui::Keystroke::parse("ctrl-1").ok()
        );
        assert_eq!(
            chord(&page, cx, "Search: All"),
            gpui::Keystroke::parse("ctrl-1").ok()
        );
        let stored: BTreeMap<String, Option<String>> = page.read_with(cx, |page, _| {
            serde_json::from_str(
                page.settings
                    .borrow()
                    .get(crate::shortcuts::STORAGE_KEY)
                    .expect("saved overrides"),
            )
            .expect("overrides json")
        });
        assert_eq!(stored.len(), 3, "{stored:?}");
        assert!(page.read_with(cx, |page, _| page.error.is_none()));
        assert!(!field.read_with(cx, |field, _| field.is_recording()));
        assert!(reassign_button(cx).is_none());
    }

    #[gpui::test]
    fn escape_leaves_a_taken_shortcut_with_its_holder(cx: &mut gpui::TestAppContext) {
        let (_fixture, page, cx) = recording_page(cx);
        let before = chord(&page, cx, "Tab: Previous");
        let field = record(&page, cx, "Tab: Previous", "cmd-1");
        cx.simulate_keystrokes("escape");
        assert!(field.read_with(cx, |field, _| field.taken().is_none()));
        assert_eq!(chord(&page, cx, "Tab: Previous"), before);
        assert_eq!(
            chord(&page, cx, "Tab: Activate 1–8"),
            gpui::Keystroke::parse("cmd-1").ok()
        );
        assert!(page.read_with(cx, |page, _| {
            page.settings
                .borrow()
                .get(crate::shortcuts::STORAGE_KEY)
                .is_none()
        }));
    }

    #[gpui::test]
    fn reassigning_an_actions_only_chord_leaves_that_action_disabled(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_fixture, page, cx) = recording_page(cx);
        page.update(cx, |page, cx| {
            page.rebind("Session: Archive", Some("cmd-alt-y".into()), cx)
        });
        record(&page, cx, "Tab: Previous", "cmd-alt-y");
        let button = reassign_button(cx)
            .expect("Reassign beside the refusal")
            .center();
        cx.simulate_click(button, gpui::Modifiers::none());
        assert_eq!(
            chord(&page, cx, "Tab: Previous"),
            gpui::Keystroke::parse("cmd-alt-y").ok()
        );
        assert_eq!(chord(&page, cx, "Session: Archive"), None);
        let archive = page.read_with(cx, |page, _| page.fields.get("Session: Archive").cloned());
        if let Some(archive) = archive {
            assert_eq!(shown(&archive, cx), "Disabled");
        }
    }
}
