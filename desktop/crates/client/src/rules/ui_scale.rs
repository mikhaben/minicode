use super::appearance_prefs::js_string_number;

pub const UI_SCALE_DEFAULT: f64 = 1.0;
pub const UI_SCALE_MIN: f64 = 0.5;
pub const UI_SCALE_MAX: f64 = 2.0;
pub const UI_SCALE_STEP: f64 = 0.1;

pub fn ui_scale_percents() -> Vec<u32> {
    let steps = ((UI_SCALE_MAX - UI_SCALE_MIN) / UI_SCALE_STEP).round() as u32;
    (0..=steps)
        .map(|index| ((UI_SCALE_MIN + f64::from(index) * UI_SCALE_STEP) * 100.0).round() as u32)
        .collect()
}

pub fn normalize_ui_scale(value: f64) -> f64 {
    if !value.is_finite() {
        return UI_SCALE_DEFAULT;
    }
    (value.clamp(UI_SCALE_MIN, UI_SCALE_MAX) * 10.0).round() / 10.0
}

pub fn stored_ui_scale(raw: Option<&str>) -> f64 {
    raw.map_or(UI_SCALE_DEFAULT, |raw| {
        normalize_ui_scale(js_string_number(raw))
    })
}

pub fn zoom_in_ui_scale(current: f64) -> f64 {
    normalize_ui_scale(current + UI_SCALE_STEP)
}

pub fn zoom_out_ui_scale(current: f64) -> f64 {
    normalize_ui_scale(current - UI_SCALE_STEP)
}
