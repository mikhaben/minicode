use minicode_app_core::machine::Machine;
use minicode_app_core::machine_settings::Data;
use gpui::{
    App, AppContext, Context, Entity, Global, IntoElement, Render, Subscription, Task, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::accounts::{
    compare_semver, harness_title_text, parse_open_code_version,
};
use minicode_connection::minicode_protocol::{
    HarnessId,
    providers::{
        ProviderBinary, ProviderParams, ProvidersInspect, ProvidersInspectParams,
        ProvidersUpdateCheck, ProvidersUpdateCheckParams, ProvidersUpdateLatest,
        ProvidersUpdateRun,
    },
};
use minicode_connection::{link::CommandError, machines::MachineId};
use minicode_ui::notice::{NoticeRow, NoticeShell};
use minicode_ui::orb::{Orb, OrbState, OrbTrack, UPDATE_FAILED_GONE, UPDATED_GONE, orb_family};
use minicode_ui::type_scale::{PX_11, TypeScaled};
use std::collections::HashMap;
#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;

pub const STARTUP_CHECK_FALLBACK: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct Update {
    pub harness: HarnessId,
    pub installed: String,
    pub latest: String,
}
#[derive(Clone, Debug)]
enum RowState {
    Updating,
    Updated(String),
    Failed(String),
    Uncertain { command_id: String, error: String },
}
#[derive(Default)]
struct UpdateOrb {
    track: OrbTrack,
    _gone: Option<Task<()>>,
}
#[derive(Default)]
struct LaunchChecks(HashMap<MachineId, Entity<Updates>>);
impl Global for LaunchChecks {}

pub struct Updates {
    machine: Machine,
    data: Option<Entity<Data>>,
    startup_ready: bool,
    checked: bool,
    updates: Vec<Update>,
    rows: HashMap<HarnessId, RowState>,
    orbs: HashMap<HarnessId, UpdateOrb>,
    closing_in: u8,
    _closing: Option<Task<()>>,
    _startup_fallback: Option<Task<()>>,
    _check: Option<Task<()>>,
    _status: Option<Subscription>,
    _settings: Option<Subscription>,
}

impl Updates {
    pub fn shared(machine: Machine, data: Entity<Data>, cx: &mut App) -> Entity<Self> {
        if let Some(updates) = cx.default_global::<LaunchChecks>().0.get(&machine.id) {
            return updates.clone();
        }
        let id = machine.id.clone();
        let updates = cx.new(|cx| Self::new(machine, data, cx));
        cx.global_mut::<LaunchChecks>()
            .0
            .insert(id, updates.clone());
        updates
    }
    fn new(machine: Machine, data: Entity<Data>, cx: &mut Context<Self>) -> Self {
        let status = cx.observe(&machine.machines, |this: &mut Self, _, cx| this.check(cx));
        let settings = cx.observe(&data, |this: &mut Self, _, cx| this.check(cx));
        let mut this = Self {
            machine,
            data: Some(data),
            startup_ready: false,
            checked: false,
            updates: Vec::new(),
            rows: HashMap::new(),
            orbs: HashMap::new(),
            closing_in: 4,
            _closing: None,
            _startup_fallback: None,
            _check: None,
            _status: Some(status),
            _settings: Some(settings),
        };
        this.check(cx);
        this
    }
    pub fn mark_startup_ready(&mut self, cx: &mut Context<Self>) {
        if self.startup_ready {
            return;
        }
        self.startup_ready = true;
        self._startup_fallback = None;
        self.check(cx);
    }
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checked
            || !self.data.as_ref().is_some_and(|data| data.read(cx).loaded)
            || !crate::settings::remaining::online(&self.machine, cx)
        {
            return;
        }
        if !self.startup_ready {
            if self._startup_fallback.is_none() {
                self._startup_fallback = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(STARTUP_CHECK_FALLBACK).await;
                    let _ = this.update(cx, |this, cx| this.mark_startup_ready(cx));
                }));
            }
            return;
        }
        self.checked = true;
        self._startup_fallback = None;
        let hidden = self
            .data
            .as_ref()
            .expect("settings loaded before update check")
            .read(cx)
            .values()
            .daemon
            .models_picker_hidden;
        self.data = None;
        self._settings = None;
        self._status = None;
        let machine = self.machine.clone();
        let claim =
            machine.request::<ProvidersUpdateCheck>(ProvidersUpdateCheckParams::default(), cx);
        self._check = Some(cx.spawn(async move |this, cx| {
            if !claim.await.is_ok_and(|claim| claim.claimed) {
                return;
            }
            let requests = cx.update(|cx| {
                minicode_app_client::rules::new_chat::HARNESS_ORDER
                    .iter()
                    .filter(|harness| !hidden.contains(harness))
                    .map(|harness| {
                        let provider = *harness;
                        (
                            provider,
                            machine.request::<ProvidersInspect>(
                                ProvidersInspectParams {
                                    provider,
                                    binary_path: None,
                                },
                                cx,
                            ),
                            machine
                                .request::<ProvidersUpdateLatest>(ProviderParams { provider }, cx),
                        )
                    })
                    .collect::<Vec<_>>()
            });
            let updates = futures::future::join_all(requests.into_iter().map(
                |(harness, installed, latest)| async move {
                    let (Ok(installed), Ok(latest)) = futures::join!(installed, latest) else {
                        return None;
                    };
                    let installed =
                        parse_open_code_version(installed.version.as_deref()?)?.to_owned();
                    let latest = parse_open_code_version(&latest.version)?.to_owned();
                    (compare_semver(&latest, &installed).is_gt()).then_some(Update {
                        harness,
                        installed,
                        latest,
                    })
                },
            ))
            .await
            .into_iter()
            .flatten()
            .collect();
            let _ = this.update(cx, |this, cx| {
                this.updates = updates;
                cx.notify();
            });
        }));
    }
    pub fn visible(&self) -> bool {
        !self.updates.is_empty()
    }
    fn busy(&self) -> bool {
        self.rows
            .values()
            .any(|row| matches!(row, RowState::Updating))
    }
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.updates.clear();
        self.rows.clear();
        self.orbs.clear();
        self._closing = None;
        cx.notify();
    }
    fn start(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if !crate::settings::remaining::online(&self.machine, cx)
            || matches!(
                self.rows.get(&harness),
                Some(RowState::Updating | RowState::Updated(_))
            )
        {
            return;
        }
        let request = match self.rows.get(&harness) {
            Some(RowState::Uncertain { command_id, .. }) => {
                self.machine.retry::<ProvidersUpdateRun>(command_id, cx)
            }
            _ => self
                .machine
                .request::<ProvidersUpdateRun>(ProviderParams { provider: harness }, cx),
        };
        self.rows.insert(harness, RowState::Updating);
        self.orbs.entry(harness).or_default()._gone = None;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| this.completed(harness, result, cx));
        })
        .detach();
        cx.notify();
    }
    fn completed(
        &mut self,
        harness: HarnessId,
        result: Result<ProviderBinary, CommandError>,
        cx: &mut Context<Self>,
    ) {
        let Some(update) = self.updates.iter().find(|update| update.harness == harness) else {
            return;
        };
        let state = match result {
            Ok(binary) => match binary.version.as_deref().and_then(parse_open_code_version) {
                Some(version) if !compare_semver(version, &update.latest).is_lt() => {
                    RowState::Updated(version.to_owned())
                }
                version => RowState::Failed(format!(
                    "Still on {} after updating.",
                    version.unwrap_or(&update.installed)
                )),
            },
            Err(CommandError::Uncertain { command_id }) => RowState::Uncertain {
                command_id,
                error: "Uncertain: waiting for the host to confirm your request.".into(),
            },
            Err(error) => RowState::Failed(error.to_string()),
        };
        let gone = match state {
            RowState::Updated(_) => UPDATED_GONE,
            _ => UPDATE_FAILED_GONE,
        };
        if let Some(orb) = self.orbs.get_mut(&harness) {
            orb._gone = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs_f64(gone))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.orbs.remove(&harness);
                    cx.notify();
                });
            }));
        }
        self.rows.insert(harness, state);
        if self.all_updated() && self._closing.is_none() {
            self.closing_in = 4;
            self._closing = Some(cx.spawn(async move |this, cx| {
                for seconds in (0..4).rev() {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            this.closing_in = seconds;
                            if seconds == 0 {
                                this.updates.clear();
                                this.rows.clear();
                                this.orbs.clear();
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }
    fn all_updated(&self) -> bool {
        !self.updates.is_empty()
            && self
                .updates
                .iter()
                .all(|update| matches!(self.rows.get(&update.harness), Some(RowState::Updated(_))))
    }
}

impl Updates {
    fn orb(&self, harness: HarnessId, state: OrbState, cx: &App) -> Option<Orb> {
        let orb = self.orbs.get(&harness)?;
        Some(
            Orb::new(format!("harness-update-orb-{harness}"))
                .family(orb_family(cx))
                .state(state)
                .flat()
                .size(px(14.))
                .vanishes()
                .track(orb.track.clone()),
        )
    }
}

impl Render for Updates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        let pending: Vec<_> = self
            .updates
            .iter()
            .filter(|update| {
                !matches!(
                    self.rows.get(&update.harness),
                    Some(RowState::Updating | RowState::Updated(_))
                )
            })
            .map(|update| update.harness)
            .collect();
        let online = crate::settings::remaining::online(&self.machine, cx);
        let mut shell = NoticeShell::new(
            "harness-updates",
            "Harness updates",
            if self.updates.len() == 1 {
                "Harness update available"
            } else {
                "Harness updates available"
            },
        )
        .on_dismiss(
            "Dismiss harness updates",
            self.busy(),
            cx.listener(|this, _, _, cx| this.dismiss(cx)),
        );
        if pending.len() > 1 {
            shell = shell.header_action(
                super::quiet_button("update-all-harnesses", "Update all", !online, cx).on_click(
                    cx.listener(move |this, _, _, cx| {
                        for harness in &pending {
                            this.start(*harness, cx);
                        }
                    }),
                ),
            );
        }
        for update in &self.updates {
            let harness = update.harness;
            let state = self.rows.get(&harness);
            let mut row = NoticeRow::new(
                format!("harness-update-{harness}"),
                minicode_ui::harness::harness_mark(&harness, px(16.), look.text),
                harness_title_text(harness.as_str()),
            );
            if let Some(RowState::Updated(version)) = state {
                row = row.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .text_step(PX_11)
                        .text_color(look.done)
                        .children(self.orb(harness, OrbState::Updated, cx))
                        .child(format!("Updated to {version}")),
                );
            } else {
                row = row
                    .child(
                        div()
                            .flex_none()
                            .text_step(PX_11)
                            .font_family(minicode_ui::font::mono_family(cx))
                            .text_color(look.text_secondary)
                            .child(format!("{} → {}", update.installed, update.latest)),
                    )
                    .child(
                        super::button(
                            format!("update-harness-{harness}"),
                            match state {
                                Some(RowState::Updating) => "Updating",
                                Some(RowState::Failed(_) | RowState::Uncertain { .. }) => "Retry",
                                _ => "Update",
                            },
                            false,
                            !online || matches!(state, Some(RowState::Updating)),
                            cx,
                        )
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .when(matches!(state, Some(RowState::Updating)), |button| {
                            button.flex_row_reverse().child(
                                div()
                                    .debug_selector(move || {
                                        format!("harness-update-loading-{harness}")
                                    })
                                    .children(self.orb(harness, OrbState::Updating, cx)),
                            )
                        })
                        .when(
                            matches!(
                                state,
                                Some(RowState::Failed(_) | RowState::Uncertain { .. })
                            ),
                            |button| {
                                button.flex_row_reverse().children(self.orb(
                                    harness,
                                    OrbState::UpdateFailed,
                                    cx,
                                ))
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.start(harness, cx))),
                    );
            }
            if let Some(RowState::Failed(error) | RowState::Uncertain { error, .. }) = state {
                row = row.below(
                    div()
                        .id(format!("harness-update-error-{harness}"))
                        .role(gpui::Role::Alert)
                        .text_color(look.failed)
                        .child(error.clone()),
                );
            }
            shell = shell.child(row);
        }
        if self.all_updated() {
            shell = shell.footer(format!(
                "CLI update complete. Closing in {}s",
                self.closing_in
            ));
        } else if self
            .rows
            .values()
            .any(|row| matches!(row, RowState::Updated(_)))
        {
            shell = shell.footer("CLI update complete.");
        }
        div().when(self.visible(), |body| body.child(shell))
    }
}
