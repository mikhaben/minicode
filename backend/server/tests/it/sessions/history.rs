use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_client::{CallError, Client, ClientOptions, Endpoint, Observed, Step};
use minicode_harness::api::{Admission, HarnessSignal, TurnOutcome};
use minicode_kernel::CommandId;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::history::{
    FoldersDelete, FoldersDeleteParams, FoldersState, FoldersTopic, FoldersTopicParams,
    FoldersUpsert, FoldersUpsertParams, HostDirectory, ProjectsBrowse, ProjectsBrowseParams,
    SearchHitKind, SessionFolder, SessionSearchParams, SessionSearchResult, SessionsList,
    SessionsListLinked, SessionsListLinkedParams, SessionsSearch,
};
use minicode_protocol::sessions::{
    Block, HostProject, HostSession, HostSessionSummary, LinkedWorkItem, ReasoningBlock,
    SessionStatus, SessionsCancel, SessionsCreate, SessionsDelete, SessionsListParams,
    SessionsSend, SystemBlock, ToolBlock, WorkItemKind,
};
use minicode_protocol::{AppId, ClientKind, EndReason, Method};
use minicode_sessions::CheckoutHold;
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::completed;
use super::{Fixture, Host, assistant, fields, user};
use crate::client::SchemaCheck;
use crate::support::pause::{self, reached, release};
use crate::support::test_module::WAIT;
use crate::support::{folder, server_error};

mod branch_switch;
mod browse;
mod folders;
mod search;

fn refusal(result: Result<impl std::fmt::Debug, CallError>) -> (ErrorCode, Option<String>) {
    crate::support::refusal(server_error(result))
}

fn session_of(
    fixture: &Fixture,
    project: &HostProject,
    id: &str,
    title: &str,
    updated_at: i64,
    blocks: Vec<Block>,
) -> HostSession {
    let mut value = fixture.session(id, blocks);
    value.project_id.clone_from(&project.id);
    value.session.cwd.clone_from(&project.cwd);
    value.session.title = title.to_owned();
    value.updated_at = updated_at;
    value
}

async fn save(fixture: &Fixture, value: &HostSession) {
    fixture
        .save(value, None, fields(), SaveEvent::Changed)
        .await;
}

async fn add_project(fixture: &Fixture, name: &str) -> HostProject {
    let cwd = fixture.sandbox.root().join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let name = name.to_owned();
    SessionStore::write(&fixture.store, move |tx| {
        SessionStore::add_project(tx, &cwd, &name)
    })
    .await
    .unwrap()
}

fn query(text: &str) -> SessionSearchParams {
    SessionSearchParams {
        app: None,
        query: text.to_owned(),
        project_id: None,
        include_archived: false,
        per_session: false,
        limit: 80,
    }
}

async fn search(client: &Client, params: SessionSearchParams) -> SessionSearchResult {
    client.call::<SessionsSearch>(params).await.unwrap()
}

fn hits(
    result: &SessionSearchResult,
) -> Vec<(String, SearchHitKind, Option<String>, Option<String>)> {
    result
        .hits
        .iter()
        .map(|hit| {
            (
                hit.session_id.clone(),
                hit.kind,
                hit.block_id.clone(),
                hit.role.clone(),
            )
        })
        .collect()
}

fn message(
    session: &str,
    block: &str,
    role: &str,
) -> (String, SearchHitKind, Option<String>, Option<String>) {
    (
        session.to_owned(),
        SearchHitKind::Message,
        Some(block.to_owned()),
        Some(role.to_owned()),
    )
}

async fn create(client: &Client, id: &str, project: &HostProject) -> Result<String, CallError> {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    let receipt = client
        .request(minicode_client::RawRequest {
            method: SessionsCreate::NAME.to_owned(),
            params,
            command_id: Some(CommandId(id.to_owned())),
            env: None,
        })
        .await?;
    Ok(receipt["sessionId"].as_str().unwrap().to_owned())
}
