use super::*;

#[tokio::test]
async fn branches_list_unborn_local_and_remote_only_branches() {
    let unborn = Repository::new().await;
    let branches = unborn
        .service()
        .branches(&unborn.root, &never())
        .await
        .unwrap();
    assert_eq!(
        (branches.current.as_deref(), branches.detached),
        (Some("main"), false)
    );
    assert_eq!(branches.branches.len(), 1);

    let repository = repo().await;
    let service = repository.service();
    service.push(&repository.root).await.unwrap();
    let peer = repository.clone_remote("peer").await;
    repository
        .git_in(&peer, &["checkout", "-qb", "remote-only"])
        .await;
    repository
        .git_in(
            &peer,
            &["push", "-q", "origin", "HEAD:refs/heads/remote-only"],
        )
        .await;
    repository.git(&["fetch", "-q", "origin"]).await;
    let branches = service.branches(&repository.root, &never()).await.unwrap();
    let listed: Vec<(&str, bool, Option<&str>)> = branches
        .branches
        .iter()
        .map(|branch| {
            (
                branch.name.as_str(),
                branch.current,
                branch.remote.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [("main", true, None), ("remote-only", false, Some("origin"))]
    );
}

#[tokio::test]
async fn create_and_check_out_branches_with_typed_refusals() {
    let repository = repo().await;
    let service = repository.service();
    assert_eq!(
        service
            .create_branch(&repository.root, "feat/picker")
            .await
            .unwrap(),
        "feat/picker"
    );
    assert_eq!(
        service
            .checkout(&repository.root, "main", None)
            .await
            .unwrap(),
        "main"
    );
    let error = service
        .create_branch(&repository.root, "feat/picker")
        .await
        .unwrap_err();
    assert_eq!(refusal(error), reason(ErrorCode::Conflict, "branch_exists"));
    let error = service
        .create_branch(&repository.root, "bad name")
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "branch_name_invalid")
    );
    let error = service
        .create_branch(&repository.root, " ")
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "branch_name_empty")
    );
    let error = service
        .checkout(&repository.root, "missing", None)
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::NotFound, "branch_not_found")
    );

    service.push(&repository.root).await.unwrap();
    let peer = repository.clone_remote("peer").await;
    repository
        .git_in(&peer, &["push", "-q", "origin", "HEAD:refs/heads/shared"])
        .await;
    repository
        .git_in(&peer, &["push", "-q", "origin", "HEAD:refs/heads/named"])
        .await;
    repository.git(&["fetch", "-q", "origin"]).await;
    assert_eq!(
        service
            .checkout(&repository.root, "shared", None)
            .await
            .unwrap(),
        "shared"
    );
    assert_eq!(
        repository
            .git(&["rev-parse", "--abbrev-ref", "@{upstream}"])
            .await
            .trim(),
        "origin/shared"
    );
    assert_eq!(
        service
            .checkout(&repository.root, "named", Some("origin"))
            .await
            .unwrap(),
        "named"
    );
    assert_eq!(
        repository
            .git(&["rev-parse", "--abbrev-ref", "@{upstream}"])
            .await
            .trim(),
        "origin/named"
    );
}

#[tokio::test]
async fn checkout_over_local_changes_is_a_conflict_until_stashed() {
    for name in ["a.txt", "new.txt"] {
        let repository = repo().await;
        let service = repository.service();
        repository.git(&["checkout", "-qb", "feature"]).await;
        repository.write(name, "on-feature\n");
        repository.commit_all("feature").await;
        repository.git(&["checkout", "-q", "main"]).await;
        repository.write(name, "dirty\n");
        let error = service
            .checkout(&repository.root, "feature", None)
            .await
            .unwrap_err();
        assert_eq!(
            refusal(error),
            reason(ErrorCode::Conflict, "local_changes"),
            "{name}"
        );
        service.stash(&repository.root, Some("wip")).await.unwrap();
        service
            .checkout(&repository.root, "feature", None)
            .await
            .unwrap();
        assert_eq!(repository.read(name), "on-feature\n");
    }
}

async fn checkout_call(
    repository: &Repository,
    name: &str,
    remote: Option<&str>,
) -> Result<GitBranchName, CallError> {
    let daemon = Daemon::start(DaemonOptions {
        env: repository.daemon_env(),
    });
    let client = daemon.connect().await;
    client
        .call::<GitCheckoutMethod>(GitCheckoutParams {
            cwd: repository.root.to_string_lossy().into_owned(),
            name: name.to_owned(),
            remote: remote.map(str::to_owned),
        })
        .await
}

async fn local_branches(repository: &Repository) -> String {
    repository
        .git(&["for-each-ref", "--format=%(refname)", "refs/heads"])
        .await
        .trim()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn checkout_never_reads_a_named_remote_as_options() {
    let repository = repo().await;
    repository.write("a.txt", "owner edit\n");
    let result = checkout_call(&repository, "feature", Some("-fBx")).await;
    assert_eq!(repository.read("a.txt"), "owner edit\n");
    assert_eq!(head_branch(&repository.root), "ref: refs/heads/main");
    assert_eq!(local_branches(&repository).await, "refs/heads/main");
    let error = match result {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(
        (error.code, error.reason),
        reason(ErrorCode::NotFound, "branch_not_found")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn checkout_never_reads_the_selected_remote_as_options() {
    let repository = repo().await;
    repository.git(&["remote", "remove", "origin"]).await;
    let bare = repository.bare.to_str().unwrap();
    repository.git(&["config", "remote.-fBx.url", bare]).await;
    repository
        .git(&[
            "config",
            "remote.-fBx.fetch",
            "+refs/heads/*:refs/remotes/-fBx/*",
        ])
        .await;
    repository
        .git(&["update-ref", "refs/remotes/-fBx/feature", "HEAD"])
        .await;
    repository.write("a.txt", "owner edit\n");
    let result = checkout_call(&repository, "feature", None).await;
    assert_eq!(repository.read("a.txt"), "owner edit\n");
    assert_eq!(
        local_branches(&repository).await,
        "refs/heads/feature\nrefs/heads/main"
    );
    assert_eq!(result.unwrap().branch, "feature");
    assert_eq!(head_branch(&repository.root), "ref: refs/heads/feature");
    assert_eq!(
        repository
            .git(&["rev-parse", "--symbolic-full-name", "@{upstream}"])
            .await
            .trim(),
        "refs/remotes/-fBx/feature"
    );
}

struct Fence {
    refuse: bool,
    seen: Arc<Mutex<Vec<String>>>,
}

fn head_branch(root: &Path) -> String {
    std::fs::read_to_string(root.join(".git/HEAD"))
        .unwrap()
        .trim()
        .to_owned()
}

struct Hold {
    root: std::path::PathBuf,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.seen
            .lock()
            .unwrap()
            .push(format!("released on {}", head_branch(&self.root)));
    }
}

impl CheckoutFence for Fence {
    fn begin<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<Box<dyn Send>, BackendError>> {
        async move {
            if self.refuse {
                return Err(BackendError::new(ErrorCode::Busy, "a removal holds it"));
            }
            self.seen
                .lock()
                .unwrap()
                .push(format!("held on {}", head_branch(cwd)));
            Ok(Box::new(Hold {
                root: cwd.to_owned(),
                seen: Arc::clone(&self.seen),
            }) as Box<dyn Send>)
        }
        .boxed()
    }
}

#[tokio::test]
async fn checkout_and_branch_creation_run_inside_the_fence() {
    let repository = repo().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let service = repository.service().with_checkout_fence(Arc::new(Fence {
        refuse: false,
        seen: Arc::clone(&seen),
    }));
    service
        .create_branch(&repository.root, "feature")
        .await
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "held on ref: refs/heads/main",
            "released on ref: refs/heads/feature"
        ]
    );
    let refusing = repository.service().with_checkout_fence(Arc::new(Fence {
        refuse: true,
        seen: Arc::new(Mutex::new(Vec::new())),
    }));
    let error = refusing
        .checkout(&repository.root, "main", None)
        .await
        .unwrap_err();
    assert_eq!(BackendError::from(error).code, ErrorCode::Busy);
    assert_eq!(head_branch(&repository.root), "ref: refs/heads/feature");
}
