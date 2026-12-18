use std::path::Path;

use minicode_protocol::history::{ProjectsBrowse, ProjectsBrowseParams};

use crate::support::alias_root;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::golden::{Recorder, assert_golden};

async fn list(client: &TestClient, path: Option<&Path>) {
    let params = ProjectsBrowseParams {
        path: path.map(|path| path.display().to_string()),
    };
    let _ = client.call::<ProjectsBrowse>(params).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn browse() {
    let daemon = Daemon::start(DaemonOptions::default());
    let recorder = Recorder::new();
    let root = daemon.sandbox().root();
    alias_root(root, &recorder);
    let folder = root.join("browse");
    for name in [
        "Zeta", "alpha", "_drafts", "Beta", "2nd", "10-items", ".config",
    ] {
        std::fs::create_dir_all(folder.join(name)).unwrap();
    }
    std::fs::write(folder.join("notes.txt"), "not a folder").unwrap();
    std::os::unix::fs::symlink(folder.join("alpha"), folder.join("linked")).unwrap();

    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;
    recorder.step("list a folder");
    list(&client, Some(&folder)).await;
    recorder.step("list a folder named through ..");
    list(&client, Some(&folder.join("alpha/.."))).await;
    recorder.step("list the home folder");
    list(&client, None).await;
    recorder.step("refuse a relative path");
    list(&client, Some(Path::new("relative/path"))).await;
    recorder.step("refuse a file");
    list(&client, Some(&folder.join("notes.txt"))).await;
    recorder.step("refuse a missing path");
    list(&client, Some(&folder.join("missing"))).await;

    assert_golden("projects", "browse_g7", &recorder);
}
