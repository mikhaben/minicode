use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::binaries::harness_binary;
use minicode_kernel::Clock;
use minicode_kernel::EnvMap;
use minicode_kernel::GuardConfig;
use minicode_kernel::ManualClock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_platform::process::{BinaryQuery, LoginEnvironment, resolve_binary};
use minicode_platform::store::Store;
use minicode_protocol::HarnessId;
use minicode_protocol::settings::SettingChange;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_runtime::settings::SettingsService;

use crate::support::daemon::wait_for_file;
use crate::support::guard;
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, assert_tree_gone, timed_out_tree};

fn isolated_root(test: &str) -> Option<PathBuf> {
    if std::env::var_os("TA_BINARY_ROOTED").is_some() {
        return Some(minicode_kernel::testing::test_root().expect("isolated test root"));
    }
    let sandbox = Sandbox::new();
    let result = sandbox
        .command(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            &format!("sessions::binaries::{test}"),
            "--nocapture",
        ])
        .env("TA_BINARY_ROOTED", "1")
        .output()
        .expect("isolated test process");
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    None
}

fn write_script(path: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_owned()
}

fn env(pairs: &[(&str, &OsString)]) -> EnvMap {
    EnvMap(
        pairs
            .iter()
            .map(|(key, value)| (OsString::from(key), (*value).clone()))
            .collect(),
    )
}

async fn settings(sandbox: &Sandbox, paths: &[(HarnessId, &Path)]) -> SettingsService {
    settings_at(sandbox.root(), paths).await
}

async fn settings_at(root: &Path, paths: &[(HarnessId, &Path)]) -> SettingsService {
    let dir = root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir(&dir).unwrap();
    let store = Store::open(
        &dir.join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let service = SettingsService::new(store, Clock::system(), crate::support::known_ids());
    if !paths.is_empty() {
        let map: BTreeMap<HarnessId, String> = paths
            .iter()
            .map(|(id, path)| (*id, path.display().to_string()))
            .collect();
        service
            .set(SettingChange::ProvidersBinaryPaths(map))
            .await
            .unwrap();
    }
    service
}

async fn resolve(
    id: HarnessId,
    settings: &SettingsService,
    login: &LoginEnvironment,
    guard: &GuardConfig,
) -> Result<PathBuf, BackendError> {
    use minicode_integrations::{claude, codex, opencode, pi};
    let integration = [
        claude::harness(),
        codex::harness(),
        opencode::harness(),
        pi::harness(),
    ]
    .into_iter()
    .find(|harness| harness.descriptor().id == id)
    .expect("an integration of this build");
    harness_binary(
        id,
        Some(&integration.descriptor().binary),
        &crate::support::native_place(),
        settings,
        login,
        guard,
    )
    .await
}

fn test_login(inherited: EnvMap) -> LoginEnvironment {
    LoginEnvironment::new(None, true).with_inherited(inherited)
}

fn reason(result: Result<PathBuf, BackendError>) -> (ErrorCode, Option<String>, String) {
    let error = result.expect_err("a binary was found");
    (error.code, error.reason, error.message)
}

#[tokio::test]
async fn a_configured_path_comes_before_the_test_map() {
    let sandbox = Sandbox::new();
    let chosen = write_script(
        &sandbox.root().join("chosen/claude"),
        "echo '2.1.4 (Claude Code)'",
    );
    let mapped = write_script(&sandbox.root().join("mapped/fake"), "exit 0");
    let map = OsString::from(format!("codex=/x,claude={}", mapped.display()));
    let login = test_login(env(&[("MINICODE_HARNESS_BINARIES", &map)]));

    let configured = settings(&sandbox, &[(HarnessId::new("claude"), &chosen)]).await;
    let found = resolve(HarnessId::new("claude"), &configured, &login, &guard()).await;
    assert_eq!(found.unwrap(), chosen);

    let plain = settings(&sandbox, &[]).await;
    let found = resolve(HarnessId::new("claude"), &plain, &login, &guard()).await;
    assert_eq!(found.unwrap(), mapped);
}

#[tokio::test]
async fn test_mode_refuses_lookup_on_path() {
    let sandbox = Sandbox::new();
    let on_path = sandbox.root().join("bin");
    write_script(&on_path.join("claude"), "exit 0");
    let login = test_login(env(&[("PATH", &on_path.into_os_string())]));
    let found = resolve(
        HarnessId::new("claude"),
        &settings(&sandbox, &[]).await,
        &login,
        &guard(),
    )
    .await;
    assert_eq!(
        reason(found),
        (
            ErrorCode::Unavailable,
            Some("harness_lookup_disabled".to_owned()),
            "harness binary lookup on PATH is disabled in test mode".to_owned()
        )
    );
}

#[tokio::test]
async fn wrong_configured_identities_are_refused() {
    let Some(root) = isolated_root("wrong_configured_identities_are_refused") else {
        return;
    };
    let ran = root.join("ran");
    let body = format!(
        ": > '{}'\ncase \"$1\" in --version) echo 'pi 0.9.1';; esac",
        ran.display()
    );
    let pi = write_script(&root.join("bin/pi"), &body);
    let login = test_login(EnvMap(std::env::vars_os().collect()));

    let as_claude = settings_at(&root, &[(HarnessId::new("claude"), &pi)]).await;
    let (code, why, message) =
        reason(resolve(HarnessId::new("claude"), &as_claude, &login, &guard()).await);
    assert_eq!(
        (code, why.as_deref()),
        (ErrorCode::Unavailable, Some("harness_binary_invalid"))
    );
    assert!(message.contains("is not a claude binary"), "{message}");
    let relative = settings_at(
        &root,
        &[(HarnessId::new("claude"), Path::new("relative/claude"))],
    )
    .await;
    let (_, _, message) =
        reason(resolve(HarnessId::new("claude"), &relative, &login, &guard()).await);
    assert!(message.contains("must be absolute"), "{message}");
    assert!(!ran.exists(), "a refused name or path was run");

    let as_pi = settings_at(&root, &[(HarnessId::new("pi"), &pi)]).await;
    let (_, _, message) = reason(resolve(HarnessId::new("pi"), &as_pi, &login, &guard()).await);
    assert!(message.contains("is not a valid pi binary"), "{message}");
}

#[tokio::test]
async fn a_pi_without_a_marker_passes_on_its_rpc_help() {
    let Some(root) = isolated_root("a_pi_without_a_marker_passes_on_its_rpc_help") else {
        return;
    };
    let pi = write_script(
        &root.join("bin/pi"),
        "case \"$1\" in --help) echo 'usage: pi --mode rpc';; --version) echo 'pi 0.9.1';; esac",
    );
    let configured = settings_at(&root, &[(HarnessId::new("pi"), &pi)]).await;
    let login = test_login(EnvMap(std::env::vars_os().collect()));
    assert_eq!(
        resolve(HarnessId::new("pi"), &configured, &login, &guard())
            .await
            .unwrap(),
        pi
    );
}

#[tokio::test]
async fn a_pi_path_to_the_fake_passes_pis_check() {
    let Some(root) = isolated_root("a_pi_path_to_the_fake_passes_pis_check") else {
        return;
    };
    std::fs::create_dir(root.join("bin")).unwrap();
    let pi = root.join("bin/pi");
    std::os::unix::fs::symlink(FAKE, &pi).unwrap();
    let configured = settings_at(&root, &[(HarnessId::new("pi"), &pi)]).await;
    let login = test_login(EnvMap(std::env::vars_os().collect()));
    assert_eq!(
        resolve(HarnessId::new("pi"), &configured, &login, &guard())
            .await
            .unwrap(),
        pi
    );
}

#[tokio::test]
async fn a_configured_version_must_name_the_harness_and_is_checked_once_per_binary() {
    let sandbox = Sandbox::new();
    let login = test_login(EnvMap::default());
    let codex = write_script(
        &sandbox.root().join("other/claude"),
        "echo 'codex-cli 0.160.0'",
    );
    let wrong = settings(&sandbox, &[(HarnessId::new("claude"), &codex)]).await;
    let (_, why, message) =
        reason(resolve(HarnessId::new("claude"), &wrong, &login, &guard()).await);
    assert_eq!(why.as_deref(), Some("harness_binary_invalid"));
    assert!(message.contains("invalid version"), "{message}");

    let count = sandbox.root().join("count");
    let body = format!(
        "echo x >> '{}'\necho '2.1.4 (Claude Code)'",
        count.display()
    );
    let claude = write_script(&sandbox.root().join("ok/claude"), &body);
    let configured = settings(&sandbox, &[(HarnessId::new("claude"), &claude)]).await;
    let runs = || std::fs::read_to_string(&count).unwrap().lines().count();
    for _ in 0..2 {
        let found = resolve(HarnessId::new("claude"), &configured, &login, &guard()).await;
        assert_eq!(found.unwrap(), claude);
    }
    assert_eq!(runs(), 1, "the version ran again for an unchanged binary");
    write_script(&claude, &format!("{body}\n# updated"));
    resolve(HarnessId::new("claude"), &configured, &login, &guard())
        .await
        .unwrap();
    assert_eq!(runs(), 2, "a changed binary kept its earlier check");
}

#[tokio::test]
async fn a_configured_pi_is_asked_for_its_version_then_once_for_its_help() {
    let Some(root) =
        isolated_root("a_configured_pi_is_asked_for_its_version_then_once_for_its_help")
    else {
        return;
    };
    let asked = root.join("asked");
    let pi = write_script(
        &root.join("bin/pi"),
        &format!(
            "echo \"$1\" >> '{}'\n\
             case \"$1\" in --help) echo 'usage: pi --mode rpc';; --version) echo 'pi 0.9.1';; esac",
            asked.display()
        ),
    );
    let configured = settings_at(&root, &[(HarnessId::new("pi"), &pi)]).await;
    let login = test_login(EnvMap(std::env::vars_os().collect()));
    for _ in 0..2 {
        let found = resolve(HarnessId::new("pi"), &configured, &login, &guard()).await;
        assert_eq!(found.unwrap(), pi);
    }
    assert_eq!(
        std::fs::read_to_string(&asked).unwrap(),
        "--version\n--help\n"
    );
}

#[tokio::test]
async fn a_fresh_binarys_slow_first_run_resolves() {
    let Some(root) = isolated_root("a_fresh_binarys_slow_first_run_resolves") else {
        return;
    };
    let (ran, started, release) = (root.join("ran"), root.join("started"), root.join("release"));
    let pi = write_script(
        &root.join("bin/pi"),
        &format!(
            "if [ ! -e '{ran}' ]; then\n\
             : > '{ran}'; : > '{started}'\n\
             while [ ! -e '{release}' ]; do /bin/sleep 0.01; done\n\
             fi\n\
             case \"$1\" in --help) echo 'usage: pi --mode rpc';; --version) echo 'pi 0.9.1';; esac",
            ran = ran.display(),
            started = started.display(),
            release = release.display()
        ),
    );
    let configured = settings_at(&root, &[(HarnessId::new("pi"), &pi)]).await;
    let login = test_login(EnvMap(std::env::vars_os().collect()));
    tokio::time::pause();
    let (done, held) = std::sync::mpsc::channel::<()>();
    let hold = tokio::task::spawn_blocking(move || held.recv());
    let mut resolving =
        tokio::spawn(
            async move { resolve(HarnessId::new("pi"), &configured, &login, &guard()).await },
        );
    tokio::select! {
        found = &mut resolving => panic!("lookup finished before its first-run barrier: {found:?}"),
        started = tokio::task::spawn_blocking(move || wait_for_file(&started)) => {
            started.unwrap();
        }
    }
    tokio::time::advance(Duration::from_secs(5)).await;
    std::fs::write(&release, b"").unwrap();
    let found = resolving.await.unwrap();
    drop(done);
    hold.await.unwrap().unwrap_err();
    assert_eq!(found.unwrap(), pi);
}

#[tokio::test(start_paused = true)]
async fn lookup_takes_the_login_path_then_the_inherited_one_then_the_home_folders() {
    let sandbox = Sandbox::new();
    let root = sandbox.root();
    let login_dir = root.join("login");
    let inherited_dir = root.join("inherited");
    let home = root.join("home");
    let printed = root.join("printed");
    let shell = write_script(
        &root.join("shell"),
        &format!(
            "echo __MINICODE_LOGIN_ENV_BEGIN__\necho PATH={}\necho __MINICODE_LOGIN_ENV_END__\n\
             : > '{}'",
            login_dir.display(),
            printed.display()
        ),
    );
    let name = "mc-test-cli";
    let inherited = env(&[
        ("PATH", &inherited_dir.clone().into_os_string()),
        ("HOME", &home.clone().into_os_string()),
    ]);
    let clock = ManualClock::new(1_000_000);
    let login =
        LoginEnvironment::with_clock(Some(shell), false, clock.clock()).with_inherited(inherited);
    let query = |markers: &'static [&'static str]| BinaryQuery {
        name,
        also: &["mc-test-cli-agent"],
        configured: None,
        version_names_itself: false,
        markers,
        package_names: &[],
        help_markers: &[],
        native_place: &[],
    };
    let in_home = write_script(&home.join(".local/bin").join(name), "exit 0");
    let in_inherited = write_script(&inherited_dir.join(name), "exit 0");
    let in_login = write_script(&login_dir.join(name), "exit 0");
    let found = async |markers| {
        resolve_binary(query(markers), &login, &guard())
            .await
            .unwrap()
    };
    let shell_printed = tokio::task::spawn_blocking(move || wait_for_file(&printed));
    let (first, printed) = tokio::join!(found(&[]), shell_printed);
    printed.unwrap();
    assert_eq!(first, in_login);
    std::fs::write(&in_inherited, "#!/bin/sh\n# mc-test-marker\nexit 0\n").unwrap();
    assert_eq!(found(&["MC-TEST-MARKER"]).await, in_inherited);
    std::fs::remove_file(&in_login).unwrap();
    std::fs::remove_file(&in_inherited).unwrap();
    assert_eq!(found(&[]).await, in_home);
    let further = write_script(&home.join(".local/bin/mc-test-cli-agent"), "exit 0");
    assert_eq!(found(&[]).await, further);
}

#[tokio::test]
async fn a_timed_out_configured_probe_leaves_no_descendant() {
    let sandbox = Sandbox::new();
    let pids = sandbox.root().join("pids");
    let claude = write_script(
        &sandbox.root().join("slow/claude"),
        &format!("exec '{FAKE}' proc tree --setsid > '{}'", pids.display()),
    );
    let configured = settings(&sandbox, &[(HarnessId::new("claude"), &claude)]).await;
    let login = test_login(sandbox.env());
    let probe = async move {
        reason(resolve(HarnessId::new("claude"), &configured, &login, &guard()).await).2
    };
    let (message, tree, grandchild) = timed_out_tree(probe, &pids).await;
    assert_tree_gone(tree, grandchild);
    assert!(
        message.ends_with("it did not finish: probe_ms=15000, still running after 15000 ms"),
        "{message}"
    );
}

#[tokio::test]
async fn a_flooding_configured_probe_fails_naming_its_limit() {
    let sandbox = Sandbox::new();
    let claude = write_script(
        &sandbox.root().join("loud/claude"),
        "exec /usr/bin/yes '2.1.4 (Claude Code)'",
    );
    let configured = settings(&sandbox, &[(HarnessId::new("claude"), &claude)]).await;
    let login = test_login(sandbox.env());
    let error = resolve(HarnessId::new("claude"), &configured, &login, &guard())
        .await
        .unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::LimitExceeded, Some("harness_binary_invalid"))
    );
    let limit = error.limit.expect("the failure carries its limit");
    assert_eq!(
        (limit.name.as_str(), limit.max),
        ("probe_output_bytes", 8_388_608)
    );
    assert!(limit.actual > limit.max, "{limit:?}");
    assert!(
        error.message.ends_with(&format!(
            "probe_output_bytes=8388608, asked for {}",
            limit.actual
        )),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn a_lookup_after_a_login_shell_timeout_names_the_deadline() {
    let sandbox = Sandbox::new();
    let shell = write_script(&sandbox.root().join("shell"), "exec /bin/sleep 600");
    let mut inherited = sandbox.env();
    inherited
        .0
        .insert("PATH".into(), sandbox.root().join("empty").into_os_string());
    let login = LoginEnvironment::new(Some(shell), false).with_inherited(inherited);
    let query = BinaryQuery {
        name: "mc-test-absent-cli",
        also: &[],
        configured: None,
        version_names_itself: false,
        markers: &[],
        package_names: &[],
        help_markers: &[],
        native_place: &[],
    };
    tokio::time::pause();
    let error = resolve_binary(query, &login, &guard()).await.unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("mc-test-absent-cli is not installed")
            && message.ends_with(
                "the login shell's PATH was left out because the shell did not finish within \
                 login_shell_ms=5000"
            ),
        "{message}"
    );
}
