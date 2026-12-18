use gpui::{AnyElement, Context, Focusable, IntoElement, div, prelude::*, px};
use minicode_app_client::rules::machines::MachineIdentityChange;
use minicode_connection::identity::{identity_pushes, push_device_identity};
use minicode_ui::{Button, theme};

use super::MachinesPage;
use crate::settings::app_identity::AppIdentity;
use crate::settings::runtime::SettingsRuntime;

impl MachinesPage {
    pub(super) fn app_identity_value(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let runtime = cx.try_global::<SettingsRuntime>()?;
        let saved = AppIdentity::load(&runtime.store.borrow());
        let fallback = self
            .hub_description
            .as_ref()
            .map(|description| description.host_name.as_str())
            .unwrap_or(if cfg!(target_os = "macos") {
                "This Mac"
            } else {
                "This computer"
            });
        let identity = saved.device(fallback);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(minicode_ui::icon::Icon::new(
                            super::icons::glyph(identity.icon.as_deref().unwrap_or("computer")),
                            px(14.),
                            theme(cx).text_tertiary,
                        )),
                )
                .child(div().min_w_0().truncate().child(identity.name))
                .child(
                    minicode_ui::IconButton::new(
                        "edit-app-identity",
                        minicode_ui::HugeIcon::Pencil,
                        px(14.),
                        "Edit app",
                    )
                    .size(minicode_ui::IconButtonSize::Medium)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.editing_app = true;
                        page.device_name.update(cx, |field, cx| {
                            field.set_text(saved.name.clone().unwrap_or_default(), cx)
                        });
                        page.device_icon.update(cx, |field, cx| {
                            field.set_text(saved.icon.clone().unwrap_or_default(), cx)
                        });
                        window.focus(&page.device_name.focus_handle(cx), cx);
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn app_identity_failures(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let runtime = cx.try_global::<SettingsRuntime>()?;
        (!runtime.identity_failures.is_empty()).then(|| {
            div()
                .mt_2()
                .flex()
                .flex_col()
                .gap_2()
                .text_color(theme(cx).failed)
                .children(runtime.identity_failures.iter().map(|failure| {
                    div().child(format!("Saved here; {}: {}", failure.name, failure.message))
                }))
                .child(
                    div().child(
                        Button::secondary("retry-app-identity", "Retry")
                            .disabled(self.busy)
                            .on_click(cx.listener(|page, _, _, cx| page.push_app_identity(cx))),
                    ),
                )
                .into_any_element()
        })
    }

    pub(super) fn save_app_identity(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = cx.try_global::<SettingsRuntime>().cloned() else {
            return;
        };
        let saved = AppIdentity::load(&runtime.store.borrow());
        let result = saved.save(
            MachineIdentityChange {
                name: Some(self.device_name.read(cx).text().to_owned()),
                icon: Some(self.device_icon.read(cx).text().to_owned()),
            },
            jiff::Timestamp::now().as_millisecond(),
            &mut runtime.store.borrow_mut(),
        );
        match result {
            Ok(_) => {
                self.editing_app = false;
                self.error = None;
                self.push_app_identity(cx);
                cx.refresh_windows();
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn push_app_identity(&mut self, cx: &mut Context<Self>) {
        let Some(runtime) = cx.try_global::<SettingsRuntime>().cloned() else {
            return;
        };
        let saved = AppIdentity::load(&runtime.store.borrow());
        let fallback = self
            .hub_description
            .as_ref()
            .map(|description| description.host_name.as_str())
            .unwrap_or("This computer");
        let identity = saved.device(fallback);
        let Some(mut services) = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned()
        else {
            return;
        };
        services.identity = minicode_connection::peers::PeerIdentity {
            name: identity.name.clone(),
            icon: identity.icon.clone(),
            updated_at: identity.updated_at,
        };
        self.services = Some(services.clone());
        cx.set_global(services.clone());
        let pushes = identity_pushes(&services.peers.read(cx).rows, services.machines.read(cx));
        let targets = pushes
            .iter()
            .map(|push| push.machine.clone())
            .collect::<Vec<_>>();
        let request = push_device_identity(&services.machines, pushes, &identity, cx);
        self.busy = true;
        self.work = Some(cx.spawn(async move |page, cx| {
            let failures = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                crate::settings::app_identity::record_delivery(&targets, failures, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
}
