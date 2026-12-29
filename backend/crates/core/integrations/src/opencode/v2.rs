use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hyper::Method;
use serde_json::{Map, Value, json};

use super::api::{
    ABORT_TIMEOUT, DIRECTORY_HEADER, Generation, PromptBody, REQUEST_TIMEOUT, Reconciliation,
    Recovery, RevertOutcome, STEER_ID_PREFIX, UNAUTHENTICATED, describe, directory, is_unsupported,
    listed_status, unwrap_data,
};
use super::permissions;
use super::protocol::{ModelSlug, PromptPart, encode, strings};
use minicode_harness::shared::envelope::{TAG, envelope_attribute, envelope_body};
use minicode_harness::shared::http_sse::{HttpError, LoopbackHttp, SseStream};
use minicode_protocol::sessions::RuntimeMode;

const INFO: &str = "/api/info";

type ReleaseRange = ([u64; 3], [u64; 3]);
const VERIFIED_RELEASES: &[ReleaseRange] = &[
    ([2, 0, 32], [2, 0, 32]),
    ([2, 1, 0], [2, 1, 4]),
    ([2, 2, 0], [2, 2, 7]),
    ([2, 3, 0], [2, 3, 2]),
    ([2, 4, 0], [2, 4, 6]),
    ([2, 5, 0], [2, 5, 1]),
    ([2, 6, 0], [2, 6, 1]),
    ([2, 6, 3], [2, 6, 7]),
    ([2, 7, 0], [2, 7, 0]),
];
const INPUT_RELEASES: &[ReleaseRange] = VERIFIED_RELEASES;
const NATIVE_STOP_RELEASES: &[ReleaseRange] = VERIFIED_RELEASES;

const INSTRUCTIONS_ENTRY: &str = "minicode";

const RECOVERY_PAGE: u32 = 50;

pub(crate) struct V2 {
    http: LoopbackHttp,
    disable_builtin_subagents: bool,
    directory: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    safe_input: bool,
    native_stop: bool,
    direct: bool,
    texts: HashMap<String, String>,
    tools: HashMap<String, Value>,
    models: HashMap<String, Value>,
    permissions: HashMap<String, Permission>,
    forms: HashMap<String, String>,
    instructions: HashMap<String, Option<String>>,
    selections: HashMap<String, (String, Option<String>)>,
    policies: HashMap<String, String>,
}

#[derive(Clone)]
struct Permission {
    session: String,
    action: String,
    resources: Vec<String>,
    call: Option<String>,
}

impl V2 {
    pub(crate) fn new(
        http: LoopbackHttp,
        directory: PathBuf,
        disable_builtin_subagents: bool,
    ) -> V2 {
        V2 {
            http,
            disable_builtin_subagents,
            directory,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn header(&self) -> String {
        encode(&directory(&self.directory))
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        timeout: Duration,
        unwrap: bool,
    ) -> Result<Value, HttpError> {
        let header = self.header();
        let value = self
            .http
            .json(
                method,
                path,
                &[(DIRECTORY_HEADER, &header)],
                body.as_ref(),
                timeout,
            )
            .await?;
        Ok(if unwrap {
            unwrap_data(value)
        } else {
            value.unwrap_or(Value::Null)
        })
    }

    async fn post(&self, path: &str, body: Option<Value>) -> Result<Value, HttpError> {
        self.call(Method::POST, path, body, REQUEST_TIMEOUT, true)
            .await
    }

    async fn list(&self, route: &str) -> Result<Vec<Value>, HttpError> {
        let path = format!(
            "{route}?{}={}",
            encode("location[directory]"),
            encode(&directory(&self.directory))
        );
        let listed = self
            .call(Method::GET, &path, None, REQUEST_TIMEOUT, true)
            .await?;
        match listed {
            Value::Array(items) => Ok(items),
            _ => Err(HttpError::Decode(format!(
                "OpenCode's {route} list is not an array."
            ))),
        }
    }

    pub(crate) async fn list_models(&self) -> Result<Vec<Value>, HttpError> {
        self.list("/api/model").await
    }

    pub(crate) async fn list_agents(&self) -> Result<Vec<Value>, HttpError> {
        self.list("/api/agent").await
    }

    async fn prepare(
        &self,
        prompt: &PromptBody,
        instructions: Option<Option<&str>>,
    ) -> Result<(), HttpError> {
        let session = encode(&prompt.session);
        let model = model_ref(&prompt.model, prompt.variant.as_deref());
        let model_key = model.to_string();
        let selected = self.state().selections.get(&prompt.session).cloned();
        if selected.as_ref().map(|(m, _)| m) != Some(&model_key) {
            self.post(
                &format!("/api/session/{session}/model"),
                Some(json!({"model": model})),
            )
            .await?;
        }
        if let Some(agent) = &prompt.agent
            && selected.as_ref().and_then(|(_, a)| a.as_ref()) != Some(agent)
        {
            self.post(
                &format!("/api/session/{session}/agent"),
                Some(json!({"agent": agent})),
            )
            .await?;
        }
        self.state()
            .selections
            .insert(prompt.session.clone(), (model_key, prompt.agent.clone()));
        let Some(instructions) = instructions else {
            return Ok(());
        };
        let value = instructions.unwrap_or_default();
        let held = self.state().instructions.get(&prompt.session).cloned();
        let unchanged = match held {
            None => value.is_empty(),
            Some(None) => false,
            Some(Some(held)) => held == value,
        };
        if unchanged {
            return Ok(());
        }
        self.entry(&prompt.session, INSTRUCTIONS_ENTRY, instructions)
            .await?;
        self.state()
            .instructions
            .insert(prompt.session.clone(), Some(value.to_owned()));
        Ok(())
    }

    async fn entry(&self, session: &str, key: &str, value: Option<&str>) -> Result<(), HttpError> {
        let path = format!(
            "/api/experimental/session/{}/instructions/entries/{key}",
            encode(session)
        );
        let value = value.unwrap_or_default();
        if value.is_empty() {
            match self
                .call(Method::DELETE, &path, None, REQUEST_TIMEOUT, true)
                .await
            {
                Ok(_) | Err(HttpError::Status { status: 404, .. }) => {}
                Err(error) => return Err(error),
            }
        } else {
            self.call(
                Method::PUT,
                &path,
                Some(json!({"value": value})),
                REQUEST_TIMEOUT,
                true,
            )
            .await?;
        }
        Ok(())
    }

    fn prompt_json(prompt: &PromptBody, delivery: Option<&str>) -> Value {
        let files: Vec<Value> = prompt
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::File { filename, url } => Some(json!({"uri": url, "name": filename})),
                PromptPart::Text(_) => None,
            })
            .collect();
        let mut body = json!({"text": prompt.text(), "files": files});
        if let Some(delivery) = delivery {
            body["delivery"] = Value::String(delivery.into());
        }
        body
    }

    fn session(value: Value) -> Result<Value, HttpError> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| HttpError::Decode("OpenCode session response has no id.".into()))?;
        let mut session = json!({"id": id});
        if let Some(parent) = value.get("parentID").and_then(Value::as_str) {
            session["parentID"] = Value::String(parent.into());
        }
        if let Some(dir) = value.pointer("/location/directory").and_then(Value::as_str) {
            session["directory"] = Value::String(dir.into());
        }
        Ok(session)
    }

    pub(crate) async fn generate(
        &self,
        run: &Generation,
        timeout: Duration,
    ) -> Result<String, String> {
        let session = encode(&run.session);
        if let Some(model) = &run.model {
            let model = model_ref(model, run.variant.as_deref());
            self.post(
                &format!("/api/session/{session}/model"),
                Some(json!({"model": model})),
            )
            .await
            .map_err(|e| describe(&e))?;
        }
        self.post(
            &format!("/api/session/{session}/agent"),
            Some(json!({"agent": run.agent})),
        )
        .await
        .map_err(|e| describe(&e))?;
        let path = format!("/api/session/{session}/generate");
        let result = self
            .call(
                Method::POST,
                &path,
                Some(json!({"prompt": run.prompt})),
                timeout,
                true,
            )
            .await
            .map_err(|e| describe(&e))?;
        let text = result
            .get("text")
            .and_then(Value::as_str)
            .ok_or("OpenCode generation did not return text.")?
            .trim();
        if text.is_empty() {
            return Err("OpenCode returned empty output.".into());
        }
        Ok(text.to_owned())
    }
}

impl V2 {
    pub(crate) async fn require_auth(&self) -> Result<(), String> {
        let header = self.header();
        let (status, _) = self
            .http
            .request(
                Method::GET,
                INFO,
                &[(DIRECTORY_HEADER, &header)],
                None,
                REQUEST_TIMEOUT,
                false,
            )
            .await
            .map_err(|e| format!("OpenCode's server didn't answer its password check: {e}"))?;
        if status != 401 {
            return Err(UNAUTHENTICATED.into());
        }
        let info = self
            .call(Method::GET, INFO, None, REQUEST_TIMEOUT, true)
            .await
            .map_err(|e| {
                format!(
                    "OpenCode's server refused its own password: {}",
                    describe(&e)
                )
            })?;
        let version = info.get("version").and_then(Value::as_str);
        if !version.is_some_and(|v| v.starts_with("2.")) {
            return Err("OpenCode /api/info did not return a supported 2.x JSON response.".into());
        }
        let mut state = self.state();
        state.safe_input = version.is_some_and(|v| qualified(v, INPUT_RELEASES));
        state.native_stop = version.is_some_and(|v| qualified(v, NATIVE_STOP_RELEASES));
        state.direct =
            state.safe_input && state.native_stop && version.is_some_and(reports_direct_runs);
        Ok(())
    }

    pub(crate) fn safe_input_supported(&self) -> bool {
        self.state().safe_input
    }

    pub(crate) fn native_stop_supported(&self) -> bool {
        self.state().native_stop
    }

    pub(crate) fn direct_supported(&self) -> bool {
        self.state().direct
    }

    pub(crate) async fn get_session(&self, id: &str) -> Result<Value, HttpError> {
        let path = format!("/api/session/{}", encode(id));
        let session = Self::session(
            self.call(Method::GET, &path, None, REQUEST_TIMEOUT, true)
                .await?,
        )?;
        self.state()
            .instructions
            .entry(id.to_owned())
            .or_insert(None);
        Ok(session)
    }

    pub(crate) async fn create_session(&self) -> Result<Value, HttpError> {
        let body = json!({"location": {"directory": directory(&self.directory)}});
        Self::session(self.post("/api/session", Some(body)).await?)
    }

    pub(crate) async fn delete_session(&self, id: &str) -> Result<(), HttpError> {
        self.call(
            Method::DELETE,
            &format!("/api/session/{}", encode(id)),
            None,
            REQUEST_TIMEOUT,
            true,
        )
        .await
        .map(drop)
    }

    pub(crate) async fn move_session(&self, id: &str) -> Result<Value, HttpError> {
        let fork = Self::session(
            self.post(
                &format!("/api/session/{}/fork", encode(id)),
                Some(json!({})),
            )
            .await?,
        )?;
        let fork_id = fork["id"].as_str().unwrap_or_default().to_owned();
        let here = directory(&self.directory);
        if fork.get("directory").and_then(Value::as_str) != Some(here.as_str()) {
            self.post(
                &format!("/api/session/{}/move", encode(&fork_id)),
                Some(json!({"directory": here})),
            )
            .await?;
        }
        let mut moved = fork;
        moved["directory"] = Value::String(here);
        Ok(moved)
    }

    pub(crate) async fn set_policy(
        &self,
        id: &str,
        mode: RuntimeMode,
        agent: &str,
    ) -> Result<(), HttpError> {
        let agents = self.list_agents().await?;
        let rules = permissions::v2_rules(mode, agent, &agents, self.disable_builtin_subagents);
        let key = Value::Array(rules.clone()).to_string();
        if self.state().policies.get(id) == Some(&key) {
            return Ok(());
        }
        self.call(
            Method::PATCH,
            &format!("/api/session/{}", encode(id)),
            Some(json!({"permissions": rules})),
            REQUEST_TIMEOUT,
            true,
        )
        .await?;
        self.state().policies.insert(id.to_owned(), key);
        Ok(())
    }

    pub(crate) async fn prompt(
        &self,
        prompt: PromptBody,
        instructions: Option<&str>,
        objectives: Option<Option<&str>>,
    ) -> Result<Option<String>, HttpError> {
        self.prepare(&prompt, Some(instructions)).await?;
        if let Some(objectives) = objectives {
            self.entry(&prompt.session, "minicode-objectives", objectives)
                .await?;
        }
        let path = format!("/api/session/{}/prompt", encode(&prompt.session));
        let receipt = self
            .post(&path, Some(Self::prompt_json(&prompt, None)))
            .await?;
        Ok(receipt.get("id").and_then(Value::as_str).map(str::to_owned))
    }

    pub(crate) async fn steer(&self, prompt: PromptBody, inbox_id: &str) -> Result<(), HttpError> {
        self.prepare(&prompt, None).await?;
        let path = format!("/api/session/{}/prompt", encode(&prompt.session));
        let mut body = Self::prompt_json(&prompt, Some("steer"));
        body["id"] = Value::String(inbox_id.to_owned());
        self.post(&path, Some(body)).await.map(drop)
    }

    pub(crate) async fn admit_input(
        &self,
        prompt: PromptBody,
        inbox_id: &str,
    ) -> Result<(), HttpError> {
        self.prepare(&prompt, None).await?;
        let path = format!("/api/session/{}/prompt", encode(&prompt.session));
        let mut body = Self::prompt_json(&prompt, Some("steer"));
        body["id"] = Value::String(inbox_id.to_owned());
        self.admit(&prompt.session, &path, body, inbox_id).await
    }

    pub(crate) async fn child_prompt(
        &self,
        child: &str,
        id: &str,
        text: &str,
    ) -> Result<(), HttpError> {
        let path = format!("/api/session/{}/prompt", encode(child));
        let body = json!({"id":id,"text":text,"delivery":"steer"});
        self.admit(child, &path, body, id).await
    }

    pub(crate) async fn child_delivered(&self, child: &str, id: &str) -> bool {
        let path = format!("/api/session/{}/message/{}", encode(child), encode(id));
        self.call(Method::GET, &path, None, REQUEST_TIMEOUT, true)
            .await
            .is_ok_and(|msg| {
                msg.get("id").and_then(Value::as_str) == Some(id)
                    && msg.get("type").and_then(Value::as_str) == Some("user")
                    && msg.get("sessionID").is_none_or(|session| session == child)
            })
    }

    async fn admit(
        &self,
        session: &str,
        path: &str,
        body: Value,
        inbox_id: &str,
    ) -> Result<(), HttpError> {
        let receipt = self.post(path, Some(body)).await?;
        if receipt.get("id").and_then(Value::as_str) != Some(inbox_id)
            || receipt.get("sessionID").and_then(Value::as_str) != Some(session)
            || receipt.get("type").and_then(Value::as_str) != Some("user")
            || receipt.get("delivery").and_then(Value::as_str) != Some("steer")
        {
            return Err(HttpError::Decode(
                "OpenCode input admission did not identify the submitted session, ID and delivery"
                    .into(),
            ));
        }
        Ok(())
    }

    pub(crate) async fn abort(&self, id: &str) -> Result<bool, HttpError> {
        let path = format!("/api/session/{}/interrupt", encode(id));
        let reply = self
            .call(Method::POST, &path, None, ABORT_TIMEOUT, true)
            .await?;
        reply["interrupted"]
            .as_bool()
            .ok_or_else(|| HttpError::Decode("OpenCode did not confirm the interrupt.".into()))
    }

    pub(crate) async fn withdraw(&self, id: &str, inbox: &str) -> Result<(), HttpError> {
        let path = format!("/api/session/{}/inbox/{}", encode(id), encode(inbox));
        self.call(Method::DELETE, &path, None, ABORT_TIMEOUT, true)
            .await
            .map(drop)
    }

    pub(crate) async fn last_user_message(&self, id: &str) -> Result<Option<String>, HttpError> {
        let route = format!("/api/session/{}/message", encode(id));
        let mut path = format!("{route}?order=desc&type=user&limit=1");
        loop {
            let page = self
                .call(Method::GET, &path, None, REQUEST_TIMEOUT, false)
                .await?;
            let Some(data) = page.get("data").and_then(Value::as_array) else {
                return Err(HttpError::Decode(
                    "OpenCode message list is not a JSON page.".into(),
                ));
            };
            let Some(message) = data
                .iter()
                .find(|message| message.get("type").and_then(Value::as_str) == Some("user"))
                .and_then(|message| message.get("id").and_then(Value::as_str))
            else {
                return Ok(None);
            };
            if !message.starts_with(STEER_ID_PREFIX) {
                return Ok(Some(message.to_owned()));
            }
            let Some(next) = page.pointer("/cursor/next").and_then(Value::as_str) else {
                return Ok(None);
            };
            path = format!("{route}?cursor={}&type=user&limit=1", encode(next));
        }
    }

    pub(crate) async fn revert(&self, id: &str, message: &str) -> Result<RevertOutcome, HttpError> {
        let session = encode(id);
        let stage = self
            .post(
                &format!("/api/session/{session}/revert/stage"),
                Some(json!({"messageID": message, "files": false})),
            )
            .await;
        match stage {
            Ok(_) => {}
            Err(error @ HttpError::Status { .. }) => return Err(error),
            Err(error) => {
                return Ok(RevertOutcome::Uncertain {
                    reason: describe(&error),
                });
            }
        }
        match self
            .post(&format!("/api/session/{session}/revert/commit"), None)
            .await
        {
            Ok(_) => Ok(RevertOutcome::Done),
            Err(error) => Ok(RevertOutcome::Uncertain {
                reason: format!(
                    "OpenCode staged the revert, then committing it failed: {}",
                    describe(&error)
                ),
            }),
        }
    }

    pub(crate) async fn summarize(&self, id: &str, model: &ModelSlug) -> Result<(), HttpError> {
        let session = encode(id);
        self.post(
            &format!("/api/session/{session}/model"),
            Some(json!({"model": {"providerID": model.provider, "id": model.model}})),
        )
        .await?;
        self.state().selections.remove(id);
        self.post(&format!("/api/session/{session}/compact"), Some(json!({})))
            .await
            .map(drop)
    }

    pub(crate) fn permission_call(&self, request: &str) -> Option<String> {
        self.state().permissions.get(request)?.call.clone()
    }

    pub(crate) async fn reply_permission(
        &self,
        request: &str,
        reply: &str,
    ) -> Result<(), HttpError> {
        let permission = self
            .state()
            .permissions
            .get(request)
            .cloned()
            .ok_or_else(|| {
                HttpError::Decode(format!(
                    "OpenCode permission {request} is no longer pending."
                ))
            })?;
        let session = encode(&permission.session);
        let reject = reply == "reject" || reply == "cancel";
        if reply == "reject" {
            let text = declined_message(&permission);
            let _ = self
                .post(
                    &format!("/api/session/{session}/synthetic"),
                    Some(json!({"text": text, "delivery": "steer", "resume": false})),
                )
                .await;
        }
        let mut body = json!({"decision": if reject { "reject" } else { "once" }});
        if reject {
            body["message"] = Value::String("The user declined this request.".into());
        }
        self.post(
            &format!(
                "/api/session/{session}/permission/{}/reply",
                encode(request)
            ),
            Some(body),
        )
        .await?;
        self.state().permissions.remove(request);
        Ok(())
    }

    pub(crate) async fn reply_question(
        &self,
        request: &str,
        answers: Value,
    ) -> Result<(), HttpError> {
        let session = self.state().forms.get(request).cloned().ok_or_else(|| {
            HttpError::Decode(format!("OpenCode form {request} is no longer pending."))
        })?;
        self.post(
            &format!(
                "/api/session/{}/form/{}/reply",
                encode(&session),
                encode(request)
            ),
            Some(json!({"answer": answers})),
        )
        .await?;
        self.state().forms.remove(request);
        Ok(())
    }

    pub(crate) async fn reject_question(&self, request: &str) -> Result<(), HttpError> {
        let Some(session) = self.state().forms.get(request).cloned() else {
            return Ok(());
        };
        self.call(
            Method::DELETE,
            &format!("/api/session/{}/form/{}", encode(&session), encode(request)),
            None,
            REQUEST_TIMEOUT,
            true,
        )
        .await?;
        self.state().forms.remove(request);
        Ok(())
    }

    pub(crate) async fn reconcile(
        &self,
        id: &str,
        steers: &[String],
        observe: impl Fn(&[String]),
    ) -> Result<Reconciliation, HttpError> {
        let (mut status, mut active) = self.active(id, &observe).await?;
        let mut delivered = Vec::new();
        if !steers.is_empty() {
            let route = format!("/api/session/{}/inbox", encode(id));
            let inbox = self
                .call(Method::GET, &route, None, REQUEST_TIMEOUT, true)
                .await?;
            let entries = inbox.as_array().ok_or_else(|| {
                HttpError::Decode("OpenCode inbox response is not an array.".into())
            })?;
            for entry in entries {
                if entry
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                    || entry.get("sessionID").and_then(Value::as_str) != Some(id)
                {
                    return Err(HttpError::Decode(
                        "OpenCode inbox entry has invalid identity.".into(),
                    ));
                }
            }
            for steer in steers {
                if let Some(entry) = entries
                    .iter()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(steer.as_str()))
                {
                    if entry.get("type").and_then(Value::as_str) != Some("user") {
                        return Err(HttpError::Decode(format!(
                            "OpenCode inbox input {steer} is not a user input."
                        )));
                    }
                    continue;
                }
                let route = format!("/api/session/{}/message/{}", encode(id), encode(steer));
                let message = self
                    .call(Method::GET, &route, None, REQUEST_TIMEOUT, true)
                    .await?;
                if message.get("id").and_then(Value::as_str) != Some(steer.as_str())
                    || message.get("type").and_then(Value::as_str) != Some("user")
                {
                    return Err(HttpError::Decode(format!(
                        "OpenCode input {steer} has no matching projected user message."
                    )));
                }
                delivered.push(steer.clone());
            }
            (status, active) = self.active(id, &observe).await?;
        }
        Ok(Reconciliation {
            status,
            delivered,
            active,
            recovery: Recovery::default(),
        })
    }

    pub(crate) async fn recover(
        &self,
        id: &str,
        start: Option<&str>,
        descendants: &[String],
    ) -> Result<Recovery, HttpError> {
        let mut recovery = Recovery {
            complete: true,
            ..Recovery::default()
        };
        if let Some(start) = start {
            match self.history(id, start).await {
                Ok(Some(messages)) => turn_frames(id, &messages, &mut recovery),
                Ok(None) => recovery.complete = false,
                Err(error) if is_unsupported(&error) => {
                    unavailable("message");
                    recovery.complete = false;
                }
                Err(error) => return Err(error),
            }
        }
        for session in std::iter::once(id).chain(descendants.iter().map(String::as_str)) {
            let session = encode(session);
            let lists = [
                ("permission", format!("/api/session/{session}/permission")),
                ("form", format!("/api/session/{session}/form")),
            ];
            for (route, path) in lists {
                let listed = self
                    .call(Method::GET, &path, None, REQUEST_TIMEOUT, true)
                    .await
                    .and_then(|listed| match listed {
                        Value::Array(items) => Ok(items),
                        _ => Err(HttpError::Decode(format!(
                            "OpenCode's {path} list is not an array."
                        ))),
                    });
                match listed {
                    Ok(items) => {
                        for item in items {
                            if let Some(listed) = item.get("id").and_then(Value::as_str) {
                                recovery.listed.insert(listed.to_owned());
                            }
                            recovery.frames.push(if route == "form" {
                                json!({"type": "form.created", "data": {"form": item}})
                            } else {
                                json!({"type": "permission.asked", "data": item})
                            });
                        }
                    }
                    Err(error) if is_unsupported(&error) => {
                        unavailable(route);
                        recovery.complete = false;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(recovery)
    }

    pub(crate) fn normalize_recovered(&self, frame: Value) -> Vec<Value> {
        let mut state = self.state();
        if state.recovered_tool_is_stale(&frame) {
            return Vec::new();
        }
        state.map(&frame)
    }

    pub(crate) async fn events(&self) -> Result<SseStream, HttpError> {
        let header = self.header();
        self.http
            .events("/api/event", &[(DIRECTORY_HEADER, &header)])
            .await
    }

    pub(crate) fn normalize(&self, frame: Value) -> Vec<Value> {
        self.state().map(&frame)
    }
}

impl V2 {
    async fn active(
        &self,
        id: &str,
        observe: &impl Fn(&[String]),
    ) -> Result<(Value, Vec<String>), HttpError> {
        const ROUTE: &str = "/api/session/active";
        let active = self
            .call(Method::GET, ROUTE, None, REQUEST_TIMEOUT, true)
            .await?;
        let others = active
            .as_object()
            .into_iter()
            .flat_map(|sessions| sessions.keys())
            .filter(|session| *session != id)
            .cloned()
            .collect::<Vec<_>>();
        observe(&others);
        Ok((listed_status(active, id, ROUTE)?, others))
    }

    async fn history(&self, id: &str, start: &str) -> Result<Option<Vec<Value>>, HttpError> {
        let route = format!("/api/session/{}/message", encode(id));
        let mut path = format!("{route}?order=desc&limit={RECOVERY_PAGE}");
        let mut messages = Vec::new();
        loop {
            let page = self
                .call(Method::GET, &path, None, REQUEST_TIMEOUT, false)
                .await?;
            let Some(data) = page.get("data").and_then(Value::as_array) else {
                return Err(HttpError::Decode(
                    "OpenCode message list is not a JSON page.".into(),
                ));
            };
            for message in data {
                if message.get("id").and_then(Value::as_str) == Some(start) {
                    return Ok(Some(messages));
                }
                messages.push(message.clone());
            }
            let next = page.pointer("/cursor/next").and_then(Value::as_str);
            let Some(next) = next.filter(|_| !data.is_empty()) else {
                return Ok(None);
            };
            path = format!("{route}?cursor={}&limit={RECOVERY_PAGE}", encode(next));
        }
    }
}

fn unavailable(route: &'static str) {
    tracing::warn!(
        event = "harness.recovery_route_unavailable",
        subsystem = "opencode",
        outcome = route,
    );
}

fn turn_frames(session: &str, messages: &[Value], recovery: &mut Recovery) {
    let of_type = |kind: &'static str| {
        messages
            .iter()
            .filter(move |message| message.get("type").and_then(Value::as_str) == Some(kind))
    };
    for message in of_type("assistant").collect::<Vec<_>>().into_iter().rev() {
        assistant_frames(session, message, &mut recovery.frames);
    }
    let interrupted = json!({"type": "session.execution.interrupted",
        "data": {"sessionID": session}});
    let Some(idle) = of_type("idle").next() else {
        recovery.unmarked = Some(interrupted);
        return;
    };
    recovery.outcome = match idle.get("outcome").and_then(Value::as_str) {
        Some("failed") => {
            let error = of_type("assistant").find_map(|message| message.get("error"));
            Some(json!({"type": "session.execution.failed",
                "data": {"sessionID": session, "error": error}}))
        }
        Some("interrupted") => Some(interrupted),
        _ => None,
    };
}

fn assistant_frames(session: &str, message: &Value, frames: &mut Vec<Value>) {
    let Some(id) = message.get("id").and_then(Value::as_str) else {
        return;
    };
    if let Some(model) = message.get("model") {
        frames.push(json!({"type": "session.step.started",
            "data": {"sessionID": session, "model": model}}));
    }
    let content = message
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let streaming = message.pointer("/time/streamed").is_none_or(Value::is_null);
    let mut ordinals = [0_u64; 2];
    for (index, part) in content.iter().enumerate() {
        let kind = part.get("type").and_then(Value::as_str).unwrap_or_default();
        let slot = match kind {
            "text" => 0,
            "reasoning" => 1,
            "tool" => {
                tool_frames(session, part, frames);
                continue;
            }
            _ => continue,
        };
        let ordinal = ordinals[slot];
        ordinals[slot] += 1;
        if streaming && index + 1 == content.len() {
            continue;
        }
        frames.push(json!({"type": format!("session.{kind}.ended"), "data": {
            "sessionID": session, "assistantMessageID": id, "ordinal": ordinal,
            "text": part.get("text")}}));
    }
    if let Some(tokens) = message.get("tokens") {
        frames.push(json!({"type": "session.step.ended",
            "data": {"sessionID": session, "assistantMessageID": id, "tokens": tokens}}));
    }
}

fn tool_frames(session: &str, part: &Value, frames: &mut Vec<Value>) {
    let state = part.get("state");
    let field = |key: &str| state.and_then(|state| state.get(key)).cloned();
    let mut data = json!({"sessionID": session, "id": part.get("id"), "name": part.get("name")});
    frames.push(json!({"type": "session.tool.input.started", "data": data}));
    data["input"] = field("input").unwrap_or(Value::Null);
    data["metadata"] = field("metadata").unwrap_or(Value::Null);
    let phase = match state
        .and_then(|state| state.get("status"))
        .and_then(Value::as_str)
    {
        Some("running") => "called",
        Some("completed") => {
            data["content"] = field("content").unwrap_or(Value::Null);
            "success"
        }
        Some("error") => {
            data["error"] = field("error").unwrap_or(Value::Null);
            "failed"
        }
        _ => return,
    };
    frames.push(json!({"type": format!("session.tool.{phase}"), "data": data}));
}

mod log;
mod state;
use state::*;

#[cfg(test)]
mod tests;
