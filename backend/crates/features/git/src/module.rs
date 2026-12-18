use std::sync::Arc;

use crate::git::{GitService, MAX_CHANGED_FILES};
use crate::removal::{ReservationsHandler, SessionsOf, editor_relay};
use crate::worktrees::WorktreeService;
use minicode_protocol::git::{
    GitBranchName, GitBranchesMethod, GitCheckoutMethod, GitCommitDetailsMethod,
    GitCommitFileDiffMethod, GitCommitFiles, GitCommitFilesMethod, GitCommitMethod,
    GitCreateBranchMethod, GitDiffIndexMethod, GitDiffStatsMethod, GitDiscardAllMethod,
    GitDiscardFileMethod, GitDone, GitFileDiffMethod, GitHeadMessage, GitHeadMessageMethod,
    GitHistoryMethod, GitPullMethod, GitPushMethod, GitRangeContextMethod, GitStageAllMethod,
    GitStageContentsMethod, GitStageFileMethod, GitStagedContextMethod, GitStashMethod,
    GitSyncMethod, GitUnstageAllMethod, GitUnstageFileMethod,
};
use minicode_protocol::worktrees::{
    EditorPreflight, WorktreesCheckRemove, WorktreesCreate, WorktreesList, WorktreesProject,
    WorktreesRemove, WorktreesRemoveReviewed, WorktreesReservations,
};
use minicode_runtime::{Module, ModuleId, Registrar};

pub struct GitModule {
    git: GitService,
    worktrees: WorktreeService,
}

impl GitModule {
    pub fn new(git: GitService, worktrees: WorktreeService) -> Arc<GitModule> {
        Arc::new(GitModule { git, worktrees })
    }
}

impl Module for GitModule {
    const ID: ModuleId = "git";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.request::<EditorPreflight>();
        api.relay_request(editor_relay());
        Self::git_api(api);
        Self::worktrees_api(api);
        api.method::<minicode_protocol::worktrees::WorktreesCleanup, _, _>(|m, ctx, params| async move {
            m.worktrees.cleanup_worktrees(params, &ctx.cancel).await
        });
        api.job("worktree-cleanup", |module, _ctx, stop| {
            Box::pin(async move {
                module.worktrees.cleanup_loop(stop).await;
            })
        });
    }
}

impl GitModule {
    fn git_api(api: &mut Registrar<Self>) {
        api.method::<GitDiffIndexMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            let sync = params.sync.unwrap_or(true);
            Ok(m.git
                .diff_index(&root, sync, Some(MAX_CHANGED_FILES), &ctx.cancel)
                .await?)
        });
        api.method::<GitDiffStatsMethod, _, _>(|m, ctx, params| async move {
            Ok(m.git
                .diff_stats(&m.git.root(&params.cwd)?, &ctx.cancel)
                .await?)
        });
        api.method::<GitFileDiffMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git
                .file_diff(&root, &params.relative, params.staged, &ctx.cancel)
                .await?)
        });
        api.method::<GitHistoryMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git
                .history(&root, params.limit, params.after.as_ref(), &ctx.cancel)
                .await?)
        });
        api.method::<GitCommitFilesMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            let files = m.git.commit_files(&root, &params.sha, &ctx.cancel).await?;
            Ok(GitCommitFiles { files })
        });
        api.method::<GitCommitDetailsMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git
                .commit_details(&root, &params.sha, &ctx.cancel)
                .await?)
        });
        api.method::<GitCommitFileDiffMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git
                .commit_file_diff(&root, &params.sha, &params.relative, &ctx.cancel)
                .await?)
        });
        api.method::<GitStageFileMethod, _, _>(|m, _ctx, params| async move {
            m.git
                .stage_file(&m.git.root(&params.cwd)?, &params.relative)
                .await?;
            Ok(GitDone {})
        });
        api.method::<GitStageContentsMethod, _, _>(|m, _ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            m.git
                .stage_contents(&root, &params.relative, &params.contents)
                .await?;
            Ok(GitDone {})
        });
        api.method::<GitStageAllMethod, _, _>(|m, _ctx, params| async move {
            m.git.stage_all(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitUnstageFileMethod, _, _>(|m, _ctx, params| async move {
            m.git
                .unstage_file(&m.git.root(&params.cwd)?, &params.relative)
                .await?;
            Ok(GitDone {})
        });
        api.method::<GitUnstageAllMethod, _, _>(|m, _ctx, params| async move {
            m.git.unstage_all(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitDiscardFileMethod, _, _>(|m, _ctx, params| async move {
            m.git
                .discard_file(&m.git.root(&params.cwd)?, &params.relative)
                .await?;
            Ok(GitDone {})
        });
        api.method::<GitDiscardAllMethod, _, _>(|m, _ctx, params| async move {
            m.git.discard_all(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitCommitMethod, _, _>(|m, _ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            m.git.commit(&root, &params.message, params.amend).await?;
            Ok(GitDone {})
        });
        api.method::<GitHeadMessageMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            let message = m.git.head_message(&root, &ctx.cancel).await?;
            Ok(GitHeadMessage { message })
        });
        api.method::<GitStagedContextMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git.staged_context(&root, &ctx.cancel).await?)
        });
        api.method::<GitRangeContextMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git.range_context(&root, &ctx.cancel).await?)
        });
        api.method::<GitPushMethod, _, _>(|m, _ctx, params| async move {
            m.git.push(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitPullMethod, _, _>(|m, _ctx, params| async move {
            m.git.pull(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitSyncMethod, _, _>(|m, _ctx, params| async move {
            m.git.sync(&m.git.root(&params.cwd)?).await?;
            Ok(GitDone {})
        });
        api.method::<GitBranchesMethod, _, _>(|m, ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            Ok(m.git.branches(&root, &ctx.cancel).await?)
        });
        api.method::<GitCheckoutMethod, _, _>(|m, _ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            let branch = m
                .git
                .checkout(&root, &params.name, params.remote.as_deref())
                .await?;
            Ok(GitBranchName { branch })
        });
        api.method::<GitCreateBranchMethod, _, _>(|m, _ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            let branch = m.git.create_branch(&root, &params.name).await?;
            Ok(GitBranchName { branch })
        });
        api.method::<GitStashMethod, _, _>(|m, _ctx, params| async move {
            let root = m.git.root(&params.cwd)?;
            m.git.stash(&root, params.message.as_deref()).await?;
            Ok(GitDone {})
        });
    }

    fn worktrees_api(api: &mut Registrar<Self>) {
        api.method::<WorktreesProject, _, _>(|m, ctx, params| async move {
            m.worktrees.project(&params.cwd, &ctx.cancel).await
        });
        api.method::<WorktreesList, _, _>(|m, ctx, params| async move {
            let of = SessionsOf::of(&ctx, params.app.as_ref())?;
            let mut listed = m.worktrees.list(&params.project_id, &ctx.cancel).await?;
            m.worktrees.scope(of, &mut listed.worktrees).await?;
            Ok(listed)
        });
        api.method::<WorktreesCreate, _, _>(|m, ctx, params| async move {
            let of = SessionsOf::of(&ctx, params.app.as_ref())?;
            let mut created = m.worktrees.create(params, &ctx.cancel).await?;
            m.worktrees
                .scope(of, std::slice::from_mut(&mut created.worktree))
                .await?;
            Ok(created)
        });
        api.method::<WorktreesCheckRemove, _, _>(|m, ctx, params| async move {
            m.worktrees.check_remove(params, &ctx.cancel).await
        });
        api.method::<WorktreesRemove, _, _>(|m, ctx, params| async move {
            let of = SessionsOf::of(&ctx, params.app.as_ref())?;
            m.worktrees.remove(params, of).await
        });
        api.method::<WorktreesRemoveReviewed, _, _>(|m, ctx, params| async move {
            let of = SessionsOf::of(&ctx, params.app.as_ref())?;
            m.worktrees.remove_reviewed(params, of).await
        });
        api.topic::<WorktreesReservations>(|m| {
            Arc::new(ReservationsHandler {
                paths: Arc::clone(m.worktrees.path_lifecycle()),
            })
        });
    }
}
