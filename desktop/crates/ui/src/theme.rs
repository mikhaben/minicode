use gpui::App;
use minicode_theme::{MiniTokens, Theme};

pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

pub fn minibot_tokens(cx: &App) -> &MiniTokens {
    cx.global::<MiniTokens>()
}
