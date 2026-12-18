use minicode_protocol::accounts::{
    AccountProvider, AccountView, AccountsForget, AccountsForgetParams, AccountsPark,
    AccountsParkParams,
};

use super::signin::{FakeProvider, codex_auth, codex_tokens, managing};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

fn codex_login(daemon: &Daemon, account: &str, refresh: &str) {
    let codex = daemon.sandbox().home().join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(
        codex.join("auth.json"),
        codex_auth(&codex_tokens(account, account, refresh)),
    )
    .unwrap();
}

async fn park(client: &TestClient) -> AccountView {
    client
        .call::<AccountsPark>(AccountsParkParams {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
            force: false,
            keep_running: false,
        })
        .await
        .unwrap()
}

fn backed_up(daemon: &Daemon) -> Vec<String> {
    let mut texts = Vec::new();
    for backup in std::fs::read_dir(daemon.data("accounts/codex/backups")).unwrap() {
        for file in std::fs::read_dir(backup.unwrap().path()).unwrap() {
            texts.push(std::fs::read_to_string(file.unwrap().path()).unwrap());
        }
    }
    texts
}

#[tokio::test(flavor = "multi_thread")]
async fn forget_removes_the_accounts_backups_and_keeps_anothers() {
    let provider = FakeProvider::start().await;
    let mut daemon = Daemon::new(DaemonOptions {
        env: vec![("MINICODE_TEST_PROVIDER_BASE".to_owned(), provider.base())],
    });
    codex_login(&daemon, "acct-1", "refresh-forgotten");
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let forgotten = park(&client).await;
    codex_login(&daemon, "acct-2", "refresh-kept");
    let kept = park(&client).await;
    assert_ne!(forgotten.id, kept.id);
    let before = backed_up(&daemon);
    assert!(before.iter().any(|text| text.contains("refresh-forgotten")));

    client
        .call::<AccountsForget>(AccountsForgetParams {
            provider: AccountProvider::Codex,
            account_id: forgotten.id.clone(),
        })
        .await
        .unwrap();
    let after = backed_up(&daemon);
    assert!(
        after.iter().all(|text| !text.contains("refresh-forgotten")),
        "{after:?}"
    );
    assert!(
        after.iter().any(|text| text.contains("refresh-kept")),
        "{after:?}"
    );
    daemon.stop();
}
