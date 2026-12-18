use gpui::{AnyElement, Context, IntoElement, div, prelude::*};
use minicode_connection::link::MachineStatus;
use minicode_connection::local::{LocalAction, LocalBusy};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_desktop_service::{Order, ServiceStatus, State};
use minicode_ui::orb::{Orb, OrbState, orb_family};
use minicode_ui::{Badge, BadgeTone, Button, ButtonKind, HugeIcon, Note, NoteTone};

use super::{MachinesPage, Removal};

impl MachinesPage {
    pub(super) fn service_badge(&self, cx: &Context<Self>) -> AnyElement {
        let word = self.service_word(cx);
        let (tone, pulse) = match word.as_str() {
            "Running" => (BadgeTone::Ok, false),
            "Failed to start" => (BadgeTone::Bad, false),
            "Update ready" => (BadgeTone::Accent, false),
            "Starting…" | "Updating…" | "Restarting…" | "Stopping…" => {
                (BadgeTone::Accent, true)
            }
            _ => (BadgeTone::Neutral, false),
        };
        Badge::new("service-badge", word)
            .tone(tone)
            .dot(true)
            .pulse(pulse)
            .into_any_element()
    }

    pub(super) fn service_word(&self, cx: &Context<Self>) -> String {
        let controller = self
            .services
            .as_ref()
            .map(|services| services.local.read(cx));
        if let Some(busy) = controller.as_ref().and_then(|controller| controller.busy) {
            return match busy {
                LocalBusy::Starting => "Starting…",
                LocalBusy::Stopping => "Stopping…",
                LocalBusy::Restarting => "Restarting…",
                LocalBusy::Updating => "Updating…",
            }
            .into();
        }
        let info = self
            .captured
            .as_ref()
            .map(|captured| &captured.service)
            .or_else(|| {
                controller
                    .as_ref()
                    .and_then(|controller| controller.info.as_ref())
            });
        if let Some(info) = info {
            return match info.state {
                State::Running if info.update_ready() => "Update ready",
                State::Running => "Running",
                State::Starting => "Starting…",
                State::Stopped | State::NotInstalled => "Stopped",
                State::Failed => "Failed to start",
            }
            .into();
        }
        if controller.is_some() {
            return "Checking backend…".into();
        }
        match self.local.status(cx) {
            Some(MachineStatus::Open { .. }) => "Running",
            Some(MachineStatus::Connecting | MachineStatus::Reconnecting { .. }) => "Connecting…",
            _ => "Unavailable",
        }
        .into()
    }

    pub fn service_action(&mut self, action: LocalAction, cx: &mut Context<Self>) {
        if let Some(services) = &self.services {
            services
                .local
                .update(cx, |controller, cx| controller.act(action, cx));
        }
    }

    pub fn pair_peer(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(services) = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned()
            .or_else(|| self.services.clone())
        else {
            self.error = Some("Paired machines are unavailable without a local connection".into());
            cx.notify();
            return;
        };
        let link = self.link.read(cx).text().trim().to_owned();
        if let Err(error) = minicode_app_client::rules::pairing_link::parse_pairing_link(&link) {
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        self.busy = true;
        let request = services
            .peers
            .update(cx, |peers, cx| peers.pair(link, services.identity, cx));
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.error = result.err();
                if page.error.is_none() {
                    page.adding = None;
                    page.link.update(cx, |field, cx| {
                        field.take(cx);
                    });
                } else if page.adding == Some(super::topology::AddKind::ConfirmLink) {
                    page.adding = Some(super::topology::AddKind::Link);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn disconnect_peer(&mut self, id: &MachineId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(services) = self.services.clone() else {
            return;
        };
        self.busy = true;
        let request = services
            .peers
            .update(cx, |peers, cx| peers.disconnect(id, cx));
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.error = result.err();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn local_service(
        &self,
        cx: &Context<Self>,
    ) -> Option<(Option<ServiceStatus>, Option<LocalBusy>, Option<String>)> {
        if self.detail.id != MachineId::local() {
            return None;
        }
        let controller = self
            .services
            .as_ref()
            .map(|services| services.local.read(cx));
        let info = self
            .captured
            .as_ref()
            .map(|captured| captured.service.clone())
            .or_else(|| {
                controller
                    .as_ref()
                    .and_then(|controller| controller.info.clone())
            });
        if controller.is_none() && info.is_none() {
            return None;
        }
        let busy = controller.as_ref().and_then(|controller| controller.busy);
        let error = controller.and_then(|controller| controller.error.clone());
        Some((info, busy, error))
    }

    pub(super) fn service_actions(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some((info, busy, _)) = self.local_service(cx) else {
            return Vec::new();
        };
        let confirm = |action: LocalAction| {
            cx.listener(
                move |page: &mut Self, _: &gpui::ClickEvent, _: &mut gpui::Window, cx| {
                    page.confirm = Some(Removal::Service(action));
                    cx.notify();
                },
            )
        };
        if let Some(busy) = busy {
            let word = match busy {
                LocalBusy::Starting => "Starting",
                LocalBusy::Stopping => "Stopping",
                LocalBusy::Restarting => "Restarting",
                LocalBusy::Updating => "Updating",
            };
            let button = Button::secondary("local-busy", word);
            let button = if busy == LocalBusy::Updating {
                button.busy_orb(
                    Orb::new("local-update-orb")
                        .family(orb_family(cx))
                        .state(OrbState::Updating)
                        .flat(),
                )
            } else {
                button.loading(true)
            };
            return vec![button.into_any_element()];
        }
        let Some(info) = info else {
            return vec![
                Button::secondary("local-checking", "Checking")
                    .loading(true)
                    .into_any_element(),
            ];
        };
        let order = info.order();
        let update = |kind: ButtonKind, label: &'static str| {
            Button::new("local-update", kind, label)
                .icon(HugeIcon::Download)
                .on_click(confirm(LocalAction::Update { force: true }))
                .into_any_element()
        };
        let restart = || {
            Button::secondary("local-restart", "Restart")
                .icon(HugeIcon::RotateCw)
                .on_click(confirm(LocalAction::Restart))
                .into_any_element()
        };
        let start = |label: &'static str, glyph: HugeIcon| {
            Button::primary("local-start", label)
                .icon(glyph)
                .on_click(cx.listener(|page, _, _, cx| page.service_action(LocalAction::Start, cx)))
                .into_any_element()
        };
        match info.state {
            State::NotInstalled => vec![start(
                if info.damage.is_some() {
                    "Repair and Start"
                } else {
                    "Install and Start"
                },
                HugeIcon::Play,
            )],
            State::Stopped => {
                let mut actions = vec![start("Start", HugeIcon::Play)];
                if order == Some(Order::Newer) {
                    actions.push(update(ButtonKind::Secondary, "Update"));
                }
                actions
            }
            State::Failed => {
                let mut actions = vec![start("Try again", HugeIcon::RotateCw)];
                if matches!(order, Some(Order::Newer | Order::Unordered)) {
                    actions.push(update(ButtonKind::Secondary, "Update"));
                }
                actions
            }
            State::Starting if info.overdue == Some(true) => vec![restart()],
            State::Starting => Vec::new(),
            State::Running => {
                let mut actions = Vec::new();
                if matches!(order, Some(Order::Newer | Order::Unordered)) {
                    actions.push(update(
                        ButtonKind::Primary,
                        if info.update_ready() {
                            "Update now"
                        } else {
                            "Update"
                        },
                    ));
                }
                actions.push(restart());
                actions.push(
                    Button::secondary("local-stop", "Stop")
                        .icon(HugeIcon::Square)
                        .on_click(confirm(LocalAction::Stop))
                        .into_any_element(),
                );
                actions
            }
        }
    }

    pub(super) fn service_notes(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some((info, _, error)) = self.local_service(cx) else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        if let Some(info) = info
            .as_ref()
            .filter(|info| matches!(info.state, State::Stopped | State::NotInstalled))
        {
            let note = Note::new(
                "backend-stopped",
                NoteTone::Plain,
                format!(
                    "Agents, SSH machines and paired devices can’t reach {} until it starts.",
                    self.hub_name()
                ),
            );
            notes.push(
                match info.damage.clone() {
                    Some(damage) => note.detail(damage),
                    None => note,
                }
                .into_any_element(),
            );
        }
        if let Some(failure) = info
            .as_ref()
            .filter(|info| info.state == State::Failed)
            .and_then(|info| info.fault_message().map(str::to_owned))
        {
            notes.push(Note::new("backend-failure", NoteTone::Bad, failure).into_any_element());
        }
        if let Some(error) = error
            && let Some(services) = &self.services
        {
            let local = services.local.clone();
            notes.push(
                Note::new("backend-error", NoteTone::Bad, error)
                    .action(
                        Button::secondary("local-retry", "Retry").on_click(move |_, _, cx| {
                            local.update(cx, |controller, cx| controller.refresh(cx))
                        }),
                    )
                    .into_any_element(),
            );
        }
        if let Some(notice) = info.as_ref().and_then(backend_notice) {
            notes.push(notice.note().into_any_element());
        }
        notes
            .into_iter()
            .map(|note| div().mt_4().child(note).into_any_element())
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum BackendNotice {
    UpdateReady { waiting: bool },
    UpdateAvailable,
    AppOutdated,
    UpdateFailed(String),
}

pub(super) fn backend_notice(info: &ServiceStatus) -> Option<BackendNotice> {
    let order = info.order()?;
    if order == Order::Older {
        return Some(BackendNotice::AppOutdated);
    }
    if info.installed_build.is_none()
        || info.state == State::NotInstalled
        || !matches!(order, Order::Newer | Order::Unordered)
    {
        return None;
    }
    if let Some(failed) = info.update_failed() {
        return Some(BackendNotice::UpdateFailed(
            failed.message.clone().unwrap_or_default(),
        ));
    }
    if info.state == State::Failed {
        return None;
    }
    Some(match order {
        Order::Newer => BackendNotice::UpdateReady {
            waiting: info.update_ready(),
        },
        _ => BackendNotice::UpdateAvailable,
    })
}

impl BackendNotice {
    fn note(&self) -> Note {
        match self {
            BackendNotice::UpdateReady { waiting } => Note::new(
                "backend-notice",
                NoteTone::Accent,
                match waiting {
                    true => ". Updating restarts it and interrupts the running work below. It installs on its own once that work ends.",
                    false => ". Updating restarts it and interrupts the running work below.",
                },
            )
            .lead("A newer backend is bundled with this app"),
            BackendNotice::UpdateAvailable => Note::new(
                "backend-notice",
                NoteTone::Accent,
                ". This app bundles a different build of the backend; updating restarts it and interrupts the running work below.",
            )
            .lead("Update available"),
            BackendNotice::AppOutdated => Note::new(
                "backend-notice",
                NoteTone::Plain,
                ". This app is older than its backend; install the latest version of Minicode.",
            )
            .lead("Update Minicode"),
            BackendNotice::UpdateFailed(detail) => {
                Note::new("backend-notice", NoteTone::Bad, format!(". {detail}"))
                    .lead("Update not installed")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::Fixture;
    use gpui::{TestAppContext, px, size};

    fn backend_fixture(state: &str, extra: &serde_json::Value) -> ServiceStatus {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../backend/server/tests/fixtures/service-status")
            .join(format!("{state}.json"));
        let mut status: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).expect("a backend status fixture"))
                .expect("fixture JSON");
        for (key, value) in extra.as_object().expect("an object") {
            status[key] = value.clone();
        }
        serde_json::from_value(status).expect("a service status")
    }

    #[test]
    fn the_notice_needs_an_installed_build_and_names_a_failed_install_of_the_bundled_one() {
        let candidate = |order: &str| {
            serde_json::json!({
                "build": { "buildId": "bundled", "version": "0.3.0", "protocol": 6 },
                "order": order, "protocolDiffers": false
            })
        };
        let fresh = backend_fixture(
            "not_installed",
            &serde_json::json!({ "candidate": candidate("newer") }),
        );
        assert_eq!(
            backend_notice(&fresh),
            None,
            "a fresh install offers no update"
        );
        let older = backend_fixture(
            "running",
            &serde_json::json!({ "candidate": candidate("older") }),
        );
        assert_eq!(backend_notice(&older), Some(BackendNotice::AppOutdated));
        let idle = backend_fixture(
            "running",
            &serde_json::json!({ "candidate": candidate("newer") }),
        );
        assert_eq!(
            backend_notice(&idle),
            Some(BackendNotice::UpdateReady { waiting: false })
        );
        let busy = backend_fixture(
            "running",
            &serde_json::json!({ "candidate": candidate("newer"), "runningWork": 1 }),
        );
        assert_eq!(
            backend_notice(&busy),
            Some(BackendNotice::UpdateReady { waiting: true })
        );
        let failed = backend_fixture(
            "stopped",
            &serde_json::json!({
                "candidate": candidate("newer"),
                "lastInstall": {
                    "buildId": "bundled", "at": 1, "outcome": "rolled_back",
                    "message": "the new build did not boot"
                }
            }),
        );
        assert_eq!(
            backend_notice(&failed),
            Some(BackendNotice::UpdateFailed(
                "the new build did not boot".into()
            ))
        );
        let unordered = backend_fixture(
            "running",
            &serde_json::json!({ "candidate": candidate("unordered") }),
        );
        assert_eq!(
            backend_notice(&unordered),
            Some(BackendNotice::UpdateAvailable)
        );
        let refused = |state: &str| {
            backend_fixture(
                state,
                &serde_json::json!({
                    "candidate": candidate("newer"),
                    "lastInstall": {
                        "buildId": "bundled", "at": 1, "outcome": "failed",
                        "reason": "update_refused", "message": "this build cannot open the database"
                    }
                }),
            )
        };
        assert_eq!(
            backend_notice(&refused("failed")),
            Some(BackendNotice::UpdateFailed(
                "this build cannot open the database".into()
            )),
            "a failed service still names the install that did not take"
        );
        assert_eq!(
            backend_notice(&backend_fixture(
                "failed",
                &serde_json::json!({ "candidate": candidate("newer"), "lastInstall": null }),
            )),
            None,
            "the fault note alone explains a failed service"
        );
        let damaged = backend_fixture(
            "not_installed",
            &serde_json::json!({
                "candidate": candidate("newer"),
                "damage": "no runtime folder",
                "installedBuild": { "buildId": "older", "version": "0.2.0", "protocol": 6 }
            }),
        );
        assert_eq!(
            backend_notice(&damaged),
            None,
            "Repair and Start installs the bundled build, so no update is offered beside it"
        );
    }

    #[gpui::test]
    fn every_service_state_offers_its_buttons_by_id(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let mut page = MachinesPage::new(fixture.machine.clone(), cx);
            page.capture_topology(cx);
            page
        });
        cx.simulate_resize(size(px(1240.), px(1600.)));
        cx.simulate_a11y_activation();
        let newer = serde_json::json!({
            "build": { "buildId": "bundled", "version": "0.3.0", "protocol": 6 },
            "order": "newer", "protocolDiffers": false
        });
        let unordered = serde_json::json!({
            "build": { "buildId": "bundled", "version": "0.3.0", "protocol": 6 },
            "order": "unordered", "protocolDiffers": false
        });
        for (state, extra, want) in [
            (
                "not_installed",
                serde_json::json!({}),
                vec![("local-start", "Install and Start")],
            ),
            (
                "not_installed",
                serde_json::json!({ "damage": "current/version.json names a build with no runtime folder" }),
                vec![("local-start", "Repair and Start")],
            ),
            (
                "stopped",
                serde_json::json!({}),
                vec![("local-start", "Start")],
            ),
            (
                "stopped",
                serde_json::json!({ "candidate": newer }),
                vec![("local-start", "Start"), ("local-update", "Update")],
            ),
            ("starting", serde_json::json!({}), vec![]),
            (
                "starting",
                serde_json::json!({ "overdue": true }),
                vec![("local-restart", "Restart")],
            ),
            (
                "failed",
                serde_json::json!({}),
                vec![("local-start", "Try again")],
            ),
            (
                "failed",
                serde_json::json!({ "candidate": newer }),
                vec![("local-start", "Try again"), ("local-update", "Update")],
            ),
            (
                "failed",
                serde_json::json!({ "candidate": unordered }),
                vec![("local-start", "Try again"), ("local-update", "Update")],
            ),
            (
                "running",
                serde_json::json!({}),
                vec![("local-restart", "Restart"), ("local-stop", "Stop")],
            ),
            (
                "running",
                serde_json::json!({ "candidate": unordered }),
                vec![
                    ("local-update", "Update"),
                    ("local-restart", "Restart"),
                    ("local-stop", "Stop"),
                ],
            ),
            (
                "running",
                serde_json::json!({ "candidate": newer, "runningWork": 2 }),
                vec![
                    ("local-update", "Update now"),
                    ("local-restart", "Restart"),
                    ("local-stop", "Stop"),
                ],
            ),
        ] {
            let status = backend_fixture(state, &extra);
            page.update(cx, |page, cx| {
                if let Some(captured) = page.captured.as_mut() {
                    captured.service = status;
                }
                cx.notify();
            });
            minicode_launch::testing::render_frame(cx);
            let mut drawn: Vec<&str> =
                ["local-start", "local-update", "local-restart", "local-stop"]
                    .into_iter()
                    .filter(|id| {
                        minicode_launch::testing::locate(
                            cx,
                            &minicode_ui::locator::Find::Id((*id).to_owned()),
                            Some(minicode_ui::locator::Target::Press),
                        )
                        .is_some()
                    })
                    .collect();
            drawn.sort_unstable();
            let names: Vec<String> = cx
                .update(|window, _| minicode_ui::a11y::Tree::read(window))
                .expect("the reader tree")
                .controls()
                .into_iter()
                .filter(|control| control.role == "Button")
                .map(|control| control.name)
                .collect();
            let mut ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
            ids.sort_unstable();
            assert_eq!(drawn, ids, "{state} {extra}");
            for (_, name) in want {
                assert!(
                    names.iter().any(|drawn| drawn == name),
                    "{state} {extra}: no {name} button in {names:?}"
                );
            }
        }
    }
}
