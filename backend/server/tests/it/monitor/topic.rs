use minicode_client::Step;
use minicode_protocol::backend::NoParams;
use minicode_protocol::monitor::MonitorStatsTopic;

use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test]
async fn serves_stats_over_the_socket() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    assert!(
        client
            .welcome()
            .topics
            .iter()
            .any(|topic| topic == "monitor.stats")
    );
    let mut stats = client
        .subscribe::<MonitorStatsTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = stats.next().await else {
        panic!("monitor must open with a snapshot");
    };
    assert_eq!(data, None);
    let Step::Event {
        data: Some(sample), ..
    } = stats.next().await
    else {
        panic!("monitor must publish a full sample");
    };
    assert!(sample.memory.total_bytes > 0);
    assert!(sample.cpu.cores > 0);
    let disk = sample.disk.expect("the test home's filesystem is readable");
    assert!(disk.total_bytes > 0);
    assert!(disk.used_bytes <= disk.total_bytes);
    assert!(sample.gpus.is_empty());
}
