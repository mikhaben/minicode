#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationAction {
    Open(String),
    OpenRun {
        session_id: String,
        message_id: Option<String>,
    },
    SetEnabled {
        id: String,
        enabled: bool,
    },
    Fix(Vec<String>),
    AskNew,
    Dismiss {
        id: String,
        run_id: String,
    },
    UnarchiveAndResume {
        session_id: String,
    },
}
