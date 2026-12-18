use super::*;

impl Workspace {
    pub(super) fn follow_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        let (env, raw) = unscoped(&project_id);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let reopen = self
            .remote_lists
            .held
            .entry(project_id.clone())
            .or_default()
            .reopening(SessionsListParams {
                project_id: raw.clone(),
                ..Default::default()
            });
        let subscribed = machine.subscribe_reopening::<SessionsListTopic>(reopen, cx);
        let sessions = self.feed(
            subscribed,
            Source::Sessions,
            project_id.clone(),
            |project_id, step| Feed::Sessions { project_id, step },
            cx,
        );
        let folders = self.follow::<FoldersTopic>(
            &machine,
            Source::Folders,
            project_id.clone(),
            FoldersTopicParams {
                project_id: raw.clone(),
                app: None,
            },
            |project_id, step| Feed::Folders { project_id, step },
            cx,
        );
        let pins = self.follow::<PinsTopic>(
            &machine,
            Source::Pins,
            project_id.clone(),
            PinsTopicParams {
                project_id: raw,
                app: None,
            },
            |project_id, step| Feed::Pins { project_id, step },
            cx,
        );
        self.remote_lists.listing.insert(project_id.clone());
        self.project_feeds
            .insert(project_id, vec![sessions, folders, pins]);
    }

    pub(super) fn follow_unfollowed_projects(&mut self, cx: &mut Context<Self>) {
        let unfollowed = self
            .sessions
            .projects()
            .iter()
            .map(|project| project.id.clone())
            .filter(|id| unscoped(id).0.is_some() || self.sessions.projects_listed())
            .filter(|id| !self.project_feeds.contains_key(id))
            .collect::<Vec<_>>();
        for project_id in unfollowed {
            self.follow_project(project_id, cx);
        }
    }
}
