use super::*;

impl WorkItems {
    pub(super) async fn fetch_searched(
        &self,
        forge: &dyn Forge,
        source: &dyn WorkItemSource,
        unique: &[String],
        query: &InboxQuery,
        cursor: Option<&str>,
    ) -> Collected {
        if unique.is_empty() {
            return Collected::default();
        }
        let paced = &self.inner.paced;
        let descriptor = forge.descriptor();
        if let Some(waiting) = paced.waiting(descriptor) {
            return Collected::failed(waiting);
        }
        let since = paced.generation(descriptor.id);
        let discovery = join_all(
            unique
                .iter()
                .map(|path| paced.repositories(descriptor, source, path)),
        )
        .await;
        let mut resolved = Vec::new();
        let mut failures = Vec::new();
        for (path, found) in unique.iter().zip(discovery) {
            match found {
                Ok(repositories) => {
                    resolved.extend(
                        repositories
                            .into_iter()
                            .filter(|repo| !repo.trim().is_empty())
                            .map(|repo| (path.clone(), repo)),
                    );
                }
                Err(error) => failures.push(error),
            }
        }
        let grouped = group_projects_by_repo(resolved);
        if grouped.is_empty() {
            let results = failures.into_iter().map(Err).collect();
            let found = collect(results, unique);
            if let Some(outcome) = &found.outcome {
                paced.record(descriptor.id, since, outcome.clone());
            }
            return found;
        }
        let projects: HashMap<String, &str> = grouped
            .iter()
            .map(|(path, repo)| (repo.trim().to_lowercase(), path.as_str()))
            .collect();
        let repos: Vec<String> = grouped.iter().map(|(_, repo)| repo.clone()).collect();
        let listing = async {
            let _lease = paced.lease(descriptor).await?;
            source.search_items(&repos, query, cursor).await
        };
        let (listed, unread) = futures::future::join(listing, self.unread(forge, source)).await;
        let listed = match listed {
            Ok(listed) => listed,
            Err(error) => {
                if error.error().code != ErrorCode::BadRequest {
                    paced.record(descriptor.id, since, Outcome::of_error(&error));
                }
                return Collected::failed(error);
            }
        };
        paced.record(descriptor.id, since, Outcome::Ok);
        let items = listed
            .items
            .into_iter()
            .map(|mut item| {
                item.provider = descriptor.id;
                item.project_path = projects
                    .get(&item.repo.to_lowercase())
                    .map_or_else(String::new, |path| (*path).to_owned());
                if let Some(threads) = &unread {
                    let thread =
                        threads.get(&lookup_key(&item.repo, item.kind.as_str(), item.number));
                    item.unread = Some(thread.is_some());
                    item.notification_id = thread.map(|thread| thread.id.clone());
                }
                item
            })
            .collect();
        Collected {
            items,
            error: None,
            capped: (!listed.capped.is_empty()).then(|| listed.capped.join("; ")),
            next: listed.next,
            outcome: Some(Outcome::Ok),
            complete: failures.is_empty(),
        }
    }

    pub(super) async fn fetch_repositories(
        &self,
        forge: &dyn Forge,
        source: &dyn WorkItemSource,
        unique: &[String],
        query: &InboxQuery,
        watch: bool,
    ) -> Collected {
        if query.review_requested {
            return Collected {
                complete: true,
                ..Collected::default()
            };
        }
        let descriptor = forge.descriptor();
        let provider = descriptor.id;
        let paced = &self.inner.paced;
        match source.status().await {
            Ok(status) if !status.connected => return Collected::default(),
            Ok(_) => {}
            Err(error) => return Collected::failed(error),
        }
        if let Some(waiting) = paced.waiting(descriptor) {
            return Collected::failed(waiting);
        }
        let since = paced.generation(provider);
        let resolved = join_all(unique.iter().map(|path| async move {
            let repo = paced
                .repositories(descriptor, source, path)
                .await
                .ok()
                .and_then(|repositories| repositories.into_iter().next())
                .unwrap_or_default();
            (path.clone(), repo.trim().to_owned())
        }))
        .await;
        let grouped = group_projects_by_repo(
            resolved
                .into_iter()
                .filter(|(_, repo)| !repo.is_empty())
                .collect(),
        );
        let limit = if watch {
            Some(WATCH_PAGE)
        } else {
            (query.state == StateFilter::All).then_some(ALL_LIMIT)
        };
        let page = |kind| ItemQuery {
            kind: Some(kind),
            assigned_to_me: watch && query.assigned_to_me,
            state: query.state,
            search: String::new(),
            limit,
        };
        let found = if query.assigned_to_me && !watch {
            let local: HashMap<String, &str> = grouped
                .iter()
                .map(|(path, repo)| (repo.to_lowercase(), path.as_str()))
                .collect();
            let local = &local;
            join_all([WorkItemKind::Issue, WorkItemKind::Pr].map(|kind| {
                let page = page(kind);
                async move {
                    let lease = paced.lease(descriptor).await?;
                    let found = source.items(&ItemScope::Todos, &page).await;
                    if let Err(error) = &found {
                        paced.record(provider, lease.generation(), Outcome::of_error(error));
                    }
                    let found = found?;
                    Ok::<Vec<InboxItem>, ForgeError>(
                        found
                            .into_iter()
                            .map(|mut item| {
                                item.provider = provider;
                                item.project_path = local
                                    .get(&item.repo.to_lowercase())
                                    .map_or_else(String::new, |path| (*path).to_owned());
                                item
                            })
                            .collect(),
                    )
                }
            }))
            .await
        } else {
            join_all(
                grouped
                    .iter()
                    .flat_map(|project| {
                        [WorkItemKind::Issue, WorkItemKind::Pr].map(|kind| (project, kind))
                    })
                    .map(|((path, repo), kind)| {
                        let page = page(kind);
                        async move {
                            let lease = paced.lease(descriptor).await?;
                            let scope = ItemScope::Repository {
                                cwd: path.clone(),
                                repo: repo.clone(),
                            };
                            let found = source.items(&scope, &page).await;
                            if let Err(error) = &found {
                                paced.record(
                                    provider,
                                    lease.generation(),
                                    Outcome::of_error(error),
                                );
                            }
                            let found = found?;
                            Ok::<Vec<InboxItem>, ForgeError>(
                                found
                                    .into_iter()
                                    .map(|mut item| {
                                        item.provider = provider;
                                        item.project_path = path.clone();
                                        if item.repo.is_empty() {
                                            item.repo = repo.clone();
                                        }
                                        item
                                    })
                                    .collect(),
                            )
                        }
                    }),
            )
            .await
        };
        let full = watch
            && found
                .iter()
                .flatten()
                .any(|batch| batch.len() as u64 >= u64::from(WATCH_PAGE));
        let mut collected = collect(found, unique);
        if let Some(outcome) = &collected.outcome {
            paced.record(provider, since, outcome.clone());
        }
        if full {
            collected.capped = Some(format!(
                "{} lists one page of a project's most recently updated items: \
                 {WATCH_CAP}={WATCH_PAGE}, asked for {WATCH_PAGE}",
                descriptor.label
            ));
        }
        collected
    }
}
