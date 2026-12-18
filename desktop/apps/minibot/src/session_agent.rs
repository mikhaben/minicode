use gpui::{App, AppContext, Context, Entity, Task};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::model_availability::{
    Input, Selection, resolve_model_availability,
};
use minicode_connection::link::CommandError;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::minibot::{
    MinibotProfileUpdate, MinibotProfileUpdateParams,
};
use minicode_connection::minicode_protocol::sessions::CommandReceipt;
use minicode_connection::minicode_protocol::sessions::{
    AgentModel, HostModelCatalog, HostSession, SessionConfigureParams, SessionsConfigure,
};
use minicode_connection::minicode_protocol::settings::{
    Settings, SettingsTopic, SettingsTopicParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_minibot_logic::rules::agent_options::{
    AgentOptions, HomeAgent, agent_options, picked_agent,
};

use crate::live::Live;

pub const GONE: &str = "The selected model is no longer available";

#[derive(Clone, Debug, PartialEq)]
pub enum AgentLoad {
    Loading,
    Ready(Box<AgentOptions>),
    Error(String),
}

pub struct SessionAgent {
    live: gpui::WeakEntity<Live>,
    machine: Option<(Entity<Machines>, MachineId)>,
    project: Option<String>,
    settings: Option<Settings>,
    catalog: Option<HostModelCatalog>,
    pub load: AgentLoad,
    pub busy: bool,
    pub uncertain: Option<String>,
    rename: Option<String>,
    pub error: Option<String>,
    pub switching: Option<HomeAgent>,
    sent: Option<(HomeAgent, u64)>,
    queued: Option<HomeAgent>,
    reads: Vec<Task<()>>,
}

impl SessionAgent {
    pub fn shared(live: &Entity<Live>, cx: &mut App) -> Entity<Self> {
        if let Some(agent) = live.read(cx).agent.clone() {
            return agent;
        }
        let agent = cx.new(|cx| Self::new(live.clone(), cx));
        live.update(cx, |live, _| live.agent = Some(agent.clone()));
        agent
    }

    pub fn new(live: Entity<Live>, cx: &mut Context<Self>) -> Self {
        cx.observe(&live, |agent, _, cx| agent.follow(cx)).detach();
        let catalogs = ModelCatalogs::shared(cx);
        cx.observe(&catalogs, |agent, catalogs, cx| {
            agent.sync_catalog(&catalogs, cx)
        })
        .detach();
        let mut agent = Self {
            live: live.downgrade(),
            machine: None,
            project: None,
            settings: None,
            catalog: None,
            load: AgentLoad::Loading,
            busy: false,
            uncertain: None,
            rename: None,
            error: None,
            switching: None,
            sent: None,
            queued: None,
            reads: Vec::new(),
        };
        agent.follow(cx);
        agent
    }

    pub fn row<'a>(&self, cx: &'a App) -> Option<&'a HostSession> {
        let live = self.live.upgrade()?.read(cx);
        live.home
            .as_ref()
            .filter(|home| Some(home.session.id.as_str()) == live.home_id())
    }

    pub fn shown(&self, cx: &App) -> Option<HomeAgent> {
        let row = self.row(cx)?;
        let sent = self
            .sent
            .as_ref()
            .filter(|(_, revision)| *revision == row.revision)
            .map(|(agent, _)| agent.clone());
        Some(self.queued.clone().or(sent).unwrap_or_else(|| HomeAgent {
            harness: row.session.harness,
            model: row.session.model.clone(),
            model_settings: row.session.model_settings.clone(),
        }))
    }

    #[cfg(test)]
    pub fn ready(&mut self, options: AgentOptions, cx: &mut Context<Self>) {
        self.load = AgentLoad::Ready(Box::new(options));
        cx.notify();
    }

    pub fn options(&self) -> Option<&AgentOptions> {
        match &self.load {
            AgentLoad::Ready(options) => Some(options),
            AgentLoad::Loading | AgentLoad::Error(_) => None,
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let machine = self.live.upgrade().and_then(|live| live.read(cx).machine());
        let project = self.row(cx).map(|row| row.project_id.clone());
        if machine.as_ref().map(|(_, id)| id) == self.machine.as_ref().map(|(_, id)| id) {
            if self.project != project {
                self.project = project;
                let catalogs = ModelCatalogs::shared(cx);
                self.read_catalog(&catalogs, cx);
            }
            return;
        }
        self.machine = machine;
        self.project = project;
        self.settings = None;
        self.catalog = None;
        self.load = AgentLoad::Loading;
        self.reads.clear();
        self.read(cx);
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some((machines, machine)) = self.machine.clone() else {
            return;
        };
        match machines
            .read(cx)
            .subscribe::<SettingsTopic>(&machine, SettingsTopicParams {})
        {
            Ok(mut subscription) => self.reads.push(cx.spawn(async move |this, cx| {
                while let Some(step) = subscription.next().await {
                    let gone = this.update(cx, |this, cx| match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            this.settings = Some(data.settings);
                            this.combine(cx);
                        }
                        Ok(Step::End { reason, .. }) if this.settings.is_none() => {
                            this.fail(format!("Machine settings unavailable ({reason:?})"), cx)
                        }
                        Err(error) => this.fail(error.to_string(), cx),
                        _ => {}
                    });
                    if gone.is_err() {
                        break;
                    }
                }
            })),
            Err(error) => self.load = AgentLoad::Error(error.to_string()),
        }
        let catalogs = ModelCatalogs::shared(cx);
        self.read_catalog(&catalogs, cx);
    }

    fn read_catalog(&mut self, catalogs: &Entity<ModelCatalogs>, cx: &mut Context<Self>) {
        let Some((machines, machine)) = &self.machine else {
            return;
        };
        catalogs.update(cx, |catalogs, cx| {
            catalogs.load(
                machines,
                machine,
                self.project.clone(),
                &HARNESSES,
                false,
                cx,
            )
        });
        self.sync_catalog(catalogs, cx);
    }

    fn sync_catalog(&mut self, catalogs: &Entity<ModelCatalogs>, cx: &mut Context<Self>) {
        let Some((_, machine)) = &self.machine else {
            return;
        };
        let Some(state) = catalogs.read(cx).state(machine, self.project.as_deref()) else {
            return;
        };
        let selection = self
            .row(cx)
            .map_or(Selection::Offers, |row| Selection::Bound {
                harness: row.session.harness,
            });
        let mut catalog = state.catalog.clone();
        catalog.models = resolve_model_availability(&Input::from_state(state, selection)).models;
        if self.catalog.as_ref() != Some(&catalog) {
            self.catalog = Some(catalog);
            self.combine(cx);
        }
    }

    fn combine(&mut self, cx: &mut Context<Self>) {
        if let (Some(settings), Some(catalog)) = (&self.settings, &self.catalog) {
            self.load = AgentLoad::Ready(Box::new(agent_options(settings, catalog)));
        }
        cx.notify();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        if self.options().is_none() {
            self.load = AgentLoad::Error(message);
            cx.notify();
        }
    }

    pub fn pick(&mut self, model: &AgentModel, cx: &mut Context<Self>) {
        let (Some(options), Some(shown)) = (self.options(), self.shown(cx)) else {
            return;
        };
        if model.harness == shown.harness && model.id == shown.model {
            return;
        }
        let Some(next) = picked_agent(options, &shown.harness, &shown.model_settings, model) else {
            self.error = Some(GONE.to_owned());
            cx.notify();
            return;
        };
        if next.harness != shown.harness {
            self.switching = Some(next);
            cx.notify();
            return;
        }
        self.configure(next, cx);
    }

    pub fn confirm_switch(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.switching.take() {
            self.configure(next, cx);
        }
    }

    pub fn cancel_switch(&mut self, cx: &mut Context<Self>) {
        self.switching = None;
        cx.notify();
    }

    pub fn set_settings(
        &mut self,
        values: std::collections::BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.shown(cx) else {
            return;
        };
        self.configure(
            HomeAgent {
                model_settings: values,
                ..shown
            },
            cx,
        );
    }

    pub fn configure(&mut self, next: HomeAgent, cx: &mut Context<Self>) {
        if self.busy {
            self.queued = Some(next);
            cx.notify();
            return;
        }
        let (Some((machines, machine)), Some(row)) = (self.machine.clone(), self.row(cx)) else {
            return;
        };
        let switching = next.harness != row.session.harness;
        let Some(live) = self.live.upgrade() else {
            return;
        };
        let live = live.read(cx);
        let home_name = live
            .profile
            .as_ref()
            .filter(|profile| {
                profile.home.as_ref().map(|home| home.session_id.as_str()) == live.home_id()
            })
            .map(|profile| profile.name.clone());
        self.sent = Some((next.clone(), row.revision));
        let task = machines.read(cx).request::<SessionsConfigure>(
            &machine,
            SessionConfigureParams {
                session_id: row.session.id.clone(),
                model: next.model,
                model_settings: next.model_settings,
                runtime_mode: row.session.runtime_mode,
                harness: Some(next.harness),
                app: None,
            },
            cx,
        );
        self.rename = switching.then_some(home_name).flatten();
        self.receive(task, machines, machine, cx);
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let Some((machines, machine)) = self.machine.clone() else {
            return;
        };
        if !matches!(
            machines.read(cx).status(&machine),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        ) {
            return;
        }
        let Some(command_id) = self.uncertain.take() else {
            return;
        };
        let task = machines
            .read(cx)
            .retry::<SessionsConfigure>(&machine, command_id, cx);
        self.receive(task, machines, machine, cx);
    }

    fn receive(
        &mut self,
        task: Task<Result<CommandReceipt, CommandError>>,
        machines: Entity<Machines>,
        machine: MachineId,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let home_name = self.rename.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let renamed = match (&result, home_name) {
                (Ok(_), Some(name)) => {
                    let rename = this.update(cx, |_, cx| {
                        machines.read(cx).request::<MinibotProfileUpdate>(
                            &machine,
                            MinibotProfileUpdateParams {
                                name: Some(name),
                                ..Default::default()
                            },
                            cx,
                        )
                    });
                    match rename {
                        Ok(rename) => rename.await.map(|_| ()).map_err(|error| error.to_string()),
                        Err(_) => return,
                    }
                }
                _ => Ok(()),
            };
            let _gone = this.update(cx, |this, cx| {
                this.uncertain = match &result {
                    Err(CommandError::Uncertain { command_id }) => Some(command_id.clone()),
                    _ => None,
                };
                this.busy = this.uncertain.is_some();
                if !this.busy {
                    this.rename = None;
                }
                if matches!(&result, Err(error) if !matches!(error, CommandError::Uncertain { .. }))
                {
                    this.sent = None;
                }
                this.error = result
                    .map(|_| ())
                    .map_err(|error| error.to_string())
                    .and(renamed)
                    .err();
                if !this.busy
                    && let Some(next) = this.queued.take()
                {
                    this.configure(next, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use minicode_connection::minicode_protocol::HarnessId;
    use serde_json::json;

    use super::*;

    fn model(harness: &str, id: &str) -> AgentModel {
        serde_json::from_value(json!({
            "id": id, "name": id, "harness": harness, "settings": []
        }))
        .expect("a synthetic model")
    }

    pub(crate) fn options() -> AgentOptions {
        let mut catalog = HostModelCatalog::default();
        catalog.models.insert(
            HarnessId::new("claude"),
            vec![model("claude", "opus"), model("claude", "sonnet")],
        );
        catalog
            .models
            .insert(HarnessId::new("codex"), vec![model("codex", "gpt")]);
        AgentOptions {
            catalog,
            harnesses: vec![HarnessId::new("claude"), HarnessId::new("codex")],
            favorites: Vec::new(),
            choice: None,
            fallbacks: Vec::new(),
            defaults: Default::default(),
            last_used: Default::default(),
            hidden: Vec::new(),
        }
    }
}
