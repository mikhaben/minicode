use super::super::{
    Feed, Machine, MachineConnection, ProjectsTopic, ProjectsTopicParams, Remote, Source,
};
use super::*;
use minicode_connection::machines::MachineId;
use minicode_connection::peers::Peer;

impl Workspace {
    pub(super) fn peers(&self, cx: &App) -> Vec<Peer> {
        cx.try_global::<crate::machine_services::MachineServices>()
            .map(|services| services.peers.read(cx).rows.clone())
            .unwrap_or_default()
    }

    pub(in crate::workspace) fn follow_peers(&mut self, cx: &mut Context<Self>) {
        if let Some(services) = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned()
        {
            self.machine_states._service_changed =
                Some(cx.observe(&services.local, |_, _, cx| cx.notify()));
            self.machine_states._peers_changed =
                Some(cx.observe(&services.peers, |workspace, peers, cx| {
                    workspace.remote_lists.peers_listed = peers.read(cx).loaded;
                    workspace.sync_remote_routes(cx);
                    workspace.sync_machine_states(cx);
                }));
            let peers = services.peers.read(cx);
            self.remote_lists.peers_listed = peers.loaded;
            self.sync_remote_routes(cx);
            self.sync_machine_states(cx);
        }
    }

    pub(in crate::workspace) fn sync_remote_routes(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.machine.clone() else {
            return;
        };
        let peers = self.peers(cx);
        let mut wanted = peers
            .iter()
            .filter(|peer| {
                peer.paired()
                    && matches!(
                        local.machines.read(cx).status(&peer.machine()),
                        Some(minicode_connection::link::MachineStatus::Open { .. })
                    )
            })
            .map(|peer| (peer.environment_id.clone(), false))
            .collect::<HashMap<_, _>>();
        for row in &self.machine_rows {
            if row.connection == MachineConnection::Connected
                && !peers
                    .iter()
                    .any(|peer| peer.environment_id == row.environment_id)
            {
                wanted.entry(row.environment_id.clone()).or_insert(true);
            }
        }
        let gone = self
            .remotes
            .iter()
            .filter(|(env, remote)| {
                let bridged = remote
                    .machine
                    .machines
                    .read(cx)
                    .bridged(&remote.machine.id)
                    .is_some();
                wanted.get(*env).is_none_or(|next| *next != bridged)
            })
            .map(|(env, _)| env.clone())
            .collect::<Vec<_>>();
        for env in gone {
            if let Some(remote) = self.remotes.remove(&env)
                && remote
                    .machine
                    .machines
                    .read(cx)
                    .bridged(&remote.machine.id)
                    .is_some()
            {
                remote.machine.forget(cx);
            }
            self.project_feeds
                .retain(|id, _| crate::scope::unscoped(id).0.as_deref() != Some(env.as_str()));
            self.remote_lists.live.remove(&env);
        }
        for (env, bridged) in wanted {
            if self.remotes.contains_key(&env) {
                continue;
            }
            let machine = if bridged {
                let Ok(machine) = local.bridged(&env, cx) else {
                    continue;
                };
                machine
            } else {
                Machine {
                    machines: local.machines.clone(),
                    id: MachineId(env.clone()),
                }
            };
            let projects = self.follow::<ProjectsTopic>(
                &machine,
                Source::Projects,
                env.clone(),
                ProjectsTopicParams::default(),
                |env, step| Feed::Projects {
                    env: Some(env),
                    step,
                },
                cx,
            );
            self.remotes.insert(
                env.clone(),
                Remote {
                    machine,
                    _projects: Some(projects),
                },
            );
            self.read_machines_views_again(&env, cx);
        }
        self.sync_remote_lists(&peers, cx);
        self.sync_reservations(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::fake_service::FakeService;
    use minicode_connection::link::{ConnectInfo, MachineStatus};
    use minicode_connection::local::{LocalHost, LocalPolicy};
    use minicode_connection::machines::Machines;
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::peers::{PeerIdentity, PeerPorts};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    struct ControlledPeer {
        info: ConnectInfo,
        open: AtomicBool,
    }

    impl minicode_connection::link::ConnectInfoSource for ControlledPeer {
        fn connect_info(&self) -> minicode_connection::link::InfoFuture {
            if self.open.load(Ordering::SeqCst) {
                self.info.connect_info()
            } else {
                Box::pin(async {
                    Err(minicode_connection::link::InfoError::Unavailable(
                        "Synthetic peer is offline".into(),
                    ))
                })
            }
        }
    }

    #[gpui::test]
    async fn a_paired_machine_has_its_own_workspace_route_and_survives_the_hubs_outage(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("isolated peer workspace");
        let runtime = minicode_connection::runtime().expect("mock runtime");
        let (options, frames) = crate::support::flow::observed(crate::app::client_options());
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        let fake = FakeService::default();
        cx.update(|cx| {
            crate::settings::runtime::init(root.path(), cx);
            crate::machine_services::start(
                &machines,
                LocalHost::new(
                    fake.ports(root.path(), true, false),
                    LocalPolicy::InstallOnConnect,
                    runtime.handle().clone(),
                ),
                PeerPorts {
                    store: PeerStore::new(
                        root.path().join("peers.json"),
                        Box::new(MemorySecrets::default()),
                    ),
                    key: DeviceKey::new(root.path().join("device-key")),
                    app: "minicode",
                },
                PeerIdentity {
                    name: "Synthetic desktop".into(),
                    icon: None,
                    updated_at: 0,
                },
                runtime.handle().clone(),
                cx,
            );
        });
        let peers = cx.read(|cx| {
            cx.global::<crate::machine_services::MachineServices>()
                .peers
                .clone()
        });
        let (sent, received) = tokio::sync::oneshot::channel();
        let mut sent = Some(sent);
        let _loaded = cx.update(|cx| {
            cx.observe(&peers, move |_, _| {
                if let Some(sent) = sent.take() {
                    let _ = sent.send(());
                }
            })
        });
        runtime
            .spawn(async move { tokio::time::timeout(Duration::from_secs(10), received).await })
            .await
            .expect("initialization task")
            .expect("peer initialization deadline")
            .expect("peer list published");
        let server = crate::support::serve("demo");
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let local = cx.update(|cx| Machine::local(machines.clone(), source.clone(), cx));
        let workspace = cx.new(|cx| {
            Workspace::new(
                Some(local.clone()),
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        });
        let id = MachineId("mock-remote".into());
        let peer_source = Arc::new(ControlledPeer {
            info: source.as_ref().clone(),
            open: AtomicBool::new(false),
        });
        machines.update(cx, |machines, cx| {
            machines.time_retries(Arc::new(minicode_connection::link::HeldRetries::default()));
            machines.connect(id.clone(), peer_source.clone(), cx);
        });
        peers.update(cx, |peers, cx| {
            peers.rows.push(Peer {
                device_id: "synthetic-peer".into(),
                environment_id: id.0.clone(),
                name: "Independent peer".into(),
                base_url: "https://synthetic.invalid".into(),
                state: "paired".into(),
            });
            cx.notify();
        });
        crate::settings::flow_tests::until(cx, "the offline peer has no project route", |cx| {
            matches!(
                machines.read(cx).status(&id),
                Some(MachineStatus::Reconnecting { .. })
            )
        });
        workspace.update(cx, |workspace, cx| {
            let mut rows = workspace.machine_rows.clone();
            rows.push(serde_json::from_value(serde_json::json!({
                "id":"also-ssh", "name":"Also reachable through SSH", "environmentId":"mock-remote",
                "ssh":{"target":"synthetic@invalid"}, "target":"linux-x64", "createdAt":0,
                "connection":"connected"
            })).expect("an SSH record for the paired machine"));
            workspace.set_machines(rows, cx);
            assert!(
                machines.read(cx).bridged(&id).is_none(),
                "a saved paired route takes precedence even while its socket is offline"
            );
        });
        workspace.read_with(cx, |workspace, _| {
            assert!(workspace.machine_of(Some(&id.0)).is_none())
        });
        peer_source.open.store(true, Ordering::SeqCst);
        workspace.update(cx, |workspace, cx| {
            assert!(workspace.retry_paired_machine(&id.0, cx))
        });
        crate::settings::flow_tests::until(cx, "peer route and projects arrive", |cx| {
            workspace.read(cx).machine_of(Some(&id.0)).is_some()
                && workspace.read(cx).machine_open(&id.0)
                && workspace
                    .read(cx)
                    .sessions
                    .projects()
                    .iter()
                    .any(|project| project.env.as_deref() == Some(&id.0))
        });
        workspace.read_with(cx, |workspace, cx| {
            let routed = workspace.machine_of(Some(&id.0)).expect("direct route");
            assert_eq!(routed.id, id);
            assert!(
                machines.read(cx).bridged(&id).is_none(),
                "a direct socket must never be replaced by an SSH bridge"
            );
        });
        crate::settings::flow_tests::until(
            cx,
            "the paired machine reports its fixture hostname",
            |cx| {
                workspace
                    .read(cx)
                    .machine_choices_with_states(cx)
                    .iter()
                    .any(|choice| choice.env.as_deref() == Some(&id.0) && choice.name == "demo")
            },
        );
        workspace.update(cx, |workspace, cx| {
            workspace.shown_connection = ConnectionState::Offline(Default::default());
            workspace.sync_machine_states(cx);
            assert_eq!(
                workspace.shown_machine_state(&id.0),
                ConnectionState::Connected
            );
        });
        workspace.update(cx, |workspace, cx| {
            let rows = workspace
                .machine_rows
                .iter()
                .filter(|row| row.environment_id != id.0)
                .cloned()
                .collect();
            workspace.set_machines(rows, cx);
        });
        peers.update(cx, |peers, cx| {
            peers.rows.clear();
            cx.notify();
        });
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.machine_of(Some(&id.0)).is_none());
            assert!(
                matches!(
                    machines.read(cx).status(&id),
                    Some(MachineStatus::Open { .. })
                ),
                "the Peers owner, not Workspace, owns the socket"
            );
        });
        use minicode_connection::minicode_protocol::worktrees::{
            WorktreesCreate, WorktreesCreateParams, WorktreesRemove, WorktreesRemoveParams,
        };
        let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
        let project_id = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.is_none())
                .expect("local project")
                .id
                .clone()
        });
        let path = control
            .call::<WorktreesCreate>(WorktreesCreateParams {
                project_id,
                branch: "mc/peer-reservation".into(),
                base: Some("HEAD".into()),
                existing: None,
                cwd: None,
                app: None,
            })
            .worktree
            .path;
        control.send(serde_json::json!({ "action": "hold", "method": "client.respond" }));
        let project_id = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.is_none())
                .expect("local project")
                .id
                .clone()
        });
        let remove = cx.update(|cx| {
            local.request::<WorktreesRemove>(
                WorktreesRemoveParams {
                    project_id,
                    path: path.clone(),
                    force: Some(true),
                    keep_sessions: Some(true),
                    app: None,
                },
                cx,
            )
        });
        cx.spawn(async move |_| {
            let _ = remove.await;
        })
        .detach();
        crate::settings::flow_tests::until(cx, "the backend publishes its held removal", |cx| {
            workspace.read(cx).worktree_reservation(&path).is_some()
        });
        peers.update(cx, |peers, cx| {
            peers.rows.push(Peer {
                device_id: "synthetic-peer".into(),
                environment_id: id.0.clone(),
                name: "Independent peer".into(),
                base_url: "https://synthetic.invalid".into(),
                state: "paired".into(),
            });
            cx.notify();
        });
        let scoped = crate::scope::Scope {
            env: Some(id.0.clone()),
        }
        .path(&path);
        crate::settings::flow_tests::until(
            cx,
            "a newly listed already-open peer follows its held removal",
            |cx| workspace.read(cx).worktree_reservation(&scoped).is_some(),
        );
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.worktree_reservation(&scoped)),
            Some(scoped.clone())
        );
        workspace.update(cx, |workspace, cx| {
            let mut rows = workspace.machine_rows.clone();
            rows.push(serde_json::from_value(serde_json::json!({ "id":"peer-now-ssh", "name":"SSH fallback", "environmentId":"mock-remote", "ssh":{"target":"synthetic@invalid"}, "target":"linux-x64", "createdAt":0, "connection":"connected" })).expect("SSH fallback"));
            workspace.set_machines(rows, cx);
        });
        peers.update(cx, |peers, cx| {
            peers.rows.clear();
            cx.notify();
        });
        crate::settings::flow_tests::until(
            cx,
            "a peer-to-SSH route change replaces the reservation follow",
            |_| {
                frames
                    .frames
                    .lock()
                    .expect("wire frames")
                    .iter()
                    .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                    .any(|frame| {
                        frame["topic"] == "worktrees.reservations" && frame["env"] == "mock-remote"
                    })
            },
        );
        control.send(serde_json::json!({ "action": "release", "method": "client.respond" }));
        crate::settings::flow_tests::until(cx, "the peer releases its removal hold", |cx| {
            workspace.read(cx).worktree_reservation(&scoped).is_none()
        });
    }
}
