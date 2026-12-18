use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::oneshot;

use super::acp;
use super::catalog::{self, REQUEST_TIMEOUT, Server};
use super::managed;
use minicode_harness::api::{CodeRefusal, CodeSignIn, HarnessError, NativeAuth, ProbeSpawn};
use minicode_kernel::EnvMap;
use minicode_platform::process::{CommandSpec, ExitInfo, SupervisedHandle};

const LINK_LIMIT: Duration = Duration::from_secs(90);
const CHECK_LIMIT: Duration = Duration::from_secs(90);
const LINK_ORIGIN: &str = "https://accounts.google.com";
const LINK_PATH: &str = "/o/oauth2/auth";
const CODE_REDIRECT: &str = "https://antigravity.google/oauth-callback";
const LINK_BYTES: usize = 16_384;
const CODE_BYTES: usize = 2_048;
const QUIET_BROWSER: &str = "true";
const NO_TERMINAL_SIGN_IN: &str = "Antigravity offers no terminal sign-in here, so Minicode can't sign it in. Run `agy` on this machine and sign in there.";
const UNFINISHED: &str = "Antigravity couldn't finish Google sign-in. Start sign-in again.";
const STILL_SIGNED_OUT: &str =
    "agy finished its sign-in, but Antigravity still asks to sign in. Start sign-in again.";

pub(super) struct AntigravityAuth;

#[async_trait]
impl NativeAuth for AntigravityAuth {
    async fn start_code_sign_in(&self, spawn: ProbeSpawn) -> Result<CodeSignIn, HarnessError> {
        let method = tokio::select! {
            biased;
            () = spawn.cancel.cancelled() => return Err(HarnessError::Cancelled),
            method = terminal_method(&spawn) => method?,
        };
        let child = minicode_platform::process::spawn(
            login_spec(&spawn.binary, &spawn.cwd, &spawn.env, method),
            &spawn.guard,
        )
        .map_err(minicode_harness::shared::spawn_error)?;
        let (stdin, stdout, mut stderr, mut handle) = child.into_parts();
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
        let Some(stdin) = stdin else {
            handle.terminate().await;
            return Err(HarnessError::Spawn {
                message: "agy started without a stdin pipe".into(),
            });
        };
        let mut lines = BufReader::new(stdout).lines();
        let found = tokio::select! {
            biased;
            () = spawn.cancel.cancelled() => Err(HarnessError::Cancelled),
            () = tokio::time::sleep(LINK_LIMIT) => Err(HarnessError::StartTimedOut {
                message: format!(
                    "agy gave no sign-in link within {} s (antigravity_signin_link_timeout={} s)",
                    LINK_LIMIT.as_secs(),
                    LINK_LIMIT.as_secs()
                ),
            }),
            found = sign_in_link(&mut lines) => found,
        };
        let link = match found {
            Ok(link) => link,
            Err(error) => {
                handle.terminate().await;
                return Err(error);
            }
        };
        let (code, pasted) = oneshot::channel();
        let state = link.state.clone();
        Ok(CodeSignIn {
            url: link.url,
            check: Box::new(move |value| login_response(&state, value)),
            code,
            finished: Box::pin(finish(handle, stdin, lines, pasted, spawn)),
        })
    }

    fn private_home_env(&self, env: &EnvMap, home: &Path) -> EnvMap {
        managed::private_home_env(env, home)
    }

    fn private_home_login(&self, home: &Path) -> PathBuf {
        managed::private_home_login(home)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TerminalMethod {
    args: Vec<String>,
    env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    url: String,
    state: String,
}

fn spec(spawn: &ProbeSpawn) -> CommandSpec {
    CommandSpec {
        program: spawn.binary.clone(),
        args: vec!["acp".into()],
        cwd: spawn.cwd.clone(),
        env: spawn.env.clone(),
    }
}

fn login_spec(program: &Path, cwd: &Path, env: &EnvMap, method: TerminalMethod) -> CommandSpec {
    let mut env = env.clone();
    for (key, value) in method.env {
        env.0.insert(key.into(), value.into());
    }
    for display in ["DISPLAY", "WAYLAND_DISPLAY"] {
        env.0.remove(OsStr::new(display));
    }
    env.0.insert("BROWSER".into(), QUIET_BROWSER.into());
    let mut args: Vec<OsString> = vec!["acp".into()];
    args.extend(method.args.into_iter().map(OsString::from));
    CommandSpec {
        program: program.to_owned(),
        args,
        cwd: cwd.to_owned(),
        env,
    }
}

async fn terminal_method(spawn: &ProbeSpawn) -> Result<TerminalMethod, HarnessError> {
    let server = Server {
        label: "antigravity-signin-methods",
        limit: LINK_LIMIT,
        what: "list its sign-in methods",
        receipt: "antigravity_signin_link_timeout",
    };
    catalog::run(spec(spawn), &spawn.guard, server, |rpc| async move {
        let initialized = catalog::request(
            &rpc,
            "initialize",
            acp::initialize_params_with_terminal_auth(),
            REQUEST_TIMEOUT,
        )
        .await?;
        advertised_terminal_method(&initialized).ok_or_else(|| HarnessError::Failed {
            message: NO_TERMINAL_SIGN_IN.to_owned(),
        })
    })
    .await
}

fn advertised_terminal_method(initialized: &Value) -> Option<TerminalMethod> {
    let method = initialized
        .get("authMethods")?
        .as_array()?
        .iter()
        .find(|method| method.get("type").and_then(Value::as_str) == Some("terminal"))?;
    let args = match method.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(args) => args
            .as_array()?
            .iter()
            .map(|arg| arg.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
    };
    let env = match method.get("env") {
        None | Some(Value::Null) => Vec::new(),
        Some(env) => env
            .as_object()?
            .iter()
            .map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
            .collect::<Option<Vec<_>>>()?,
    };
    Some(TerminalMethod { args, env })
}

async fn sign_in_link(lines: &mut Lines<BufReader<ChildStdout>>) -> Result<Link, HarnessError> {
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                let line = line.trim();
                if line.starts_with(LINK_ORIGIN) {
                    return parse_link(line).ok_or_else(|| HarnessError::Protocol {
                        message: "agy gave a Google sign-in link Minicode doesn't recognize".into(),
                    });
                }
            }
            Ok(None) | Err(_) => {
                return Err(HarnessError::Failed {
                    message: "agy ended its sign-in before giving a sign-in link".into(),
                });
            }
        }
    }
}

fn parse_link(line: &str) -> Option<Link> {
    if line.len() > LINK_BYTES || line.chars().any(char::is_whitespace) {
        return None;
    }
    let url = url::Url::parse(line).ok()?;
    let single = |name: &str| {
        let mut values = url.query_pairs().filter(|(key, _)| key == name);
        let first = values.next()?.1.into_owned();
        values.next().is_none().then_some(first)
    };
    let state = single("state")?;
    let valid = url.origin().ascii_serialization() == LINK_ORIGIN
        && url.path() == LINK_PATH
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && single("response_type").as_deref() == Some("code")
        && single("redirect_uri").as_deref() == Some(CODE_REDIRECT)
        && !state.is_empty()
        && state.len() <= 512;
    valid.then(|| Link {
        url: line.to_owned(),
        state,
    })
}

fn login_response(state: &str, pasted: &str) -> Result<String, CodeRefusal> {
    let value = pasted.trim();
    let plain = !value.is_empty()
        && value.len() <= CODE_BYTES
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '~' | '-'));
    if plain {
        return Ok(value.to_owned());
    }
    if value.len() > LINK_BYTES || value.chars().any(char::is_whitespace) {
        return Err(CodeRefusal::Malformed);
    }
    let url = url::Url::parse(value).map_err(|_| CodeRefusal::Malformed)?;
    let values = |name: &str| -> Vec<String> {
        url.query_pairs()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .collect()
    };
    let redirect = format!("{}{}", url.origin().ascii_serialization(), url.path());
    let states = values("state");
    let codes = values("code");
    let shaped = redirect == CODE_REDIRECT
        && url.username().is_empty()
        && url.password().is_none()
        && states.len() == 1
        && codes.len() == 1
        && !codes[0].is_empty();
    match (shaped, states.first().is_some_and(|found| found == state)) {
        (true, true) => Ok(value.to_owned()),
        (true, false) => Err(CodeRefusal::StateMismatch),
        (false, _) => Err(CodeRefusal::Malformed),
    }
}

async fn finish(
    mut handle: SupervisedHandle,
    stdin: ChildStdin,
    mut lines: Lines<BufReader<ChildStdout>>,
    pasted: oneshot::Receiver<String>,
    spawn: ProbeSpawn,
) -> Result<(), HarnessError> {
    let exited = tokio::select! {
        biased;
        () = spawn.cancel.cancelled() => None,
        exited = pass_code(&mut handle, stdin, &mut lines, pasted) => Some(exited),
    };
    let exit = match exited {
        Some(Ok(exit)) => exit,
        Some(Err(error)) => {
            handle.terminate().await;
            return Err(error);
        }
        None => {
            handle.terminate().await;
            return Err(HarnessError::Cancelled);
        }
    };
    if exit.code != Some(0) {
        return Err(HarnessError::Failed {
            message: format!("{UNFINISHED} (agy ended with {exit})"),
        });
    }
    confirm(&spawn).await
}

async fn pass_code(
    handle: &mut SupervisedHandle,
    mut stdin: ChildStdin,
    lines: &mut Lines<BufReader<ChildStdout>>,
    pasted: oneshot::Receiver<String>,
) -> Result<ExitInfo, HarnessError> {
    let drain = async {
        while let Ok(Some(_)) = lines.next_line().await {}
        std::future::pending::<()>().await;
    };
    let work = async {
        let code = tokio::select! {
            biased;
            code = pasted => code.map_err(|_| HarnessError::Cancelled)?,
            exit = handle.wait() => {
                return Err(HarnessError::Failed {
                    message: format!("{UNFINISHED} (agy ended with {exit} before the code arrived)"),
                });
            }
        };
        let mut line = code.into_bytes();
        line.push(b'\n');
        let written = stdin.write_all(&line).await.and(stdin.flush().await);
        line.fill(0);
        written.map_err(|_| HarnessError::Failed {
            message: format!("{UNFINISHED} (agy stopped reading the code)"),
        })?;
        drop(stdin);
        Ok(handle.wait().await)
    };
    tokio::select! {
        result = work => result,
        () = drain => unreachable!("draining stdout never finishes"),
    }
}

async fn confirm(spawn: &ProbeSpawn) -> Result<(), HarnessError> {
    let server = Server {
        label: "antigravity-signin-check",
        limit: CHECK_LIMIT,
        what: "confirm the sign-in",
        receipt: "antigravity_signin_check_timeout",
    };
    let cwd = spawn.cwd.clone();
    let checked = catalog::run(spec(spawn), &spawn.guard, server, |rpc| async move {
        catalog::request(
            &rpc,
            "initialize",
            acp::initialize_params(),
            REQUEST_TIMEOUT,
        )
        .await?;
        catalog::request(
            &rpc,
            "session/new",
            acp::session_params(&cwd, None),
            REQUEST_TIMEOUT,
        )
        .await?;
        Ok(())
    })
    .await;
    match checked {
        Err(HarnessError::NotAuthenticated { .. }) => Err(HarnessError::Failed {
            message: STILL_SIGNED_OUT.to_owned(),
        }),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const STATE: &str = "s-123";

    fn link(redirect: &str) -> String {
        format!(
            "{LINK_ORIGIN}{LINK_PATH}?client_id=c&redirect_uri={}&response_type=code&state={STATE}",
            url::form_urlencoded::byte_serialize(redirect.as_bytes()).collect::<String>()
        )
    }

    #[test]
    fn the_advertised_terminal_method_supplies_the_login_arguments() {
        let offered = json!({"authMethods": [
            {"id": "oauth-personal", "name": "Log in with Google"},
            {"id": "terminal-login", "name": "Paste a code", "type": "terminal", "args": ["--login"], "env": {"AGY_X": "1"}}
        ]});
        assert_eq!(
            advertised_terminal_method(&offered),
            Some(TerminalMethod {
                args: vec!["--login".into()],
                env: vec![("AGY_X".into(), "1".into())],
            })
        );
        let agent_only = json!({"authMethods": [{"id": "oauth-personal"}]});
        assert_eq!(advertised_terminal_method(&agent_only), None);
        let odd_args = json!({"authMethods": [{"id": "t", "type": "terminal", "args": [1]}]});
        assert_eq!(advertised_terminal_method(&odd_args), None);
    }

    #[test]
    fn only_a_google_link_back_to_antigravitys_code_page_is_shown() {
        let good = link(CODE_REDIRECT);
        assert_eq!(
            parse_link(&good),
            Some(Link {
                url: good.clone(),
                state: STATE.into()
            })
        );
        assert_eq!(parse_link(&link("http://127.0.0.1:8080/")), None);
        assert_eq!(
            parse_link(&good.replace(LINK_ORIGIN, "https://accounts.google.com.evil")),
            None
        );
        assert_eq!(parse_link(&format!("{good}&state=other")), None);
        assert_eq!(parse_link(&format!("{good}#frag")), None);
        assert_eq!(
            parse_link(&good.replace("response_type=code", "response_type=token")),
            None
        );
    }

    #[test]
    fn a_pasted_code_or_its_own_callback_page_is_accepted_and_nothing_else() {
        assert_eq!(
            login_response(STATE, "  4/0AbC-d_e.f~g  "),
            Ok("4/0AbC-d_e.f~g".into())
        );
        let page = format!("{CODE_REDIRECT}?code=4/0abc&state={STATE}");
        assert_eq!(login_response(STATE, &page), Ok(page.clone()));
        assert_eq!(
            login_response("other", &page),
            Err(CodeRefusal::StateMismatch)
        );
        assert_eq!(
            login_response(
                STATE,
                &format!("https://evil.example/oauth-callback?code=x&state={STATE}")
            ),
            Err(CodeRefusal::Malformed)
        );
        for malformed in ["two\nlines", "", &"a".repeat(CODE_BYTES + 1)] {
            assert_eq!(
                login_response(STATE, malformed),
                Err(CodeRefusal::Malformed)
            );
        }
    }

    #[test]
    fn the_login_runs_agys_advertised_arguments_without_a_display_or_browser() {
        let mut env = EnvMap::default();
        env.0.insert("DISPLAY".into(), ":0".into());
        env.0.insert("WAYLAND_DISPLAY".into(), "w".into());
        env.0.insert("HOME".into(), "/home/u".into());
        let spec = login_spec(
            Path::new("/bin/agy"),
            Path::new("/home/u"),
            &env,
            TerminalMethod {
                args: vec!["--login".into()],
                env: vec![("AGY_X".into(), "1".into())],
            },
        );
        assert_eq!(
            spec.args,
            vec![OsString::from("acp"), OsString::from("--login")]
        );
        assert!(!spec.env.0.contains_key(OsStr::new("DISPLAY")));
        assert!(!spec.env.0.contains_key(OsStr::new("WAYLAND_DISPLAY")));
        assert_eq!(
            spec.env.0.get(OsStr::new("BROWSER")),
            Some(&OsString::from(QUIET_BROWSER))
        );
        assert_eq!(
            spec.env.0.get(OsStr::new("AGY_X")),
            Some(&OsString::from("1"))
        );
        assert_eq!(
            spec.env.0.get(OsStr::new("HOME")),
            Some(&OsString::from("/home/u"))
        );
    }
}
