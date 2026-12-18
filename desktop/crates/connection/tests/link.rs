mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use minicode_connection::link::{
    CommandError, ConnectInfo, ConnectRefusal, HeldSessions, InfoError, InfoFuture, Link,
    MachineStatus, RefusalReason,
};
use minicode_connection::loopback_port;
use minicode_connection::minicode_client::{ClientOptions, Step};
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::remote::MachinesTopic;
use minicode_connection::minicode_protocol::sessions::{
    CommandReceipt, HostSessionSummary, ProjectsList, ProjectsListParams, SessionCreateParams,
    SessionDeleteParams, SessionUpdateParams, SessionsCreate, SessionsDelete, SessionsListEvent,
    SessionsListParams, SessionsListSnapshot, SessionsListTopic, SessionsUpdate,
};
use serde_json::json;
use support::flow::{WAIT, observed, until_failed, until_frames, until_open, until_sent};
use support::mock_fault::MockFault;
use support::proxy::Proxy;
use support::{options, serve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const MOCK_LOCAL: &str = "mock-local";
const MOCK_ENV_B: &str = "mock-env-b";
const MOCK_REMOTE: &str = "mock-remote";

async fn first_session(link: &Link) -> (String, HostSessionSummary) {
    let projects = timeout(
        WAIT,
        link.request::<ProjectsList>(ProjectsListParams::default()),
    )
    .await
    .expect("projects.list answers")
    .expect("projects.list");
    let project = projects
        .first()
        .expect("the demo scenario has a project")
        .id
        .clone();
    let mut list = link
        .subscribe::<SessionsListTopic>(list_params(&project))
        .expect("subscribe");
    match next(&mut list).await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(rows),
            ..
        } => (project, rows.into_iter().next().expect("a demo session")),
        other => panic!("expected a sessions.list snapshot, got {other:?}"),
    }
}

fn list_params(project_id: &str) -> SessionsListParams {
    SessionsListParams {
        project_id: project_id.to_owned(),
        accept_unchanged: None,
        filter: None,
        app: None,
        known: None,
    }
}

fn rename(project_id: &str, session_id: &str, title: &str) -> SessionUpdateParams {
    serde_json::from_value(
        json!({ "projectId": project_id, "sessionId": session_id, "title": title }),
    )
    .expect("update params")
}

async fn next(
    subscription: &mut minicode_connection::link::LinkSubscription<SessionsListTopic>,
) -> Step<SessionsListTopic> {
    timeout(WAIT, subscription.next())
        .await
        .expect("a step arrives")
        .expect("the subscription goes on")
        .expect("the step decodes")
}

fn mock_link(proxy: &Proxy, ticket: &str, options: ClientOptions) -> Link {
    let info = ConnectInfo {
        url: proxy.url(),
        ticket: ticket.to_owned(),
    };
    Link::spawn(&Handle::current(), Arc::new(info), options)
}

fn list_opens(sent: &support::flow::Sent, project: &str) -> Vec<serde_json::Value> {
    sent.frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| {
            frame["topic"] == "sessions.list" && frame["params"]["projectId"] == project
        })
        .collect()
}

fn known_ids(open: &serde_json::Value) -> Option<Vec<String>> {
    open["params"]["known"].as_array().map(|known| {
        let mut ids = known
            .iter()
            .map(|held| held["id"].as_str().expect("a known id").to_owned())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    })
}

struct EnvSwitchProxy {
    port: u16,
    use_env_b: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
    accept: JoinHandle<()>,
}

impl EnvSwitchProxy {
    async fn start(upstream: u16) -> EnvSwitchProxy {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind env-switch proxy");
        let port = listener.local_addr().expect("env-switch proxy addr").port();
        let use_env_b = Arc::new(AtomicBool::new(false));
        let connections: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let accept = tokio::spawn({
            let (use_env_b, connections) = (use_env_b.clone(), connections.clone());
            async move {
                while let Ok((client, _)) = listener.accept().await {
                    client.set_nodelay(true).expect("client TCP_NODELAY");
                    let Ok(server) = TcpStream::connect(("127.0.0.1", upstream)).await else {
                        continue;
                    };
                    server.set_nodelay(true).expect("upstream TCP_NODELAY");
                    let rewrite = use_env_b.load(Ordering::SeqCst);
                    let task = tokio::spawn(pipe_with_env_rewrite(client, server, rewrite));
                    connections.lock().await.push(task);
                }
            }
        });
        EnvSwitchProxy {
            port,
            use_env_b,
            connections,
            accept,
        }
    }

    fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/ws", self.port)
    }

    fn switch_to_env_b(&self, enabled: bool) {
        self.use_env_b.store(enabled, Ordering::SeqCst);
    }

    async fn sever(&self) {
        for task in self.connections.lock().await.drain(..) {
            task.abort();
        }
    }
}

impl Drop for EnvSwitchProxy {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

fn trailing_prefix_len(bytes: &[u8], needle: &[u8]) -> usize {
    let max = bytes.len().min(needle.len().saturating_sub(1));
    for len in (1..=max).rev() {
        if bytes.ends_with(&needle[..len]) {
            return len;
        }
    }
    0
}

fn rewrite_same_len(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    let mut index = 0;
    while index + from.len() <= bytes.len() {
        if &bytes[index..index + from.len()] == from {
            bytes[index..index + from.len()].copy_from_slice(to);
            index += from.len();
        } else {
            index += 1;
        }
    }
}

async fn pipe_with_env_rewrite(client: TcpStream, server: TcpStream, rewrite: bool) {
    let (mut client_read, mut client_write) = client.into_split();
    let (mut server_read, mut server_write) = server.into_split();
    let upward = async {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(read) = client_read.read(&mut buffer).await {
            if read == 0 || server_write.write_all(&buffer[..read]).await.is_err() {
                return;
            }
        }
    };
    let downward = async {
        let mut buffer = vec![0; 64 * 1024];
        let mut pending = Vec::new();
        while let Ok(read) = server_read.read(&mut buffer).await {
            if read == 0 {
                if !pending.is_empty() {
                    let _ = client_write.write_all(&pending).await;
                }
                return;
            }
            if !rewrite {
                if client_write.write_all(&buffer[..read]).await.is_err() {
                    return;
                }
                continue;
            }
            pending.extend_from_slice(&buffer[..read]);
            rewrite_same_len(&mut pending, MOCK_LOCAL.as_bytes(), MOCK_ENV_B.as_bytes());
            let keep = trailing_prefix_len(&pending, MOCK_LOCAL.as_bytes());
            let flush = pending.len() - keep;
            if flush > 0 && client_write.write_all(&pending[..flush]).await.is_err() {
                return;
            }
            pending.drain(..flush);
        }
    };
    tokio::select! {
        () = upward => {}
        () = downward => {}
    }
}

async fn until_open_env(link: &Link, expected_env: &str) -> String {
    timeout(WAIT, async {
        let mut seen = link.status();
        loop {
            match &seen {
                MachineStatus::Open { welcome } if welcome.environment_id == expected_env => {
                    return welcome.build.clone();
                }
                MachineStatus::Failed { reason, message } => {
                    panic!("the link failed ({reason}): {message}");
                }
                _ => seen = link.status_changed(&seen).await,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("link did not open on {expected_env}: {:?}", link.status()))
}

struct Refusing(RefusalReason);

impl minicode_connection::link::ConnectInfoSource for Refusing {
    fn connect_info(&self) -> InfoFuture {
        let refusal = ConnectRefusal {
            reason: self.0,
            message: "the local backend speaks a newer protocol".into(),
        };
        Box::pin(async move { Err(InfoError::Refused(refusal)) })
    }
}

struct RefusingUntilUpdated {
    updated: AtomicBool,
    info: ConnectInfo,
}

impl minicode_connection::link::ConnectInfoSource for RefusingUntilUpdated {
    fn connect_info(&self) -> InfoFuture {
        if self.updated.load(Ordering::SeqCst) {
            let info = self.info.clone();
            return Box::pin(async move { Ok(info) });
        }
        Refusing(RefusalReason::AppOutdated).connect_info()
    }
}

mod connection {
    mod link {
        use super::super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_dropped_connection_redials_and_resumes_from_the_last_cursor() {
            let server = serve("demo");
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let (options, sent) = observed(options());
            let link = mock_link(&proxy, &server.ticket, options);
            let (project, session) = first_session(&link).await;
            let mut list = link
                .subscribe::<SessionsListTopic>(list_params(&project))
                .expect("subscribe");
            let cursor = match next(&mut list).await {
                Step::Snapshot { cursor, .. } => cursor,
                other => panic!("expected a snapshot, got {other:?}"),
            };

            proxy.sever().await;
            let mut seen = link.status();
            seen = timeout(WAIT, link.status_changed(&seen))
                .await
                .expect("status moves");
            assert!(
                matches!(seen, MachineStatus::Reconnecting { attempt: 1, .. }),
                "{seen:?}"
            );
            until_open(&link).await;

            assert!(
                matches!(next(&mut list).await, Step::Snapshot { .. }),
                "a resubscription answers with a snapshot"
            );
            let resumed = sent
                .frames
                .lock()
                .expect("sent frames")
                .iter()
                .rfind(|frame| frame.contains("\"sessions.list\"") && frame.contains(&project))
                .cloned()
                .expect("a resubscription frame");
            assert!(
                resumed.contains(&format!("\"cursor\":\"{cursor}\"")),
                "{resumed}"
            );

            timeout(
                WAIT,
                link.request::<SessionsUpdate>(rename(
                    &project,
                    &session.id,
                    "Renamed after redial",
                )),
            )
            .await
            .expect("the rename answers")
            .expect("rename");
            match next(&mut list).await {
                Step::Event {
                    data: SessionsListEvent::Upsert { session: row },
                    ..
                } => assert_eq!(
                    (row.id.as_str(), row.title.as_str()),
                    (session.id.as_str(), "Renamed after redial")
                ),
                other => panic!("expected the rename as an event, got {other:?}"),
            }
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_command_in_flight_at_a_drop_is_uncertain_until_retried() {
            let server = serve("demo");
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let (options, sent) = observed(options());
            let link = mock_link(&proxy, &server.ticket, options);
            let (project, session) = first_session(&link).await;

            proxy.hold_answers(true);
            let sending = tokio::spawn({
                let (link, project, id) = (link.clone(), project.clone(), session.id.clone());
                async move {
                    link.request::<SessionsUpdate>(rename(&project, &id, "Lost answer"))
                        .await
                }
            });
            until_sent(&sent, "\"commandId\"").await;
            proxy.sever().await;
            proxy.hold_answers(false);
            let command_id = match timeout(WAIT, sending)
                .await
                .expect("the command settles")
                .expect("joined")
            {
                Err(CommandError::Uncertain { command_id }) => command_id,
                other => panic!("expected an uncertain command, got {other:?}"),
            };
            let uncertain = link.uncertain();
            assert_eq!(uncertain.len(), 1);
            assert_eq!(
                (
                    uncertain[0].command_id.as_str(),
                    uncertain[0].method.as_str()
                ),
                (command_id.as_str(), "sessions.update")
            );

            until_open(&link).await;
            let retried = timeout(WAIT, link.retry::<SessionsUpdate>(&command_id))
                .await
                .expect("the retry answers")
                .expect("retry");
            assert_eq!(retried.session.title, "Lost answer");
            assert!(link.uncertain().is_empty());
            assert!(matches!(
                link.retry::<SessionsUpdate>(&command_id).await,
                Err(CommandError::NotUncertain(_))
            ));
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_bridged_link_reaches_the_mock_remote_and_retries_there() {
            let server = serve("demo");
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let (options, sent) = observed(options());
            let link = mock_link(&proxy, &server.ticket, options);
            let remote = link.bridged(MOCK_REMOTE);
            let project_ids = |link: Link| async move {
                timeout(
                    WAIT,
                    link.request::<ProjectsList>(ProjectsListParams::default()),
                )
                .await
                .expect("projects.list answers")
                .expect("projects.list")
                .into_iter()
                .map(|project| project.id)
                .collect::<Vec<_>>()
            };
            let local_projects = project_ids(link.clone()).await;
            let remote_projects = project_ids(remote.clone()).await;
            assert!(!remote_projects.is_empty());
            assert!(
                remote_projects
                    .iter()
                    .all(|id| !local_projects.contains(id)),
                "local {local_projects:?}, remote {remote_projects:?}"
            );
            assert!(
                sent.frames
                    .lock()
                    .expect("sent frames")
                    .iter()
                    .any(|frame| {
                        frame.contains("\"projects.list\"")
                            && frame.contains(&format!("\"env\":\"{MOCK_REMOTE}\""))
                    })
            );

            let (project, session) = first_session(&remote).await;
            assert!(remote_projects.contains(&project));
            proxy.hold_answers(true);
            let sending = tokio::spawn({
                let (remote, project, id) = (remote.clone(), project.clone(), session.id.clone());
                async move {
                    remote
                        .request::<SessionsUpdate>(rename(&project, &id, "Renamed on the remote"))
                        .await
                }
            });
            until_sent(&sent, "Renamed on the remote").await;
            proxy.sever().await;
            proxy.hold_answers(false);
            let command_id = match timeout(WAIT, sending)
                .await
                .expect("the command settles")
                .expect("joined")
            {
                Err(CommandError::Uncertain { command_id }) => command_id,
                other => panic!("expected an uncertain command, got {other:?}"),
            };
            assert!(link.uncertain().is_empty(), "the local machine has none");
            let uncertain = remote.uncertain();
            assert_eq!(uncertain.len(), 1);
            assert_eq!(uncertain[0].env.as_deref(), Some(MOCK_REMOTE));

            until_open(&link).await;
            let retried = timeout(WAIT, link.retry::<SessionsUpdate>(&command_id))
                .await
                .expect("the retry answers")
                .expect("the retry reaches the remote");
            assert_eq!(retried.session.title, "Renamed on the remote");
            let mut list = remote
                .subscribe::<SessionsListTopic>(list_params(&project))
                .expect("subscribe");
            match next(&mut list).await {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    ..
                } => assert!(
                    rows.iter()
                        .any(|row| row.id == session.id && row.title == "Renamed on the remote")
                ),
                other => panic!("expected a sessions.list snapshot, got {other:?}"),
            }
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_list_follow_reopens_naming_the_rows_it_holds_at_the_reopen() {
            let server = serve("demo");
            let port = loopback_port(&server.url).expect("mock port");
            let proxy = Proxy::start(port).await;
            let (options, sent) = observed(options());
            let link = mock_link(&proxy, &server.ticket, options);
            let control = Link::spawn(
                &Handle::current(),
                Arc::new(ConnectInfo {
                    url: server.url.clone(),
                    ticket: server.ticket.clone(),
                }),
                support::options(),
            );
            let (project, _) = first_session(&link).await;
            let mut list =
                link.subscribe_reopening(HeldSessions::default().reopening(list_params(&project)));
            let mut rows = match next(&mut list).await {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    ..
                } => rows.into_iter().map(|row| row.id).collect::<Vec<_>>(),
                other => panic!("expected the first list, got {other:?}"),
            };
            assert_eq!(known_ids(&list_opens(&sent, &project)[1]), None);
            let created: CommandReceipt = timeout(
                WAIT,
                control.request::<SessionsCreate>(
                    serde_json::from_value::<SessionCreateParams>(json!({
                        "projectId": project, "harness": "claude",
                        "model": "claude:sonnet-5", "runtimeMode": "supervised",
                    }))
                    .expect("create params"),
                ),
            )
            .await
            .expect("sessions.create answers")
            .expect("sessions.create");
            loop {
                if let Step::Event {
                    data: SessionsListEvent::Upsert { session },
                    ..
                } = next(&mut list).await
                    && session.id == created.session_id
                {
                    break;
                }
            }
            let closed = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a port to refuse")
                .local_addr()
                .expect("its address")
                .port();
            proxy.point_at(closed);
            proxy.sever().await;
            timeout(
                WAIT,
                control.request::<SessionsDelete>(SessionDeleteParams {
                    project_id: project.clone(),
                    session_id: created.session_id.clone(),
                    app: None,
                }),
            )
            .await
            .expect("sessions.delete answers")
            .expect("sessions.delete");
            proxy.point_at(port);
            let listed = match next(&mut list).await {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    ..
                } => rows,
                other => panic!("expected the reopened list, got {other:?}"),
            };
            assert!(
                listed.iter().all(|row| row.id != created.session_id),
                "the session deleted while the link was down is gone after the reopen"
            );
            let opens = list_opens(&sent, &project);
            assert_eq!(
                opens.len(),
                3,
                "first_session's list, then this follow's two opens: {opens:?}"
            );
            rows.push(created.session_id.clone());
            rows.sort();
            assert_eq!(
                known_ids(&opens[2]),
                Some(rows),
                "the reopen names every row held then, the live-event row included"
            );
            link.close();
            control.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_bridged_list_follow_sends_known_only_for_its_machines_current_build() {
            let server = serve("demo");
            let (options, sent) = observed(options());
            let link = Link::spawn(
                &Handle::current(),
                Arc::new(ConnectInfo {
                    url: server.url.clone(),
                    ticket: server.ticket.clone(),
                }),
                options,
            );
            let mut machines = link
                .subscribe::<MachinesTopic>(NoParams {})
                .expect("machine index");
            let build = match timeout(WAIT, machines.next())
                .await
                .expect("machine snapshot")
                .expect("a step")
                .expect("decoded")
            {
                Step::Snapshot { data, .. } => data
                    .into_iter()
                    .find(|machine| machine.environment_id == MOCK_REMOTE)
                    .and_then(|machine| machine.build)
                    .expect("the connected remote lists its build"),
                other => panic!("expected the machine list, got {other:?}"),
            };
            let remote = link.bridged(MOCK_REMOTE);
            let project = timeout(
                WAIT,
                remote.request::<ProjectsList>(ProjectsListParams::default()),
            )
            .await
            .expect("projects.list answers")
            .expect("projects.list")
            .first()
            .expect("the remote has a project")
            .id
            .clone();
            let held = [("held-row".to_owned(), 1)];
            for (rows_from, sends_known) in [("an-earlier-build".to_owned(), false), (build, true)]
            {
                let mut list = remote.subscribe_reopening(
                    HeldSessions::seeded(
                        Some(MOCK_REMOTE.to_owned()),
                        Some(rows_from.clone()),
                        held.clone(),
                    )
                    .reopening(list_params(&project)),
                );
                assert!(matches!(next(&mut list).await, Step::Snapshot { .. }));
                let open = list_opens(&sent, &project)
                    .pop()
                    .expect("the bridged list open");
                assert_eq!(open["env"], MOCK_REMOTE);
                assert_eq!(
                    known_ids(&open).is_some(),
                    sends_known,
                    "rows from build {rows_from}: {open}"
                );
            }
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_wrong_ticket_fails_unpaired_and_never_redials() {
            let server = serve("demo");
            let proxy = Proxy::start(loopback_port(&server.url).expect("mock port")).await;
            let link = mock_link(&proxy, &format!("{}0", server.ticket), options());
            let (reason, _) = until_failed(&link).await;
            assert_eq!(reason, "unpaired");
            assert!(matches!(
                link.request::<ProjectsList>(ProjectsListParams::default()).await,
                Err(CommandError::Failed { reason, .. }) if reason == "unpaired"
            ));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_refused_connect_info_fails_with_its_reason() {
            let link = Link::spawn(
                &Handle::current(),
                Arc::new(Refusing(RefusalReason::AppOutdated)),
                options(),
            );
            let (reason, message) = until_failed(&link).await;
            assert_eq!(reason, "app_outdated");
            assert!(message.contains("newer protocol"), "{message}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_redial_after_a_failure_reconnects_and_keeps_waiting_subscriptions() {
            let server = serve("demo");
            let source = Arc::new(RefusingUntilUpdated {
                updated: AtomicBool::new(false),
                info: ConnectInfo {
                    url: server.url.clone(),
                    ticket: server.ticket.clone(),
                },
            });
            let link = Link::spawn(&Handle::current(), source.clone(), options());
            until_failed(&link).await;
            let mut projects = link
                .subscribe::<SessionsListTopic>(list_params("p-unknown"))
                .expect("subscribe");
            assert!(matches!(
                link.request::<ProjectsList>(ProjectsListParams::default()).await,
                Err(CommandError::Failed { reason, .. }) if reason == "app_outdated"
            ));

            source.updated.store(true, Ordering::SeqCst);
            let failed = link.status();
            link.redial();
            timeout(WAIT, link.status_changed(&failed))
                .await
                .expect("the redial leaves the failure");
            until_open(&link).await;
            let listed = timeout(
                WAIT,
                link.request::<ProjectsList>(ProjectsListParams::default()),
            )
            .await
            .expect("projects.list answers")
            .expect("projects.list after the redial");
            assert!(!listed.is_empty());
            assert!(
                timeout(WAIT, projects.next())
                    .await
                    .expect("the waiting subscription answers")
                    .is_some(),
                "the subscription made while failed follows the redial"
            );
            link.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn closing_a_failed_link_ends_its_waiting_subscriptions() {
            let link = Link::spawn(
                &Handle::current(),
                Arc::new(Refusing(RefusalReason::AppOutdated)),
                options(),
            );
            until_failed(&link).await;
            let mut list = link
                .subscribe::<SessionsListTopic>(list_params("p"))
                .expect("subscribe");
            link.close();
            assert!(matches!(
                timeout(WAIT, list.next()).await.expect("the subscription ends"),
                Some(Err(CommandError::Failed { reason, .. })) if reason == "closed"
            ));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_local_follow_drops_cursor_and_known_when_redialing_to_another_environment_on_the_same_build()
         {
            let server = serve("demo");
            let proxy = EnvSwitchProxy::start(loopback_port(&server.url).expect("mock port")).await;
            let control = Link::spawn(
                &Handle::current(),
                Arc::new(ConnectInfo {
                    url: server.url.clone(),
                    ticket: server.ticket.clone(),
                }),
                options(),
            );
            until_open(&control).await;
            let project = timeout(
                WAIT,
                control.request::<ProjectsList>(ProjectsListParams::default()),
            )
            .await
            .expect("projects.list answers")
            .expect("projects.list")
            .first()
            .expect("the demo scenario has a project")
            .id
            .clone();

            let (client_options, sent) = observed(options());
            let link = Link::spawn(
                &Handle::current(),
                Arc::new(ConnectInfo {
                    url: proxy.url(),
                    ticket: server.ticket.clone(),
                }),
                client_options,
            );
            let build_a = until_open_env(&link, MOCK_LOCAL).await;

            let seeded_same = HeldSessions::seeded(
                Some(MOCK_LOCAL.to_owned()),
                Some(build_a.clone()),
                [("seed-a".to_owned(), 1)],
            );
            let mut seeded_same_sub =
                link.subscribe_reopening(seeded_same.reopening(list_params(&project)));
            assert!(matches!(
                next(&mut seeded_same_sub).await,
                Step::Snapshot { .. }
            ));
            let seeded_same_open = list_opens(&sent, &project).pop().expect("seeded A->A open");
            assert_eq!(
                known_ids(&seeded_same_open),
                Some(vec!["seed-a".to_owned()]),
                "seeded A->A on same build should send known: {seeded_same_open}"
            );
            drop(seeded_same_sub);

            let unattributed = HeldSessions::seeded(
                None,
                Some(build_a.clone()),
                [("seed-unattributed".to_owned(), 1)],
            );
            let mut unattributed_sub =
                link.subscribe_reopening(unattributed.reopening(list_params(&project)));
            assert!(matches!(
                next(&mut unattributed_sub).await,
                Step::Snapshot { .. }
            ));
            let unattributed_open = list_opens(&sent, &project)
                .pop()
                .expect("unattributed open");
            assert_eq!(
                known_ids(&unattributed_open),
                None,
                "unattributed seed must not send known: {unattributed_open}"
            );
            drop(unattributed_sub);

            let held = HeldSessions::default();
            let mut reopen_list = link.subscribe_reopening(held.reopening(list_params(&project)));
            let mut fixed_list = link
                .subscribe::<SessionsListTopic>(list_params(&project))
                .expect("fixed subscribe");
            let (cursor_reopen, expected_ids) = match next(&mut reopen_list).await {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    cursor,
                } => {
                    held.applied();
                    let mut ids: Vec<String> = rows.into_iter().map(|row| row.id).collect();
                    ids.sort();
                    (cursor, ids)
                }
                other => panic!("expected initial reopen snapshot, got {other:?}"),
            };
            assert!(!expected_ids.is_empty());
            let cursor_fixed = match next(&mut fixed_list).await {
                Step::Snapshot { cursor, .. } => cursor,
                other => panic!("expected initial fixed snapshot, got {other:?}"),
            };

            let before_a_redial = list_opens(&sent, &project).len();
            proxy.sever().await;
            assert!(matches!(
                next(&mut reopen_list).await,
                Step::Snapshot { .. }
            ));
            held.applied();
            assert!(matches!(next(&mut fixed_list).await, Step::Snapshot { .. }));
            let a_redial_opens = &list_opens(&sent, &project)[before_a_redial..];
            assert_eq!(a_redial_opens.len(), 2, "{a_redial_opens:?}");
            assert!(
                a_redial_opens.iter().any(|open| {
                    known_ids(open) == Some(expected_ids.clone())
                        && open["cursor"].as_str() == Some(cursor_reopen.as_str())
                }),
                "same-environment A->A reopen should send known and cursor: {a_redial_opens:?}"
            );
            assert!(
                a_redial_opens.iter().any(|open| {
                    known_ids(open).is_none()
                        && open["cursor"].as_str() == Some(cursor_fixed.as_str())
                }),
                "same-environment A->A fixed follow should send cursor: {a_redial_opens:?}"
            );

            timeout(
                WAIT,
                control.request::<MockFault>(json!({
                    "action": "hold",
                    "topic": "sessions.list"
                })),
            )
            .await
            .expect("hold answers")
            .expect("hold sessions.list");

            let before_b_redial = list_opens(&sent, &project).len();
            proxy.switch_to_env_b(true);
            proxy.sever().await;
            let build_b = until_open_env(&link, MOCK_ENV_B).await;
            assert_eq!(
                build_b, build_a,
                "test must exercise same-build A->B switch"
            );

            until_frames(
                &sent,
                "both follows send initial subscribe to B",
                |frames| {
                    frames
                        .iter()
                        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                        .filter(|frame| {
                            frame["topic"] == "sessions.list"
                                && frame["params"]["projectId"] == project
                        })
                        .count()
                        >= before_b_redial + 2
                },
            )
            .await;

            let b_opens = &list_opens(&sent, &project)[before_b_redial..];
            assert_eq!(b_opens.len(), 2, "{b_opens:?}");
            for open in b_opens {
                assert!(
                    open.get("cursor").is_none_or(serde_json::Value::is_null),
                    "A->B redial must drop A cursor before sending to B: {open}"
                );
                assert_eq!(
                    known_ids(open),
                    None,
                    "A->B redial must drop A known rows before sending to B: {open}"
                );
            }
            assert_eq!(
                held.rows(),
                None,
                "A->B mismatch must clear stale held rows immediately"
            );
            assert_eq!(
                held.build(),
                None,
                "A->B mismatch must clear stale held build immediately"
            );

            let before_seeded_b = list_opens(&sent, &project).len();
            let seeded_from_a = HeldSessions::seeded(
                Some(MOCK_LOCAL.to_owned()),
                Some(build_a),
                [("seed-from-a".to_owned(), 1)],
            );
            let _seeded_b_sub =
                link.subscribe_reopening(seeded_from_a.reopening(list_params(&project)));
            until_frames(
                &sent,
                "seeded A follow sends initial subscribe to B",
                |frames| {
                    frames
                        .iter()
                        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                        .filter(|frame| {
                            frame["topic"] == "sessions.list"
                                && frame["params"]["projectId"] == project
                        })
                        .count()
                        > before_seeded_b
                },
            )
            .await;
            let seeded_b_open = list_opens(&sent, &project).pop().expect("seeded A->B open");
            assert!(
                seeded_b_open
                    .get("cursor")
                    .is_none_or(serde_json::Value::is_null),
                "seeded A->B must send no cursor: {seeded_b_open}"
            );
            assert_eq!(
                known_ids(&seeded_b_open),
                None,
                "seeded A->B on same build must drop A known rows before sending to B: {seeded_b_open}"
            );
            assert_eq!(seeded_from_a.rows(), None);
            assert_eq!(seeded_from_a.build(), None);

            let _ = timeout(
                WAIT,
                control.request::<MockFault>(json!({
                    "action": "release",
                    "topic": "sessions.list"
                })),
            )
            .await;
            link.close();
            control.close();
        }
    }
}
