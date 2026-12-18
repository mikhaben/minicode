use std::fmt;
use std::path::Path;

use hyper::Method;
use serde_json::{Value, json};

use super::api::{REQUEST_TIMEOUT, describe};
use super::server;
use super::v2::V2;
use minicode_harness::api::HarnessError;
use minicode_harness::shared::http_sse::LoopbackHttp;
use minicode_kernel::{EnvMap, GuardConfig};

const DATABASE: &str = "opencode.db";

const CREDENTIALS: &str = "/api/credential";

#[derive(Clone, PartialEq, Eq)]
pub struct CredentialEntry {
    pub id: String,
    pub integration: String,
    pub label: String,
    pub active: bool,
    pub key: Option<String>,
}

impl fmt::Debug for CredentialEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CredentialEntry")
            .field("id", &self.id)
            .field("integration", &self.integration)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

struct Api {
    http: LoopbackHttp,
}

impl Api {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Option<Value>, String> {
        self.http
            .json(method.clone(), path, &[], body, REQUEST_TIMEOUT)
            .await
            .map_err(|error| format!("OpenCode's {method} {path} failed: {}", describe(&error)))
    }

    async fn list(&self, integration: &str) -> Result<Vec<CredentialEntry>, String> {
        let answer = self.call(Method::GET, CREDENTIALS, None).await?;
        let entries = answer
            .as_ref()
            .and_then(|answer| answer.get("data"))
            .and_then(Value::as_array)
            .ok_or_else(|| "OpenCode's credential list holds no data".to_owned())?;
        Ok(entries
            .iter()
            .filter_map(entry)
            .filter(|entry| entry.integration == integration)
            .collect())
    }

    async fn activate(&self, id: &str) -> Result<(), String> {
        let path = format!("{CREDENTIALS}/{}/activate", segment(id)?);
        self.call(Method::POST, &path, None).await.map(drop)
    }

    async fn create(
        &self,
        integration: &str,
        label: &str,
        key: &str,
        activate: bool,
    ) -> Result<CredentialEntry, String> {
        let body = json!({
            "integrationID": integration,
            "label": label,
            "value": { "type": "key", "key": key },
            "activate": activate,
        });
        let answer = self.call(Method::POST, CREDENTIALS, Some(&body)).await?;
        answer
            .as_ref()
            .and_then(|answer| answer.get("data"))
            .and_then(entry)
            .ok_or_else(|| "OpenCode's answer to the new credential holds no entry".to_owned())
    }

    async fn remove(&self, id: &str) -> Result<(), String> {
        let path = format!("{CREDENTIALS}/{}", segment(id)?);
        self.call(Method::DELETE, &path, None).await.map(drop)
    }
}

fn entry(value: &Value) -> Option<CredentialEntry> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let credential = value.get("value");
    let key = credential
        .filter(|credential| credential.get("type").and_then(Value::as_str) == Some("key"))
        .and_then(|credential| credential.get("key"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(CredentialEntry {
        id: text("id")?,
        integration: text("integrationID")?,
        label: text("label").unwrap_or_default(),
        active: value
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        key,
    })
}

fn segment(id: &str) -> Result<&str, String> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    if !id.is_empty() && id.bytes().all(plain) {
        Ok(id)
    } else {
        Err(format!(
            "OpenCode credential id {id:?} isn't one OpenCode issues"
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    VersionUnsupported(String),
    Failed(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::VersionUnsupported(message) | StartError::Failed(message) => {
                f.write_str(message)
            }
        }
    }
}

pub struct CredentialServer {
    server: server::Server,
    api: Api,
}

impl CredentialServer {
    pub async fn start(
        binary: &Path,
        cwd: &Path,
        env: &EnvMap,
        guard: &GuardConfig,
    ) -> Result<CredentialServer, StartError> {
        server::require_v2(binary, env, guard)
            .await
            .map_err(|error| match error {
                HarnessError::VersionUnsupported { .. } => {
                    StartError::VersionUnsupported(format!("OpenCode: {error}"))
                }
                other => StartError::Failed(other.to_string()),
            })?;
        let mut env = env.clone();
        env.0.insert("OPENCODE_DB".into(), DATABASE.into());
        let mut started = server::start(binary, cwd, &env, guard)
            .await
            .map_err(|error| {
                StartError::Failed(match error {
                    HarnessError::Spawn { message } | HarnessError::StartTimedOut { message } => {
                        message
                    }
                    other => other.to_string(),
                })
            })?;
        let checked = V2::new(started.http.clone(), cwd.to_owned(), false)
            .require_auth()
            .await;
        if let Err(error) = checked {
            started.child.terminate().await;
            return Err(StartError::Failed(error));
        }
        let api = Api {
            http: started.http.clone(),
        };
        Ok(CredentialServer {
            server: started,
            api,
        })
    }

    pub async fn list(&self, integration: &str) -> Result<Vec<CredentialEntry>, String> {
        self.api.list(integration).await
    }

    pub async fn activate(&self, id: &str) -> Result<(), String> {
        self.api.activate(id).await
    }

    pub async fn create(
        &self,
        integration: &str,
        label: &str,
        key: &str,
        activate: bool,
    ) -> Result<CredentialEntry, String> {
        self.api.create(integration, label, key, activate).await
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        self.api.remove(id).await
    }

    pub async fn stop(mut self) {
        self.server.child.terminate().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    async fn stub(answers: Vec<(u16, Value)>) -> (Api, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        tokio::spawn(async move {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let read = stream.read(&mut buffer).await.unwrap();
                    bytes.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|value| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            let line = text.lines().next().unwrap().to_owned();
                            kept.lock()
                                .unwrap()
                                .push(format!("{line} {}", &text[end + 4..]));
                            break;
                        }
                    }
                }
                let body = body.to_string();
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let http = LoopbackHttp::new(&format!("http://127.0.0.1:{port}"), None).unwrap();
        (Api { http }, seen)
    }

    #[tokio::test]
    async fn opencode_credentials_lists_only_the_integrations_entries() {
        let (api, seen) = stub(vec![(
            200,
            json!({ "data": [
                { "id": "c1", "integrationID": "opencode-go", "label": "work", "active": true,
                  "value": { "type": "key", "key": "sk-one" } },
                { "id": "c2", "integrationID": "anthropic", "label": "default", "active": true,
                  "value": { "type": "key", "key": "sk-other" } },
                { "id": "c3", "integrationID": "opencode-go", "label": "console", "active": false,
                  "value": { "type": "oauth", "access": "a", "refresh": "r", "expires": 0 } },
            ] }),
        )])
        .await;
        let listed = api.list("opencode-go").await.unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|entry| (entry.id.as_str(), entry.active, entry.key.as_deref()))
                .collect::<Vec<_>>(),
            [("c1", true, Some("sk-one")), ("c3", false, None)]
        );
        assert!(seen.lock().unwrap()[0].starts_with("GET /api/credential HTTP/1.1"));
    }

    #[tokio::test]
    async fn opencode_credentials_creates_activates_and_removes() {
        let created = json!({ "data": { "id": "c9", "integrationID": "opencode-go",
            "label": "Minicode", "active": true, "value": { "type": "key", "key": "sk-new" } } });
        let (api, seen) = stub(vec![(200, created), (204, Value::Null), (204, Value::Null)]).await;
        let entry = api
            .create("opencode-go", "Minicode", "sk-new", true)
            .await
            .unwrap();
        assert_eq!((entry.id.as_str(), entry.active), ("c9", true));
        api.activate("c9").await.unwrap();
        api.remove("c9").await.unwrap();
        let seen = seen.lock().unwrap();
        let (line, body) = seen[0].split_once(" HTTP/1.1 ").unwrap();
        assert_eq!(line, "POST /api/credential");
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({ "integrationID": "opencode-go", "label": "Minicode",
                "value": { "type": "key", "key": "sk-new" }, "activate": true })
        );
        assert!(seen[1].starts_with("POST /api/credential/c9/activate HTTP/1.1"));
        assert!(seen[2].starts_with("DELETE /api/credential/c9 HTTP/1.1"));
    }

    #[tokio::test]
    async fn opencode_credentials_failures_name_opencode() {
        let (api, _) = stub(vec![(500, json!({ "message": "database is locked" }))]).await;
        let error = api.list("opencode-go").await.unwrap_err();
        assert!(
            error.starts_with("OpenCode's GET /api/credential failed"),
            "{error}"
        );
        assert!(error.contains("database is locked"), "{error}");
        assert!(api.remove("../x").await.is_err());
    }
}
