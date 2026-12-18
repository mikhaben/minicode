use gpui::{AnyElement, Context, Entity, IntoElement, Role, div, prelude::*, px};
use minicode_app_client::rules::machines::MACHINE_ICONS;
use minicode_connection::minicode_protocol::auth::DeviceKind;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::{Field, theme};

use super::MachinesPage;
use minicode_ui::a11y::Named;

pub(crate) fn glyph(id: &str) -> HugeIcon {
    match id {
        "laptop" => HugeIcon::Laptop,
        "phone" => HugeIcon::Smartphone,
        "server" => HugeIcon::Server,
        "cloud" => HugeIcon::CloudServer,
        "home" => HugeIcon::Home,
        "work" => HugeIcon::Briefcase,
        "office" => HugeIcon::Building,
        "cpu" => HugeIcon::Cpu,
        "database" => HugeIcon::Database,
        "game" => HugeIcon::GameController,
        "coffee" => HugeIcon::Coffee,
        "travel" => HugeIcon::Plane,
        "rocket" => HugeIcon::Rocket,
        "satellite" => HugeIcon::Satellite,
        "atom" => HugeIcon::Atom,
        _ => HugeIcon::Monitor,
    }
}

pub(crate) fn device_glyph(kind: DeviceKind, icon: Option<&str>) -> HugeIcon {
    match icon {
        Some(icon) => glyph(icon),
        None => match kind {
            DeviceKind::Mobile => HugeIcon::Smartphone,
            DeviceKind::Web => HugeIcon::Globe,
            DeviceKind::Desktop | DeviceKind::Unknown => HugeIcon::Monitor,
        },
    }
}

impl MachinesPage {
    pub(super) fn icon_picker(&self, field: &Entity<Field>, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let selected = field.read(cx).text();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child("Icon")
            .child(
                div()
                    .id("machine-icon-picker")
                    .named(Role::RadioGroup, "Icon")
                    .grid()
                    .grid_cols(6)
                    .gap(px(6.))
                    .children(MACHINE_ICONS.into_iter().enumerate().map(|(index, id)| {
                        let field = field.clone();
                        let keys = field.clone();
                        let active = selected == id;
                        div()
                            .id(("machine-icon", index))
                            .debug_selector(move || format!("connection-icon-{id}"))
                            .named(Role::RadioButton, id)
                            .aria_toggled(if active {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .track_focus(&self.icon_focus[index])
                            .tab_stop(active || (!MACHINE_ICONS.contains(&selected) && index == 0))
                            .aspect_square()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .rounded(minicode_theme::RADIUS_DESKTOP.md)
                            .border_color(if active {
                                look.accent.opacity(0.6)
                            } else {
                                look.stroke_control
                            })
                            .when(active, |button| button.bg(look.accent_soft))
                            .hover(|button| button.bg(look.fill_subtle))
                            .child(Icon::new(
                                glyph(id),
                                px(20.),
                                if active {
                                    look.text
                                } else {
                                    look.text_tertiary
                                },
                            ))
                            .when(!self.busy, |button| {
                                button
                                    .on_click(cx.listener(move |page, _, window, cx| {
                                        field.update(cx, |field, cx| field.set_text(id, cx));
                                        window.focus(&page.icon_focus[index], cx);
                                        cx.notify();
                                    }))
                                    .on_key_down(cx.listener(
                                        move |page, event: &gpui::KeyDownEvent, window, cx| {
                                            let step: isize = match event.keystroke.key.as_str() {
                                                "right" | "down" => 1,
                                                "left" | "up" => -1,
                                                "enter" | "space" => 0,
                                                _ => return,
                                            };
                                            let next = (index as isize + step)
                                                .rem_euclid(MACHINE_ICONS.len() as isize)
                                                as usize;
                                            keys.update(cx, |field, cx| {
                                                field.set_text(MACHINE_ICONS[next], cx)
                                            });
                                            window.focus(&page.icon_focus[next], cx);
                                            cx.stop_propagation();
                                            cx.notify();
                                        },
                                    ))
                            })
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::TestAppContext;

    #[gpui::test]
    fn choosing_an_icon_updates_the_identity_and_arrows_move_the_checked_choice(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        let (page, cx) =
            cx.add_window_view(|_, cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        until(cx, "hub identity loaded", |cx| {
            page.read(cx).description.is_some()
        });
        page.update(cx, |page, cx| {
            page.editing_machine = true;
            cx.notify();
        });
        cx.run_until_parked();
        let cloud = cx
            .debug_bounds("connection-icon-cloud")
            .expect("Cloud icon")
            .center();
        cx.simulate_click(cloud, gpui::Modifiers::none());
        assert_eq!(
            page.read_with(cx, |page, cx| page.icon.read(cx).text().to_owned()),
            "cloud"
        );
        cx.simulate_keystrokes("right");
        assert_eq!(
            page.read_with(cx, |page, cx| page.icon.read(cx).text().to_owned()),
            "home"
        );
    }
}
