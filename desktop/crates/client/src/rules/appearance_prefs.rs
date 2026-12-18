use serde::{Deserialize, Serialize};
use serde_json::Value;

use minicode_kernel::js_trim;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptLayout {
    Full,
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatBackgroundScope {
    Empty,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NewThreadBackgroundEffect {
    None,
    Dither,
    Ascii,
    Halftone,
    Scanlines,
    GradientBlur,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangesView {
    List,
    Tree,
}

pub const NEW_THREAD_BACKGROUND_EFFECTS: [NewThreadBackgroundEffect; 6] = [
    NewThreadBackgroundEffect::None,
    NewThreadBackgroundEffect::Dither,
    NewThreadBackgroundEffect::Ascii,
    NewThreadBackgroundEffect::Halftone,
    NewThreadBackgroundEffect::Scanlines,
    NewThreadBackgroundEffect::GradientBlur,
];
pub const NEW_THREAD_BACKGROUND_EFFECT_DEFAULT: NewThreadBackgroundEffect =
    NewThreadBackgroundEffect::None;

pub const TRANSCRIPT_LAYOUT_DEFAULT: TranscriptLayout = TranscriptLayout::Chat;
pub const CHANGES_VIEW_DEFAULT: ChangesView = ChangesView::List;
pub const TRANSCRIPT_ANCHOR_DEFAULT: bool = true;
pub const SHOW_EXCLUDED_FILES_DEFAULT: bool = false;

pub const SIDEBAR_OPACITY_MIN: f64 = 0.15;
pub const SIDEBAR_OPACITY_MAX: f64 = 1.0;
pub const SIDEBAR_OPACITY_DEFAULT: f64 = 0.85;

pub const SIDEBAR_BLUR_MIN: f64 = 1.0;
pub const SIDEBAR_BLUR_MAX: f64 = 64.0;
pub const SIDEBAR_BLUR_DEFAULT: f64 = 24.0;

pub const PROJECT_RAIL_WIDTH_MIN: f64 = 180.0;
pub const PROJECT_RAIL_WIDTH_MAX: f64 = 360.0;
pub const PROJECT_RAIL_WIDTH_DEFAULT: f64 = 200.0;

pub const CHAT_BACKGROUND_OPACITY_MIN: f64 = 0.05;
pub const CHAT_BACKGROUND_OPACITY_MAX: f64 = 0.65;
pub const CHAT_BACKGROUND_OPACITY_DEFAULT: f64 = 0.24;
pub const CHAT_BACKGROUND_EMPTY_OPACITY_DEFAULT: f64 = CHAT_BACKGROUND_OPACITY_DEFAULT;
pub const CHAT_BACKGROUND_SESSION_OPACITY_DEFAULT: f64 = CHAT_BACKGROUND_OPACITY_DEFAULT;
pub const CHAT_BACKGROUND_SCOPE_DEFAULT: ChatBackgroundScope = ChatBackgroundScope::All;

pub fn js_string_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        0.0
    } else {
        text.parse().unwrap_or(f64::NAN)
    }
}

pub fn js_value_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => js_string_number(text),
        Some(_) => f64::NAN,
    }
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.clamp(min, max)
}

pub fn stored_number(raw: Option<&str>) -> Option<f64> {
    raw.map(js_string_number).filter(|value| value.is_finite())
}

pub fn stored_flag(raw: Option<&str>) -> Option<bool> {
    raw.map(|raw| raw == "1" || raw == "true")
}

pub fn parse_flag(raw: Option<&str>, fallback: bool) -> bool {
    stored_flag(raw).unwrap_or(fallback)
}

pub fn normalize_sidebar_opacity(value: Option<f64>) -> f64 {
    clamp(
        value.unwrap_or(SIDEBAR_OPACITY_DEFAULT),
        SIDEBAR_OPACITY_MIN,
        SIDEBAR_OPACITY_MAX,
    )
}

pub fn normalize_sidebar_blur(value: Option<f64>) -> f64 {
    clamp(
        value.unwrap_or(SIDEBAR_BLUR_DEFAULT),
        SIDEBAR_BLUR_MIN,
        SIDEBAR_BLUR_MAX,
    )
    .round()
}

pub fn normalize_project_rail_width(value: Option<f64>) -> f64 {
    clamp(
        value.unwrap_or(PROJECT_RAIL_WIDTH_DEFAULT),
        PROJECT_RAIL_WIDTH_MIN,
        PROJECT_RAIL_WIDTH_MAX,
    )
    .round()
}

pub fn normalize_chat_background_opacity(value: Option<f64>) -> f64 {
    clamp(
        value.unwrap_or(CHAT_BACKGROUND_OPACITY_DEFAULT),
        CHAT_BACKGROUND_OPACITY_MIN,
        CHAT_BACKGROUND_OPACITY_MAX,
    )
}

pub fn parse_transcript_layout(raw: Option<&str>) -> TranscriptLayout {
    match raw {
        Some("full") => TranscriptLayout::Full,
        Some("chat") => TranscriptLayout::Chat,
        _ => TRANSCRIPT_LAYOUT_DEFAULT,
    }
}

pub fn parse_changes_view(raw: Option<&str>) -> ChangesView {
    match raw {
        Some("list") => ChangesView::List,
        Some("tree") => ChangesView::Tree,
        _ => CHANGES_VIEW_DEFAULT,
    }
}

pub fn parse_chat_background_scope(raw: Option<&str>) -> ChatBackgroundScope {
    match raw {
        Some("empty") => ChatBackgroundScope::Empty,
        Some("all") => ChatBackgroundScope::All,
        _ => CHAT_BACKGROUND_SCOPE_DEFAULT,
    }
}

pub fn parse_new_thread_background_effect(raw: Option<&str>) -> NewThreadBackgroundEffect {
    match raw {
        Some("none") => NewThreadBackgroundEffect::None,
        Some("dither") => NewThreadBackgroundEffect::Dither,
        Some("ascii") => NewThreadBackgroundEffect::Ascii,
        Some("halftone") => NewThreadBackgroundEffect::Halftone,
        Some("scanlines") => NewThreadBackgroundEffect::Scanlines,
        Some("gradient-blur") => NewThreadBackgroundEffect::GradientBlur,
        _ => NEW_THREAD_BACKGROUND_EFFECT_DEFAULT,
    }
}

pub fn parse_chat_background_path(raw: Option<&str>) -> Option<String> {
    raw.map(js_trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}
