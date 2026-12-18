mod support;

use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::{
    ProjectsList, ProjectsListParams, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
};
use minicode_connection::{ConnectFailure, connect_url};
use support::{options, serve};

mod connection {
    mod probe {
        use super::super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn connects_and_reads_a_typed_sessions_snapshot() {
            let server = serve("demo");
            let client = connect_url(&server.url, &server.ticket, options())
                .await
                .expect("connect");
            assert_eq!(
                client.welcome().protocol,
                minicode_connection::minicode_protocol::PROTOCOL_GENERATION
            );
            let projects = client
                .call::<ProjectsList>(ProjectsListParams::default())
                .await
                .expect("projects.list");
            let project = projects.first().expect("the demo scenario has a project");
            let mut subscription = client
                .subscribe::<SessionsListTopic>(
                    SessionsListParams {
                        project_id: project.id.clone(),
                        accept_unchanged: None,
                        filter: None,
                        app: None,
                        known: None,
                    },
                    None,
                )
                .await
                .expect("subscribe sessions.list");
            match subscription
                .next()
                .await
                .expect("a first step")
                .expect("sessions.list step")
            {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    ..
                } => {
                    assert!(!rows.is_empty(), "the demo project lists sessions");
                    assert!(rows.iter().all(|row| !row.id.is_empty()));
                }
                other => panic!("expected a sessions.list snapshot, got {other:?}"),
            }
            client.close();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_paired_peer_keeps_its_non_loopback_shaped_origin_and_ticket() {
            let server = serve("demo");
            let url = server.url.replace("127.0.0.1", "localhost");
            let client = connect_url(&url, &server.ticket, options())
                .await
                .expect("a peer URL is not restricted to the webview loopback shape");
            let projects = client
                .call::<ProjectsList>(ProjectsListParams::default())
                .await
                .expect("a typed request over the peer connection");
            assert!(!projects.is_empty());
            client.close();
            assert!(matches!(
                connect_url(&url, "synthetic-wrong-ticket", options()).await,
                Err(ConnectFailure::Unpaired(_))
            ));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_wrong_ticket_is_refused_as_unpaired() {
            let server = serve("demo");
            let wrong = format!("{}0", server.ticket);
            match connect_url(&server.url, &wrong, options()).await {
                Err(ConnectFailure::Unpaired(_)) => {}
                Err(other) => panic!("expected an unpaired refusal, got {other}"),
                Ok(_) => panic!("a wrong ticket connected"),
            }
        }
    }
}
