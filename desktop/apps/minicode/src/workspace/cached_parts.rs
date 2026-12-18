use std::collections::BTreeMap;

use gpui::{
    AnyElement, App, BorrowAppContext, Context, Entity, Global, IntoElement, Render,
    StyleRefinement, WeakEntity, Window, div, prelude::*,
};
use minicode_app_client::rules::workspace_tabs::WorkspaceTab;
use minicode_ui::orb;

use super::Workspace;
use super::machine_badge::MachineInfo;

#[cfg(test)]
mod freshness;

#[derive(Clone, Copy, Debug)]
enum Part {
    RailList,
    TabStrip,
}

pub(super) struct PartView {
    workspace: WeakEntity<Workspace>,
    part: Part,
}

impl Render for PartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        cx.global::<InputsChanged>();
        let part = self.part;
        let content = self
            .workspace
            .update(cx, |workspace, cx| {
                #[cfg(test)]
                workspace.parts.freshness.rendered(part);
                match part {
                    Part::RailList => workspace.rail_list(window, cx),
                    Part::TabStrip => workspace.strip(cx),
                }
            })
            .ok();
        orb::layer_root(div().flex().flex_col().size_full().children(content))
    }
}

#[derive(Default)]
struct InputsChanged;

impl Global for InputsChanged {}

#[derive(Default, PartialEq)]
pub(super) struct PartInputs {
    pub open_row: Option<String>,
    pub title_above: bool,
    pub show_tabs: bool,
    pub tabs: Vec<WorkspaceTab>,
    pub active_tab: Option<String>,
    pub relistings: u64,
    pub badges: BTreeMap<String, MachineInfo>,
}

pub(super) struct CachedParts {
    rail_list: Entity<PartView>,
    tab_strip: Entity<PartView>,
    pub inputs: PartInputs,
    pub relistings: u64,
    #[cfg(test)]
    freshness: freshness::Freshness,
}

impl CachedParts {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        cx.default_global::<InputsChanged>();
        let workspace = cx.weak_entity();
        let mut part = |part| {
            let workspace = workspace.clone();
            cx.new(|_| PartView { workspace, part })
        };
        Self {
            rail_list: part(Part::RailList),
            tab_strip: part(Part::TabStrip),
            inputs: PartInputs::default(),
            relistings: 0,
            #[cfg(test)]
            freshness: Default::default(),
        }
    }

    pub fn rail_list(&self) -> AnyElement {
        #[cfg(test)]
        self.freshness.placed(Part::RailList);
        let style = StyleRefinement::default()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0();
        orb::layer("rail-orbs", self.rail_list.clone().cached(style)).into_any_element()
    }

    pub fn tab_strip(&self) -> AnyElement {
        #[cfg(test)]
        self.freshness.placed(Part::TabStrip);
        let style = StyleRefinement::default()
            .flex_none()
            .w_full()
            .h(gpui::px(crate::nav::HEADER_HEIGHT));
        orb::layer("tab-strip-orbs", self.tab_strip.clone().cached(style)).into_any_element()
    }
}

impl Workspace {
    pub(super) fn sync_cached_parts(&mut self, title_above: bool, cx: &mut Context<Self>) {
        let inputs = PartInputs {
            open_row: self.open_row_id(cx),
            title_above,
            show_tabs: self.title_tab_strip_visible(cx),
            tabs: self.decks.tabs().to_vec(),
            active_tab: self.decks.active_id().map(str::to_owned),
            relistings: self.parts.relistings,
            badges: self.machine_presentation.facts(),
        };
        if self.parts.inputs != inputs {
            self.parts.inputs = inputs;
            cx.update_global::<InputsChanged, _>(|_, _| ());
        }
    }

    fn open_row_id(&self, cx: &App) -> Option<String> {
        let view = self.open.as_ref().filter(|_| self.deck_shown())?;
        Some(view.read(cx).row_id().to_owned())
    }
}
