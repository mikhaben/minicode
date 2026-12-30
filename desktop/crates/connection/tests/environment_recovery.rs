mod support;

use std::sync::Arc;
use std::time::Duration;

use minicode_connection::link::{ConnectInfo, Link};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::context::{NotesListParams, NotesRevisionTopic};
use minicode_connection::minicode_protocol::remote::{
    MachineIdParams, MachinesConnect, MachinesDisconnect, MachinesTopic,
};
use serde_json::json;
use support::flow::{WAIT, until_open};
use support::mock_fault::MockFault;
use tokio::time::timeout;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_following_remote_subscription_reopens_after_environment_offline_without_redialing_local()
{
    let server = support::serve("demo");
    let link = Link::spawn(
        &tokio::runtime::Handle::current(),
        Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        }),
        support::options(),
    );
    until_open(&link).await;
    let mut machines = link
        .subscribe::<MachinesTopic>(NoParams {})
        .expect("machine index");
    let Step::Snapshot { data, .. } = timeout(WAIT, machines.next())
        .await
        .expect("machine snapshot")
        .expect("a step")
        .expect("decoded")
    else {
        panic!("machine snapshot");
    };
    let machine = data.first().expect("a demo remote");
    let remote = link.bridged(&machine.environment_id);
    let mut revisions = remote
        .subscribe::<NotesRevisionTopic>(NotesListParams {
            source_session_id: None,
            project_id: None,
        })
        .expect("note revisions");
    assert!(matches!(
        timeout(WAIT, revisions.next())
            .await
            .expect("first note revision"),
        Some(Ok(Step::Snapshot { .. }))
    ));
    let before = link.status();
    link.request::<MachinesDisconnect>(MachineIdParams {
        id: machine.id.clone(),
    })
    .await
    .expect("disconnect remote only");
    link.request::<MockFault>(json!({"action":"end", "topic":"notes.revision", "env":machine.environment_id,
        "error":{"code":"unavailable","message":"remote offline","retryable":true,"uncertain":false}, "end":"environment_offline"})).await.expect("end the remote topic");
    assert!(
        timeout(Duration::from_millis(150), revisions.next())
            .await
            .is_err(),
        "a temporary remote outage must not end the follower or reopen it before the remote is online"
    );
    link.request::<MachinesConnect>(MachineIdParams {
        id: machine.id.clone(),
    })
    .await
    .expect("connect the remote");
    assert!(matches!(
        timeout(WAIT, revisions.next())
            .await
            .expect("note revisions recover"),
        Some(Ok(Step::Snapshot { .. } | Step::Event { .. }))
    ));
    assert_eq!(
        link.status(),
        before,
        "recovering the remote never redials the local connection"
    );
    link.close();
}
