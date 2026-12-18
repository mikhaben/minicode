use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::machine_status::ConnectionState;
use minicode_connection::machines::MachineId;
use minicode_theme::Theme;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::Align;
use minicode_ui::status_dot::status_dot;
use minicode_ui::tooltip::tooltip;
use minicode_ui::{ActionMenu, Anchor, AnchorSlot, MenuEntry, MenuItem};

use super::{Composer, ComposerEvent};
use crate::notice::THIS_COMPUTER;
use crate::project_picker::{SEGMENT_MARK, segment_style};
use crate::workspace::machine_states::{
    MachineChoice, MachineStatusLine, dot_ink, dot_tone, note_dot, pickable, pulses, status_item,
};
use minicode_app_client::rules::machine_states::trouble_note;
use minicode_ui::a11y::Named;
use minicode_ui::theme;

pub const MACHINE_CHIP: &str = "composer-machine";
pub const FRESH_HEADING: &str = "Run on";
const MENU_WIDTH: f32 = 320.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceMachine {
    pub environment_id: String,
    pub name: String,
    pub local: bool,
    pub icon: Option<String>,
    pub state: ConnectionState,
    pub line: Option<MachineStatusLine>,
    pub trouble: bool,
}

impl ChoiceMachine {
    pub fn pickable(&self) -> bool {
        pickable(&self.state)
    }

    fn word(&self) -> Option<&'static str> {
        self.line.as_ref().map(|line| line.word)
    }
}

pub fn machine_chip_name(machine: &ChoiceMachine, note: Option<&str>) -> String {
    let word = machine
        .word()
        .map(|word| format!(", {word}"))
        .unwrap_or_default();
    let note = note.map(|note| format!(". {note}")).unwrap_or_default();
    format!("Run on {}{word}{note}", machine.name)
}

#[derive(Default)]
pub(super) struct MachineChip {
    machines: Vec<ChoiceMachine>,
    open: bool,
    anchor: AnchorSlot,
}

impl Composer {
    pub fn set_machines(&mut self, machines: Vec<ChoiceMachine>, cx: &mut Context<Self>) {
        let chip = &mut self.machine_chip;
        if chip.machines != machines {
            chip.open &= minicode_app_client::rules::machines::has_machine_choice(&machines);
            chip.machines = machines;
            cx.notify();
        }
    }

    fn current_machine(&self) -> Option<&ChoiceMachine> {
        let machines = &self.machine_chip.machines;
        if !minicode_app_client::rules::machines::has_machine_choice(machines) {
            return None;
        }
        let local = self.machine.id == MachineId::local();
        machines.iter().find(|machine| {
            if local {
                machine.local
            } else {
                !machine.local && machine.environment_id == self.machine.id.0
            }
        })
    }

    fn trouble_elsewhere(&self, current: &ChoiceMachine) -> Option<String> {
        let names = self
            .machine_chip
            .machines
            .iter()
            .filter(|machine| machine.trouble && machine.environment_id != current.environment_id)
            .map(|machine| machine.name.as_str())
            .collect::<Vec<_>>();
        trouble_note(&names)
    }

    fn fresh(&self) -> bool {
        self.send_state_session().is_none()
    }

    fn toggle_machines(&mut self, cx: &mut Context<Self>) {
        self.machine_chip.open = !self.machine_chip.open;
        cx.notify();
    }

    fn pick_machine(&mut self, environment_id: String, cx: &mut Context<Self>) {
        self.machine_chip.open = false;
        let current = self
            .current_machine()
            .map(|machine| machine.environment_id.clone());
        if current.as_deref() != Some(environment_id.as_str()) {
            cx.emit(ComposerEvent::PickMachine { environment_id });
        }
        cx.notify();
    }

    pub(super) fn render_machine_chip(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.fresh() {
            return None;
        }
        let current = self.current_machine()?;
        let note = self.trouble_elsewhere(current);
        let name = machine_chip_name(current, note.as_deref());
        let open = self.machine_chip.open;
        let ink = if open {
            theme.text
        } else {
            theme.text_tertiary
        };
        let tone = dot_tone(&current.state);
        Some(
            div()
                .id(MACHINE_CHIP)
                .debug_selector(|| MACHINE_CHIP.to_owned())
                .relative()
                .map(|chip| segment_style(chip, open, theme))
                .named(Role::Button, SharedString::from(name.clone()))
                .children(minicode_ui::locator::locator(
                    cx,
                    minicode_ui::locator::Target::Press,
                    Some(MACHINE_CHIP.into()),
                    name.into(),
                ))
                .tooltip(tooltip(
                    note.clone().unwrap_or_else(|| current.name.clone()),
                ))
                .aria_expanded(open)
                .cursor_pointer()
                .on_click(cx.listener(|composer, _, _, cx| composer.toggle_machines(cx)))
                .child(self.machine_chip.anchor.probe())
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .child(Icon::new(machine_glyph(current), px(SEGMENT_MARK), ink))
                        .child(status_dot(
                            format!("{MACHINE_CHIP}-dot"),
                            dot_ink(tone, theme),
                            theme.bg,
                            pulses(tone),
                        )),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(ink)
                        .child(current.name.clone()),
                )
                .children(note.map(|_| note_dot(format!("{MACHINE_CHIP}-note").into(), theme)))
                .into_any_element(),
        )
    }

    pub(super) fn render_machine_menu(
        &self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ActionMenu> {
        if !self.machine_chip.open || !self.fresh() {
            return None;
        }
        let current = self.current_machine()?.environment_id.clone();
        let heading = FRESH_HEADING;
        let composer = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = composer.update(cx, |composer, cx| {
                composer.machine_chip.open = false;
                cx.notify();
            });
        };
        let mut entries = vec![MenuEntry::Heading(heading.into())];
        for machine in &self.machine_chip.machines {
            let composer = cx.entity().downgrade();
            let picked = machine.environment_id.clone();
            let item = MenuItem::new(machine.name.clone(), move |_, cx| {
                let picked = picked.clone();
                let _ = composer.update(cx, |composer, cx| composer.pick_machine(picked, cx));
            })
            .icon(machine_glyph(machine))
            .selected(machine.environment_id == current)
            .disabled(!machine.pickable());
            let item = if machine.local {
                item.badge(THIS_COMPUTER)
            } else {
                item
            };
            let choice = MachineChoice {
                env: (!machine.local).then(|| machine.environment_id.clone()),
                name: machine.name.clone(),
                state: machine.state.clone(),
                trouble: machine.trouble,
            };
            let composer = cx.entity().downgrade();
            entries.push(
                status_item(
                    item,
                    &choice,
                    machine.line.clone(),
                    theme(cx),
                    move |env, action, _, cx| {
                        let env = env.map(str::to_owned);
                        let _ = composer.update(cx, |composer, cx| {
                            composer.machine_chip.open = false;
                            cx.emit(ComposerEvent::MachineAction { env, action });
                            cx.notify();
                        });
                    },
                )
                .into(),
            );
        }
        Some(
            ActionMenu::new(
                "composer-machine-menu",
                Anchor::Slot(self.machine_chip.anchor.clone()),
                heading,
                close,
            )
            .width(px(MENU_WIDTH))
            .align(Align::Start)
            .entries(entries),
        )
    }
}

fn machine_glyph(machine: &ChoiceMachine) -> HugeIcon {
    if let Some(icon) = machine.icon.as_deref() {
        return crate::settings::machines::icons::glyph(icon);
    }
    if machine.local {
        HugeIcon::Laptop
    } else {
        HugeIcon::Server
    }
}
