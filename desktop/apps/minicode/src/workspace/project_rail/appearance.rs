use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Subscription, Window, px,
};
use minicode_app_client::rules::appearance::{HexColor, PROJECT_MASCOTS, Paint};
use minicode_theme::{PROJECT_COLORS, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::{MascotGlyph, paint_color};

use super::RailMenu;
use crate::project_appearance::controls::{AppearanceControls, Event};
use crate::settings::color_picker::{ColorPicker, Picked};
use crate::workspace::Workspace;
use crate::workspace::folders::packed;

const MASCOT: &str = "Mascot";
const MASCOT_GLYPH: f32 = 12.;

pub struct GroupColour {
    pub id: String,
    pub picker: Entity<ColorPicker>,
    pub open: bool,
    _picked: Subscription,
}

pub struct ProjectAppearance {
    pub controls: Entity<AppearanceControls>,
    _events: Subscription,
    _changed: Subscription,
}

impl Workspace {
    pub(super) fn prepare_group_colour(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(group) = self.projects.groups.iter().find(|group| group.id == id) else {
            self.projects_ui.group_colour = None;
            return;
        };
        let start = group
            .custom_color
            .as_deref()
            .and_then(HexColor::parse)
            .map(|hex| hex.packed())
            .unwrap_or_else(|| {
                let index = group.color_index.unwrap_or(0) as usize;
                packed(
                    PROJECT_COLORS
                        .get(index)
                        .copied()
                        .unwrap_or(PROJECT_COLORS[0]),
                )
            });
        let picker = cx.new(|cx| ColorPicker::new(start, cx));
        let painted = id.to_owned();
        let picked = cx.subscribe(&picker, move |workspace, _, Picked(color), cx| {
            workspace.set_project_group_custom_color(&painted, *color, cx)
        });
        self.projects_ui.group_colour = Some(GroupColour {
            id: id.to_owned(),
            picker,
            open: false,
            _picked: picked,
        });
    }

    pub fn toggle_group_colour_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(colour) = &mut self.projects_ui.group_colour {
            colour.open = !colour.open;
            cx.notify();
        }
    }

    pub(super) fn group_colour_picker(&self, id: &str) -> Option<Entity<ColorPicker>> {
        self.projects_ui
            .group_colour
            .as_ref()
            .filter(|colour| colour.open && colour.id == id)
            .map(|colour| colour.picker.clone())
    }

    pub fn set_project_group_custom_color(&mut self, id: &str, color: u32, cx: &mut Context<Self>) {
        if let Some(group) = self.projects.groups.iter_mut().find(|group| group.id == id) {
            group.color_index = None;
            group.custom_color = Some(format!("#{color:06x}"));
            self.save_projects(cx);
        }
    }

    pub fn set_project_group_mascot(&mut self, id: &str, mascot: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.projects.groups.iter_mut().find(|group| group.id == id) {
            group.mascot = Some(mascot.to_owned());
            self.save_projects(cx);
        }
    }

    pub(super) fn group_mascots(
        &self,
        id: &str,
        chosen: &str,
        color: &Paint,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ink = paint_color(color);
        minicode_ui::menu::picker::picker_panel()
            .child(minicode_ui::menu::picker::picker_header(MASCOT, theme))
            .child(
                minicode_ui::menu::picker::picker_grid().children(PROJECT_MASCOTS.iter().map(
                    |mascot| {
                        let picked = mascot.name == chosen;
                        let group = id.to_owned();
                        let selector = format!("group-mascot-{}", mascot.name);
                        minicode_ui::menu::picker::picker_glyph(
                            gpui::SharedString::from(selector.clone()),
                            format!("Mascot {}", mascot.name),
                            picked,
                            theme,
                        )
                        .debug_selector(move || selector)
                        .named(Role::Button, format!("Mascot {}", mascot.name))
                        .aria_selected(picked)
                        .reachable(minicode_outline(theme))
                        .child(MascotGlyph::new(mascot, px(MASCOT_GLYPH), ink))
                        .on_click(cx.listener(
                            move |workspace, _, _, cx| {
                                workspace.set_project_group_mascot(&group, mascot.name, cx)
                            },
                        ))
                    },
                )),
            )
    }

    pub(super) fn prepare_project_appearance(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects_ui.appearance = None;
        let Some(project) = self
            .sessions
            .projects()
            .iter()
            .find(|project| project.cwd == path)
        else {
            return;
        };
        let machine = match &project.env {
            None => self.machine.clone(),
            Some(env) => self.remotes.get(env).map(|remote| remote.machine.clone()),
        };
        let Some(machine) = machine else {
            return;
        };
        let (cwd, id, look) = (
            project.cwd.clone(),
            crate::scope::unscoped(&project.id).1,
            project.look.clone(),
        );
        let controls = cx.new(|cx| AppearanceControls::new(cwd, id, look, machine, window, cx));
        let events = cx.subscribe_in(
            &controls,
            window,
            |workspace, controls, event: &Event, window, cx| {
                match event {
                    Event::Close => workspace.close_rail_menu(cx),
                    Event::Background => {
                        let project = controls.read(cx).project.clone();
                        let name = controls.read(cx).name.read(cx).text().to_owned();
                        workspace.close_rail_menu(cx);
                        workspace.open_project_background(project, name, window, cx);
                    }
                }
                cx.notify();
            },
        );
        self.projects_ui.appearance = Some(ProjectAppearance {
            _changed: cx.observe(&controls, |_, _, cx| cx.notify()),
            controls,
            _events: events,
        });
    }

    pub(super) fn project_appearance(&self, path: &str) -> Option<Entity<AppearanceControls>> {
        matches!(&self.projects_ui.menu, Some(RailMenu::Project { path: open, .. }) if open == path)
            .then(|| self.projects_ui.appearance.as_ref())
            .flatten()
            .map(|appearance| appearance.controls.clone())
    }
}
