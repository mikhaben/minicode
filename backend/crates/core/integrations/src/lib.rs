pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod opencode;
pub mod pi;

#[cfg(test)]
mod descriptor_snapshots;

#[cfg(test)]
mod test_helpers {
    use minicode_harness::api::TurnOutcome;

    pub(crate) const TOOL_NAMES: [&str; 21] = [
        "TodoWrite",
        "TaskCreate",
        "Bash",
        "run_terminal",
        "shell",
        "Edit",
        "MultiEdit",
        "str_replace",
        "apply_patch",
        "Read",
        "WebSearch",
        "WebFetch",
        "Grep",
        "Glob",
        "find",
        "ls",
        "Skill",
        "Agent",
        "Task",
        "subagent",
        "mcp__x__tool",
    ];

    pub(crate) const FAILURE_TEXTS: [(&str, bool); 4] = [
        ("Not logged in · Please run /login", true),
        ("Your session has expired, please sign in again", true),
        ("connection reset by peer", false),
        ("Codex app-server exited with code 1", false),
    ];

    pub(crate) fn failure_text_outcome(message: &str, auth_required: bool) -> TurnOutcome {
        TurnOutcome::Failed {
            message: message.to_owned(),
            auth_required,
            unavailable: None,
        }
    }

    use minicode_harness::shared::jsonrpc::{Incoming, RpcClient, RpcOptions};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, DuplexStream};

    pub(crate) struct UnsolicitedRequest {
        pub rpc: RpcClient,
        pub incoming: tokio::sync::mpsc::Receiver<Incoming>,
        pub written: DuplexStream,
        pub cli: DuplexStream,
    }

    pub(crate) async fn unsolicited_request(header: bool) -> UnsolicitedRequest {
        let (stdin, written) = tokio::io::duplex(4096);
        let (mut cli, stdout) = tokio::io::duplex(4096);
        let (rpc, incoming) = RpcClient::start(
            stdin,
            stdout,
            RpcOptions {
                header,
                label: "pinned-probe",
                incoming_capacity: 8,
            },
        );
        cli.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ask\",\"params\":{}}\n")
            .await
            .expect("request");
        UnsolicitedRequest {
            rpc,
            incoming,
            written,
            cli,
        }
    }

    pub(crate) async fn first_reply(written: &mut DuplexStream) -> serde_json::Value {
        let mut line = String::new();
        tokio::io::BufReader::new(written)
            .read_line(&mut line)
            .await
            .expect("reply");
        serde_json::from_str(&line).expect("reply json")
    }

    pub(crate) fn env_of<V: AsRef<std::ffi::OsStr>>(
        pairs: &[(&str, V)],
    ) -> minicode_kernel::EnvMap {
        minicode_kernel::EnvMap(
            pairs
                .iter()
                .map(|(key, value)| (key.into(), value.as_ref().to_owned()))
                .collect(),
        )
    }

    pub(crate) fn env_var<'a>(env: &'a minicode_kernel::EnvMap, key: &str) -> Option<&'a str> {
        env.0
            .get(std::ffi::OsStr::new(key))
            .and_then(|value| value.to_str())
    }

    pub(crate) fn make_fifo(path: &std::path::Path) {
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(path)
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "mkfifo failed");
    }

    pub(crate) fn replace_fifo_with_sparse_file(path: &std::path::Path, len: u64) {
        std::fs::remove_file(path).expect("remove owned FIFO");
        std::fs::File::create(path)
            .expect("sparse file")
            .set_len(len)
            .expect("sparse length");
    }

    pub(crate) fn png_attachment(path: &std::path::Path) -> minicode_harness::api::TurnAttachment {
        minicode_harness::api::TurnAttachment {
            name: "image.png".into(),
            mime_type: "image/png".into(),
            kind: minicode_harness::api::AttachmentKind::Image,
            path: path.to_owned(),
        }
    }

    pub(crate) fn rooted(name: &str, run: impl FnOnce(&std::path::Path)) {
        if std::env::var_os("TA_ROOTED").is_some() {
            run(&minicode_kernel::testing::test_root().expect("test root"));
            return;
        }
        let root = tempfile::tempdir().expect("root");
        let home = root.path().join("home");
        std::fs::create_dir(&home).expect("home");
        let result = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", name, "--nocapture"])
            .env_clear()
            .env("TA_ROOTED", "1")
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", root.path())
            .env("HOME", home)
            .output()
            .expect("rooted child");
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
