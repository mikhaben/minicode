use gpui::{App, Context, FocusHandle, Window};
use minibot_native::settings::layers::page_dialog_open;

use super::SettingsHost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Settings,
    PageDialog,
    Switch,
}

#[derive(Default)]
pub(super) struct Openers(Vec<(Layer, Option<FocusHandle>)>);

impl SettingsHost {
    fn layers(&self, cx: &App) -> Vec<Layer> {
        let shown = match (&self.screen, &self.bare) {
            (Some(screen), _) => Some(screen.read(cx).settings.clone()),
            (None, Some(bare)) => Some(bare.clone()),
            (None, None) => None,
        };
        let mut layers = Vec::new();
        if let Some(settings) = shown {
            layers.push(Layer::Settings);
            if page_dialog_open(&settings, cx) {
                layers.push(Layer::PageDialog);
            }
        }
        if self.pending_switch.is_some() {
            layers.push(Layer::Switch);
        }
        layers
    }

    pub(super) fn return_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layers = self.layers(cx);
        let kept = self
            .openers
            .0
            .iter()
            .zip(&layers)
            .take_while(|((opened, _), now)| opened == *now)
            .count();
        let restored = self
            .openers
            .0
            .drain(kept..)
            .next()
            .and_then(|(_, opener)| opener);
        let opener = restored.clone().or_else(|| window.focused(cx));
        for layer in &layers[kept..] {
            self.openers.0.push((*layer, opener.clone()));
        }
        if layers[kept..].contains(&Layer::Settings) {
            let trap = self.trap.clone();
            window.defer(cx, move |window, cx| window.focus(&trap, cx));
        }
        if let Some(opener) = restored {
            window.defer(cx, move |window, cx| window.focus(&opener, cx));
        }
    }
}
