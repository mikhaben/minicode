use gpui::{Div, Stateful};
use minicode_theme::MiniTokens;
use minicode_ui::focus::{Reachable, minibot_outline};

pub trait Pressable {
    fn pressable(self, t: &MiniTokens) -> Self;
}

impl Pressable for Stateful<Div> {
    fn pressable(self, t: &MiniTokens) -> Self {
        self.reachable(minibot_outline(t))
    }
}
