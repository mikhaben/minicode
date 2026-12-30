use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, Role, Window, div, prelude::*, px, relative,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::remote::MachineConnection;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::menu::picker::{picker_panel, picker_popover};
use minicode_ui::popover::{Align, Dismiss, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, PX_15, TypeScaled};
use minicode_ui::{Anchor, PopoverOptions, theme};

use super::state::{job_machine, machine_slots_label};
use super::view::JobsView;
use crate::scope::MachineScope;
use crate::window::TitlebarDrag;

impl JobsView {
    pub(super) fn machine_identity(
        &self,
        env: Option<&str>,
        fallback: Option<&str>,
        cx: &App,
    ) -> (String, HugeIcon) {
        let host_env =
            (self.machine.id != MachineId::local()).then_some(self.machine.id.0.as_str());
        let scoped_env = env.or(host_env);
        let identity = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.upgrade())
            .map(|workspace| workspace.read(cx).jobs_machine_identity(scoped_env, cx));
        let (name, icon) = identity.unwrap_or((
            None,
            if scoped_env.is_none() {
                HugeIcon::Laptop
            } else {
                HugeIcon::Server
            },
        ));
        let name = name
            .or_else(|| {
                let env = env?;
                self.machines
                    .iter()
                    .find(|machine| machine.environment_id == env)
                    .map(|machine| machine.name.clone())
                    .or_else(|| {
                        self.active
                            .as_ref()?
                            .remote_machines
                            .iter()
                            .find(|machine| machine.environment_id == env)
                            .map(|machine| machine.name.clone())
                    })
            })
            .unwrap_or_else(|| fallback.or(scoped_env).unwrap_or("This Mac").to_owned());
        (name, icon)
    }

    fn scope_identity(&self, scope: &MachineScope, cx: &App) -> (String, HugeIcon) {
        match scope {
            MachineScope::All => ("All machines".into(), HugeIcon::Server),
            MachineScope::One(env) => self.machine_identity(env.as_deref(), None, cx),
        }
    }

    fn scope_capacity(&self, scope: &MachineScope) -> String {
        let Some(active) = &self.active else {
            return String::new();
        };
        match scope {
            MachineScope::All => format!(
                "{} running · {} queued",
                active.running.len(),
                active.queued.len()
            ),
            MachineScope::One(None) => machine_slots_label(active),
            MachineScope::One(Some(env)) => {
                if let Some(machine) = active
                    .remote_machines
                    .iter()
                    .find(|machine| machine.environment_id == *env)
                {
                    if !machine.online {
                        return "Offline".into();
                    }
                    let mut capacity = machine.slots.map_or_else(
                        || format!("{} running", machine.running),
                        |slots| format!("{}/{} slots", machine.running, slots),
                    );
                    if machine.queued > 0 {
                        capacity.push_str(&format!(" · {} queued", machine.queued));
                    }
                    if machine.paused {
                        capacity.push_str(" · paused");
                    }
                    return capacity;
                }
                if let Some(machine) = self
                    .machines
                    .iter()
                    .find(|machine| machine.environment_id == *env)
                    && machine.connection != MachineConnection::Connected
                {
                    return if machine.connection == MachineConnection::Offline {
                        "Offline".into()
                    } else {
                        "Disconnected".into()
                    };
                }
                let part = |jobs: &[minicode_connection::minicode_protocol::jobs::Job]| {
                    jobs.iter()
                        .filter(|job| job_machine(job) == Some(env.as_str()))
                        .count()
                };
                format!(
                    "{} running · {} queued",
                    part(&active.running),
                    part(&active.queued)
                )
            }
        }
    }

    pub(super) fn render_sidebar_header(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let (name, icon) = self.scope_identity(&self.scope, cx);
        let capacity = self.scope_capacity(&self.scope);
        let short_capacity = capacity
            .replacen(" slots", "", 1)
            .replacen(" running", " active", 1);
        let ring = self
            .scope_focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.sm, px(0.), look.accent));
        let hover = look.fill_hover;
        div()
            .debug_selector(|| "jobs-sidebar-header".into())
            .flex()
            .flex_none()
            .items_center()
            .min_w_0()
            .h(px(40.))
            .pl(px(self.title_inset + 14.))
            .pr(px(10.))
            .gap(px(8.))
            .border_b_1()
            .border_color(look.stroke_separator)
            .titlebar_drag()
            .child(
                div()
                    .flex_none()
                    .text_step(PX_15)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child("Jobs"),
            )
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .child(self.scope_anchor.probe())
                    .child(
                        div()
                            .id("jobs-machine-filter")
                            .debug_selector(|| "scope-trigger".into())
                            .named(Role::Button, format!("Filter jobs by machine, {name}"))
                            .aria_expanded(self.scope_menu)
                            .track_button(&self.scope_focus)
                            .outside_titlebar_drag()
                            .relative()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .h(px(26.))
                            .gap(px(5.))
                            .px(px(5.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .bg(if self.scope_menu {
                                hover
                            } else {
                                look.fill_subtle
                            })
                            .hover(move |style| style.bg(hover))
                            .children(ring)
                            .child(Icon::new(icon, px(14.), look.text_secondary))
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_12)
                                    .text_color(look.text_secondary)
                                    .child(name),
                            )
                            .child(Icon::new(
                                HugeIcon::ChevronDown,
                                px(11.),
                                look.text_tertiary,
                            ))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.scope_menu = !view.scope_menu;
                                cx.notify();
                            })),
                    )
                    .children(self.scope_menu.then(|| self.render_scope_menu(cx))),
            )
            .child(
                div()
                    .id("jobs-machine-slots")
                    .debug_selector(|| "machine-slots".into())
                    .flex_shrink(0.)
                    .max_w(relative(0.52))
                    .truncate()
                    .text_step(PX_11)
                    .text_color(look.text_tertiary)
                    .when(!capacity.is_empty(), |slots| {
                        slots.tooltip(tooltip(capacity.clone()))
                    })
                    .child(short_capacity),
            )
            .into_any_element()
    }

    fn render_scope_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let remote_ids = self
            .machines
            .iter()
            .map(|machine| machine.environment_id.as_str())
            .chain(self.active.iter().flat_map(|active| {
                active
                    .remote_machines
                    .iter()
                    .map(|machine| machine.environment_id.as_str())
            }))
            .chain(self.all_jobs().filter_map(job_machine))
            .collect::<std::collections::BTreeSet<_>>();
        let scopes = [MachineScope::All, MachineScope::One(None)]
            .into_iter()
            .chain(
                remote_ids
                    .into_iter()
                    .map(|env| MachineScope::One(Some(env.to_owned()))),
            );
        let weak = cx.weak_entity();
        picker_popover("jobs-machine-menu", Anchor::Slot(self.scope_anchor.clone()))
            .options(PopoverOptions {
                side: Side::Bottom,
                align: Align::Start,
                width: Some(px(300.)),
                ..PopoverOptions::default()
            })
            .autofocus()
            .on_dismiss(move |reason, window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.scope_menu = false;
                    if reason == Dismiss::Escape {
                        view.scope_focus.focus(window, cx);
                    }
                    cx.notify();
                });
            })
            .child(
                picker_panel().children(scopes.enumerate().map(|(index, scope)| {
                    let (name, icon) = self.scope_identity(&scope, cx);
                    let capacity = self.scope_capacity(&scope);
                    let selected = self.scope == scope;
                    let selector = match &scope {
                        MachineScope::All => "jobs-machine-all".to_owned(),
                        MachineScope::One(None) => "jobs-machine-local".to_owned(),
                        MachineScope::One(Some(env)) => format!("jobs-machine-{env}"),
                    };
                    div()
                        .id(("jobs-machine-option", index))
                        .debug_selector(move || selector.clone())
                        .named(Role::Button, format!("{name} · {capacity}"))
                        .reachable(minicode_outline(&look))
                        .flex()
                        .items_center()
                        .min_w_0()
                        .gap(px(6.))
                        .px(px(6.))
                        .py(px(4.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .when(selected, |row| row.bg(look.fill_control))
                        .hover(move |style| style.bg(look.fill_subtle))
                        .child(Icon::new(icon, px(14.), look.text_secondary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_step(PX_12)
                                .when(selected, |name| name.font_weight(FontWeight::MEDIUM))
                                .child(name),
                        )
                        .child(
                            div()
                                .text_step(PX_11)
                                .text_color(look.text_tertiary)
                                .child(capacity),
                        )
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.select_scope(scope.clone(), cx);
                            view.scope_focus.focus(window, cx);
                        }))
                })),
            )
    }
}
