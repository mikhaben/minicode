pub mod archives;
pub mod chat;
pub mod context;
pub mod data;
pub mod general;
pub mod inbox;
#[cfg(all(test, target_os = "macos"))]
pub(in crate::settings) mod kit_captures;
pub mod local;
pub mod new_chats;
pub mod permissions;
#[cfg(test)]
mod plugin_page_tests;
pub mod plugins;
#[cfg(test)]
mod plugins_tests;
pub mod skills_changes;
#[cfg(test)]
mod tests;
pub mod tools;
pub mod worktree_policy;
pub mod worktree_settings;

use crate::machine::Machine;
use gpui::{App, Context, ParentElement, Styled, div};
use minicode_ui::controls::{SettingsLook, SettingsRow, Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub fn online(machine: &Machine, cx: &App) -> bool {
    matches!(
        machine.status(cx),
        Some(minicode_connection::link::MachineStatus::Open { .. })
    )
}

pub fn state_text(machine: &Machine, held: bool, cx: &App) -> Option<String> {
    (!online(machine, cx)).then(|| {
        if held {
            "This machine is offline. These are its last settings; reconnect to make changes."
                .into()
        } else {
            "This machine is offline. Connect it to read its settings.".into()
        }
    })
}

pub fn error(message: impl Into<gpui::SharedString>, cx: &App) -> gpui::Div {
    div()
        .text_step(PX_12)
        .text_color(minicode_ui::theme(cx).failed)
        .child(message.into())
}

pub(crate) fn toggle<T: 'static>(
    reveal: &crate::settings::search::Reveal,
    id: &'static str,
    label: &'static str,
    value: bool,
    disabled: bool,
    cx: &Context<T>,
    set: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
) -> SettingsRow {
    reveal.row(
        id,
        SettingsRow::new(label),
        switch(id, label, value, disabled, cx, set),
        cx,
    )
}

pub(crate) fn switch<T: 'static>(
    id: &'static str,
    label: &'static str,
    value: bool,
    disabled: bool,
    cx: &Context<T>,
    set: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
) -> Toggle {
    let weak = cx.weak_entity();
    Toggle::new(
        id,
        label,
        value,
        ToggleLook::minicode(minicode_ui::theme(cx)),
    )
    .disabled(disabled)
    .on_change(crate::settings::with_switch_sound(move |value, _, cx| {
        let _ = weak.update(cx, |page, cx| set(page, value, cx));
    }))
}

pub fn look(cx: &App) -> SettingsLook {
    SettingsLook::minicode(minicode_ui::theme(cx))
}
