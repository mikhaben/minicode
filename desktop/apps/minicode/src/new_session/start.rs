use super::*;
use minicode_app_client::rules::labels::harness_title;
use minicode_app_client::rules::models::ModelCatalogState;

pub(super) struct DraftDefaults {
    defaults: ModelDefaults,
    last_used: LastUsedModel,
    hidden: Vec<HarnessId>,
}

impl DraftDefaults {
    fn is_substitute(
        &self,
        source: minicode_app_client::rules::model_availability::Source,
        picks: &[Start],
    ) -> bool {
        !matches!(
            source,
            minicode_app_client::rules::model_availability::Source::Preferred
        ) && (!picks.is_empty()
            || self.defaults.default_harness.is_some()
            || self
                .last_used
                .harness
                .zip(self.last_used.model.as_ref())
                .is_some())
    }

    fn resolve(&self, state: &ModelCatalogState, picks: &[Start]) -> Decision {
        resolve_model_availability(&AvailabilityInput {
            catalog: state.catalog.clone(),
            hidden: self.hidden.clone(),
            default_ids: self.defaults.default_models.clone(),
            pending: HARNESSES
                .into_iter()
                .filter(|id| !state.settled(&[*id]))
                .collect(),
            read_errors: state.read_errors.clone(),
            selection: new_model_selection(
                &self.defaults,
                &self.last_used,
                &picks.iter().map(Preference::from).collect::<Vec<_>>(),
            ),
            ..Default::default()
        })
        .selection
    }
}

pub(crate) struct RetargetDraft {
    picks: Vec<Start>,
    intent: DraftStart,
    input: Option<Draft>,
    draft_mode: bool,
}

pub(crate) struct StartResolution {
    pub(crate) start: Option<Start>,
    pub(crate) catalog: HostModelCatalog,
    pub(crate) substitute: bool,
}

pub fn load_start(
    machine: &Machine,
    project_id: impl Into<Option<String>>,
    cx: &mut gpui::App,
) -> Task<Result<(Option<Start>, HostModelCatalog), String>> {
    let task = load_start_with_picks(machine, project_id, Vec::new(), cx);
    cx.spawn(async move |_| task.await.map(|result| (result.start, result.catalog)))
}

pub(crate) fn load_start_with_picks(
    machine: &Machine,
    project_id: impl Into<Option<String>>,
    picks: Vec<Start>,
    cx: &mut gpui::App,
) -> Task<Result<StartResolution, String>> {
    let project_id = project_id.into();
    let settings = load_defaults(machine, cx);
    let catalogs = ModelCatalogs::shared(cx);
    let (changed, mut changes) = unbounded();
    let watch = cx.observe(&catalogs, move |_, _| {
        let _ = changed.unbounded_send(());
    });
    catalogs.update(cx, |catalogs, cx| {
        catalogs.load(
            &machine.machines,
            &machine.id,
            project_id.clone(),
            &HARNESSES,
            false,
            cx,
        )
    });
    let machine_id = machine.id.clone();
    cx.spawn(async move |cx| {
        let _watch = watch;
        let defaults = settings.await?;
        let (decision, catalog) = loop {
            let available = catalogs.read_with(cx, |catalogs, _| {
                let state = catalogs.state(&machine_id, project_id.as_deref())?;
                let decision = defaults.resolve(state, &picks);
                (!matches!(decision, Decision::Waiting)).then(|| (decision, state.catalog.clone()))
            });
            if let Some(available) = available {
                break available;
            }
            if changes.next().await.is_none() {
                return Err("The model list stopped loading".to_owned());
            }
        };
        match decision {
            Decision::Chosen { effective, source } => Ok(StartResolution {
                start: Some(effective.into()),
                catalog,
                substitute: defaults.is_substitute(source, &picks),
            }),
            Decision::ReadFailed { message } => Err(message),
            Decision::Blocked { failure } => Err(failure_text(&failure.harness, &failure.message)),
            Decision::Empty { failures } if !failures.is_empty() => {
                Err(std::iter::once("No models available".to_owned())
                    .chain(
                        failures
                            .into_iter()
                            .map(|failure| failure_text(&failure.harness, &failure.message)),
                    )
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            _ => Ok(StartResolution {
                start: None,
                catalog,
                substitute: false,
            }),
        }
    })
}

fn load_defaults(machine: &Machine, cx: &mut App) -> Task<Result<DraftDefaults, String>> {
    let settings = machine.request::<SettingsGet>(
        SettingsGetParams {
            keys: vec![
                SettingKey::ModelsDefaults,
                SettingKey::ModelsLastUsed,
                SettingKey::ModelsPickerHidden,
            ],
        },
        cx,
    );
    cx.spawn(async move |_| {
        let settings = settings.await.map_err(problem)?;
        let (mut defaults, mut last_used, mut hidden) = (
            ModelDefaults::default(),
            LastUsedModel::default(),
            Vec::new(),
        );
        for value in settings.values {
            match value {
                SettingChange::ModelsDefaults(value) => defaults = value,
                SettingChange::ModelsLastUsed(value) => last_used = value,
                SettingChange::ModelsPickerHidden(value) => hidden = value,
                _ => {}
            }
        }
        Ok(DraftDefaults {
            defaults,
            last_used,
            hidden,
        })
    })
}

impl NewSession {
    pub(crate) fn retarget_draft(&self, cx: &App) -> RetargetDraft {
        let composer = self.composer.read(cx);
        RetargetDraft {
            picks: self.picks.clone(),
            intent: composer.draft_start(),
            input: composer.draft(cx),
            draft_mode: composer.draft_selected(),
        }
    }

    pub(crate) fn restore_retarget(&mut self, state: RetargetDraft, cx: &mut Context<Self>) {
        self.seed_project(None, cx);
        self.picks = state.picks;
        self.restore_start(state.intent, cx);
        if let Some(mut input) = state.input {
            input.workspace_preparation = Default::default();
            self.restore(input, cx);
        }
        if state.draft_mode {
            self.composer.update(cx, |composer, cx| {
                composer.set_draft_mode(true, cx);
            });
        }
    }

    pub(crate) fn snapshot(
        &self,
        id: &str,
    ) -> Option<minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub> {
        use minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub;
        if self.created.is_some() {
            return None;
        }
        let start = self.picks.first();
        Some(WorkspaceSessionStub {
            id: id.to_owned(),
            pending_model_choice: start.is_none(),
            backend: None,
            cwd: self.cwd.clone(),
            harness: start.map_or(HarnessId::new("claude"), |s| s.choice.harness),
            model: start.map_or_else(String::new, |s| s.choice.model.clone()),
            model_settings: start.map_or_else(BTreeMap::new, |s| s.choice.model_settings.clone()),
            runtime_mode: start.map_or(RuntimeMode::Supervised, |s| s.access),
            title: "New chat".into(),
            inbox_ask: None,
            provider_session_id: None,
            branch: None,
            worktree_cwd: self.work_in.clone(),
            worktree_removed: false,
        })
    }

    pub(crate) fn restore_choice(
        &mut self,
        stub: &minicode_app_client::rules::workspace_tabs::WorkspaceSessionStub,
        cx: &mut Context<Self>,
    ) {
        if stub.pending_model_choice {
            return;
        }
        self.restore_model_choice(
            Start {
                choice: NewChatChoice {
                    harness: stub.harness,
                    model: stub.model.clone(),
                    model_settings: stub.model_settings.clone(),
                },
                access: stub.runtime_mode,
            },
            cx,
        );
    }

    pub(crate) fn restore_model_choice(&mut self, start: Start, cx: &mut Context<Self>) {
        self.remember_pick(start, cx);
    }

    pub(crate) fn seed_project(&mut self, seed: Option<Start>, cx: &mut Context<Self>) {
        self.automatic = None;
        self.picks = seed.into_iter().collect();
        self.set_choice(Choice::Loading, cx);
        let catalogs = ModelCatalogs::shared(cx);
        catalogs.update(cx, |catalogs, cx| {
            catalogs.load(
                &self.machine.machines,
                &self.machine.id,
                self.project_id.clone(),
                &HARNESSES,
                false,
                cx,
            )
        });
        let defaults = load_defaults(&self.machine, cx);
        self._loading = cx.spawn(async move |session, cx| {
            let result = defaults.await;
            let _ = session.update(cx, |session, cx| match result {
                Ok(defaults) => {
                    session.automatic = Some(defaults);
                    session.sync_default(cx);
                }
                Err(error) => session.set_choice(Choice::Failed(error), cx),
            });
        });
        cx.notify();
    }

    pub(crate) fn refresh_if_unsettled(&mut self, cx: &mut Context<Self>) {
        if self.creating || self.created.is_some() {
            return;
        }
        if self.automatic.is_none() || matches!(self.choice, Choice::Failed(_)) {
            self.refresh_project(cx);
        }
    }

    pub(super) fn machine_changed(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.machine.machines.read(cx).status(&self.machine.id),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        ) {
            self.refresh_if_unsettled(cx);
        }
    }

    pub(crate) fn reconcile_project_id(
        &mut self,
        project_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.creating || self.created.is_some() {
            return;
        }
        if self.project_id == project_id
            && self.automatic.is_some()
            && !matches!(self.choice, Choice::Failed(_))
        {
            return;
        }
        self.project_id = project_id;
        self.refresh_project(cx);
    }

    #[cfg(test)]
    pub(crate) fn project_id(&self) -> Option<&str> {
        self.project_id.as_deref()
    }

    pub(super) fn refresh_project(&mut self, cx: &mut Context<Self>) {
        match self.choice.clone() {
            Choice::Ready(start) | Choice::Retargeting(start) => {
                self.set_choice(Choice::Retargeting(start), cx);
            }
            _ => {
                let (project_id, cwd) = (self.project_id.clone(), self.cwd.clone());
                self.composer.update(cx, |composer, cx| {
                    composer.follow_draft(project_id, cwd, String::new(), cx);
                });
            }
        }
        let catalogs = ModelCatalogs::shared(cx);
        catalogs.update(cx, |catalogs, cx| {
            catalogs.load(
                &self.machine.machines,
                &self.machine.id,
                self.project_id.clone(),
                &HARNESSES,
                false,
                cx,
            )
        });
        if self.automatic.is_some() {
            self.sync_default(cx);
        }
        let defaults = load_defaults(&self.machine, cx);
        self._loading = cx.spawn(async move |session, cx| {
            let result = defaults.await;
            let _ = session.update(cx, |session, cx| match result {
                Ok(defaults) => {
                    session.automatic = Some(defaults);
                    session.sync_default(cx);
                }
                Err(error) if session.automatic.is_none() => {
                    session.set_choice(Choice::Failed(error), cx);
                }
                Err(_) => {}
            });
        });
        cx.notify();
    }

    pub(super) fn catalog<'a>(&self, cx: &'a App) -> Option<&'a ModelCatalogState> {
        ModelCatalogs::read_shared(cx)?.state(&self.machine.id, self.project_id.as_deref())
    }

    pub(super) fn remember_pick(&mut self, start: Start, cx: &mut Context<Self>) {
        let same = |other: &Start| {
            start.choice.harness == other.choice.harness && start.choice.model == other.choice.model
        };
        self.picks.retain(|other| !same(other));
        self.picks.insert(0, start.clone());
        self.sync_default(cx);
    }

    pub(super) fn sync_default(&mut self, cx: &mut Context<Self>) {
        let Some(defaults) = &self.automatic else {
            return;
        };
        let Some(state) = self.catalog(cx) else {
            return;
        };
        let (choice, substitute) = match defaults.resolve(state, &self.picks) {
            Decision::Chosen { effective, source } => (
                Choice::Ready(effective.into()),
                defaults.is_substitute(source, &self.picks),
            ),
            Decision::Waiting if matches!(self.choice, Choice::Retargeting(_)) => {
                cx.notify();
                return;
            }
            Decision::Waiting => (Choice::Loading, false),
            Decision::ReadFailed { message } => (Choice::Failed(message), false),
            Decision::Blocked { failure } => (
                Choice::Failed(failure_text(&failure.harness, &failure.message)),
                false,
            ),
            Decision::Empty { failures } => (Choice::NoCli(failures), false),
            _ => (Choice::Loading, false),
        };
        if self.choice == choice {
            if let Choice::Ready(start) = &choice
                && self.composer.read(cx).followed_project_id() != self.project_id.as_deref()
            {
                let project_id = self.project_id.clone();
                let start = start.clone();
                self.composer.update(cx, |composer, cx| {
                    composer.follow_start(project_id, &start.choice, start.access, cx);
                });
            }
            cx.notify();
        } else {
            self.set_choice(choice, cx);
        }
        self.composer
            .update(cx, |composer, cx| composer.set_substitute(substitute, cx));
    }

    pub(super) fn notices(&self, cx: &Context<Self>) -> Vec<Notice> {
        let entity = cx.weak_entity();
        if let Some(error) = &self.error {
            return vec![Notice {
                text: error.clone(),
                detail: None,
                alert: true,
                actions: vec![NoticeAction {
                    label: DISMISS,
                    run: Rc::new(move |_, cx| {
                        let _ = entity.update(cx, |session, cx| {
                            session.error = None;
                            cx.notify();
                        });
                    }),
                }],
                disabled: false,
            }];
        }
        let retry = NoticeAction {
            label: crate::session_notice::RETRY,
            run: Rc::new(move |_, cx| {
                let _ = entity.update(cx, |draft, cx| {
                    if matches!(
                        draft.machine.machines.read(cx).status(&draft.machine.id),
                        Some(
                            minicode_connection::link::MachineStatus::Failed { .. }
                                | minicode_connection::link::MachineStatus::Reconnecting { .. }
                        )
                    ) {
                        draft.machine.machines.read(cx).reconnect(&draft.machine.id);
                        return;
                    }
                    ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
                        catalogs.load(
                            &draft.machine.machines,
                            &draft.machine.id,
                            draft.project_id.clone(),
                            &HARNESSES,
                            true,
                            cx,
                        )
                    });
                    if draft.automatic.is_none() {
                        draft.refresh_project(cx);
                    }
                });
            }),
        };
        match &self.choice {
            Choice::NoCli(failures) => {
                let mut notices = vec![Notice {
                    text: "No models available".to_owned(),
                    detail: None,
                    alert: false,
                    actions: Vec::new(),
                    disabled: false,
                }];
                notices.extend(failures.iter().map(|failure| Notice {
                    text: failure_text(&failure.harness, &failure.message),
                    detail: None,
                    alert: true,
                    actions: Vec::new(),
                    disabled: false,
                }));
                if let Some(last) = notices.last_mut() {
                    last.actions.push(retry);
                }
                notices
            }
            Choice::Failed(error) => vec![Notice {
                text: error.clone(),
                detail: None,
                alert: true,
                actions: vec![retry],
                disabled: false,
            }],
            _ => Vec::new(),
        }
    }
}

fn failure_text(harness: &HarnessId, message: &str) -> String {
    format!(
        "{}: {message}",
        harness_title(harness).unwrap_or(harness.as_str())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::TestAppContext;
    use minicode_app_client::rules::composer_action::ComposerPrimaryAction;
    use serde_json::{Value, json};

    fn ready_draft(cx: &mut TestAppContext) -> (Fixture, Entity<NewSession>) {
        let fixture = Fixture::new(cx);
        let draft = cx.new(|cx| {
            NewSession::new(
                fixture.machine.clone(),
                "Mac".into(),
                Some("project-atlas".into()),
                "/Users/demo/code/atlas-api".into(),
                cx,
            )
        });
        until(cx, "the initial catalog is ready", |cx| {
            let draft = draft.read(cx);
            draft.start().is_some()
                && draft
                    .catalog(cx)
                    .is_some_and(|state| state.settled(&HARNESSES))
        });
        (fixture, draft)
    }

    fn catalog(draft: &Entity<NewSession>, models: Value, errors: Value, cx: &mut TestAppContext) {
        let catalog = serde_json::from_value(json!({"models": models, "errors": errors}))
            .expect("synthetic catalog");
        let state = HARNESSES
            .into_iter()
            .fold(ModelCatalogState::default(), |state, harness| {
                state
                    .read(harness, &catalog)
                    .expect("catalog phase changed")
            });
        draft.update(cx, |draft, cx| {
            ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
                catalogs.set_state(
                    &draft.machine.machines,
                    &draft.machine.id,
                    draft.project_id.as_deref(),
                    state,
                    cx,
                )
            });
        });
        cx.run_until_parked();
    }

    fn models() -> Value {
        json!({
            "claude": [{"id":"claude:opus-5-5","harness":"claude","name":"Claude"}],
            "codex": [{"id":"codex:gpt-5.4","harness":"codex","name":"GPT"}],
            "pi": [{"id":"pi:default","harness":"pi","name":"Pi"}]
        })
    }

    #[gpui::test]
    fn a_failed_desktop_default_sends_the_first_message_with_the_available_last_used_model(
        cx: &mut TestAppContext,
    ) {
        let (fixture, draft) = ready_draft(cx);
        draft.update(cx, |draft, _| {
            draft.automatic = Some(DraftDefaults {
                defaults: ModelDefaults {
                    default_harness: Some(HarnessId::new("claude")),
                    ..Default::default()
                },
                last_used: LastUsedModel {
                    harness: Some(HarnessId::new("pi")),
                    model: Some("pi:default".into()),
                    ..Default::default()
                },
                hidden: Vec::new(),
            });
        });
        catalog(&draft, models(), json!({"claude":"Sign in to Claude"}), cx);
        draft.update(cx, |draft, cx| {
            assert!(draft.notices(cx).is_empty());
            assert_eq!(
                draft.start().expect("a usable start").choice.model,
                "pi:default"
            );
            draft.create(
                "Use the available model".into(),
                Vec::new(),
                First::Send,
                cx,
            );
        });
        until(cx, "the first message was sent with Pi", |_| {
            fixture.calls("sessions.create").iter().any(|frame| {
                frame["params"]["harness"] == "pi"
                    && frame["params"]["initialMessage"]["text"] == "Use the available model"
            })
        });
    }

    #[gpui::test]
    fn a_failed_desktop_pick_returns_to_the_previous_model_and_only_an_empty_catalog_warns(
        cx: &mut TestAppContext,
    ) {
        let (_fixture, draft) = ready_draft(cx);
        catalog(&draft, models(), json!({}), cx);
        draft.update(cx, |draft, cx| {
            draft.pick_start(
                NewChatChoice {
                    harness: HarnessId::new("codex"),
                    model: "codex:gpt-5.4".into(),
                    model_settings: Default::default(),
                },
                RuntimeMode::Supervised,
                cx,
            );
            draft
                .composer
                .update(cx, |composer, cx| composer.set_text("Ship it", cx));
        });
        catalog(&draft, models(), json!({"codex":"Sign in to Codex"}), cx);
        draft.update(cx, |draft, cx| {
            assert_eq!(
                draft.start().expect("previous model").choice.model,
                "claude:opus-5-5"
            );
            assert_eq!(
                draft.composer.read(cx).primary_action(cx),
                ComposerPrimaryAction::Send
            );
            assert!(draft.notices(cx).is_empty());
        });
        catalog(&draft, models(), json!({}), cx);
        draft.read_with(cx, |draft, cx| {
            assert_eq!(
                draft
                    .start()
                    .expect("the explicit model recovered")
                    .choice
                    .model,
                "codex:gpt-5.4"
            );
            assert_eq!(
                draft.composer.read(cx).primary_action(cx),
                ComposerPrimaryAction::Send
            );
        });
        catalog(
            &draft,
            json!({}),
            json!({"claude":"Sign in to Claude","codex":"Sign in to Codex"}),
            cx,
        );
        draft.update(cx, |draft, cx| {
            assert_eq!(
                draft.composer.read(cx).primary_action(cx),
                ComposerPrimaryAction::DisabledSend
            );
            let notices = draft.notices(cx);
            assert_eq!(
                notices
                    .iter()
                    .map(|notice| notice.text.as_str())
                    .collect::<Vec<_>>(),
                [
                    "No models available",
                    "Claude Code: Sign in to Claude",
                    "Codex: Sign in to Codex"
                ]
            );
            assert_eq!(
                notices
                    .iter()
                    .flat_map(|notice| notice.actions.iter().map(|action| action.label))
                    .collect::<Vec<_>>(),
                ["Retry"]
            );
        });
    }

    #[gpui::test]
    fn retargeting_a_ready_new_session_keeps_controls_visible_but_gates_send_until_settled(
        cx: &mut TestAppContext,
    ) {
        let (fixture, draft) = ready_draft(cx);
        catalog(&draft, models(), json!({}), cx);
        let initial_model = draft.read_with(cx, |draft, cx| {
            assert_eq!(
                draft.composer.read(cx).models_phase(cx),
                Some(minicode_app_client::rules::models::CatalogPhase::Ready)
            );
            assert!(draft.composer.read(cx).model_picker().is_some());
            assert!(draft.composer.read(cx).access_picker().is_some());
            draft.start().expect("initial start").choice.model.clone()
        });
        draft.update(cx, |draft, cx| {
            draft
                .composer
                .update(cx, |composer, cx| composer.set_text("Early send", cx));
            draft.retarget(
                "project-minicode".into(),
                "/Users/demo/code/minicode".into(),
                cx,
            );
            assert!(
                draft.start().is_none(),
                "submission waits until the retargeted project's catalog settles"
            );
            assert_eq!(
                draft
                    .displayed_start()
                    .expect("displayed choice stays visible while retargeting")
                    .choice
                    .model,
                initial_model
            );
            assert!(draft.composer.read(cx).model_picker().is_some());
            assert!(draft.composer.read(cx).access_picker().is_some());
            assert_eq!(
                draft.composer.read(cx).models_phase(cx),
                Some(minicode_app_client::rules::models::CatalogPhase::Ready)
            );
            assert_eq!(
                draft.composer.read(cx).primary_action(cx),
                ComposerPrimaryAction::DisabledSend
            );
            draft.create("Early send".into(), Vec::new(), First::Send, cx);
        });
        assert!(
            fixture.calls("sessions.create").is_empty(),
            "a quick submit during retargeting cannot send with the previous project's model"
        );
        catalog(&draft, models(), json!({"claude": "Sign in to Claude"}), cx);
        draft.update(cx, |draft, cx| {
            let resolved = draft.start().expect("validated model for target project");
            assert_eq!(resolved.choice.harness, HarnessId::new("codex"));
            assert_eq!(resolved.choice.model, "codex:gpt-5.4");
            assert_eq!(
                draft.composer.read(cx).followed_project_id(),
                Some("project-minicode")
            );
            assert_eq!(
                draft.composer.read(cx).models_phase(cx),
                Some(minicode_app_client::rules::models::CatalogPhase::Ready)
            );
            assert_eq!(
                draft.composer.read(cx).primary_action(cx),
                ComposerPrimaryAction::Send
            );
            draft.create("Validated send".into(), Vec::new(), First::Send, cx);
        });
        until(
            cx,
            "the retargeted project sends with its validated model",
            |_| {
                fixture.calls("sessions.create").iter().any(|frame| {
                    frame["params"]["projectId"] == "project-minicode"
                        && frame["params"]["harness"] == "codex"
                        && frame["params"]["initialMessage"]["text"] == "Validated send"
                })
            },
        );
    }
}
