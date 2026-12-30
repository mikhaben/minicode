use std::ffi::OsString;
use std::path::Path;

use minicode_harness::binaries::child_environment;
use minicode_integrations::claude;
use minicode_kernel::EnvMap;

fn env(pairs: &[(&str, &str)]) -> EnvMap {
    EnvMap(
        pairs
            .iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value)))
            .collect(),
    )
}

#[test]
fn markers_never_reach_a_child() {
    let got = child_environment(
        &env(&[
            ("PATH", "/bin"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ("CLAUDE_CODE_SSE_PORT", "1234"),
            ("CLAUDE_AGENT_SDK_VERSION", "0.2.0"),
            ("CLAUDE_CODE_CHILD_SESSION", "1"),
            ("CLAUDE_CODE_SESSION_ID", "abc"),
            ("CLAUDE_CODE_BRIDGE_SESSION_ID", "def"),
            ("CLAUDE_CODE_MESSAGING_TOKEN", "tok"),
            ("CODEX_THREAD_ID", "thr"),
            ("OMPCODE", "1"),
            ("HERDR_ENV", "1"),
            ("HERDR_SOCKET_PATH", "/tmp/herdr.sock"),
            ("HERDR_CLIENT_SOCKET_PATH", "/tmp/client.sock"),
            ("HERDR_PANE_ID", "x"),
            ("HERDR_PANE_RUNTIME_ID", "r"),
            ("HERDR_TAB_ID", "t"),
            ("HERDR_WORKSPACE_ID", "w"),
            ("HERDR_BIN_PATH", "/usr/local/bin/herdr"),
            ("HERDR_SESSION", "s"),
            ("claudecode", "1"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ]),
        &[],
        Path::new(""),
    );
    assert_eq!(
        got,
        env(&[
            ("PATH", "/bin"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("MINICODE_HOST", "1"),
        ])
    );
}

#[test]
fn the_cli_grant_the_parent_marker_and_the_native_place_never_reach_a_child() {
    let got = child_environment(
        &env(&[
            ("HOME", "/home/u"),
            ("MINICODE_CLI_TOKEN", "inherited-secret"),
            ("MINICODE_CLI_ENDPOINT", "127.0.0.1:1"),
            ("minicode_cli_token", "lower-case"),
            ("MINICODE_HARNESS_PARENT", "s1"),
            ("CLAUDE_CONFIG_DIR", "/home/u/.claude-work"),
            ("CLAUDE_SECURESTORAGE_CONFIG_DIR", "/home/u/.claude-work"),
            ("MINICODE_HOST", "0"),
        ]),
        &[claude::CONFIG_DIR, claude::SECURE_STORAGE_DIR],
        Path::new(""),
    );
    assert_eq!(got, env(&[("HOME", "/home/u"), ("MINICODE_HOST", "1")]));
}
