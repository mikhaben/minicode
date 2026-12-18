use gpui::{AnyView, Context, IntoElement, Render, Window, div, prelude::*};

#[derive(Default)]
pub struct Overlays {
    layers: Vec<AnyView>,
}

impl Overlays {
    pub fn push(&mut self, layer: AnyView, cx: &mut Context<Self>) {
        self.layers.push(layer);
        cx.notify();
    }

    pub fn top(&self) -> Option<&AnyView> {
        self.layers.last()
    }

    pub fn layers(&self) -> &[AnyView] {
        &self.layers
    }

    pub fn dismiss_top(&mut self, cx: &mut Context<Self>) -> bool {
        let dismissed = self.layers.pop().is_some();
        if dismissed {
            cx.notify();
        }
        dismissed
    }
}

impl Render for Overlays {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.layers.is_empty() {
            return div();
        }
        div()
            .absolute()
            .inset_0()
            .children(self.layers.iter().cloned())
    }
}
