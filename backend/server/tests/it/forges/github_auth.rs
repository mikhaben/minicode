use minicode_forges::WorkItemSource;
use minicode_forges::git_remote::ForgeGit;
use minicode_forges::github::{DESCRIPTOR, Github, GithubForge};
use minicode_forges::paced::{Outcome, Paced};
use minicode_kernel::ManualClock;
use minicode_protocol::inbox::{InboxQuery, StateFilter};
use minicode_testkit::gh::GhRule;
use tokio_util::sync::CancellationToken;

use crate::workspace::fixtures::{FakeGh, Repository};

#[tokio::test]
async fn a_signed_out_gh_backs_github_off_for_30_s_and_never_holds_it_for_credentials() {
    for (stderr, exit) in [
        (
            "To get started with GitHub CLI, please run:  gh auth login\n",
            4,
        ),
        (
            "HTTP 401: Bad credentials (https://api.github.com/search/issues)\n",
            1,
        ),
    ] {
        let repository = Repository::new().await;
        let gh = FakeGh::new(
            repository.sandbox.root(),
            &[GhRule {
                args: vec!["api".into()],
                stdout: String::new(),
                stderr: stderr.into(),
                exit,
            }],
        );
        let git = ForgeGit::new(
            repository.runner_with(&gh.env()),
            repository.sandbox.home().to_owned(),
            &repository.env,
            CancellationToken::new(),
        );
        let forge = GithubForge(Github::new(git, &repository.sandbox.root().join("data")));
        let query = InboxQuery {
            assigned_to_me: false,
            state: StateFilter::Open,
            search: String::new(),
            review_requested: false,
        };
        let failure = forge
            .search_items(&["acme/app".to_owned()], &query, None)
            .await
            .unwrap_err();
        assert!(!gh.calls().is_empty(), "{stderr}: gh was never asked");
        let outcome = Outcome::of_error(&failure);
        assert!(
            matches!(outcome, Outcome::Failed(_)),
            "a gh sign-in failure must back off, not hold GitHub until a setting changes: {stderr}: {outcome:?}"
        );
        let clock = ManualClock::new(1_000_000);
        let paced = Paced::new(clock.clock());
        paced.record(DESCRIPTOR.id, paced.generation(DESCRIPTOR.id), outcome);
        let held = paced.waiting(&DESCRIPTOR).expect("GitHub backs off");
        assert_eq!(held.error().reason.as_deref(), Some("backing_off"));
        clock.set_ms(1_030_000);
        assert!(
            paced.waiting(&DESCRIPTOR).is_none(),
            "a re-authenticated gh is asked again once the 30 s backoff ends"
        );
    }
}
