use minicode_app_client::rules::models::{CatalogPhase, ModelCatalogState};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
use minicode_connection::model_catalogs::ModelCatalogs;

use super::*;

fn renamed(
    state: &ModelCatalogState,
    harness: HarnessId,
    id: &str,
    name: &str,
) -> ModelCatalogState {
    let models = state
        .models(&harness)
        .iter()
        .cloned()
        .map(|mut model| {
            if model.id == id {
                model.name = name.to_owned();
            }
            model
        })
        .collect();
    let catalog = HostModelCatalog {
        models: [(harness, models)].into(),
        errors: Default::default(),
    };
    state
        .read(harness, &catalog)
        .unwrap_or_else(|| state.clone())
}

#[gpui::test]
fn a_sessions_composer_names_its_model_from_the_projects_catalog(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    flow.until("the session's model catalog is ready", |workspace, cx| {
        (open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .models_phase(cx)
            == Some(CatalogPhase::Ready))
        .then_some(())
    });
    let view = flow.view();
    let (picker, project, machine) = flow.cx.read(|cx| {
        let view = view.read(cx);
        let picker = view
            .composer()
            .read(cx)
            .model_picker()
            .cloned()
            .expect("an open session's composer has a model picker");
        let project = view.live().value().expect("the session").project_id.clone();
        (picker, project, view.machine().clone())
    });
    let (current, loaded) = flow.cx.read(|cx| {
        let picker = picker.read(cx);
        (
            picker.current(cx),
            picker.state(cx).cloned().expect("the project's catalog"),
        )
    });
    flow.cx.update(|_, cx| {
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            let named = |name| renamed(&loaded, current.harness, &current.id, name);
            catalogs.set_state(
                &machine.machines,
                &machine.id,
                None,
                named("Machine-wide name"),
                cx,
            );
            catalogs.set_state(
                &machine.machines,
                &machine.id,
                Some(&project),
                named("Project name"),
                cx,
            );
        })
    });
    flow.cx.run_until_parked();
    assert_eq!(
        flow.cx.read(|cx| picker.read(cx).current(cx).name),
        "Project name",
        "the composer's model is the project's catalog entry"
    );
}
