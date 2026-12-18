use super::*;

const SESSION_WINDOW: &str = "5h";
const WEEKLY_WINDOW: &str = "weekly";
const SESSION_MINUTES: u64 = 300;
const WEEKLY_MINUTES: u64 = 10_080;
const PRIVATE_HOMES: &str = "antigravity-homes";
const BELOW_THRESHOLD: &str = "USAGE_BELOW_THRESHOLD";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoogleCustody {
    Place,
    Parked,
    Uncertain,
}

impl GoogleCustody {
    pub(super) fn of(record: &Record) -> GoogleCustody {
        if record.refresh_uncertain {
            GoogleCustody::Uncertain
        } else {
            GoogleCustody::Parked
        }
    }
}

impl UsageService {
    pub(super) async fn antigravity_place_usage(
        &self,
        place_id: &str,
    ) -> Result<Read, AccountsError> {
        let pool = self.inner.cli.pool();
        let login = pool
            .slot(Provider::Antigravity, place_id)
            .await?
            .read()
            .await?;
        let Some(login) = login else {
            return Ok(missed(
                Miss::NoUsage,
                UsageFailureReason::NotSignedIn,
                "No Google account is active for Antigravity sessions here",
            ));
        };
        let identity_key = usage_identity(&login)?;
        let mut read = self
            .antigravity_account_usage(&login, None, GoogleCustody::Place)
            .await?;
        read.usage.identity_key = identity_key;
        Ok(read)
    }

    pub(super) async fn antigravity_account_usage(
        &self,
        credential: &Credential,
        parked_account: Option<&str>,
        custody: GoogleCustody,
    ) -> Result<Read, AccountsError> {
        let read = self
            .read_google_account(credential, parked_account, custody)
            .await?;
        if custody == GoogleCustody::Parked
            && let Some(id) = parked_account
            && matches!(credential, Credential::AntigravityOauth { .. })
            && access_refused(&read)
            && credential
                .secrets()?
                .refresh
                .is_some_and(|token| !token.is_empty())
        {
            match self.inner.renewal.renew_parked_google(id, credential).await {
                Ok(Some(renewed)) => {
                    let retry = self
                        .read_google_account(&renewed, parked_account, custody)
                        .await?;
                    return Ok(without_credential(retry, &renewed));
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.usage_renewal",
                    subsystem = "accounts",
                    outcome = "error",
                    provider = Provider::Antigravity.as_str(),
                    "a parked login's usage read couldn't renew it: {error}"
                ),
            }
        }
        Ok(without_credential(read, credential))
    }

    async fn read_google_account(
        &self,
        credential: &Credential,
        parked_account: Option<&str>,
        custody: GoogleCustody,
    ) -> Result<Read, AccountsError> {
        let renew = custody == GoogleCustody::Place;
        let pool = self.inner.cli.pool();
        let env = &pool.env;
        let Credential::AntigravityOauth { token_json } = credential else {
            return credential_usage(env, Provider::Antigravity, credential, None, false).await;
        };
        let (api, plan) = google_cloud_account_usage(env, credential, renew).await?;
        if let Some(plan) = plan {
            let _ = self
                .remember_google_plan(credential, parked_account, &plan)
                .await;
        }
        let no_subscription = api
            .usage
            .failure
            .as_ref()
            .is_some_and(|failure| failure.reason == UsageFailureReason::NoSubscription);
        if !api.failed
            || no_subscription
            || custody == GoogleCustody::Uncertain
            || (!renew && access_refused(&api))
        {
            return Ok(api);
        }
        let cli_said = match self
            .antigravity_cli_usage(credential, token_json, parked_account)
            .await
        {
            Ok(cli) if !cli.failed && cli.usage.failure.is_none() => return Ok(cli),
            Ok(cli) => cli
                .usage
                .failure
                .map(|failure| failure.message)
                .unwrap_or_default(),
            Err(error) => error.to_string(),
        };
        let api_said = api
            .usage
            .failure
            .as_ref()
            .map_or("", |failure| failure.message.as_str());
        let mut both = api.clone();
        if let Some(failure) = &mut both.usage.failure {
            failure.message = format!("{api_said}; agy's own usage read also failed: {cli_said}");
        }
        Ok(both)
    }

    async fn remember_google_plan(
        &self,
        credential: &Credential,
        parked_account: Option<&str>,
        plan: &str,
    ) -> Result<(), AccountsError> {
        let _guard = self.inner.lock.lock().await;
        let pool = self.inner.cli.pool();
        let mut record = if let Some(id) = parked_account {
            pool.record(Provider::Antigravity, id).await?
        } else {
            let Some(record) = pool
                .records(Provider::Antigravity)
                .await?
                .into_iter()
                .find(|record| crate::records::matches(record, credential).unwrap_or(false))
            else {
                return Ok(());
            };
            record
        };
        let identity = record.identity.get_or_insert(AccountIdentity {
            email: None,
            name: None,
            plan: None,
            organization: None,
        });
        if identity.plan.as_deref() == Some(plan) {
            return Ok(());
        }
        identity.plan = Some(plan.to_owned());
        pool.store.save(&record).await
    }

    async fn antigravity_cli_usage(
        &self,
        credential: &Credential,
        token_json: &str,
        parked_account: Option<&str>,
    ) -> Result<Read, AccountsError> {
        let _work = self
            .inner
            .fence
            .admit(crate::WORK_ACCOUNT_REFRESH, "antigravity.accountUsage")
            .await?;
        let cli = &self.inner.cli;
        let harness = cli.harness(Provider::Antigravity)?.clone();
        let (Some(probe), Some(auth)) = (harness.usage(), harness.native_auth()) else {
            return Err(AccountsError::Backend(BackendError::new(
                ErrorCode::Unsupported,
                "the Antigravity integration can't read a parked account's usage",
            )));
        };
        let binary = match cli.binaries().resolve(harness.descriptor().id).await {
            Ok(binary) => binary,
            Err(error) if not_installed(&error) => {
                return Ok(missed(
                    Miss::NoUsage,
                    UsageFailureReason::CliNotInstalled,
                    &error.message,
                ));
            }
            Err(error) => return Err(error.into()),
        };
        let pool = cli.pool();
        let home = PrivateHome::create(&pool.env)?;
        let current = if let Some(id) = parked_account {
            let record = pool.record(Provider::Antigravity, id).await?;
            pool.parked(Provider::Antigravity, &record.id).await?
        } else {
            pool.slot(Provider::Antigravity, NATIVE_PLACE)
                .await?
                .read()
                .await?
        };
        if current.as_ref() != Some(credential) {
            return Err(crate::operations::conflict(
                "usage_login_changed",
                "The Google login changed before agy could read its usage.",
            ));
        }
        let probe_login = parked_account
            .map(|_| usage_login(token_json))
            .transpose()?;
        home.write(
            &auth.private_home_login(home.path()),
            probe_login.as_deref().unwrap_or(token_json),
        )?;
        let inherited = cli.binaries().environment(&binary).await;
        let (control, done) = RunControl::new(self.inner.stop.child_token());
        let spawn = ProbeSpawn {
            env: auth.private_home_env(&inherited, home.path()),
            binary,
            cwd: home.path().to_owned(),
            guard: cli.binaries().guard().clone(),
            cancel: control.cancel().clone(),
            discovery: PROBE_DISCOVERY,
            request: PROBE_REQUEST,
        };
        let report = probe.read_rate_limits(spawn).await;
        drop(done);
        home.close()?;
        Ok(cli_read(report)?)
    }
}

fn access_refused(read: &Read) -> bool {
    read.usage.failure.as_ref().is_some_and(|failure| {
        matches!(
            failure.reason,
            UsageFailureReason::SignInExpired | UsageFailureReason::NotSignedIn
        )
    })
}

fn usage_login(token_json: &str) -> Result<String, AccountsError> {
    let bad = |_| AccountsError::BadCredential {
        what: "Google login",
    };
    let mut login =
        minicode_harness::api::json_text::JsonObjectText::parse(token_json).map_err(bad)?;
    let mut token = login.object("token").ok_or(AccountsError::BadCredential {
        what: "Google token",
    })?;
    token.remove("refresh_token");
    login.set_raw("token", token.as_str()).map_err(bad)?;
    Ok(login.into_string())
}

fn google_quota_request(access: &str) -> HttpRequest {
    let headers = vec![
        header("Authorization", format!("Bearer {access}")),
        header("Accept", "application/json"),
        header("User-Agent", APP_USER_AGENT),
    ];
    get(GOOGLE_QUOTA_URL, headers, USAGE_TIMEOUT)
}

pub(crate) async fn google_offered_resets(
    env: &AccountsEnv,
    access: &str,
) -> Option<Vec<minicode_protocol::accounts::UsageReset>> {
    match send(env, google_quota_request(access)).await {
        Reply::Response { status, body, .. } if success(status) => {
            serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|quota| google_meters(&quota, env.clock.now_ms()))
                .map(|meters| meters.resets)
        }
        _ => None,
    }
}

async fn google_cloud_account_usage(
    env: &AccountsEnv,
    credential: &Credential,
    renew: bool,
) -> Result<(Read, Option<String>), AccountsError> {
    let secrets = credential.secrets()?;
    let now = env.clock.now_ms();
    let expired = credential.expires_at()?.is_some_and(|expiry| expiry <= now);
    let mut refreshed = false;
    let mut access = if expired {
        None
    } else {
        secrets.access.clone()
    };
    if renew
        && access.as_deref().is_none_or(str::is_empty)
        && let Some(refresh) = secrets.refresh.as_deref().filter(|token| !token.is_empty())
        && let Some(next) =
            crate::oauth::google::refresh_google_token(&*env.http, refresh, now).await
    {
        access = Some(next.access);
        refreshed = true;
    }
    let Some(access) = access.filter(|token| !token.is_empty()) else {
        if expired {
            return Ok((
                missed(
                    Miss::Failed,
                    UsageFailureReason::SignInExpired,
                    "Google usage is unavailable until its access token is renewed",
                ),
                None,
            ));
        }
        return Ok((
            missed(
                Miss::NoUsage,
                UsageFailureReason::NotSignedIn,
                "The Google login has no access token",
            ),
            None,
        ));
    };
    let (read, plan) = super::antigravity_cloud::cloud_code_usage(env, &access).await;
    if renew
        && !refreshed
        && read
            .usage
            .failure
            .as_ref()
            .is_some_and(|failure| failure.reason == UsageFailureReason::SignInExpired)
        && let Some(refresh) = secrets.refresh.as_deref().filter(|token| !token.is_empty())
        && let Some(next) =
            crate::oauth::google::refresh_google_token(&*env.http, refresh, now).await
    {
        return Ok(super::antigravity_cloud::cloud_code_usage(env, &next.access).await);
    }
    Ok((read, plan))
}

pub(super) async fn google_usage(env: &AccountsEnv, access: &str) -> Read {
    super::antigravity_cloud::cloud_code_usage(env, access)
        .await
        .0
}

fn cli_read(report: Result<Value, HarnessError>) -> Result<Read, BackendError> {
    Ok(match report {
        Ok(envelope) => match antigravity_meters(&envelope) {
            Some(meters) => answered(Ok(meters), "Antigravity reported no quota"),
            None => missed(
                Miss::Failed,
                UsageFailureReason::UnexpectedResponse,
                "`agy usage` answered with something other than a quota report",
            ),
        },
        Err(HarnessError::NotAuthenticated { hint }) => {
            missed(Miss::NoUsage, UsageFailureReason::NotSignedIn, &hint)
        }
        Err(
            error @ (HarnessError::TimedOut { .. }
            | HarnessError::Protocol { .. }
            | HarnessError::Closed
            | HarnessError::Failed { .. }
            | HarnessError::Spawn { .. }
            | HarnessError::StartTimedOut { .. }
            | HarnessError::VersionUnsupported { .. }),
        ) => missed(
            Miss::Failed,
            UsageFailureReason::CliFailed,
            &harness_error(error).message,
        ),
        Err(HarnessError::Unavailable { message, .. }) => {
            missed(Miss::Failed, UsageFailureReason::Unreachable, &message)
        }
        Err(error) => return Err(harness_error(error)),
    })
}

const SECRET_WITHHELD: &str = "Couldn't read this Google login's usage, and the answer repeated the login's own credential, so Minicode didn't keep it. Try again.";

fn credential_secrets(credential: &Credential) -> Vec<String> {
    let mut secrets = credential
        .secrets()
        .map(|secrets| [secrets.access, secrets.refresh])
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if let Credential::AntigravityOauth { token_json } = credential
        && let Ok(Value::Object(login)) = serde_json::from_str::<Value>(token_json)
        && let Some(id_token) = login.get("id_token").and_then(Value::as_str)
    {
        secrets.push(id_token.to_owned());
    }
    secrets.retain(|secret| secret.len() >= MIN_SECRET_LEN);
    secrets
}

const MIN_SECRET_LEN: usize = 8;

pub(super) fn without_credential(mut read: Read, credential: &Credential) -> Read {
    if let Some(failure) = &mut read.usage.failure
        && credential_secrets(credential)
            .iter()
            .any(|secret| failure.message.contains(secret.as_str()))
    {
        failure.message = SECRET_WITHHELD.to_owned();
    }
    read
}

pub(crate) struct PrivateHome {
    dir: std::path::PathBuf,
    _lock: minicode_platform::fs::FileLock,
}

impl PrivateHome {
    pub(crate) fn create(env: &AccountsEnv) -> Result<PrivateHome, AccountsError> {
        let (root, lock) = Self::lock(env)?;
        let dir = root.join(uuid::Uuid::now_v7().simple().to_string());
        env.guard_pool(&dir)?;
        minicode_platform::fs::ensure_private_dir(&dir)
            .map_err(|error| AccountsError::io("create", &dir, error))?;
        Ok(PrivateHome { dir, _lock: lock })
    }

    fn lock(
        env: &AccountsEnv,
    ) -> Result<(std::path::PathBuf, minicode_platform::fs::FileLock), AccountsError> {
        use minicode_platform::fs::{FileLock, LockError, check_private};
        let pool = env.pool_root();
        let path = pool.join("antigravity-homes.lock");
        env.guard_pool(&path)?;
        minicode_platform::fs::ensure_private_dir(&pool)
            .map_err(|error| AccountsError::io("create", &pool, error))?;
        check_private(&pool).map_err(|error| AccountsError::NotPrivate {
            path: pool.clone(),
            detail: error.to_string(),
        })?;
        let lock = FileLock::acquire(&path).map_err(|error| match error {
            LockError::Held { .. } => crate::operations::conflict(
                "google_private_home_busy",
                "Another Google sign-in or usage read is using a private credential. Wait for it to finish and try again.",
            ),
            LockError::Io { source, .. } => AccountsError::io("lock", &path, source),
        })?;
        let root = pool.join(PRIVATE_HOMES);
        minicode_platform::fs::ensure_private_dir(&root)
            .map_err(|error| AccountsError::io("create", &root, error))?;
        check_private(&root).map_err(|error| AccountsError::NotPrivate {
            path: root.clone(),
            detail: error.to_string(),
        })?;
        Ok((root, lock))
    }

    pub(crate) fn recover(
        env: &AccountsEnv,
    ) -> Result<minicode_platform::fs::FileLock, AccountsError> {
        let (root, lock) = Self::lock(env)?;
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(lock),
            Err(error) => return Err(AccountsError::io("read", &root, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| AccountsError::io("read", &root, error))?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.len() == 32 && uuid::Uuid::parse_str(name).is_ok())
            {
                remove_private_home(&entry.path())?;
            }
        }
        Ok(lock)
    }

    pub(crate) fn close(self) -> Result<(), AccountsError> {
        remove_private_home(&self.dir)
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        &self.dir
    }

    pub(crate) fn write(&self, path: &std::path::Path, text: &str) -> Result<(), AccountsError> {
        if let Some(parent) = path.parent() {
            minicode_platform::fs::ensure_private_dir(parent)
                .map_err(|error| AccountsError::io("create", parent, error))?;
        }
        minicode_platform::fs::write_atomic(path, text.as_bytes())
            .map_err(|error| AccountsError::io("write", path, error))
    }
}

impl Drop for PrivateHome {
    fn drop(&mut self) {
        if let Err(error) = remove_private_home(&self.dir) {
            tracing::warn!(
                event = "accounts.usage_store",
                subsystem = "accounts",
                outcome = "error",
                "cannot remove the temporary Google login: {error}"
            );
        }
    }
}

fn remove_private_home(path: &std::path::Path) -> Result<(), AccountsError> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                minicode_platform::fs::sync_dir(parent)
                    .map_err(|error| AccountsError::io("sync", parent, error))?;
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AccountsError::io("remove", path, error)),
    }
}

impl UsageService {
    pub(crate) async fn native_code_sign_in(
        &self,
        home: &std::path::Path,
        cancel: CancellationToken,
    ) -> Result<(HarnessId, CodeSignIn, std::path::PathBuf), BackendError> {
        let harness = self.inner.cli.harness(Provider::Antigravity)?.clone();
        let auth = harness.native_auth().ok_or_else(no_antigravity)?;
        let machine = self.native_spawn(&harness, cancel).await?;
        let spawn = ProbeSpawn {
            env: auth.private_home_env(&machine.env, home),
            cwd: home.to_owned(),
            ..machine
        };
        let started = auth
            .start_code_sign_in(spawn)
            .await
            .map_err(harness_error)?;
        Ok((
            harness.descriptor().id,
            started,
            auth.private_home_login(home),
        ))
    }

    async fn native_spawn(
        &self,
        harness: &Arc<dyn Harness>,
        cancel: CancellationToken,
    ) -> Result<ProbeSpawn, BackendError> {
        let cli = &self.inner.cli;
        let binary = cli.binaries().resolve(harness.descriptor().id).await?;
        let env = cli.binaries().environment(&binary).await;
        Ok(ProbeSpawn {
            binary,
            env,
            cwd: cli.pool().env.home.clone(),
            guard: cli.binaries().guard().clone(),
            cancel,
            discovery: PROBE_DISCOVERY,
            request: PROBE_REQUEST,
        })
    }
}

fn no_antigravity() -> BackendError {
    BackendError::new(
        ErrorCode::Unsupported,
        "This machine's daemon runs no Antigravity harness, so it can't sign agy in",
    )
}

pub(crate) fn antigravity_meters(envelope: &Value) -> Option<Meters> {
    if envelope.get("status").and_then(Value::as_str) != Some("SUCCESS")
        || envelope.get("num_turns").and_then(Value::as_u64) != Some(0)
    {
        return None;
    }
    let command = envelope.get("command")?;
    if command.get("name").and_then(Value::as_str) != Some("usage") {
        return None;
    }
    let groups = command.get("data")?.get("groups")?.as_array()?;
    Some(Meters {
        windows: group_windows(groups),
        resets: Vec::new(),
    })
}

pub(crate) fn google_meters(quota: &Value, now: i64) -> Option<Meters> {
    let summary = field(quota, &["quotaSummary", "quota_summary"])
        .and_then(Value::as_object)
        .or_else(|| {
            quota.as_object().filter(|object| {
                object.get("groups").is_some_and(Value::is_array)
                    || field_of(object, &["bankedResets", "banked_resets"])
                        .is_some_and(Value::is_array)
            })
        })?;
    let groups = summary
        .get("groups")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .map(group_windows)
        .unwrap_or_default();
    let resets = field_of(summary, &["bankedResets", "banked_resets"])
        .and_then(Value::as_array)
        .map(|resets| {
            resets
                .iter()
                .filter_map(|reset| banked_reset(reset, now))
                .collect()
        })
        .unwrap_or_default();
    Some(Meters {
        windows: groups,
        resets,
    })
}

fn banked_reset(reset: &Value, now: i64) -> Option<minicode_protocol::accounts::UsageReset> {
    let id = text_of(reset, &["resetId", "reset_id"])?;
    let left = field(reset, &["remainingCount", "remaining_count"]).and_then(Value::as_u64);
    if left == Some(0) {
        return None;
    }
    let expires_at = text_of(reset, &["expireTime", "expire_time"]).and_then(|at| parse_time(&at));
    let claimable = reset.get("claimable").and_then(Value::as_bool) == Some(true);
    let unavailable = if expires_at.is_some_and(|at| at <= now) {
        Some("Expired".to_owned())
    } else if claimable {
        None
    } else if text_of(reset, &["ineligibleReason", "ineligible_reason"]).as_deref()
        == Some(BELOW_THRESHOLD)
    {
        Some("Usable once more of the limit it refills is used".to_owned())
    } else {
        Some("Google doesn't offer this reset right now".to_owned())
    };
    Some(minicode_protocol::accounts::UsageReset {
        id,
        title: text_of(reset, &["displayLabel", "display_label"])
            .unwrap_or_else(|| "Banked reset".to_owned()),
        expires_at,
        unavailable,
    })
}

fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names
        .iter()
        .find_map(|name| value.get(*name).filter(|found| !found.is_null()))
}

fn field_of<'a>(object: &'a serde_json::Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    names
        .iter()
        .find_map(|name| object.get(*name).filter(|found| !found.is_null()))
}

fn text_of(value: &Value, names: &[&str]) -> Option<String> {
    field(value, names)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

const GEMINI_5H_ID: &str = "gemini-5h";
const GEMINI_WEEKLY_ID: &str = "gemini-weekly";
const ARGON_GROUP: &str = "gemini 4 argon";

fn group_windows(groups: &[Value]) -> Vec<LimitWindow> {
    let mut session: Option<LimitWindow> = None;
    let mut weekly: Option<LimitWindow> = None;
    let mut argon: Option<LimitWindow> = None;
    for group in groups {
        let group_name = text_of(group, &["name", "displayName", "display_name"]);
        let group_lower = group_name
            .as_deref()
            .map(|name| name.to_ascii_lowercase())
            .unwrap_or_default();
        if is_third_party_group(&group_lower) {
            continue;
        }
        let is_gemini = group_lower == "gemini";
        let is_argon = group_lower == ARGON_GROUP;
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            if !bucket_enabled(bucket) {
                continue;
            }
            let bucket_id = text_of(bucket, &["bucketId", "bucket_id", "id"]);
            let bucket_id_lower = bucket_id
                .as_deref()
                .map(|id| id.to_ascii_lowercase())
                .unwrap_or_default();
            if bucket_id_lower.starts_with("3p-") {
                continue;
            }
            let window = bucket.get("window").and_then(Value::as_str);
            if session.is_none()
                && (bucket_id_lower == GEMINI_5H_ID
                    || (is_gemini && window == Some(SESSION_WINDOW)))
            {
                session = gemini_window(
                    bucket,
                    LimitWindowKind::Session,
                    None,
                    "5-hour",
                    SESSION_MINUTES,
                );
            } else if weekly.is_none()
                && (bucket_id_lower == GEMINI_WEEKLY_ID
                    || (is_gemini && window == Some(WEEKLY_WINDOW)))
            {
                weekly = gemini_window(
                    bucket,
                    LimitWindowKind::Weekly,
                    None,
                    "Weekly",
                    WEEKLY_MINUTES,
                );
            } else if argon.is_none()
                && is_argon
                && window == Some(WEEKLY_WINDOW)
                && !bucket_id_lower.is_empty()
                && bucket_id_lower != GEMINI_5H_ID
                && bucket_id_lower != GEMINI_WEEKLY_ID
            {
                argon = gemini_window(
                    bucket,
                    LimitWindowKind::ModelWeekly,
                    Some("Argon".to_owned()),
                    "Argon weekly",
                    WEEKLY_MINUTES,
                );
            }
        }
    }
    [session, weekly, argon].into_iter().flatten().collect()
}

fn is_third_party_group(lower: &str) -> bool {
    lower.contains("claude")
        || lower.contains("gpt")
        || lower.contains("third-party")
        || lower.contains("third party")
        || lower == "3p"
}

fn bucket_enabled(bucket: &Value) -> bool {
    matches!(
        bucket.get("disabled"),
        None | Some(Value::Null) | Some(Value::Bool(false))
    )
}

fn gemini_window(
    bucket: &Value,
    kind: LimitWindowKind,
    model: Option<String>,
    label: &str,
    window_minutes: u64,
) -> Option<LimitWindow> {
    let remaining = field(bucket, &["remaining_fraction", "remainingFraction"])
        .and_then(Value::as_f64)
        .filter(|fraction| fraction.is_finite())?;
    Some(LimitWindow {
        observed_at: None,
        kind,
        model,
        label: label.to_owned(),
        used_percent: ((1.0 - remaining) * 100.0).clamp(0.0, 100.0),
        window_minutes,
        resets_at: text_of(bucket, &["reset_time", "resetTime"])
            .and_then(|at| parse_time(&at))
            .filter(|&at| at != 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(groups: Value) -> Value {
        json!({
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {"name": "usage", "data": {"groups": groups}}
        })
    }

    #[test]
    fn only_gemini_and_enabled_argon_buckets_are_kept_and_third_party_is_dropped() {
        let meters = antigravity_meters(&envelope(json!([
            {"name": "Gemini", "buckets": [
                {"id": "gemini-5h", "name": "5-hour", "window": "5h", "remaining_fraction": 0.25, "reset_time": "2026-12-01T15:00:00Z"},
                {"id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.9}
            ]},
            {"displayName": "Gemini 4 Argon", "buckets": [
                {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 0.6, "disabled": false}
            ]},
            {"name": "Third-party", "buckets": [
                {"id": "3p-pool", "name": "Pool", "window": "daily-ish", "remaining_fraction": 1.4}
            ]},
            {"displayName": "Claude and GPT models", "buckets": [
                {"bucketId": "3p-5h", "window": "5h", "remainingFraction": 0.5},
                {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.5}
            ]},
            {"name": "Claude/GPT", "buckets": [
                {"name": "5-hour", "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                {"name": "Weekly", "window": "weekly", "remaining_fraction": 1.0, "resetTime": "1970-01-01T01:00:00+01:00"}
            ]}
        ])))
        .expect("quota report");
        let windows = &meters.windows;
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].kind, LimitWindowKind::Session);
        assert_eq!(windows[0].model, None);
        assert_eq!(windows[0].label, "5-hour");
        assert_eq!(windows[0].window_minutes, SESSION_MINUTES);
        assert_eq!(windows[0].used_percent, 75.0);
        assert_eq!(windows[0].resets_at, parse_time("2026-12-01T15:00:00Z"));
        assert_eq!(windows[1].kind, LimitWindowKind::Weekly);
        assert_eq!(windows[1].model, None);
        assert_eq!(windows[1].label, "Weekly");
        assert_eq!(windows[1].window_minutes, WEEKLY_MINUTES);
        assert_eq!(windows[1].resets_at, None);
        assert_eq!(windows[2].kind, LimitWindowKind::ModelWeekly);
        assert_eq!(windows[2].model.as_deref(), Some("Argon"));
        assert_eq!(windows[2].label, "Argon weekly");
        assert_eq!(windows[2].window_minutes, WEEKLY_MINUTES);
        assert!((windows[2].used_percent - 40.0).abs() < 0.001);
    }

    #[test]
    fn disabled_buckets_are_unmetered_and_never_drawn_as_headroom() {
        let meters = antigravity_meters(&envelope(json!([
            {"name": "Gemini", "buckets": [
                {"id": "gemini-5h", "window": "5h", "remaining_fraction": 1.0, "disabled": true},
                {"id": "gemini-weekly", "name": "Weekly", "window": "weekly", "remaining_fraction": 0.0}
            ]},
            {"displayName": "Gemini 4 Argon", "buckets": [
                {"bucketId": "argon-weekly", "window": "weekly", "remainingFraction": 1.0, "disabled": true}
            ]}
        ])))
        .expect("quota report");
        assert_eq!(meters.windows.len(), 1);
        assert_eq!(meters.windows[0].label, "Weekly");
        assert_eq!(meters.windows[0].model, None);
        assert_eq!(meters.windows[0].used_percent, 100.0);
    }

    #[test]
    fn a_cli_read_keeps_the_probes_own_words_when_unreachable_or_signed_out() {
        let read = cli_read(Err(HarnessError::Unavailable {
            message: "agy couldn't reach Google to read usage.".into(),
            reason: minicode_protocol::sessions::FallbackReason::Unreachable,
        }))
        .expect("a stored failure, not a refused call");
        let failure = read.usage.failure.expect("failure");
        assert_eq!(failure.reason, UsageFailureReason::Unreachable);
        assert_eq!(failure.message, "agy couldn't reach Google to read usage.");
        let hint = "Antigravity isn't signed in on this machine. Choose Sign in.";
        let signed_out = cli_read(Err(HarnessError::NotAuthenticated { hint: hint.into() }))
            .expect("a stored failure");
        let failure = signed_out.usage.failure.expect("failure");
        assert_eq!(failure.reason, UsageFailureReason::NotSignedIn);
        assert_eq!(failure.message, hint);
    }

    #[test]
    fn a_failure_that_repeats_the_logins_credential_is_never_kept() {
        let login = Credential::AntigravityOauth {
            token_json: json!({"token": {"access_token": "ya29.synthetic-access",
                "refresh_token": "1//synthetic-refresh"}, "id_token": "h.synthetic-id.s"})
            .to_string(),
        };
        for echoed in [
            "ya29.synthetic-access",
            "1//synthetic-refresh",
            "h.synthetic-id.s",
        ] {
            let read = without_credential(
                missed(
                    Miss::Failed,
                    UsageFailureReason::CliFailed,
                    &format!("Google answered 500; agy's own usage read also failed: {echoed}"),
                ),
                &login,
            );
            let failure = read.usage.failure.expect("failure");
            assert_eq!(failure.message, SECRET_WITHHELD);
            assert_eq!(failure.reason, UsageFailureReason::CliFailed);
        }
        let key = Credential::Token {
            token: "AIza-synthetic-key".into(),
            identity: None,
            expires_at: None,
        };
        let read = without_credential(
            missed(
                Miss::Failed,
                UsageFailureReason::ProviderError,
                "bad key AIza-synthetic-key",
            ),
            &key,
        );
        assert_eq!(
            read.usage.failure.expect("failure").message,
            SECRET_WITHHELD
        );
        let plain = without_credential(
            missed(
                Miss::Failed,
                UsageFailureReason::Unreachable,
                "Google usage request failed",
            ),
            &login,
        );
        assert_eq!(
            plain.usage.failure.expect("failure").message,
            "Google usage request failed"
        );
    }

    #[test]
    fn a_model_reply_or_failed_command_is_never_a_quota_report() {
        let mut turn = envelope(json!([]));
        turn["num_turns"] = json!(1);
        assert_eq!(antigravity_meters(&turn), None);
        let mut other = envelope(json!([]));
        other["command"]["name"] = json!("model");
        assert_eq!(antigravity_meters(&other), None);
        let mut failed = envelope(json!([]));
        failed["status"] = json!("ERROR");
        assert_eq!(antigravity_meters(&failed), None);
        assert_eq!(
            antigravity_meters(&envelope(json!([]))),
            Some(Meters::default())
        );
    }
}
