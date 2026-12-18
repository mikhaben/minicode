use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use minicode_protocol::accounts::AccountProvider;

use super::signin::snapshot;
use crate::support::daemon::Daemon;

#[tokio::test(flavor = "multi_thread")]
async fn a_parked_login_without_its_record_is_listed_again_once() {
    let mut daemon = Daemon::new(Default::default());
    let id = "6f1c2d3e-4b5a-4c6d-8e7f-0123456789ab";
    let folder = daemon.data("accounts/codex").join(id);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .unwrap();
    let credential = serde_json::json!({
        "type": "codexAuth",
        "authJson": r#"{"tokens":{"access_token":"a","refresh_token":"r","account_id":"acct-parked"}}"#,
    });
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(folder.join("credential.json"))
        .unwrap()
        .write_all(credential.to_string().as_bytes())
        .unwrap();

    daemon.launch();
    for _start in 0..2 {
        let client = daemon.connect().await;
        let accounts = snapshot(&client, AccountProvider::Codex).await.accounts;
        let [account] = &accounts[..] else {
            panic!("one parked account, got {accounts:?}");
        };
        assert_eq!(
            (
                account.id.as_str(),
                account.identity_key.as_str(),
                account.pooled
            ),
            (id, "acct-parked", true)
        );
        assert!(account.place_ids.is_empty());
        drop(client);
        daemon.stop();
        daemon.restart();
    }
    daemon.stop();
}
