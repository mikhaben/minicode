mod cards;
pub(crate) mod chrome;
#[cfg(test)]
mod submit_tests;
pub use cards::ProvidersOverview;

use gpui::{App, AppContext, Context, Entity, Render, Subscription, Task, Window};
use minicode_app_client::rules::{accounts, settings::MachineSettings};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::providers::*;
use minicode_connection::minicode_protocol::settings::*;
use minicode_connection::{link::CommandError, minicode_client::Step};
use minicode_kernel::error::ErrorCode;
use minicode_ui::{Field, FieldEvent, FieldKind};

use crate::machine::Machine;
use crate::notice::cards::updates::Updates;
use minicode_app_core::machine_settings::Data;

enum CliInspectionIssue {
    Missing,
    InvalidBinary(String),
    Permission(String),
    Failed(String),
}

impl CliInspectionIssue {
    fn message(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::InvalidBinary(message) | Self::Permission(message) | Self::Failed(message) => {
                Some(message)
            }
        }
    }
}

pub struct ProvidersPage {
    machine: Machine,
    harness: HarnessId,
    pub path: Entity<Field>,
    pub folder: Entity<Field>,
    settings: MachineSettings,
    loaded: bool,
    feed: Option<Task<()>>,
    pub binary: Option<ProviderBinary>,
    cli_issue: Option<CliInspectionIssue>,
    home: Option<String>,
    description: Option<Task<()>>,
    pub error: Option<String>,
    work: Option<Task<()>>,
    busy: bool,
    toggles: std::collections::HashMap<&'static str, (bool, Task<()>)>,
    dialog: Option<cards::PathTarget>,
    dialog_focus: minicode_ui::modal::ModalFocus,
    menu: Option<cards::PathTarget>,
    menu_anchor: [minicode_ui::popover::AnchorSlot; 2],
    _edited: Vec<Subscription>,
    online: bool,
    updates: Entity<Updates>,
    _status: Subscription,
    _updates: Subscription,
}

impl ProvidersPage {
    pub fn new(machine: Machine, harness: HarnessId, cx: &mut Context<Self>) -> Self {
        let online = matches!(
            machine.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        );
        let status = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            let online = matches!(
                page.machine.status(cx),
                Some(minicode_connection::link::MachineStatus::Open { .. })
            );
            let reopened = online && !page.online;
            page.online = online;
            page.sync_disabled(cx);
            if reopened {
                page.follow_settings(cx);
                page.inspect(None, cx);
            }
            cx.notify();
        });
        let path = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Find on PATH", cx);
            field.set_label("CLI path");
            field
        });
        let folder = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Data folder");
            field.set_placeholder("CLI default folder", cx);
            field
        });
        let edited = [&path, &folder]
            .into_iter()
            .map(|field| {
                cx.subscribe(
                    field,
                    |page: &mut Self, _, event: &FieldEvent, cx| match event {
                        FieldEvent::Changed if page.dialog.is_some() && !page.busy => {
                            page.error = None;
                            cx.notify();
                        }
                        FieldEvent::Submit => page.submit_dialog(cx),
                        _ => {}
                    },
                )
            })
            .collect();
        let data = Data::shared(machine.clone(), cx);
        let updates = Updates::shared(machine.clone(), data, cx);
        let updated = cx.observe(&updates, |_, _, cx| cx.notify());
        let mut page = Self {
            machine,
            harness,
            path,
            folder,
            settings: MachineSettings::default(),
            loaded: false,
            feed: None,
            binary: None,
            cli_issue: None,
            home: None,
            description: None,
            error: None,
            work: None,
            busy: false,
            toggles: Default::default(),
            dialog: None,
            dialog_focus: minicode_ui::modal::ModalFocus::new(cx),
            menu: None,
            menu_anchor: Default::default(),
            _edited: edited,
            online,
            updates,
            _status: status,
            _updates: updated,
        };
        page.follow_settings(cx);
        page.inspect(None, cx);
        let read = page
            .machine
            .request::<minicode_connection::minicode_protocol::backend::BackendDescribe>(
                minicode_connection::minicode_protocol::backend::NoParams::default(),
                cx,
            );
        page.description = Some(cx.spawn(async move |page, cx| {
            if let Ok(description) = read.await {
                let _ = page.update(cx, |page, cx| {
                    page.home = Some(description.home_dir);
                    cx.notify();
                });
            }
        }));
        page
    }

    fn default_folder(&self) -> Option<String> {
        let folder = match self.harness.as_str() {
            "claude" => ".claude",
            "codex" => ".codex",
            "pi" => ".pi/agent",
            "opencode" => ".local/share/opencode",
            _ => return None,
        };
        Some(format!("{}/{folder}", self.home.as_deref().unwrap_or("~")))
    }

    pub(super) fn sync_disabled(&self, cx: &mut Context<Self>) {
        let disabled = !self.online || self.busy;
        for field in [&self.path, &self.folder] {
            field.update(cx, |field, cx| field.set_disabled(disabled, cx));
        }
    }

    pub(super) fn submit_dialog(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.writable(cx) || self.error.is_some() {
            return;
        }
        match self.dialog {
            Some(cards::PathTarget::Cli) => self.save_path(cx),
            Some(cards::PathTarget::Folder) => self.save_folder(cx),
            None => {}
        }
    }

    fn writable(&self, cx: &App) -> bool {
        self.loaded
            && matches!(
                self.machine.status(cx),
                Some(minicode_connection::link::MachineStatus::Open { .. })
            )
    }

    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let subscribed = self
            .machine
            .subscribe::<SettingsTopic>(SettingsTopicParams {}, cx);
        self.feed = Some(cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.error = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if page
                    .update(cx, |page, cx| {
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                let previous = page.settings.values().daemon.providers_binary_paths;
                                page.settings.snapshot(&data);
                                if !page.loaded {
                                    page.loaded = true;
                                    page.fill_paths(cx);
                                }
                                if previous != page.settings.values().daemon.providers_binary_paths
                                    && !page.busy
                                {
                                    page.inspect(None, cx);
                                }
                            }
                            Err(error) => page.error = Some(error.to_string()),
                            Ok(_) => {
                                page.error =
                                    Some("Settings stream ended; reopen CLIs to reconnect".into())
                            }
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

    fn fill_paths(&mut self, cx: &mut Context<Self>) {
        let values = self.settings.values().daemon;
        self.path.update(cx, |field, cx| {
            field.set_text(
                values
                    .providers_binary_paths
                    .get(&self.harness)
                    .cloned()
                    .unwrap_or_default(),
                cx,
            )
        });
        self.folder.update(cx, |field, cx| {
            field.set_text(
                values
                    .providers_data_folders
                    .get(&self.harness)
                    .cloned()
                    .unwrap_or_default(),
                cx,
            )
        });
    }

    fn save_path(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.writable(cx) {
            return;
        }
        let path = self.path.read(cx).text().trim().to_owned();
        if path.is_empty() {
            let mut paths = self.settings.values().daemon.providers_binary_paths;
            paths.remove(&self.harness);
            self.setting(
                SettingKey::ProvidersBinaryPaths,
                serde_json::to_value(paths).expect("CLI paths serialize"),
                cx,
            );
            return;
        }
        let inspect = self.machine.request::<ProvidersInspect>(
            ProvidersInspectParams {
                provider: self.harness,
                binary_path: Some(path.clone()),
            },
            cx,
        );
        self.busy = true;
        self.sync_disabled(cx);
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = async {
                let binary = inspect.await.map_err(|error| error.to_string())?;
                page.update(cx, |page, _| {
                    accounts::cli_path_problem(page.harness.as_str(), &binary)
                })
                .map_err(|error| error.to_string())?
                .map_or(Ok(()), Err)?;
                let request = page
                    .update(cx, |page, cx| {
                        let mut paths = page.settings.values().daemon.providers_binary_paths;
                        paths.insert(page.harness, path);
                        page.machine.request::<SettingsSet>(
                            SettingsSetParams {
                                key: SettingKey::ProvidersBinaryPaths,
                                value: serde_json::to_value(paths).expect("CLI paths serialize"),
                            },
                            cx,
                        )
                    })
                    .map_err(|error| error.to_string())?;
                request
                    .await
                    .map(|saved| (saved, binary))
                    .map_err(|error| error.to_string())
            }
            .await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.sync_disabled(cx);
                match result {
                    Ok((saved, binary)) => {
                        page.settings.accept(saved.saved, saved.revision);
                        page.look_for_update(&binary, cx);
                        page.binary = Some(binary);
                        page.cli_issue = None;
                        page.dialog = None;
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn save_folder(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.writable(cx) || !cards::folder_changeable(self.harness) {
            return;
        }
        self.busy = true;
        self.sync_disabled(cx);
        let folder = self.folder.read(cx).text().trim().to_owned();
        let machine = self.machine.clone();
        let harness = self.harness;
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = async {
                if !folder.is_empty() {
                    let inspection = cx
                        .update(|cx| {
                            machine.request::<ProvidersInspectFolder>(
                                ProvidersInspectFolderParams {
                                    harness,
                                    path: folder.clone(),
                                },
                                cx,
                            )
                        })
                        .await
                        .map_err(|error| error.to_string())?;
                    if let Some(problem) = accounts::folder_problem(harness.as_str(), &inspection) {
                        return Err(problem);
                    }
                }
                cx.update(|cx| {
                    machine.request::<ProvidersSetDataFolder>(
                        ProvidersSetDataFolderParams {
                            harness,
                            path: (!folder.is_empty()).then_some(folder),
                        },
                        cx,
                    )
                })
                .await
                .map_err(|error| match error {
                    minicode_connection::link::CommandError::Server(error) => {
                        accounts::folder_save_problem(error.reason.as_deref(), &error.message)
                    }
                    other => other.to_string(),
                })
            }
            .await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.sync_disabled(cx);
                match result {
                    Ok(folder) => {
                        if let Some(binary) = &mut page.binary {
                            binary.data_folder = Some(folder.path);
                        }
                        page.dialog = None;
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    fn look_for_update(&self, binary: &ProviderBinary, cx: &mut Context<Self>) {
        if let Some(installed) = &binary.version {
            self.updates.update(cx, |updates, cx| {
                updates.look(self.harness, installed, cx);
            });
        }
    }

    pub fn inspect(&mut self, binary_path: Option<String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.sync_disabled(cx);
        self.binary = None;
        self.cli_issue = None;
        self.error = None;
        let request = self.machine.request::<ProvidersInspect>(
            ProvidersInspectParams {
                provider: self.harness,
                binary_path,
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                page.sync_disabled(cx);
                match result {
                    Ok(binary) => {
                        page.look_for_update(&binary, cx);
                        page.binary = Some(binary);
                    }
                    Err(CommandError::Server(error)) => {
                        page.cli_issue = Some(match (error.code, error.reason.as_deref()) {
                            (ErrorCode::Forbidden, _) => {
                                CliInspectionIssue::Permission(error.message)
                            }
                            (_, Some("harness_not_installed")) => CliInspectionIssue::Missing,
                            (ErrorCode::BadRequest, Some("harness_binary_invalid")) => {
                                CliInspectionIssue::InvalidBinary(error.message)
                            }
                            _ => CliInspectionIssue::Failed(error.message),
                        });
                    }
                    Err(error) => {
                        page.cli_issue = Some(CliInspectionIssue::Failed(error.to_string()))
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for ProvidersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        self.render_card(cx)
    }
}
