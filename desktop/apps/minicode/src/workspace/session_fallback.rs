use gpui::{Context, Window};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::labels::harness_title;
use minicode_app_client::rules::model_availability::{
    Input, Selection, resolve_model_availability,
};
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionUpdateParams, SessionsUpdate,
};
use minicode_connection::minicode_protocol::settings::FallbackModel;
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::HugeIcon;
use minicode_ui::menu::{MenuEntry, MenuItem};

use super::Workspace;
use super::session_menu::update;

impl Workspace {
    fn tab_fallback_session<'a>(
        &'a self,
        tab: &str,
        cx: &'a gpui::App,
    ) -> Option<(&'a str, &'a HostSession)> {
        let tab = self.decks.tab(tab)?;
        let value = self.views.get(&tab.content_id)?.0.read(cx).live().value()?;
        (!value.archived).then_some((tab.content_id.as_str(), value))
    }

    pub(super) fn load_tab_fallback_models(&self, tab: &str, cx: &mut Context<Self>) {
        let Some((id, _)) = self.tab_fallback_session(tab, cx) else {
            return;
        };
        let Some((machine, project, _)) = self.target_of(id) else {
            return;
        };
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.ensure_project(&machine.machines, &machine.id, &project, cx);
        });
    }

    pub(super) fn tab_fallback_menu(&self, tab: &str, cx: &mut Context<Self>) -> Option<MenuEntry> {
        let (id, value) = self.tab_fallback_session(tab, cx)?;
        let (machine, project, raw) = self.target_of(id)?;
        let current = &value.session.fallback_models;
        let disabled = value.session.fallback_disabled;
        let workspace = cx.weak_entity();
        let choose = |label: String, models: Option<Vec<FallbackModel>>, selected: bool| {
            let (machine, workspace) = (machine.clone(), workspace.clone());
            let params = SessionUpdateParams {
                fallback_models: Some(models),
                ..update(project.clone(), raw.clone())
            };
            MenuItem::new(label, move |_: &mut Window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.tab_menu = None;
                    cx.notify();
                    let request = machine.request::<SessionsUpdate>(params.clone(), cx);
                    cx.spawn(async move |workspace, cx| {
                        if let Err(error) = request.await {
                            let _ = workspace.update(cx, |workspace, cx| {
                                workspace
                                    .report(format!("Could not set the fallback model. {error}"));
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                });
            })
            .selected(selected)
            .disabled(selected)
        };
        let mut choices = vec![
            choose(
                "Use machine defaults".to_owned(),
                None,
                !disabled && current.is_empty(),
            )
            .into(),
            choose("Off".to_owned(), Some(Vec::new()), disabled).into(),
        ];
        let state = ModelCatalogs::read_shared(cx)
            .and_then(|catalogs| catalogs.state(&machine.id, Some(&project)));
        let offers = state.map(|state| {
            resolve_model_availability(&Input::from_state(state, Selection::Offers)).models
        });
        let mut providers = Vec::<MenuEntry>::new();
        for harness in HARNESSES {
            let Some(models) = offers
                .as_ref()
                .and_then(|offers| offers.get(&harness))
                .filter(|models| !models.is_empty())
            else {
                continue;
            };
            let items = models
                .iter()
                .filter(|model| {
                    model.harness != value.session.harness || model.id != value.session.model
                })
                .map(|model| {
                    let entry = FallbackModel {
                        harness: model.harness,
                        model: model.id.clone(),
                        model_settings: Default::default(),
                    };
                    let selected = !disabled
                        && matches!(current.as_slice(), [current]
                            if current.harness == entry.harness && current.model == entry.model);
                    choose(model.name.clone(), Some(vec![entry]), selected)
                })
                .collect::<Vec<_>>();
            if !items.is_empty() {
                providers.push(
                    MenuItem::submenu(
                        harness_title(&harness)
                            .unwrap_or(harness.as_str())
                            .to_owned(),
                        items,
                    )
                    .into(),
                );
            }
        }
        choices.push(MenuEntry::Separator);
        if providers.is_empty() {
            let label = if state.is_some_and(|state| state.settled(&HARNESSES)) {
                "No fallback models available"
            } else {
                "Loading models…"
            };
            choices.push(MenuItem::new(label, |_, _| {}).disabled(true).into());
        } else {
            choices.extend(providers);
        }
        let menu = MenuItem::submenu("Fallback model", choices).icon(HugeIcon::Settings);
        let hint = if disabled {
            "Off".to_owned()
        } else if let Some(first) = current.first() {
            let name = state.map_or(first.model.as_str(), |state| {
                state.display_name(&first.model)
            });
            if current.len() == 1 {
                name.to_owned()
            } else {
                format!("{name} +{}", current.len() - 1)
            }
        } else {
            "Machine defaults".to_owned()
        };
        Some(menu.hint(hint).into())
    }
}
