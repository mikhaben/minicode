use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::models::{CatalogPhase, ModelCatalogState, model_id_name};
use minicode_client::Step;
use minicode_protocol::backend::NoParams;
use minicode_protocol::sessions::{
    HostModelCatalog, ModelsChangedTopic, ModelsList, ModelsListParams,
};
use minicode_protocol::{EndReason, HarnessId};

use crate::link::{CommandError, MachineStatus};
use crate::machines::{MachineId, Machines};

type Project = Option<String>;

pub const RESUBSCRIBE: Duration = Duration::from_secs(1);
const RETRY_CAP: Duration = Duration::from_secs(60);

fn retry_backoff(attempt: u32) -> Duration {
    RESUBSCRIBE
        .saturating_mul(1 << attempt.min(6))
        .min(RETRY_CAP)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Initial,
    Refresh,
    RecoverFailed,
}

#[derive(Default)]
struct Scope {
    state: ModelCatalogState,
    active: bool,
    running: HashMap<HarnessId, Task<()>>,
    dirty: HashSet<HarnessId>,
    retry_after: HashMap<HarnessId, (u32, Instant)>,
}

struct Machine {
    machines: Entity<Machines>,
    online: bool,
    ready: bool,
    epoch: u64,
    scopes: HashMap<Project, Scope>,
    watch: Option<Task<()>>,
    _status: Subscription,
}

pub struct ModelCatalogs {
    machines: HashMap<MachineId, Machine>,
}

#[derive(Default)]
struct Shared(Option<Entity<ModelCatalogs>>);

impl Global for Shared {}

fn adopt(
    state: &mut ModelCatalogState,
    step: impl FnOnce(&ModelCatalogState) -> Option<ModelCatalogState>,
) -> bool {
    match step(state) {
        Some(next) => {
            *state = next;
            true
        }
        None => false,
    }
}

fn problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error) => error.message,
        other => other.to_string(),
    }
}

impl ModelCatalogs {
    pub fn shared(cx: &mut App) -> Entity<ModelCatalogs> {
        if let Some(catalogs) = cx.default_global::<Shared>().0.clone() {
            return catalogs;
        }
        let catalogs = cx.new(|_| ModelCatalogs {
            machines: HashMap::new(),
        });
        cx.global_mut::<Shared>().0 = Some(catalogs.clone());
        catalogs
    }

    pub fn read_shared(cx: &App) -> Option<&ModelCatalogs> {
        Some(cx.try_global::<Shared>()?.0.as_ref()?.read(cx))
    }

    pub fn state(&self, machine: &MachineId, project: Option<&str>) -> Option<&ModelCatalogState> {
        self.machines
            .get(machine)?
            .scopes
            .get(&project.map(str::to_owned))
            .map(|scope| &scope.state)
    }

    pub fn display_name<'a>(&'a self, machine: &MachineId, id: &'a str) -> &'a str {
        self.state(machine, None)
            .map_or_else(|| model_id_name(id), |state| state.display_name(id))
    }

    pub fn ensure(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        cx: &mut Context<Self>,
    ) {
        self.load(machines, machine, None, &HARNESSES, false, cx);
    }

    pub fn ensure_project(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        project: &str,
        cx: &mut Context<Self>,
    ) {
        self.load(
            machines,
            machine,
            Some(project.to_owned()),
            &HARNESSES,
            false,
            cx,
        );
    }

    pub fn load(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        project: Project,
        harnesses: &[HarnessId],
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.attach(machines, machine, cx);
        let Some(entry) = self.machines.get_mut(machine) else {
            return;
        };
        let ready = entry.ready;
        let scope = entry.scopes.entry(project.clone()).or_default();
        scope.active = true;
        if !refresh && scope.state.settled(harnesses) {
            return;
        }
        if !ready {
            let mut changed = false;
            for harness in harnesses {
                if scope.state.phase(harness) == CatalogPhase::Idle {
                    changed |= adopt(&mut scope.state, |state| state.loading(*harness));
                }
            }
            if changed {
                cx.notify();
            }
            return;
        }
        let mode = if refresh {
            ReadMode::Refresh
        } else {
            ReadMode::Initial
        };
        for harness in harnesses {
            self.read(machine, &project, harness, mode, cx);
        }
    }

    pub fn retry_failed(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        project: Project,
        harnesses: &[HarnessId],
        cx: &mut Context<Self>,
    ) {
        self.attach(machines, machine, cx);
        let Some(entry) = self.machines.get_mut(machine) else {
            return;
        };
        if !entry.online || !entry.ready {
            return;
        }
        let scope = entry.scopes.entry(project.clone()).or_default();
        scope.active = true;
        let now = cx.background_executor().now();
        let failed: Vec<HarnessId> = harnesses
            .iter()
            .copied()
            .filter(|harness| {
                scope.state.phase(harness) == CatalogPhase::Failed
                    && !scope.running.contains_key(harness)
                    && scope
                        .retry_after
                        .get(harness)
                        .is_none_or(|(_, deadline)| now >= *deadline)
            })
            .collect();
        for harness in failed {
            self.read(machine, &project, &harness, ReadMode::RecoverFailed, cx);
        }
    }

    #[cfg(feature = "testing")]
    pub fn set_state(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        project: Option<&str>,
        state: ModelCatalogState,
        cx: &mut Context<Self>,
    ) {
        self.attach(machines, machine, cx);
        if let Some(entry) = self.machines.get_mut(machine) {
            let scope = entry.scopes.entry(project.map(str::to_owned)).or_default();
            scope.running.clear();
            scope.dirty.clear();
            scope.retry_after.clear();
            scope.state = state;
            cx.notify();
        }
    }

    fn attach(&mut self, machines: &Entity<Machines>, machine: &MachineId, cx: &mut Context<Self>) {
        if self.machines.contains_key(machine) {
            return;
        }
        let id = machine.clone();
        let status = cx.observe(machines, move |catalogs, machines, cx| {
            catalogs.status_changed(&id, &machines, cx)
        });
        self.machines.insert(
            machine.clone(),
            Machine {
                machines: machines.clone(),
                online: false,
                ready: false,
                epoch: 0,
                scopes: HashMap::new(),
                watch: None,
                _status: status,
            },
        );
        self.status_changed(machine, machines, cx);
    }

    fn status_changed(
        &mut self,
        id: &MachineId,
        machines: &Entity<Machines>,
        cx: &mut Context<Self>,
    ) {
        let online = matches!(
            machines.read(cx).status(id),
            Some(MachineStatus::Open { .. })
        );
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if entry.online == online {
            return;
        }
        entry.online = online;
        entry.ready = false;
        entry.epoch += 1;
        entry.watch = None;
        for scope in entry.scopes.values_mut() {
            scope.running.clear();
            scope.dirty.clear();
            scope.retry_after.clear();
        }
        if !online {
            cx.notify();
            return;
        }
        let epoch = entry.epoch;
        self.watch(id, epoch, cx);
    }

    fn watch(&mut self, id: &MachineId, epoch: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if entry.epoch != epoch || !entry.online {
            return;
        }
        let subscription = entry
            .machines
            .read(cx)
            .subscribe::<ModelsChangedTopic>(id, NoParams::default());
        let id = id.clone();
        entry.watch = Some(cx.spawn(async move |catalogs, cx| {
            let Ok(mut subscription) = subscription else {
                let _ = catalogs.update(cx, |catalogs, cx| {
                    catalogs.receive(&id, epoch, Vec::new(), cx)
                });
                return;
            };
            let mut lasting = true;
            while let Some(step) = subscription.next().await {
                let harnesses = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data.harnesses,
                    Ok(Step::End {
                        reason: EndReason::NotFound | EndReason::Forbidden,
                        ..
                    }) => {
                        lasting = false;
                        break;
                    }
                    Ok(Step::End { .. }) | Err(_) => break,
                    Ok(_) => continue,
                };
                let gone = catalogs.update(cx, |catalogs, cx| {
                    catalogs.receive(&id, epoch, harnesses, cx)
                });
                if gone.is_err() {
                    return;
                }
            }
            if !lasting {
                let _ = catalogs.update(cx, |catalogs, cx| {
                    catalogs.receive(&id, epoch, Vec::new(), cx)
                });
                return;
            }
            cx.background_executor().timer(RESUBSCRIBE).await;
            let _ = catalogs.update(cx, |catalogs, cx| catalogs.rewatch(&id, epoch, cx));
        }));
    }

    fn rewatch(&mut self, id: &MachineId, epoch: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        entry.ready = false;
        self.watch(id, epoch, cx);
    }

    fn receive(
        &mut self,
        id: &MachineId,
        epoch: u64,
        harnesses: Vec<HarnessId>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        let wanted: Vec<HarnessId> = HARNESSES
            .into_iter()
            .filter(|harness| !entry.ready || harnesses.contains(harness))
            .collect();
        entry.ready = true;
        let active: Vec<Project> = entry
            .scopes
            .iter()
            .filter(|(_, scope)| scope.active)
            .map(|(project, _)| project.clone())
            .collect();
        for project in active {
            for harness in &wanted {
                let Some(scope) = self
                    .machines
                    .get_mut(id)
                    .and_then(|entry| entry.scopes.get_mut(&project))
                else {
                    continue;
                };
                if scope.running.contains_key(harness) {
                    scope.dirty.insert(*harness);
                } else {
                    self.read(id, &project, harness, ReadMode::Refresh, cx);
                }
            }
        }
    }

    fn read(
        &mut self,
        id: &MachineId,
        project: &Project,
        harness: &HarnessId,
        mode: ReadMode,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if !entry.online || !entry.ready {
            return;
        }
        let epoch = entry.epoch;
        let machines = entry.machines.clone();
        let Some(scope) = entry.scopes.get_mut(project) else {
            return;
        };
        match mode {
            ReadMode::Initial => {
                if scope.running.contains_key(harness)
                    || scope.state.phase(harness) != CatalogPhase::Idle
                {
                    return;
                }
                if adopt(&mut scope.state, |state| state.loading(*harness)) {
                    cx.notify();
                }
            }
            ReadMode::Refresh => {
                if scope.running.contains_key(harness) {
                    return;
                }
                scope.retry_after.remove(harness);
                if adopt(&mut scope.state, |state| state.loading(*harness)) {
                    cx.notify();
                }
            }
            ReadMode::RecoverFailed => {
                if scope.running.contains_key(harness)
                    || scope.state.phase(harness) != CatalogPhase::Failed
                {
                    return;
                }
                let attempt = scope
                    .retry_after
                    .get(harness)
                    .map_or(0, |(attempt, _)| *attempt);
                let deadline = cx.background_executor().now() + retry_backoff(attempt);
                scope
                    .retry_after
                    .insert(*harness, (attempt.saturating_add(1), deadline));
            }
        }
        let request = machines.read(cx).request::<ModelsList>(
            id,
            ModelsListParams {
                project_id: project.clone(),
                harnesses: Some(vec![*harness]),
            },
            cx,
        );
        let (id, project, harness_id) = (id.clone(), project.clone(), *harness);
        let task = cx.spawn(async move |catalogs, cx| {
            let answer = request.await;
            let _ = catalogs.update(cx, |catalogs, cx| {
                catalogs.answered(&id, &project, &harness_id, epoch, answer, cx)
            });
        });
        scope.running.insert(*harness, task);
    }

    fn answered(
        &mut self,
        id: &MachineId,
        project: &Project,
        harness: &HarnessId,
        epoch: u64,
        answer: Result<HostModelCatalog, CommandError>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.machines.get_mut(id) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        let Some(scope) = entry.scopes.get_mut(project) else {
            return;
        };
        if let Some(finished) = scope.running.remove(harness) {
            finished.detach();
        }
        let again = scope.dirty.remove(harness);
        let changed = !again
            && match answer {
                Ok(catalog) => {
                    if catalog.errors.contains_key(harness) {
                        if let Some((attempt, deadline)) = scope.retry_after.get_mut(harness) {
                            *deadline = cx.background_executor().now()
                                + retry_backoff(attempt.saturating_sub(1));
                        }
                    } else {
                        scope.retry_after.remove(harness);
                    }
                    adopt(&mut scope.state, |state| state.read(*harness, &catalog))
                }
                Err(error) => {
                    if let Some((attempt, deadline)) = scope.retry_after.get_mut(harness) {
                        *deadline = cx.background_executor().now()
                            + retry_backoff(attempt.saturating_sub(1));
                    }
                    adopt(&mut scope.state, |state| {
                        state.request_failed(*harness, &problem(error))
                    })
                }
            };
        if changed {
            cx.notify();
        }
        if again {
            self.read(id, project, harness, ReadMode::Refresh, cx);
        }
    }
}
