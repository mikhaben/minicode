use super::*;

#[tokio::test]
async fn a_cancelled_read_is_cancelled() {
    let repository = repo().await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = repository
        .service()
        .diff_index(&repository.root, true, Some(CAP), &cancel)
        .await
        .unwrap_err();
    assert_eq!(BackendError::from(error).code, ErrorCode::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn git_methods_answer_through_the_daemon() {
    let repository = repo().await;
    let daemon = Daemon::start(DaemonOptions {
        env: repository.daemon_env(),
    });
    let client = daemon.connect().await;
    let cwd = repository.root.to_string_lossy().into_owned();
    repository.write("a.txt", "beta\n");
    let index = client
        .call::<GitDiffIndexMethod>(GitDiffIndexParams {
            cwd: cwd.clone(),
            sync: Some(false),
        })
        .await
        .unwrap();
    assert_eq!(
        rows(&index.files),
        [("a.txt", GitFileStatus::Modified, 1, 1, false, true)]
    );
    client
        .call::<GitStageFileMethod>(GitFileParams {
            cwd: cwd.clone(),
            relative: "a.txt".to_owned(),
        })
        .await
        .unwrap();
    client
        .call::<GitCommitMethod>(GitCommitMessageParams {
            cwd: cwd.clone(),
            message: "From the daemon".to_owned(),
            amend: false,
        })
        .await
        .unwrap();
    assert_eq!(
        repository.git(&["log", "-1", "--format=%s"]).await.trim(),
        "From the daemon"
    );
}
