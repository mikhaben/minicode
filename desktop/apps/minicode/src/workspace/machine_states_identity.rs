use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Task};
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::{
    BackendDescribe, BackendStatusTopic, NoParams,
};
use serde::{Deserialize, Serialize};

use super::super::Workspace;

const KEY: &str = "minicode.machineNames.v1";

fn machine_key(id: &minicode_connection::machines::MachineId, welcome_id: String) -> String {
    if *id == minicode_connection::machines::MachineId::local() {
        welcome_id
    } else {
        id.0.clone()
    }
}

fn saved_names(raw: Option<&str>) -> BTreeMap<String, SavedName> {
    let value: serde_json::Value = raw
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, value)| {
            value.as_object()?;
            Some((
                id.clone(),
                SavedName {
                    identity_name: value["identityName"].as_str().map(str::to_owned),
                    host_name: value["hostName"].as_str().map(str::to_owned),
                    icon: value["icon"].as_str().map(str::to_owned),
                },
            ))
        })
        .collect()
}

pub(crate) fn presentation(
    machine: &crate::machine::Machine,
    cx: &App,
) -> (String, Option<String>) {
    let id = match machine.status(cx) {
        Some(MachineStatus::Open { welcome, .. }) => {
            machine_key(&machine.id, welcome.environment_id)
        }
        _ => machine.id.0.clone(),
    };
    let saved = cx
        .try_global::<crate::settings::runtime::SettingsRuntime>()
        .map(|runtime| saved_names(runtime.store.borrow().get(KEY)))
        .unwrap_or_default();
    let name = saved.get(&id).cloned().unwrap_or_default();
    (
        name.label(
            if machine.id == minicode_connection::machines::MachineId::local() {
                crate::notice::THIS_COMPUTER
            } else {
                &id
            },
            true,
        ),
        name.icon,
    )
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedName {
    #[serde(skip_serializing_if = "Option::is_none")]
    identity_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

impl SavedName {
    fn label(&self, fallback: &str, prefer_host: bool) -> String {
        self.identity_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .or((!prefer_host && !fallback.is_empty()).then_some(fallback))
            .or(self.host_name.as_deref().filter(|name| !name.is_empty()))
            .unwrap_or(fallback)
            .to_owned()
    }
}

#[derive(Default)]
pub(super) struct Identities {
    saved: Option<BTreeMap<String, SavedName>>,
    active: HashMap<String, Followed>,
    generation: u64,
}

struct Followed {
    generation: u64,
    reopen: Rc<Cell<bool>>,
    _status: Task<()>,
    _description: Task<()>,
}

#[derive(Default)]
struct RetryDelay(u32);

impl RetryDelay {
    fn next(&mut self) -> Duration {
        self.0 = if self.0 == 0 { 2 } else { (self.0 * 2).min(60) };
        Duration::from_secs(u64::from(self.0))
    }
}

impl Workspace {
    pub(in crate::workspace) fn identity_name(
        &self,
        env: Option<&str>,
        fallback: &str,
        prefer_host: bool,
    ) -> String {
        let id = env.or(self.environment_id.as_deref());
        id.and_then(|id| self.machine_states.identities.saved.as_ref()?.get(id))
            .map_or_else(
                || fallback.to_owned(),
                |saved| saved.label(fallback, prefer_host),
            )
    }

    pub(in crate::workspace) fn identity_icon(&self, env: Option<&str>) -> Option<String> {
        let id = env.or(self.environment_id.as_deref())?;
        self.machine_states
            .identities
            .saved
            .as_ref()?
            .get(id)?
            .icon
            .clone()
    }

    fn remember_identity(
        &mut self,
        id: &str,
        generation: u64,
        change: impl FnOnce(&mut SavedName),
        cx: &mut Context<Self>,
    ) {
        if !self
            .machine_states
            .identities
            .active
            .get(id)
            .is_some_and(|entry| entry.generation == generation)
        {
            return;
        }
        let saved = self
            .machine_states
            .identities
            .saved
            .as_mut()
            .expect("loaded identity cache");
        let previous = saved.get(id).cloned().unwrap_or_default();
        let mut next = previous.clone();
        change(&mut next);
        if previous == next {
            return;
        }
        saved.insert(id.to_owned(), next);
        let raw = serde_json::to_string(saved).expect("machine names serialize");
        let result = match cx.try_global::<crate::settings::runtime::SettingsRuntime>() {
            Some(runtime) => runtime.store.borrow_mut().set(KEY, &raw),
            None => self.settings.set(KEY, &raw),
        };
        self.device_saved(result, cx);
        self.local_name = self
            .environment_id
            .as_deref()
            .map(|id| self.identity_name(Some(id), crate::notice::THIS_COMPUTER, true));
        self.sync_machine_choices(cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(in crate::workspace) fn sync_machine_identities(&mut self, cx: &mut Context<Self>) {
        if self.machine_states.identities.saved.is_none() {
            self.machine_states.identities.saved = Some(
                match cx.try_global::<crate::settings::runtime::SettingsRuntime>() {
                    Some(runtime) => saved_names(runtime.store.borrow().get(KEY)),
                    None => saved_names(self.settings.get(KEY)),
                },
            );
        }
        let wanted = std::iter::once(None)
            .chain(self.machine_states.shown.keys().cloned().map(Some))
            .filter_map(|env| {
                let machine = self.machine_of(env.as_deref())?;
                let Some(MachineStatus::Open { welcome, .. }) = machine.status(cx) else {
                    return None;
                };
                Some((machine_key(&machine.id, welcome.environment_id), machine))
            })
            .collect::<HashMap<_, _>>();
        self.machine_states
            .identities
            .active
            .retain(|id, _| wanted.contains_key(id));
        self.machine_states
            .disks
            .keep(&|machine| wanted.contains_key(machine));
        for (id, machine) in wanted {
            if self
                .machine_states
                .identities
                .active
                .get(&id)
                .is_some_and(|entry| !entry.reopen.get())
            {
                continue;
            }
            let previous = self.machine_states.identities.active.remove(&id);
            let generation = previous.as_ref().map_or_else(
                || {
                    self.machine_states.identities.generation += 1;
                    self.machine_states.identities.generation
                },
                |entry| entry.generation,
            );
            let reopen = Rc::new(Cell::new(false));
            let ended = reopen.clone();
            let subscribed = machine.subscribe::<BackendStatusTopic>(NoParams::default(), cx);
            let status_id = id.clone();
            let status = cx.spawn(async move |workspace, cx| {
                let Ok(mut feed) = subscribed else {
                    return;
                };
                while let Some(step) = feed.next().await {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            if workspace
                                .update(cx, |workspace, cx| {
                                    let (boot_id, storage) = (data.boot_id.clone(), data.storage);
                                    workspace.remember_identity(
                                        &status_id,
                                        generation,
                                        |saved| {
                                            saved.identity_name = data.name;
                                            saved.icon = data.icon;
                                        },
                                        cx,
                                    );
                                    if workspace
                                        .machine_states
                                        .identities
                                        .active
                                        .get(&status_id)
                                        .is_some_and(|entry| entry.generation == generation)
                                    {
                                        workspace.note_storage(&status_id, boot_id, storage, cx);
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Ok(Step::End { reason: minicode_connection::minicode_protocol::EndReason::EnvironmentOffline, .. }) => { ended.set(true); return; }
                        _ => return,
                    }
                }
            });
            let description_id = id.clone();
            let description = previous.map(|entry| entry._description).unwrap_or_else(|| {
                cx.spawn(async move |workspace, cx| {
                    let mut delay = RetryDelay::default();
                    loop {
                        let Ok(request) = workspace.update(cx, |_, cx| {
                            machine.request::<BackendDescribe>(NoParams::default(), cx)
                        }) else {
                            return;
                        };
                        match request.await {
                            Ok(description) => {
                                let _ = workspace.update(cx, |workspace, cx| {
                                    workspace.remember_identity(
                                        &description_id,
                                        generation,
                                        |saved| saved.host_name = Some(description.host_name),
                                        cx,
                                    )
                                });
                                return;
                            }
                            Err(_) => cx.background_executor().timer(delay.next()).await,
                        }
                    }
                })
            });
            self.machine_states.identities.active.insert(
                id,
                Followed {
                    generation,
                    reopen,
                    _status: status,
                    _description: description,
                },
            );
        }
        self.local_name = self
            .environment_id
            .as_deref()
            .map(|id| self.identity_name(Some(id), crate::notice::THIS_COMPUTER, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::TestAppContext;
    use minicode_connection::minicode_protocol::backend::{
        BackendIdentityParams, BackendIdentitySet,
    };

    #[test]
    fn an_ssh_bridge_never_uses_its_local_transport_welcome_as_the_remote_identity() {
        use minicode_connection::machines::MachineId;
        assert_eq!(
            machine_key(&MachineId::local(), "local-env".into()),
            "local-env"
        );
        assert_eq!(
            machine_key(&MachineId("remote-env".into()), "local-env".into()),
            "remote-env"
        );
        assert_eq!(
            machine_key(&MachineId("paired-env".into()), "paired-env".into()),
            "paired-env"
        );
    }

    #[gpui::test]
    fn jobs_labels_use_the_saved_ssh_identity_and_find_peer_only_machines(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let (services, _) = fixture.services(cx);
        services.peers.update(cx, |peers, cx| {
            peers.rows.push(minicode_connection::peers::Peer {
                device_id: "synthetic-peer-device".into(),
                environment_id: "synthetic-peer-only".into(),
                name: "Paired device".into(),
                base_url: "https://synthetic.invalid".into(),
                state: "paired".into(),
            });
            cx.notify();
        });
        fixture.workspace().update(cx, |workspace, cx| {
            workspace.machine_rows.push(
                serde_json::from_value(serde_json::json!({
                    "id": "synthetic-ssh-entry",
                    "environmentId": "synthetic-ssh",
                    "name": "SSH alias",
                    "ssh": { "target": "synthetic@invalid" },
                    "target": "linux-x64",
                    "createdAt": 0,
                    "connection": "offline"
                }))
                .expect("synthetic SSH machine"),
            );
            workspace.machine_states.identities.saved = Some(saved_names(Some(
                r#"{"synthetic-ssh":{"identityName":"Named SSH host"},"synthetic-peer-only":{"hostName":"peer.local"}}"#,
            )));
            assert_eq!(
                workspace.jobs_machine_identity(Some("synthetic-ssh"), cx).0.as_deref(),
                Some("Named SSH host"),
            );
            assert_eq!(
                workspace.jobs_machine_identity(Some("synthetic-peer-only"), cx).0.as_deref(),
                Some("peer.local"),
            );
        });
    }

    #[gpui::test]
    fn a_live_machine_identity_updates_the_rail_and_the_device_cache(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let faults = fixture.faults();
        until(cx, "local machine host name read", |cx| {
            fixture.workspace().read(cx).local_name.is_some()
        });
        faults.call::<BackendIdentitySet>(BackendIdentityParams {
            name: Some("My synthetic machine".into()),
            icon: Some("rocket".into()),
            ..Default::default()
        });
        until(cx, "live machine name and icon", |cx| {
            let workspace = fixture.workspace().read(cx);
            workspace.local_name() == "My synthetic machine"
                && workspace.identity_icon(None).as_deref() == Some("rocket")
        });
        fixture.workspace().read_with(cx, |workspace, cx| {
            let runtime = cx.global::<crate::settings::runtime::SettingsRuntime>();
            let store = runtime.store.borrow();
            let values = saved_names(store.get(KEY));
            let saved = &values[workspace
                .environment_id
                .as_deref()
                .expect("valid synthetic fixture")];
            assert_eq!(saved.icon.as_deref(), Some("rocket"));
            assert!(saved.host_name.is_some());
        });
        fixture.workspace().update(cx, |workspace, cx| {
            let id = workspace
                .environment_id
                .clone()
                .expect("valid synthetic fixture");
            let generation = workspace.machine_states.identities.active[&id].generation;
            workspace.remember_identity(
                &id,
                generation + 1,
                |saved| saved.identity_name = Some("late obsolete result".into()),
                cx,
            );
            assert_eq!(workspace.local_name(), "My synthetic machine");
        });
        faults.call::<BackendIdentitySet>(BackendIdentityParams {
            clear_name: true,
            clear_icon: true,
            ..Default::default()
        });
        until(cx, "cleared identity falls back to host name", |cx| {
            let workspace = fixture.workspace().read(cx);
            workspace.local_name() != "My synthetic machine"
                && workspace.identity_icon(None).is_none()
        });
        let name = fixture
            .workspace()
            .read_with(cx, |workspace, _| workspace.local_name());
        cx.update(|cx| fixture.machine.forget(cx));
        cx.run_until_parked();
        fixture.workspace().read_with(cx, |workspace, _| {
            assert!(workspace.machine_states.identities.active.is_empty());
            assert_eq!(workspace.local_name(), name);
        });
    }

    #[gpui::test]
    fn an_offline_ended_identity_topic_reopens_on_the_next_machine_publish(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        until(cx, "identity snapshot is held", |cx| {
            fixture
                .workspace()
                .read(cx)
                .machine_states
                .identities
                .saved
                .as_ref()
                .is_some_and(|names| names.values().any(|name| name.host_name.is_some()))
        });
        let faults = fixture.faults();
        faults.send(serde_json::json!({"action":"end","topic":"backend.status","end":"environment_offline","error":{"code":"unavailable","message":"Bridge briefly closed","uncertain":false,"retryable":true}}));
        until(cx, "offline topic end arrives", |cx| {
            fixture
                .workspace()
                .read(cx)
                .machine_states
                .identities
                .active
                .values()
                .any(|entry| entry.reopen.get())
        });
        fixture
            .workspace()
            .update(cx, |workspace, cx| workspace.sync_machine_states(cx));
        faults.call::<BackendIdentitySet>(BackendIdentityParams {
            name: Some("After transient topic end".into()),
            ..Default::default()
        });
        until(
            cx,
            "identity subscription recovers without a socket replacement",
            |cx| fixture.workspace().read(cx).local_name() == "After transient topic end",
        );
    }

    #[test]
    fn description_failures_back_off_from_two_seconds_to_one_minute_without_waiting() {
        let mut retry = RetryDelay::default();
        assert_eq!(
            (0..9).map(|_| retry.next().as_secs()).collect::<Vec<_>>(),
            [2, 4, 8, 16, 32, 60, 60, 60, 60]
        );
    }

    #[test]
    fn cached_identity_keeps_host_name_when_the_status_clears_name_and_icon() {
        let mut saved: SavedName = serde_json::from_str(
            r#"{"identityName":"Atlas","hostName":"atlas.local","icon":"rocket"}"#,
        )
        .expect("valid synthetic fixture");
        assert_eq!(saved.label("SSH alias", false), "Atlas");
        saved.identity_name = None;
        saved.icon = None;
        assert_eq!(saved.label("SSH alias", false), "SSH alias");
        assert_eq!(saved.label("Paired alias", true), "atlas.local");
        assert_eq!(
            serde_json::to_value(saved).expect("valid synthetic fixture"),
            serde_json::json!({"hostName":"atlas.local"})
        );
    }

    #[test]
    fn one_invalid_saved_name_does_not_erase_other_machines_or_valid_fields() {
        let names = saved_names(Some(
            r#"{"good":{"identityName":"Atlas","hostName":7,"icon":"rocket"},"bad":false}"#,
        ));
        assert_eq!(names.len(), 1);
        assert_eq!(names["good"].label("fallback", false), "Atlas");
        assert_eq!(names["good"].icon.as_deref(), Some("rocket"));
        assert!(saved_names(Some("[]")).is_empty());
    }
}
