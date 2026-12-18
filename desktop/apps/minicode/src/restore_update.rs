use gpui::{
    App, AppContext, Context, Entity, IntoElement, PromptLevel, Render, Window, div, prelude::*,
};
use minicode_connection::local::{IDENTITY_CHANGED, LocalAction, LocalController};
use minicode_theme::OPACITY;
use minicode_ui::theme;

use crate::machine_services::MachineServices;
use crate::workspace::Workspace;

pub const UPDATE_BACKEND: &str = "Update backend";
pub const UPDATE_WARNING: &str =
    "Updating restarts the backend and interrupts any running turns or automations.";

pub struct RestoreUpdate {
    local: Option<Entity<LocalController>>,
    acted: bool,
}

pub fn restore_update(cx: &mut Context<Workspace>) -> Entity<RestoreUpdate> {
    let update = cx.new(RestoreUpdate::new);
    cx.observe(&update, |_, _, cx| cx.notify()).detach();
    update
}

impl RestoreUpdate {
    pub fn new(cx: &mut Context<RestoreUpdate>) -> RestoreUpdate {
        let local = cx
            .try_global::<MachineServices>()
            .map(|services| services.local.clone());
        if let Some(local) = &local {
            cx.observe(local, |_, _, cx| cx.notify()).detach();
        }
        RestoreUpdate {
            local,
            acted: false,
        }
    }

    pub fn ready(&self, cx: &App) -> bool {
        self.local.as_ref().is_some_and(|local| {
            local
                .read(cx)
                .info
                .as_ref()
                .is_some_and(|info| info.update_ready())
        })
    }

    pub fn failure(&self, cx: &App) -> Option<String> {
        let local = self.local.as_ref().filter(|_| self.acted)?;
        local.read(cx).error.clone()
    }

    pub fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else {
            return;
        };
        if local.read(cx).busy.is_some() {
            return;
        }
        let warning = match local.read(cx).identity_changed() {
            true => format!("{UPDATE_WARNING} {IDENTITY_CHANGED}"),
            false => UPDATE_WARNING.to_owned(),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            UPDATE_BACKEND,
            Some(&warning),
            &[UPDATE_BACKEND, "Cancel"],
            cx,
        );
        cx.spawn(async move |update, cx| {
            if !matches!(answer.await, Ok(0)) {
                return;
            }
            let _ = update.update(cx, |update, cx| {
                update.acted = true;
                local.update(cx, |local, cx| {
                    local.act(LocalAction::Update { force: true }, cx)
                });
            });
        })
        .detach();
    }
}

impl Render for RestoreUpdate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.ready(cx) {
            return div().into_any_element();
        }
        let busy = self
            .local
            .as_ref()
            .is_some_and(|local| local.read(cx).busy.is_some());
        div()
            .id("restore-update")
            .debug_selector(|| "restore-update".into())
            .flex_shrink_0()
            .text_color(theme(cx).text)
            .underline()
            .when(busy, |button| button.opacity(OPACITY.disabled))
            .when(!busy, |button| {
                button
                    .cursor_pointer()
                    .on_click(cx.listener(|update, _, window, cx| update.update(window, cx)))
            })
            .child(UPDATE_BACKEND)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use minicode_connection::fake_service::{FakeService, NEWER, OLDER, Service, app_bundle};
    use minicode_connection::local::{LocalHost, LocalPolicy, LocalPorts};
    use minicode_connection::machines::Machines;
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::payload::Env;
    use minicode_connection::peers::{PeerIdentity, PeerPorts};

    use super::*;

    fn until(
        cx: &mut gpui::VisualTestContext,
        what: &str,
        done: impl Fn(&mut gpui::VisualTestContext) -> bool,
    ) {
        let started = std::time::Instant::now();
        while !done(cx) {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(20),
                "{what} within 20 s"
            );
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn an_update_held_by_running_work_offers_update_backend_which_asks_then_installs(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("isolated machine data");
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let service = FakeService::default();
        let paths = service.shared(root.path(), Service::Running, OLDER);
        service.working(2);
        let exe = app_bundle(root.path(), "Minicode", "minicode", NEWER);
        let ports = LocalPorts::bundled(
            paths,
            &exe,
            "Minicode",
            &Env {
                host_bin: None,
                appdir: None,
                root: root.path().to_owned(),
            },
            service.source(),
        );
        let local = LocalHost::new(
            ports,
            LocalPolicy::InstallOnConnect,
            runtime.handle().clone(),
        );
        let peers = PeerPorts {
            store: PeerStore::new(
                root.path().join("peers.json"),
                Box::new(MemorySecrets::default()),
            ),
            key: DeviceKey::new(root.path().join("device-key")),
            app: "minicode",
        };
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        cx.update(|cx| {
            crate::settings::appearance::Preferences::default().apply(cx);
            crate::machine_services::start(
                &machines,
                local,
                peers,
                PeerIdentity {
                    name: "Synthetic Minicode".into(),
                    icon: None,
                    updated_at: 0,
                },
                runtime.handle().clone(),
                cx,
            );
        });
        let controller = cx.read(|cx| cx.global::<MachineServices>().local.clone());
        let (update, cx) = cx.add_window_view(|_, cx| RestoreUpdate::new(cx));
        until(cx, "the first read lands with running work", |cx| {
            controller.read_with(cx, |controller, _| {
                controller
                    .info
                    .as_ref()
                    .is_some_and(|info| info.update_ready())
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("restore-update").is_some());
        update.update_in(cx, |update, window, cx| update.update(window, cx));
        cx.run_until_parked();
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer(UPDATE_BACKEND);
        until(cx, "the confirmed update settles", |cx| {
            update.read_with(cx, |update, _| update.acted)
                && controller.read_with(cx, |controller, _| controller.busy.is_none())
        });
        assert_eq!(
            service.serving().as_deref(),
            Some(NEWER.id),
            "{:?}, error {:?}",
            service.calls(),
            controller.read_with(cx, |controller, _| controller.error.clone())
        );
        assert!(service.calls().iter().any(|call| call
            == "service install --interrupt-work --replace-other-generation --allow-unordered --clear-stop"));
    }
}
