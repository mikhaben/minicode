use gpui::{AnyElement, App, Context, FontWeight, Role, SharedString, Window, div, prelude::*, px};
use minicode_connection::link::MachineStatus;
use minicode_connection::local::LocalBusy;
use minicode_connection::minicode_desktop_service::{Order, ServiceStatus, State};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{self, TracksButton};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::locator::{Target, locator};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{LEADING_TIGHT, PX_11, PX_12, TypeScaled};
use minicode_ui::{Orb, OrbState, orb_family};

use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateMark {
    Offered,
    Failed,
    Updating,
}

#[derive(Debug, PartialEq, Eq)]
struct Lines {
    title: &'static str,
    line: &'static str,
    mark: UpdateMark,
}

pub(crate) struct BackendUpdate {
    pub label: SharedString,
    pub mark: UpdateMark,
}

pub(crate) const UPDATE_FAILED_DOT: &str = "Update failed";

fn lines(info: &ServiceStatus, refusal: Option<&str>, busy: Option<LocalBusy>) -> Option<Lines> {
    let candidate = info.installed_build.as_ref().and_then(|_| info.order());
    let (title, line, mark) = if busy == Some(LocalBusy::Updating) {
        (
            "Updating backend",
            "Restarting with the new build",
            UpdateMark::Updating,
        )
    } else if refusal == Some("app_outdated") || candidate == Some(Order::Older) {
        (
            "Update Minicode",
            "Its backend is newer",
            UpdateMark::Offered,
        )
    } else if info.state == State::Failed
        || !matches!(candidate, Some(Order::Newer | Order::Unordered))
    {
        return None;
    } else if info.update_failed().is_some() {
        (
            "Update failed",
            "Open Settings for details",
            UpdateMark::Failed,
        )
    } else if candidate == Some(Order::Newer) && info.update_ready() {
        (
            "Update ready",
            "Waiting for running work",
            UpdateMark::Offered,
        )
    } else if candidate == Some(Order::Newer) {
        (
            "Update ready",
            "Restart backend to update",
            UpdateMark::Offered,
        )
    } else {
        (
            "Update available",
            "Confirm to install",
            UpdateMark::Offered,
        )
    };
    Some(Lines { title, line, mark })
}

pub(crate) fn update_orb(id: &'static str, cx: &App) -> Orb {
    Orb::new(id)
        .family(orb_family(cx))
        .state(OrbState::Updating)
        .flat()
        .size(px(16.))
}

fn backend_update(cx: &App) -> Option<Lines> {
    let services = cx.try_global::<crate::machine_services::MachineServices>()?;
    let controller = services.local.read(cx);
    let info = controller.info.as_ref()?;
    let busy = controller.busy;
    let refusal = match services
        .machines
        .read(cx)
        .status(&minicode_connection::machines::MachineId::local())
    {
        Some(MachineStatus::Failed { reason, .. }) => Some(reason.as_str()),
        _ => None,
    };
    lines(info, refusal, busy)
}

pub(crate) fn backend_update_label(cx: &App) -> Option<BackendUpdate> {
    let lines = backend_update(cx)?;
    Some(BackendUpdate {
        label: format!("{}, {}", lines.title, lines.line.to_lowercase()).into(),
        mark: lines.mark,
    })
}

impl Workspace {
    pub(crate) fn render_backend_update_notice(
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let lines = backend_update(cx)?;
        let name: SharedString = format!("{}: {}", lines.title, lines.line).into();
        let stop = focus::tab_stop(SharedString::from("rail-backend-update"), window, cx);
        let ring = stop
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.md, px(0.), theme.accent));
        let target = locator(
            cx,
            Target::Press,
            Some("rail-backend-update".into()),
            name.clone(),
        );
        let hovered = theme.fill_hover;
        Some(
            div()
                .id("rail-backend-update")
                .named(Role::Button, name)
                .relative()
                .track_button(&stop)
                .rounded(RADIUS_DESKTOP.md)
                .bg(theme.fill_selected)
                .mb(px(6.))
                .p(px(8.))
                .flex()
                .items_start()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(
                    div()
                        .relative()
                        .mt(px(2.))
                        .size(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match lines.mark {
                            UpdateMark::Updating => {
                                update_orb("rail-backend-update-orb", cx).into_any_element()
                            }
                            _ => Icon::new(HugeIcon::Download, px(16.), theme.text)
                                .into_any_element(),
                        })
                        .when(lines.mark == UpdateMark::Failed, |slot| {
                            slot.child(
                                div()
                                    .id("rail-backend-update-dot")
                                    .debug_selector(|| "rail-backend-update-dot".into())
                                    .named(Role::Image, UPDATE_FAILED_DOT)
                                    .absolute()
                                    .top(px(-1.))
                                    .right(px(-1.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(theme.failed),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .text_step(PX_12.with_leading(LEADING_TIGHT))
                                .font_weight(FontWeight::MEDIUM)
                                .child(lines.title),
                        )
                        .child(
                            div()
                                .id("rail-backend-update-detail")
                                .mt(px(2.))
                                .truncate()
                                .tooltip(tooltip(lines.line))
                                .text_step(PX_11.with_leading(LEADING_TIGHT))
                                .text_color(theme.text_tertiary)
                                .child(lines.line),
                        ),
                )
                .children(ring)
                .children(target)
                .on_click(cx.listener(|workspace, _, window, cx| {
                    workspace.open_settings_page("machines", window, cx)
                }))
                .on_key_down(
                    cx.listener(|workspace, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            workspace.open_settings_page("machines", window, cx);
                        }
                    }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(value: serde_json::Value) -> ServiceStatus {
        serde_json::from_value(value).expect("a service status")
    }

    #[test]
    fn the_rail_marks_a_failed_update_and_animates_one_in_progress() {
        let build =
            serde_json::json!({ "buildId": "installed", "version": "0.1.0", "protocol": 3 });
        let candidate = |order: &str| {
            serde_json::json!({
                "build": { "buildId": "bundled", "version": "0.2.0", "protocol": 3 },
                "order": order, "protocolDiffers": false
            })
        };
        let base = serde_json::json!({
            "namespace": "prod", "state": "running", "installed": true, "stopRequested": false,
            "candidate": candidate("newer"),
        });
        let shown = |info: &serde_json::Value, refusal, busy| {
            lines(&status(info.clone()), refusal, busy).map(|lines| (lines.title, lines.mark))
        };
        assert_eq!(shown(&base, None, None), None, "no installed build");
        let mut info = base;
        info["installedBuild"] = build;
        assert_eq!(
            lines(&status(info.clone()), None, None)
                .expect("newer build")
                .line,
            "Restart backend to update"
        );
        info["runningWork"] = 2.into();
        assert_eq!(
            lines(&status(info.clone()), None, None),
            Some(Lines {
                title: "Update ready",
                line: "Waiting for running work",
                mark: UpdateMark::Offered,
            })
        );
        info["lastInstall"] = serde_json::json!({
            "buildId": "bundled", "at": 1, "outcome": "failed",
            "reason": "update_refused", "message": "schema_drift"
        });
        assert_eq!(
            shown(&info, None, None),
            Some(("Update failed", UpdateMark::Failed))
        );
        assert_eq!(
            shown(&info, None, Some(LocalBusy::Updating)),
            Some(("Updating backend", UpdateMark::Updating))
        );
        assert_eq!(
            shown(&info, None, Some(LocalBusy::Restarting)),
            Some(("Update failed", UpdateMark::Failed))
        );
        info["candidate"] = candidate("same");
        assert_eq!(
            shown(&info, None, None),
            None,
            "a failure with nothing left to install"
        );
        info["lastInstall"] = serde_json::Value::Null;
        info["candidate"] = candidate("unordered");
        assert_eq!(
            shown(&info, None, None),
            Some(("Update available", UpdateMark::Offered))
        );
        assert_eq!(
            shown(&info, Some("app_outdated"), None),
            Some(("Update Minicode", UpdateMark::Offered))
        );
        info["state"] = "failed".into();
        assert_eq!(shown(&info, None, None), None);
    }
}
