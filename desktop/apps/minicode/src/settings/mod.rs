pub mod accounts;
pub mod app_identity;
pub mod appearance;
pub mod background;
pub mod background_pixels;
pub mod color_picker;
pub mod keybindings;
pub mod machines;
pub mod pair_device;
pub mod providers;
pub mod remaining;
pub mod runtime;
mod search;
mod sections;
pub mod ssh_prompts;
pub mod view;

#[cfg(test)]
pub(crate) mod flow_tests;

pub type PreferencesStore = std::rc::Rc<std::cell::RefCell<crate::device::DeviceSettings>>;

pub(crate) fn with_switch_sound(
    change: impl Fn(bool, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl Fn(bool, &mut gpui::Window, &mut gpui::App) {
    move |on, window, cx| {
        change(on, window, cx);
        crate::notifications::host::play_ui_sound(
            minicode_notifications::sounds::Sound::Toggle,
            cx,
        );
    }
}
