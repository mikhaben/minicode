#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod date;
pub mod default_browser;
pub mod external_editor;
pub mod glass;
pub mod hotkey;
pub mod http;
#[cfg(target_os = "linux")]
mod linux_sound;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_clipboard;
#[cfg(target_os = "macos")]
mod macos_dock;
#[cfg(target_os = "macos")]
mod macos_hotkey;
#[cfg(target_os = "macos")]
mod macos_panel;
#[cfg(target_os = "macos")]
mod macos_sound;
pub mod reduce_motion;
pub mod screenshot;

use gpui::Window;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrafficLights {
    Pinned { strip_height: f32 },
    Inset { x: f32, y: f32 },
}

impl TrafficLights {
    pub const MINICODE: TrafficLights = TrafficLights::Pinned { strip_height: 40. };
    pub const MINIBOT: TrafficLights = TrafficLights::Inset { x: 20., y: 46. };
}

pub fn fit_keeping_top(window: &mut Window, size: gpui::Size<gpui::Pixels>) {
    #[cfg(target_os = "macos")]
    macos_panel::fit_keeping_top(window, size);
    #[cfg(not(target_os = "macos"))]
    window.resize(size);
}

pub fn round_backdrop(window: &Window, radius: gpui::Pixels) {
    #[cfg(target_os = "macos")]
    macos_panel::round_backdrop(window, radius);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, radius);
}

pub fn show_about_panel() {
    #[cfg(target_os = "macos")]
    macos::show_about_panel();
}

pub fn pointer_display() -> Option<u32> {
    #[cfg(target_os = "macos")]
    return macos_panel::pointer_display();
    #[cfg(not(target_os = "macos"))]
    None
}

pub fn copy_file_to_pasteboard(path: &std::path::Path) -> Result<(), String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    #[cfg(target_os = "macos")]
    return macos::copy_file_to_pasteboard(path);
    #[cfg(not(target_os = "macos"))]
    Err("Copying files to the clipboard is only supported on macOS".into())
}

#[derive(Clone, Debug, PartialEq)]
pub enum SeparateItem {
    File(std::path::PathBuf),
    Text(String),
    EncodedImage(gpui::ImageFormat, Vec<u8>),
}

pub fn separate_clipboard_items() -> Vec<SeparateItem> {
    #[cfg(target_os = "macos")]
    return macos_clipboard::general_separate_items();
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

pub fn play_wav(bytes: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return macos_sound::play_wav(bytes);
    #[cfg(target_os = "linux")]
    return linux_sound::play_wav(bytes);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = bytes;
        Err("Sound cues are only supported on macOS and Linux".into())
    }
}

pub const DOCK_BADGE_MAX: u32 = 99;

pub fn dock_badge_label(count: u32) -> Option<String> {
    match count {
        0 => None,
        count if count > DOCK_BADGE_MAX => Some(format!("{DOCK_BADGE_MAX}+")),
        count => Some(count.to_string()),
    }
}

pub fn set_dock_badge(count: u32) {
    #[cfg(target_os = "macos")]
    macos_dock::set_dock_badge(count);
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

pub fn place_traffic_lights(window: &Window, lights: TrafficLights) {
    #[cfg(target_os = "macos")]
    macos::place_traffic_lights(window, lights);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, lights);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonFrame {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

pub fn traffic_light_frames(window: &Window) -> Vec<ButtonFrame> {
    #[cfg(target_os = "macos")]
    return macos::traffic_light_frames(window);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::dock_badge_label;

    #[test]
    fn the_dock_badge_hides_at_zero_and_caps_at_ninety_nine_plus() {
        assert_eq!(dock_badge_label(0), None);
        assert_eq!(dock_badge_label(7).as_deref(), Some("7"));
        assert_eq!(dock_badge_label(99).as_deref(), Some("99"));
        assert_eq!(dock_badge_label(100).as_deref(), Some("99+"));
    }
}
