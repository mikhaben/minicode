use gpui::{AnyElement, App, Context, Entity, div, prelude::*, px};
use minicode_connection::minicode_protocol::plugins::PluginSlot;

use super::Workspace;
use crate::composer::Composer;
use crate::machine::Machine;
use crate::nav;
use crate::plugin_buttons::PluginButtons;

const PAD_X: f32 = 8.;
const GAP: f32 = 2.;

pub(super) struct Toolbar {
    buttons: Option<Entity<PluginButtons>>,
    _changed: Option<gpui::Subscription>,
}

impl Toolbar {
    pub(super) fn new(machine: Option<&Machine>, cx: &mut Context<Workspace>) -> Self {
        let workspace = cx.weak_entity();
        let buttons = machine.map(|machine| {
            PluginButtons::new(
                &machine.machines,
                PluginSlot::SessionToolbar,
                move |cx| workspace.upgrade()?.read(cx).shown_composer(cx),
                cx,
            )
        });
        Self {
            _changed: buttons
                .as_ref()
                .map(|buttons| cx.observe(buttons, |_, _, cx| cx.notify())),
            buttons,
        }
    }

    pub(super) fn refresh(&self, cx: &mut Context<Workspace>) {
        if let Some(buttons) = self.buttons.clone() {
            buttons.update(cx, |buttons, cx| buttons.refresh(cx));
        }
    }
}

impl Workspace {
    pub(super) fn shown_composer(&self, cx: &App) -> Option<Entity<Composer>> {
        self.new_session_draft()
            .map(|draft| draft.read(cx).composer().clone())
            .or_else(|| {
                self.open
                    .as_ref()
                    .and_then(|view| view.read(cx).shown_composer().cloned())
            })
    }

    pub(super) fn strip_end(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let plugins = self.shown_toolbar_plugins(cx);
        let toggle = self.closed_panel_toggle(cx);
        (plugins.is_some() || toggle.is_some()).then(|| {
            div()
                .id("strip-end")
                .debug_selector(|| "strip-end".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(GAP))
                .px(px(PAD_X))
                .children(plugins)
                .children(toggle)
                .into_any_element()
        })
    }

    pub(super) fn strip_end_without_tabs(&self, cx: &mut Context<Self>) -> StripEnd {
        let Some(end) = self.strip_end(cx) else {
            return StripEnd::default();
        };
        let row = div()
            .h(px(nav::HEADER_HEIGHT))
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .child(end);
        if self.shown_toolbar_plugins(cx).is_some() {
            StripEnd {
                header: Some(row.into_any_element()),
                floating: None,
            }
        } else {
            StripEnd {
                header: None,
                floating: Some(row.absolute().top_0().right_0().into_any_element()),
            }
        }
    }

    pub(super) fn shown_toolbar_plugins(&self, cx: &App) -> Option<Entity<PluginButtons>> {
        self.toolbar
            .buttons
            .clone()
            .filter(|buttons| self.deck_shown() && !buttons.read(cx).is_empty(cx))
    }
}

#[derive(Default)]
pub(super) struct StripEnd {
    pub header: Option<AnyElement>,
    pub floating: Option<AnyElement>,
}
