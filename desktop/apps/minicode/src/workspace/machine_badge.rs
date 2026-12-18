use super::Workspace;
use super::machine_states::{dot_ink, dot_tone};
use gpui::{
    AnyElement, App, IntoElement, RenderOnce, Role, SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::rules::machine_states::syncing;
use minicode_app_client::rules::machine_status::{ConnectionState, connection_word};
use minicode_ui::a11y::Named;
use minicode_ui::focus::ButtonFocus;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Anchor, AnchorSlot, Popover, PopoverOptions};
use minicode_ui::{Orb, OrbState, orb_family};

const MAX_PROJECT_MACHINE_ICONS: usize = 3;

fn loading_orb(id: String, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .debug_selector({
            let id = id.clone();
            move || id
        })
        .child(
            Orb::new(SharedString::from(id))
                .state(OrbState::Working)
                .family(orb_family(cx)),
        )
        .into_any_element()
}

fn card_state(state: &ConnectionState) -> Option<String> {
    (state != &ConnectionState::Connected).then(|| connection_word(state).to_owned())
}

#[derive(Clone, IntoElement)]
pub(crate) struct MachineBadge {
    id: String,
    name: String,
    state: Option<String>,
    icon: HugeIcon,
    loading: bool,
    machines: Vec<MachineInfo>,
    focus: Option<ButtonFocus>,
}

#[derive(Clone, PartialEq)]
pub(super) struct MachineInfo {
    name: String,
    state: ConnectionState,
    icon: HugeIcon,
    loading: bool,
}

impl MachineInfo {
    fn label(&self) -> String {
        format!("{}, {}", self.name, connection_word(&self.state))
    }

    #[cfg(test)]
    pub(super) fn described(&self) -> String {
        format!("{}, loading {}", self.label(), self.loading)
    }
}

fn project_badges(mut badges: Vec<MachineBadge>, id: &str) -> Vec<MachineBadge> {
    if badges.len() > MAX_PROJECT_MACHINE_ICONS {
        let machines: Vec<_> = badges
            .into_iter()
            .flat_map(|badge| badge.machines)
            .collect();
        badges = vec![MachineBadge {
            id: format!("{id}-machines"),
            name: machines
                .iter()
                .map(MachineInfo::label)
                .collect::<Vec<_>>()
                .join("; "),
            state: None,
            icon: HugeIcon::Server,
            loading: machines.iter().any(|machine| machine.loading),
            machines,
            focus: None,
        }];
    }
    badges
}

#[derive(Default)]
pub(super) struct MachinePresentation {
    badges: std::collections::HashMap<String, MachineBadge>,
    pub(super) groups: std::collections::HashMap<String, Vec<String>>,
}

impl MachinePresentation {
    pub(super) fn facts(&self) -> std::collections::BTreeMap<String, MachineInfo> {
        self.badges
            .iter()
            .flat_map(|(env, badge)| {
                badge
                    .machines
                    .iter()
                    .map(|info| (env.clone(), info.clone()))
            })
            .collect()
    }
}

impl MachineBadge {
    pub(crate) fn focused(mut self, focus: &ButtonFocus) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

impl RenderOnce for MachineBadge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let id = SharedString::from(self.id);
        let hovered =
            window.use_keyed_state(SharedString::from(format!("{id}-hover")), cx, |_, _| false);
        let open = *hovered.read(cx)
            || self
                .focus
                .as_ref()
                .is_some_and(|focus| focus.is_focus_visible(window));
        let anchor = AnchorSlot::default();
        let card = open.then(|| {
            Popover::new(
                SharedString::from(format!("{id}-card")),
                Anchor::Slot(anchor.clone()),
            )
            .options(PopoverOptions {
                width: Some(px(240.)),
                ..Default::default()
            })
            .child(
                div()
                    .id(SharedString::from(format!("{id}-content")))
                    .debug_selector({
                        let id = format!("{id}-content");
                        move || id.clone()
                    })
                    .named(Role::Dialog, self.name.clone())
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_color(theme.text)
                    .when(self.machines.len() <= 1, |card| {
                        card.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(Icon::new(self.icon, px(16.), theme.text_tertiary))
                                .child(self.name.clone()),
                        )
                    })
                    .children(
                        self.state
                            .map(|state| div().text_color(theme.text_tertiary).child(state)),
                    )
                    .when(self.machines.len() > 1, |card| {
                        card.children(self.machines.iter().enumerate().map(|(index, machine)| {
                            div()
                                .id(SharedString::from(format!("{id}-machine-{index}")))
                                .named(Role::Group, machine.label())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(Icon::new(machine.icon, px(16.), theme.text_tertiary))
                                .child(div().flex_1().child(machine.name.clone()))
                                .child(if machine.loading {
                                    loading_orb(format!("{id}-machine-{index}-loading"), cx)
                                } else {
                                    div()
                                        .debug_selector({
                                            let selector = format!("{id}-machine-{index}-dot");
                                            move || selector.clone()
                                        })
                                        .flex_none()
                                        .size(px(minicode_ui::status_dot::DOT))
                                        .rounded_full()
                                        .bg(dot_ink(dot_tone(&machine.state), &theme))
                                        .into_any_element()
                                })
                        }))
                    }),
            )
        });
        let orb = self
            .loading
            .then(|| loading_orb(format!("{id}-loading"), cx));
        div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .named(Role::Image, format!("Machine: {}", self.name))
            .flex()
            .flex_none()
            .items_center()
            .map(|badge| match self.loading {
                true => badge.h(px(16.)).gap(px(4.)),
                false => badge.size(px(16.)),
            })
            .child(anchor.probe())
            .child(Icon::new(self.icon, px(14.), theme.text_tertiary))
            .children(orb)
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |value, cx| {
                    *value = *over;
                    cx.notify();
                })
            })
            .children(card)
    }
}

impl Workspace {
    pub(super) fn sync_machine_presentation(&mut self, cx: &App) {
        let choices = self.machine_presentation_choices(cx);
        self.machine_presentation.badges = choices
            .iter()
            .filter(|_| choices.len() > 1)
            .filter_map(|choice| {
                let env = choice.env.as_ref()?;
                let loading = self.machine_loading(Some(env.as_str()));
                let icon = self
                    .identity_icon(Some(env))
                    .as_deref()
                    .map(crate::settings::machines::icons::glyph)
                    .unwrap_or(HugeIcon::Server);
                Some((
                    env.clone(),
                    MachineBadge {
                        id: String::new(),
                        name: choice.name.clone(),
                        state: card_state(&choice.state),
                        icon,
                        loading,
                        machines: vec![MachineInfo {
                            name: choice.name.clone(),
                            state: choice.state.clone(),
                            icon,
                            loading,
                        }],
                        focus: None,
                    },
                ))
            })
            .collect();
    }

    pub(crate) fn machine_badge(
        &self,
        env: Option<&str>,
        id: String,
        _cx: &App,
    ) -> Option<MachineBadge> {
        let env = env?;
        let mut badge = self.machine_presentation.badges.get(env)?.clone();
        badge.id = id;
        Some(badge)
    }

    pub(crate) fn project_machine_badges(
        &self,
        path: &str,
        id: &str,
        cx: &App,
    ) -> Vec<MachineBadge> {
        let (env, _) = crate::scope::host_path(path);
        self.machine_badge(
            env.as_deref(),
            format!("{id}-machine-{}", env.as_deref().unwrap_or_default()),
            cx,
        )
        .into_iter()
        .collect()
    }

    pub(crate) fn group_machine_badges(
        &self,
        section: &str,
        path: &str,
        id: &str,
        cx: &App,
    ) -> Vec<MachineBadge> {
        match self.machine_presentation.groups.get(section) {
            Some(members) => project_badges(
                members
                    .iter()
                    .filter_map(|env| {
                        self.machine_badge(Some(env), format!("{id}-machine-{env}"), cx)
                    })
                    .collect(),
                id,
            ),
            None => self.project_machine_badges(path, id, cx),
        }
    }

    fn machine_state(&self, env: Option<&str>) -> ConnectionState {
        match env {
            None => self.shown_connection.clone(),
            Some(env) => self.shown_machine_state(env),
        }
    }

    fn list_in_flight(&self, project_id: &str) -> bool {
        self.remote_lists.listing.contains(project_id)
            && self.project_feeds.contains_key(project_id)
    }

    fn lists_settled(&self, env: Option<&str>, in_flight: bool) -> bool {
        match env {
            None => self.sessions.projects_listed() && !in_flight,
            Some(env) => {
                !self.remotes.contains_key(env)
                    || (self.remote_lists.live.contains(env) && !in_flight)
            }
        }
    }

    pub(super) fn machine_loading(&self, env: Option<&str>) -> bool {
        let in_flight = self.sessions.projects().iter().any(|project| {
            crate::scope::unscoped(&project.id).0.as_deref() == env
                && self.list_in_flight(&project.id)
        });
        syncing(&self.machine_state(env), self.lists_settled(env, in_flight))
    }

    pub(super) fn list_loading(&self, project_id: &str) -> bool {
        let (env, _) = crate::scope::unscoped(project_id);
        let env = env.as_deref();
        syncing(
            &self.machine_state(env),
            self.lists_settled(env, self.list_in_flight(project_id)),
        )
    }

    pub(crate) fn project_loading_orb(
        &self,
        section: &str,
        path: &str,
        cx: &App,
    ) -> Option<AnyElement> {
        let grouped = self.machine_presentation.groups.contains_key(section);
        let key = self.sessions.repository_keys.get(path);
        self.sessions
            .projects()
            .iter()
            .filter(|project| {
                project.cwd == path
                    || (grouped
                        && key.is_some()
                        && self.sessions.repository_keys.get(&project.cwd) == key)
            })
            .filter(|project| {
                let (env, _) = crate::scope::unscoped(&project.id);
                env.is_none_or(|env| !self.machine_presentation.badges.contains_key(&env))
            })
            .any(|project| self.list_loading(&project.id))
            .then(|| loading_orb(format!("{section}-loading"), cx))
    }

    pub(crate) fn row_machine_badge(
        &self,
        session: &str,
        id: String,
        under_project: bool,
        cx: &App,
    ) -> Option<MachineBadge> {
        if under_project
            && self.narrow.sort == minicode_app_client::rules::navigator::SessionSort::Project
            && self
                .settings
                .get(crate::listing::repositories::GROUP_ACROSS_MACHINES)
                == Some("false")
        {
            return None;
        }
        let (env, _) = crate::scope::unscoped(session);
        self.machine_badge(env.as_deref(), id, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};
    use minicode_app_client::rules::machine_status::Progress;
    use minicode_ui::focus::{self, TracksButton};

    #[test]
    fn machine_card_shows_connection_state_only_when_not_connected() {
        assert_eq!(card_state(&ConnectionState::Connected), None);
        assert_eq!(
            card_state(&ConnectionState::Disconnected).as_deref(),
            Some("Disconnected")
        );
        assert_eq!(
            card_state(&ConnectionState::Connecting {
                progress: Some(Progress::Reconnecting)
            })
            .as_deref(),
            Some("Reconnecting…")
        );
    }

    struct BadgeProbe {
        clicks: usize,
        machine_count: usize,
    }

    fn badges(count: usize) -> Vec<MachineBadge> {
        (0..count)
            .map(|index| {
                let state = match index {
                    0 => ConnectionState::Connected,
                    1 => ConnectionState::Connecting {
                        progress: Some(Progress::Reconnecting),
                    },
                    _ => ConnectionState::Disconnected,
                };
                let name = format!("Studio {index}");
                MachineBadge {
                    id: format!("machine-{index}"),
                    name: name.clone(),
                    state: card_state(&state),
                    icon: HugeIcon::Laptop,
                    loading: false,
                    machines: vec![MachineInfo {
                        name,
                        state,
                        icon: HugeIcon::Laptop,
                        loading: false,
                    }],
                    focus: None,
                }
            })
            .collect()
    }

    #[test]
    fn project_machine_badges_keep_three_icons_but_unite_four_with_all_states() {
        assert_eq!(project_badges(badges(3), "project").len(), 3);
        let united = project_badges(badges(4), "project");
        assert_eq!(united.len(), 1);
        assert_eq!(united[0].icon, HugeIcon::Server);
        assert_eq!(united[0].machines.len(), 4);
        assert_eq!(
            united[0].name,
            "Studio 0, Online; Studio 1, Reconnecting…; Studio 2, Disconnected; Studio 3, Disconnected"
        );
        assert_eq!(
            united[0]
                .machines
                .iter()
                .map(|machine| machine.name.as_str())
                .collect::<Vec<_>>(),
            ["Studio 0", "Studio 1", "Studio 2", "Studio 3"]
        );
    }

    impl Render for BadgeProbe {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let focus = focus::tab_stop("machine-proof-row", window, cx);
            div()
                .id("machine-proof-row")
                .track_button(&focus)
                .on_key_down(focus::traverse)
                .on_click(cx.listener(|this, _, _, _| this.clicks += 1))
                .flex()
                .items_center()
                .gap(px(4.))
                .children(
                    project_badges(badges(self.machine_count), "project-proof")
                        .into_iter()
                        .map(|badge| badge.focused(&focus)),
                )
                .when(self.machine_count == 0, |row| {
                    row.child(MachineBadge {
                        id: "machine-proof".into(),
                        name: "Studio".into(),
                        state: Some("Offline".into()),
                        icon: HugeIcon::Laptop,
                        loading: false,
                        machines: Vec::new(),
                        focus: Some(focus),
                    })
                })
                .child(
                    div()
                        .debug_selector(|| "machine-proof-status".into())
                        .child("2m"),
                )
        }
    }

    #[gpui::test]
    fn keyboard_focus_opens_the_machine_card_and_the_icon_precedes_status(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (probe, cx) = cx.add_window_view(|_, _| BadgeProbe {
            clicks: 0,
            machine_count: 0,
        });
        cx.run_until_parked();
        let icon = cx.debug_bounds("machine-proof").expect("machine icon");
        let status = cx.debug_bounds("machine-proof-status").expect("status");
        assert!(icon.right() <= status.left());
        assert!(cx.debug_bounds("machine-proof-content").is_none());
        cx.simulate_mouse_down(
            icon.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_up(
            icon.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        assert_eq!(
            probe.read_with(cx, |probe, _| probe.clicks),
            1,
            "the icon does not swallow its row's click"
        );
        cx.simulate_mouse_move(
            gpui::point(px(800.), px(600.)),
            None,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("machine-proof-content").is_none(),
            "no hover or keyboard focus yet"
        );
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("machine-proof-content").is_some(),
            "keyboard focus opens the same card without a hover"
        );
    }

    #[gpui::test]
    fn united_machine_badge_hover_and_keyboard_focus_show_every_status_dot(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        let (_, cx) = cx.add_window_view(|_, _| BadgeProbe {
            clicks: 0,
            machine_count: 4,
        });
        cx.run_until_parked();
        let mark = cx
            .debug_bounds("project-proof-machines")
            .expect("united mark");
        assert!(cx.debug_bounds("project-proof-machines-content").is_none());
        cx.simulate_mouse_move(mark.center(), None, gpui::Modifiers::none());
        cx.run_until_parked();
        for selector in [
            "project-proof-machines-machine-0-dot",
            "project-proof-machines-machine-1-dot",
            "project-proof-machines-machine-2-dot",
            "project-proof-machines-machine-3-dot",
        ] {
            assert!(cx.debug_bounds(selector).is_some());
        }
        cx.simulate_mouse_down(
            mark.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_up(
            mark.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.simulate_mouse_move(
            gpui::point(px(800.), px(600.)),
            None,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        assert!(cx.debug_bounds("project-proof-machines-content").is_none());
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        for selector in [
            "project-proof-machines-machine-0-dot",
            "project-proof-machines-machine-1-dot",
            "project-proof-machines-machine-2-dot",
            "project-proof-machines-machine-3-dot",
        ] {
            assert!(cx.debug_bounds(selector).is_some());
        }
    }
}
