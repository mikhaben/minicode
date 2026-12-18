use gpui::{App, Modifiers};

use crate::device::DeviceSettings;

pub const KEY: &str = "session-new-tab-modifier";
pub const LABEL: &str = "Open session in new tab";
pub const REPLACE_LABEL: &str = "Replace current tab with";
pub const NEW_TABS_KEY: &str = "session-click-new-tabs";
pub const NEW_TABS_LABEL: &str = "Open sessions in new tabs";

pub fn new_tabs(settings: &DeviceSettings) -> bool {
    settings.get(NEW_TABS_KEY) == Some("1")
}

pub fn modifier_label(new_tabs: bool) -> &'static str {
    if new_tabs {
        REPLACE_LABEL
    } else {
        "Open in new tab with"
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Modifier {
    #[default]
    Option,
    Command,
    Shift,
    Control,
}

impl Modifier {
    pub fn load(settings: &DeviceSettings) -> Self {
        match settings.get(KEY) {
            Some("command") => Self::Command,
            Some("shift") => Self::Shift,
            Some("control") => Self::Control,
            _ => Self::Option,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::Option => "option",
            Self::Command => "command",
            Self::Shift => "shift",
            Self::Control => "control",
        }
    }

    pub fn matches(self, modifiers: Modifiers) -> bool {
        match self {
            Self::Option => modifiers.alt,
            Self::Command => modifiers.platform,
            Self::Shift => modifiers.shift,
            Self::Control => modifiers.control,
        }
    }
}

pub fn modifier_held(modifiers: Modifiers, cx: &App) -> bool {
    cx.try_global::<super::super::runtime::SettingsRuntime>()
        .map(|runtime| Modifier::load(&runtime.store.borrow()))
        .unwrap_or_default()
        .matches(modifiers)
}

pub fn opens_new_tab(modifiers: Modifiers, cx: &App) -> bool {
    let new_tabs = cx
        .try_global::<super::super::runtime::SettingsRuntime>()
        .is_some_and(|runtime| new_tabs(&runtime.store.borrow()));
    modifier_held(modifiers, cx) != new_tabs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_keybindings_choice_is_saved_and_reloaded(cx: &mut gpui::TestAppContext) {
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let root = tempfile::tempdir().expect("isolated preferences");
        let store = std::rc::Rc::new(std::cell::RefCell::new(DeviceSettings::load(root.path())));
        let shortcuts = cx.read(|cx| {
            cx.global::<crate::settings::runtime::SettingsRuntime>()
                .shortcuts
                .clone()
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            super::super::KeybindingsPage::new(shortcuts, store.clone(), cx)
        });
        page.update(cx, |page, cx| {
            page.filter
                .update(cx, |field, cx| field.set_text(LABEL, cx))
        });
        cx.simulate_a11y_activation();
        crate::settings::view::control_tests::click(cx, "Open in new tab with: Option / Alt");
        crate::settings::view::control_tests::click(cx, "Control");
        assert_eq!(
            Modifier::load(&DeviceSettings::load(root.path())),
            Modifier::Control
        );
        assert!(page.read_with(cx, |page, _| page.error.is_none()));
    }

    #[gpui::test]
    fn the_new_tabs_switch_is_off_by_default_and_saved_and_reloaded(cx: &mut gpui::TestAppContext) {
        let _fixture = crate::settings::flow_tests::Fixture::new(cx);
        let root = tempfile::tempdir().expect("isolated preferences");
        let store = std::rc::Rc::new(std::cell::RefCell::new(DeviceSettings::load(root.path())));
        assert!(!new_tabs(&store.borrow()));
        let shortcuts = cx.read(|cx| {
            cx.global::<crate::settings::runtime::SettingsRuntime>()
                .shortcuts
                .clone()
        });
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            super::super::KeybindingsPage::new(shortcuts, store.clone(), cx)
        });
        page.update(cx, |page, cx| {
            page.filter.update(cx, |field, cx| field.set_text("", cx))
        });
        cx.simulate_a11y_activation();
        crate::settings::view::control_tests::click(cx, NEW_TABS_LABEL);
        assert!(new_tabs(&DeviceSettings::load(root.path())));
        assert!(
            minicode_launch::testing::locate(
                cx,
                &minicode_ui::locator::Find::Label("Replace current tab with: Option / Alt".into()),
                Some(minicode_ui::locator::Target::Press),
            )
            .is_some()
        );
        crate::settings::view::control_tests::click(cx, NEW_TABS_LABEL);
        assert!(!new_tabs(&DeviceSettings::load(root.path())));
        assert!(
            minicode_launch::testing::locate(
                cx,
                &minicode_ui::locator::Find::Label("Open in new tab with: Option / Alt".into()),
                Some(minicode_ui::locator::Target::Press),
            )
            .is_some()
        );
        assert!(page.read_with(cx, |page, _| page.error.is_none()));
    }
}
