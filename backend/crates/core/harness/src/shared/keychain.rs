use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::api::accounts::SlotError;
use minicode_kernel::{EnvMap, testing};
use minicode_platform::process::command::{CommandError, RunOptions, run_command};
use minicode_platform::process::{user_umask, within_deadline};

const SECURITY: &str = "/usr/bin/security";

const KEYCHAIN_DEADLINE: Duration = Duration::from_secs(5);
const SECURITY_OUTPUT_BYTES: usize = 1024 * 1024;

const ABSENT: i32 = 44;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityProgram(PathBuf);

impl SecurityProgram {
    pub fn resolve(env: &EnvMap, isolated: bool) -> Result<SecurityProgram, SlotError> {
        if !(isolated || testing::test_mode()) {
            return Ok(SecurityProgram(PathBuf::from(SECURITY)));
        }
        testing::external_tool_in("security", env, true)
            .map(SecurityProgram)
            .map_err(|error| SlotError::KeychainUnavailable {
                detail: error.message,
            })
    }
}

pub fn parse_keychain_account(listing: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        line.trim()
            .strip_prefix("\"acct\"<blob>=\"")?
            .strip_suffix('"')
            .map(str::to_owned)
    })
}

#[derive(Clone, PartialEq, Eq)]
pub struct KeychainItem {
    pub account: String,
    pub blob: String,
}

impl fmt::Debug for KeychainItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeychainItem")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

struct Answer {
    code: Option<i32>,
    stdout: Vec<u8>,
}

#[derive(Clone)]
pub struct Keychain {
    program: SecurityProgram,
    env: EnvMap,
    user_umask: u32,
}

impl fmt::Debug for Keychain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keychain")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl Keychain {
    pub fn new(env: &EnvMap, isolated: bool) -> Result<Keychain, SlotError> {
        let mask = user_umask().ok_or_else(|| SlotError::KeychainUnavailable {
            detail: "the user's umask was not captured before the daemon's threads started"
                .to_owned(),
        })?;
        Keychain::with_user_umask(SecurityProgram::resolve(env, isolated)?, env.clone(), mask)
    }

    pub fn with_user_umask(
        program: SecurityProgram,
        env: EnvMap,
        user_umask: u32,
    ) -> Result<Keychain, SlotError> {
        if user_umask > 0o777 {
            return Err(SlotError::KeychainUnavailable {
                detail: format!("user_umask must be within 0777, not {user_umask:o}"),
            });
        }
        Ok(Keychain {
            program,
            env,
            user_umask,
        })
    }

    pub async fn find(
        &self,
        service: &str,
        account: Option<&str>,
    ) -> Result<Option<String>, SlotError> {
        let mut args = vec!["find-generic-password", "-s", service];
        if let Some(account) = account {
            args.extend(["-a", account]);
        }
        args.push("-w");
        let unreadable = |detail: String| SlotError::KeychainUnreadable {
            service: service.to_owned(),
            detail,
        };
        let answer = self.run(&args).await.map_err(unreadable)?;
        match answer.code {
            Some(ABSENT) => Ok(None),
            Some(0) => {
                let text = String::from_utf8(answer.stdout)
                    .map_err(|_| unreadable("its text isn't UTF-8".to_owned()))?;
                Ok(Some(text.trim_end_matches('\n').to_owned()))
            }
            code => Err(unreadable(exit_detail(code))),
        }
    }

    pub async fn items(
        &self,
        service: &str,
        accounts: &[String],
    ) -> Result<Vec<KeychainItem>, SlotError> {
        let mut found = Vec::new();
        for account in accounts {
            if let Some(blob) = self.find(service, Some(account)).await? {
                found.push(KeychainItem {
                    account: account.clone(),
                    blob,
                });
            }
        }
        let unreadable = |detail: String| SlotError::KeychainUnreadable {
            service: service.to_owned(),
            detail,
        };
        let listing = self
            .run(&["find-generic-password", "-s", service])
            .await
            .map_err(unreadable)?;
        match listing.code {
            Some(ABSENT) => return Ok(found),
            Some(0) => {}
            code => return Err(unreadable(exit_detail(code))),
        }
        let listing = String::from_utf8(listing.stdout)
            .map_err(|_| unreadable("its attributes aren't UTF-8".to_owned()))?;
        let owner = parse_keychain_account(&listing)
            .ok_or_else(|| unreadable("it names no account".to_owned()))?;
        if accounts.contains(&owner) {
            return Ok(found);
        }
        if let Some(blob) = self.find(service, Some(&owner)).await? {
            found.push(KeychainItem {
                account: owner,
                blob,
            });
        }
        Ok(found)
    }

    pub async fn write(&self, service: &str, account: &str, blob: &str) -> Result<(), SlotError> {
        let failed = |detail: String| SlotError::Keychain {
            action: "write",
            service: service.to_owned(),
            detail,
        };
        let answer = self
            .run(&[
                "add-generic-password",
                "-U",
                "-a",
                account,
                "-s",
                service,
                "-w",
                blob,
            ])
            .await
            .map_err(failed)?;
        match answer.code {
            Some(0) => Ok(()),
            code => Err(failed(exit_detail(code))),
        }
    }

    pub async fn delete(&self, service: &str, account: Option<&str>) -> Result<(), SlotError> {
        let mut args = vec!["delete-generic-password", "-s", service];
        if let Some(account) = account {
            args.extend(["-a", account]);
        }
        let failed = |detail: String| SlotError::Keychain {
            action: "remove",
            service: service.to_owned(),
            detail,
        };
        let answer = self.run(&args).await.map_err(failed)?;
        match answer.code {
            Some(0 | ABSENT) => Ok(()),
            code => Err(failed(exit_detail(code))),
        }
    }

    async fn run(&self, args: &[&str]) -> Result<Answer, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut options = RunOptions {
            input: None,
            max_bytes: SECURITY_OUTPUT_BYTES,
            env: self.env.clone(),
            cancel: CancellationToken::new(),
            guard: None,
            user_umask: self.user_umask,
            on_chunk: None,
        };
        let deadline = options.cancel.clone();
        let started = tokio::time::Instant::now();
        let run = run_command(
            self.program.0.as_os_str(),
            Path::new("/"),
            &args,
            &mut options,
        );
        let (result, _) = within_deadline(run, &deadline, KEYCHAIN_DEADLINE).await;
        match result {
            Ok(output) if output.truncated => Err(format!(
                "security printed too much: security_output_bytes={SECURITY_OUTPUT_BYTES}, \
                 asked for {}",
                output.stdout_bytes
            )),
            Ok(output) => Ok(Answer {
                code: output.code,
                stdout: output.stdout,
            }),
            Err(CommandError::Cancelled) => Err(format!(
                "security did not answer in time: keychain_ms={}, asked for {}",
                KEYCHAIN_DEADLINE.as_millis(),
                started.elapsed().as_millis()
            )),
            Err(CommandError::Missing(error) | CommandError::Io(error)) => {
                Err(format!("cannot run {}: {error}", self.program.0.display()))
            }
            Err(CommandError::Limit(limit)) => Err(format!("security printed too much: {limit}")),
            Err(CommandError::Refused(error)) => Err(format!("security was refused: {error}")),
        }
    }
}

fn exit_detail(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("security exit {code}"),
        None => "security was ended by a signal".to_owned(),
    }
}
