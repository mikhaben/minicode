use super::*;

#[derive(Clone)]
pub struct GithubForge(pub Github);

impl Forge for GithubForge {
    fn descriptor(&self) -> &ForgeDescriptor {
        &DESCRIPTOR
    }

    fn tracker(&self) -> Option<&dyn WorkItemSource> {
        Some(self)
    }

    fn code_host(&self) -> Option<&dyn CodeHost> {
        Some(self)
    }

    fn links(&self) -> Option<&dyn ItemLinks> {
        Some(self)
    }
}

#[async_trait]
impl WorkItemSource for GithubForge {
    async fn status(&self) -> ForgeResult<ProviderStatus> {
        Ok(self.0.status().await)
    }

    async fn search_items(
        &self,
        repos: &[String],
        query: &InboxQuery,
        cursor: Option<&str>,
    ) -> ForgeResult<ItemPage> {
        self.0.search_items(repos, query, cursor).await
    }

    async fn unread_threads(&self) -> ForgeResult<Vec<UnreadThread>> {
        self.0.unread_threads().await
    }

    async fn mark_thread_read(&self, id: &str) -> ForgeResult<()> {
        self.0.mark_thread_read(id).await
    }

    async fn details(&self, item: &ItemRef) -> ForgeResult<ItemDetails> {
        let (cwd, repo, kind, number) = repo_item_ref(item, DESCRIPTOR.label)?;
        self.0.work_item_details(cwd, repo, kind, number).await
    }

    async fn thread(&self, item: &ItemRef) -> ForgeResult<InboxThread> {
        let (cwd, repo, kind, number) = repo_item_ref(item, DESCRIPTOR.label)?;
        self.0.work_item_thread(cwd, repo, kind, number).await
    }

    async fn comment(
        &self,
        item: &ItemRef,
        body: &str,
        reply_to: Option<&str>,
    ) -> ForgeResult<String> {
        let (cwd, repo, kind, number) = repo_item_ref(item, DESCRIPTOR.label)?;
        self.0
            .comment(cwd, repo, kind, number, body, reply_to)
            .await
    }

    fn check_comment(&self, item: &ItemRef, body: &str, reply_to: Option<&str>) -> ForgeResult<()> {
        let (_, repo, kind, number) = repo_item_ref(item, DESCRIPTOR.label)?;
        parse::comment_input(Some(kind), number, body)?;
        repo_name(repo)?;
        if reply_to
            .map(str::trim)
            .is_some_and(|reply| !reply.is_empty() && !parse::valid_node_id(reply))
        {
            return Err(bad_input("Invalid review thread").into());
        }
        Ok(())
    }

    async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        match self
            .0
            .git
            .repository_for(cwd, DESCRIPTOR.label, |remote| {
                let remote = normalize_remote(remote);
                remote.starts_with("github.com/").then_some(remote)
            })
            .await
        {
            Ok(_) => {}
            Err(error) if error.error().reason.as_deref() == Some("stopping") => {
                return Err(error);
            }
            Err(_) => return Ok(Vec::new()),
        }
        let repositories = self.0.repositories(cwd).await?;
        if repositories.is_empty() {
            return Err(invalid("GitHub did not return a repository").into());
        }
        Ok(repositories)
    }

    async fn diff(&self, item: &ItemRef, full_context: bool) -> ForgeResult<InboxDiff> {
        let (cwd, repo, number) = repo_pr_ref(item, DESCRIPTOR.label)?;
        self.0.pr_diff(cwd, repo, number, full_context).await
    }

    async fn item(&self, item: &ItemRef) -> ForgeResult<InboxItem> {
        let (cwd, repo, kind, number) = repo_item_ref(item, DESCRIPTOR.label)?;
        let found = self.0.work_item(cwd, repo, kind, number).await?;
        Ok(found.to_item(""))
    }
}

impl ItemLinks for GithubForge {
    fn parse_url(&self, text: &str) -> Option<LinkedWorkItem> {
        minicode_display::github::parse_github_work_item_url(text)
    }

    fn url(&self, repo: &str, kind: LinkedKind, number: u64) -> String {
        let path = match kind {
            LinkedKind::Pr => "pull",
            _ => "issues",
        };
        format!("https://github.com/{repo}/{path}/{number}")
    }

    fn link<'a>(
        &'a self,
        message: &'a str,
        cwd: &'a Path,
        hint: Option<WorkItemHint>,
    ) -> BoxFuture<'a, Option<LinkedWorkItem>> {
        links::resolve_with(message, cwd, hint, self).boxed()
    }
}
