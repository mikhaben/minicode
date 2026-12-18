use minicode_client::{ConnectError, EndpointRecord, read_endpoint};
use minicode_protocol::Namespace;

use crate::support::sandbox::Sandbox;

#[test]
fn the_record_reads_and_a_missing_one_is_not_running() {
    let sandbox = Sandbox::new();
    let path = sandbox.root().join("endpoint.json");
    assert_eq!(read_endpoint(&path), Err(ConnectError::NotRunning));

    std::fs::write(
        &path,
        r#"{"pid":4242,"bootId":"b1","namespace":"dev","socket":"/tmp/x/server/host.sock","port":3785,"protocol":1,"build":"3f9a0c4e"}"#,
    )
    .unwrap();
    assert_eq!(
        read_endpoint(&path),
        Ok(EndpointRecord {
            pid: 4242,
            boot_id: "b1".to_owned(),
            namespace: Namespace::Dev,
            socket: "/tmp/x/server/host.sock".into(),
            port: 3785,
            protocol: 1,
            build: "3f9a0c4e".to_owned(),
        })
    );

    std::fs::write(&path, "{").unwrap();
    let Err(ConnectError::Io(message)) = read_endpoint(&path) else {
        panic!("a malformed record must fail Io");
    };
    assert!(message.contains(&path.display().to_string()), "{message}");
}
