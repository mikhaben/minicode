use std::ffi::OsStr;

const AGENT_SESSION_MARKERS: [&str; 10] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_BRIDGE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CODEX_THREAD_ID",
    "OMPCODE",
];

const HERDR_VARIABLES: [&str; 9] = [
    "HERDR_ENV",
    "HERDR_SOCKET_PATH",
    "HERDR_CLIENT_SOCKET_PATH",
    "HERDR_PANE_ID",
    "HERDR_PANE_RUNTIME_ID",
    "HERDR_TAB_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_BIN_PATH",
    "HERDR_SESSION",
];

const JOB_VARIABLES: [&str; 1] = ["MINICODE_JOB_ID"];

pub fn is_scrubbed(key: &OsStr) -> bool {
    scrubbed_names().any(|name| {
        key.to_str()
            .is_some_and(|key| name.eq_ignore_ascii_case(key))
    })
}

pub fn scrubbed_names() -> impl Iterator<Item = &'static str> {
    AGENT_SESSION_MARKERS
        .into_iter()
        .chain(HERDR_VARIABLES)
        .chain(JOB_VARIABLES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_and_herdr_variables_match_in_any_case_and_nothing_else() {
        for key in [
            "CLAUDECODE",
            "claudecode",
            "Codex_Thread_Id",
            "OMPCODE",
            "HERDR_ENV",
            "herdr_pane_id",
            "HERDR_SOCKET_PATH",
            "HERDR_SESSION",
            "MINICODE_JOB_ID",
            "minicode_job_id",
        ] {
            assert!(is_scrubbed(OsStr::new(key)), "{key}");
        }
        for key in [
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_SECURESTORAGE_CONFIG_DIR",
            "PATH",
            "CLAUDECODE_X",
            "HERDR",
            "HERDR_PANE",
        ] {
            assert!(!is_scrubbed(OsStr::new(key)), "{key}");
        }
    }
}
