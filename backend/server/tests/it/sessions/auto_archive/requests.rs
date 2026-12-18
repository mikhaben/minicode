use super::*;
use minicode_kernel::{ClientId, CommandId};
use minicode_minibot::MinibotModule;
use minicode_protocol::ClientKind;
use minicode_protocol::minibot::{MinibotHomeEnsure, MinibotProfileUpdate};
use minicode_runtime::{
    Admitted, CallContext, ClientInfo, Handler, Module, Registry, Running, Via,
};
use tokio_util::sync::CancellationToken;

fn context(app: AppId, command: String) -> CallContext {
    CallContext {
        client: ClientInfo {
            id: ClientId("owner".to_owned()),
            kind: ClientKind::Desktop,
            name: "Owner".to_owned(),
            app: Some(app),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 0,
        env: None,
        grant: None,
        command_id: Some(CommandId(command)),
        cancel: CancellationToken::new(),
    }
}

pub(super) async fn update(job: &Job, app: AppId, id: &str, archived: bool) {
    let value = job.find(id).await;
    let mut registry = Registry::new();
    job.engine.module.clone().bind(&mut registry);
    let Handler::Command(handler) = &registry.method_entry(SessionsUpdate::NAME).unwrap().handler
    else {
        panic!("sessions.update must admit a command");
    };
    let result = handler(
        context(app, format!("update-{id}-{}-{archived}", value.revision)),
        json!({
            "projectId": value.project_id, "sessionId": id, "archived": archived,
        }),
    )
    .await
    .unwrap();
    if let Admitted::Effect(effect) = result {
        effect.await.unwrap();
    }
}

#[tokio::test]
async fn minibot_home_realign_restores_helpers_without_keeping_them() {
    let job = Job::boot().await;
    job.engine.fixture.sql(MinibotModule::SCHEMA).await;
    let module = MinibotModule::new(
        job.engine.fixture.store.clone(),
        job.clock.clock(),
        job.engine.module.api(),
        job.engine.organization.clone(),
        job.engine.fixture.sandbox.root().join("minibot"),
    );
    let mut registry = Registry::new();
    module.bind(&mut registry);
    let Handler::Plain(ensure) = &registry
        .method_entry(MinibotHomeEnsure::NAME)
        .unwrap()
        .handler
    else {
        panic!("home.ensure must be a method");
    };
    let params = json!({"harness":"claude", "model":"claude:test", "runtimeMode":"supervised"});
    let home = ensure(context(MINIBOT_APP, "ensure".to_owned()), params.clone())
        .await
        .unwrap();
    let parent = home["sessionId"].as_str().unwrap();
    for (index, method) in [MinibotHomeEnsure::NAME, MinibotProfileUpdate::NAME]
        .into_iter()
        .enumerate()
    {
        let at = SWEEP + i64::try_from(index).unwrap() * 10 * DAY;
        let helper = format!("helper-{index}");
        job.seed(&helper, MINIBOT_APP, Some(parent), at - 10 * DAY, |value| {
            value.project_id = home["projectId"].as_str().unwrap().to_owned();
        })
        .await;
        job.sweep(at).await;
        assert!(job.archived(&helper).await);
        assert_eq!(job.find(&helper).await.archived_by, Some(Actor::daemon()));
        job.update(MINIBOT_APP, parent, true).await;
        let Handler::Plain(handler) = &registry.method_entry(method).unwrap().handler else {
            panic!("realign entry point must be a method");
        };
        let params = if method == MinibotHomeEnsure::NAME {
            params.clone()
        } else {
            json!({"name":"Named"})
        };
        handler(context(MINIBOT_APP, format!("realign-{index}")), params)
            .await
            .unwrap();
        assert!(!job.archived(parent).await);
        assert!(!job.archived(&helper).await);
        assert_eq!(job.engine.fixture.rows("SELECT id FROM sessions WHERE coalesce(json_extract(body, '$.autoArchiveKept'), 0) != 0").await, Vec::<Vec<Option<String>>>::new(), "{method} is not an owner's unarchive request");
        job.sweep(at + 8 * DAY).await;
        assert!(
            job.archived(&helper).await,
            "{method} permanently exempted its helper"
        );
        assert!(!job.archived(parent).await);
    }
}
