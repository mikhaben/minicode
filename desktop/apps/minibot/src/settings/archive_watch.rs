use super::*;

impl SettingsSession {
    pub(super) fn read_archives(
        &mut self,
        machine: MachineId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        use minicode_connection::minicode_protocol::sessions::{
            ProjectsTopic, ProjectsTopicParams,
        };
        let subscription = self
            .machines
            .read(cx)
            .subscribe::<ProjectsTopic>(&machine, ProjectsTopicParams::default());
        let mut subscription = match subscription {
            Ok(subscription) => subscription,
            Err(error) => {
                self.archive_group(&machine, |group| group.error = Some(error.to_string()), cx);
                return;
            }
        };
        self.archive_feeds.push(cx.spawn(async move |this, cx| {
            while let Some(result) = subscription.next().await {
                let _updated = this.update(cx, |this, cx| {
                    if this.archive_generation != generation {
                        return;
                    }
                    match result {
                        Ok(
                            Step::Snapshot { data: projects, .. }
                            | Step::Event { data: projects, .. },
                        ) => {
                            let ids = projects.into_iter().map(|project| project.id).collect();
                            this.watch_archives(machine.clone(), ids, generation, cx)
                        }
                        Err(error) => this.archive_group(
                            &machine,
                            |group| group.error = Some(error.to_string()),
                            cx,
                        ),
                        Ok(Step::End { reason, .. }) => this.archive_group(
                            &machine,
                            |group| group.error = Some(format!("Projects ended: {reason:?}")),
                            cx,
                        ),
                        Ok(_) => {}
                    }
                });
            }
        }));
    }

    fn watch_archives(
        &mut self,
        machine: MachineId,
        projects: Vec<String>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        use minicode_connection::minicode_protocol::sessions::{
            SessionsListEvent, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
        };
        self.archive_projects
            .retain(|(id, project), _| id != &machine || projects.contains(project));
        let added: Vec<_> = projects
            .iter()
            .filter(|project| {
                !self
                    .archive_projects
                    .contains_key(&(machine.clone(), (*project).clone()))
            })
            .cloned()
            .collect();
        self.archives.update(cx, |archives, cx| {
            archives
                .chats
                .retain(|chat| chat.machine != machine || projects.contains(&chat.project_id));
            if let Some(group) = archives.group_mut(&machine) {
                group.reconcile_projects(&projects, &added);
            }
            cx.notify();
        });
        for project_id in added {
            let subscription = self.machines.read(cx).subscribe::<SessionsListTopic>(
                &machine,
                SessionsListParams {
                    project_id: project_id.clone(),
                    accept_unchanged: Some(false),
                    filter: None,
                    app: None,
                    known: None,
                },
            );
            let mut subscription = match subscription {
                Ok(subscription) => subscription,
                Err(error) => {
                    let message = error.to_string();
                    self.archive_group(&machine, |group| group.error = Some(message), cx);
                    continue;
                }
            };
            let machine = machine.clone();
            let key = (machine.clone(), project_id.clone());
            let task = cx.spawn(async move |this, cx| {
                while let Some(step) = subscription.next().await {
                    let gone = this.update(cx, |this, cx| {
                        if this.archive_generation != generation
                            || !this
                                .archive_projects
                                .contains_key(&(machine.clone(), project_id.clone()))
                        {
                            return;
                        }
                        match step {
                            Ok(Step::Snapshot {
                                data: SessionsListSnapshot::List(rows),
                                ..
                            }) => {
                                this.archives.update(cx, |archives, cx| {
                                    archives.chats.retain(|chat| {
                                        chat.machine != machine || chat.project_id != project_id
                                    });
                                    if let Some(group) = archives.group_mut(&machine) {
                                        group.listed(&project_id);
                                    }
                                    cx.notify();
                                });
                                for row in rows {
                                    this.archive_row(&machine, row, cx);
                                }
                            }
                            Ok(Step::Event {
                                data: SessionsListEvent::Upsert { session },
                                ..
                            }) => this.archive_row(&machine, *session, cx),
                            Ok(Step::Event {
                                data: SessionsListEvent::Remove { session_id },
                                ..
                            }) => this.archives.update(cx, |archives, cx| {
                                archives.chats.retain(|chat| {
                                    chat.machine != machine || chat.session_id != session_id
                                });
                                cx.notify();
                            }),
                            Err(error) => {
                                let message = error.to_string();
                                this.archive_group(
                                    &machine,
                                    |group| group.error = Some(message),
                                    cx,
                                )
                            }
                            Ok(Step::End { reason, .. }) => {
                                let message = format!("Archives ended: {reason:?}");
                                this.archive_group(
                                    &machine,
                                    |group| group.error = Some(message),
                                    cx,
                                )
                            }
                            _ => {}
                        }
                    });
                    if gone.is_err() {
                        break;
                    }
                }
            });
            self.archive_projects.insert(key, task);
        }
    }
}
