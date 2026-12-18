use gpui::{AnyElement, Context, IntoElement, div, prelude::*};
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_13, TypeScaled};

use super::cells::{Size, Tone, button, cell, cell_text, end, group, tile};
use super::{Settings, SettingsEvent};

pub const ALERTS: &[(&str, &str)] = &[
    ("attention", "Needs attention"),
    ("finished", "Session finished"),
    ("automations", "Routines"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Unknown,
    Granted,
    Denied,
    Unsupported,
}

pub(super) fn page(
    settings: &Settings,
    look: &MiniTokens,
    cx: &mut Context<Settings>,
) -> AnyElement {
    let enabled = settings.preferences.notifications_enabled;
    let entity = cx.entity();
    let mut trailing = end(look);
    if enabled && settings.permission == Permission::Denied {
        trailing = trailing.child(locked("Permission needed", look)).child(
            button(
                "notification-settings",
                "Open System Settings",
                None,
                (Tone::Quiet, Size::Small),
                true,
                look,
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::OpenNotificationSettings))),
        );
    } else if enabled && settings.permission == Permission::Unsupported {
        trailing = trailing.child(locked("Not available in this build", look));
    }
    let mut rows = vec![
        cell("notifications-row", look)
            .child(tile(LucideIcon::Bell, look))
            .child(cell_text("Notifications", None, look))
            .child(
                trailing.child(
                    Toggle::new(
                        "notifications-enabled",
                        "Notifications",
                        enabled,
                        ToggleLook::minibot(look),
                    )
                    .on_change(move |enabled, _, cx| {
                        entity.update(cx, |this, cx| {
                            if this.save_device(|prefs| prefs.notifications_enabled = enabled, cx)
                                && enabled
                            {
                                cx.emit(SettingsEvent::RequestNotifications);
                            }
                        });
                    }),
                ),
            ),
    ];
    if enabled {
        for &(key, name) in ALERTS {
            let entity = cx.entity();
            let active = settings
                .preferences
                .alerts
                .get(key)
                .copied()
                .unwrap_or(true);
            rows.push(
                cell(gpui::SharedString::from(format!("alert-{key}-row")), look)
                    .child(cell_text(name, None, look))
                    .child(
                        Toggle::new(
                            format!("alert-{key}"),
                            name,
                            active,
                            ToggleLook::minibot(look),
                        )
                        .on_change(move |active, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.save_device(
                                    |prefs| {
                                        prefs.alerts.insert(key.into(), active);
                                    },
                                    cx,
                                );
                            });
                        }),
                    ),
            );
        }
    }
    group(None, rows, look).into_any_element()
}

fn locked(text: &'static str, look: &MiniTokens) -> gpui::Div {
    div()
        .text_step(PX_13)
        .font_weight(gpui::FontWeight(560.))
        .text_color(look.ink3)
        .child(text)
}
