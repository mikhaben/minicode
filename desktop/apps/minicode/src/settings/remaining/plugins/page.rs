use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use minicode_app_client::rules::plugins::what_it_can_do;
use minicode_connection::minicode_protocol::plugins::{
    PluginInfo, PluginSetting, PluginSettingControl, PluginSettingValue, PluginsSettingsSetParams,
};
use minicode_ui::controls::{
    Select, SelectLook, SettingsGroup, SettingsLook, SettingsRow, Toggle, ToggleLook,
};
use minicode_ui::type_scale::{LEADING_RELAXED, PX_12, TypeScaled};
use minicode_ui::{Button, HugeIcon, InputLook, TextInput};

use super::{Plugins, name, page_states, state_lines};

pub const BACK: &str = "plugin-back";
pub const SETTINGS_ERROR: &str = "plugin-settings-error";
const TEXT_WIDTH: f32 = 208.;

impl Plugins {
    pub(super) fn render_plugin(
        &self,
        plugin: &PluginInfo,
        writable: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let look = super::super::look(cx);
        let theme = minicode_ui::theme(cx);
        let switch = SettingsRow::new("Enabled").control(self.switch(plugin, writable, cx));
        let states = page_states(plugin);
        let switch = if states.is_empty() {
            switch
        } else {
            switch.below(state_lines(&states, theme))
        };
        let mut about = SettingsGroup::new(look).title(name(plugin)).row(switch);
        if let Some(description) = &plugin.description {
            about = about.description(description.clone());
        }
        let about = about.rows(self.fact_rows(plugin, cx));
        let back = Button::ghost(BACK, "All plugins")
            .icon(HugeIcon::ArrowLeft)
            .on_click(cx.listener(|page, _, _, cx| page.close_plugin(cx)));
        let settings: Vec<_> = plugin
            .settings
            .iter()
            .filter_map(|setting| self.setting_row(plugin, setting, writable, cx))
            .collect();
        let settings = (!settings.is_empty()).then(|| {
            SettingsGroup::new(SettingsLook {
                row_centered: true,
                ..look
            })
            .title("Settings")
            .rows(settings)
        });
        let mut errors = self.values.errors(&plugin.id, cx).peekable();
        let errors = errors.peek().is_some().then(|| {
            div()
                .debug_selector(|| SETTINGS_ERROR.into())
                .children(errors.map(|error| super::super::error(error.to_owned(), cx)))
                .into_any_element()
        });
        [
            Some(div().flex().child(back).into_any_element()),
            Some(about.into_any_element()),
            self.abilities(plugin, "plugin", cx),
            errors,
            settings.map(IntoElement::into_any_element),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub(super) fn facts(&self, plugin: &PluginInfo, cx: &Context<Self>) -> SettingsGroup {
        SettingsGroup::new(super::super::look(cx)).rows(self.fact_rows(plugin, cx))
    }

    fn fact_rows(&self, plugin: &PluginInfo, cx: &Context<Self>) -> Vec<SettingsRow> {
        let ink = minicode_ui::theme(cx).text_secondary;
        let folder = self
            .list
            .as_ref()
            .map(|list| format!("{}/{}", list.folder.trim_end_matches('/'), plugin.id));
        [
            ("Version", plugin.version.clone()),
            ("Folder", folder),
            ("Machine", Some(self.machine_name.clone())),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            let value = value?;
            Some(
                SettingsRow::new(label).control(
                    div()
                        .min_w_0()
                        .text_right()
                        .text_step(PX_12)
                        .text_color(ink)
                        .child(value),
                ),
            )
        })
        .collect()
    }

    pub(super) fn abilities(
        &self,
        plugin: &PluginInfo,
        prefix: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let remote_machine = self
            .local_plugins
            .is_none()
            .then_some(self.machine_name.as_str());
        let lines = what_it_can_do(plugin, remote_machine);
        if lines.is_empty() {
            return None;
        }
        let look = super::super::look(cx);
        let lines = lines.into_iter().enumerate().map(|(index, line)| {
            let id = format!("{prefix}-ability-{index}");
            div()
                .relative()
                .debug_selector({
                    let id = id.clone();
                    move || id
                })
                .children(minicode_ui::locator::surface(cx, id, line.clone()))
                .child(line)
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .px(look.row_padding_x)
            .py(look.row_padding_y)
            .text_step(PX_12.with_leading(LEADING_RELAXED))
            .text_color(minicode_ui::theme(cx).text_secondary)
            .children(lines);
        Some(
            SettingsGroup::new(look)
                .title("What it can do")
                .child(body)
                .into_any_element(),
        )
    }

    fn setting_row(
        &self,
        plugin: &PluginInfo,
        setting: &PluginSetting,
        writable: bool,
        cx: &Context<Self>,
    ) -> Option<SettingsRow> {
        let theme = minicode_ui::theme(cx);
        let id = SharedString::from(format!("plugin-setting-{}", setting.id));
        let label = setting.label.clone();
        let edit = {
            let (page, plugin, setting) = (cx.weak_entity(), plugin.id.clone(), setting.id.clone());
            move |value: PluginSettingValue, cx: &mut gpui::App| {
                let edit = PluginsSettingsSetParams {
                    plugin_id: plugin.clone(),
                    setting_id: setting.clone(),
                    value: Some(value),
                };
                let _ = page.update(cx, |page, cx| page.edit(edit, cx));
            }
        };
        let row = SettingsRow::new(label.clone());
        Some(match &setting.control {
            PluginSettingControl::Toggle { value, .. } => row.control(
                Toggle::new(
                    id,
                    label,
                    self.values.toggle(&plugin.id, &setting.id, *value, cx),
                    ToggleLook::minicode(theme),
                )
                .disabled(!writable)
                .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
                    edit(PluginSettingValue::Toggle(on), cx)
                })),
            ),
            PluginSettingControl::Select { options, value, .. } => row.control(
                Select::new(
                    id,
                    label,
                    options
                        .iter()
                        .map(|option| (option.value.clone(), option.label.clone().into()))
                        .collect(),
                    self.values.text(&plugin.id, &setting.id, value, cx),
                    SelectLook::minicode(theme),
                )
                .disabled(!writable)
                .on_change(move |value: &String, _, cx| {
                    edit(PluginSettingValue::Text(value.clone()), cx)
                }),
            ),
            PluginSettingControl::Text { .. } => row.control(
                TextInput::new(
                    id,
                    self.values.field(&setting.id)?.clone(),
                    InputLook::minicode(theme),
                )
                .width(px(TEXT_WIDTH))
                .disabled(!writable),
            ),
            PluginSettingControl::Unknown => return None,
        })
    }
}
