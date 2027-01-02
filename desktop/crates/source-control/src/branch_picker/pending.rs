use gpui::App;
use minicode_app_core::background::{self, Work, WorkId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    Create(String),
    Checkout {
        name: String,
        remote: Option<String>,
    },
}

impl Pending {
    pub(super) fn name(&self) -> &str {
        match self {
            Pending::Create(name) | Pending::Checkout { name, .. } => name,
        }
    }

    pub(super) fn start(&self, cx: &mut App) -> WorkId {
        let name = self.name();
        background::start(
            Work::new(match self {
                Pending::Create(_) => format!("Creating branch {name}"),
                Pending::Checkout { .. } => format!("Switching to {name}"),
            })
            .in_dialog(),
            cx,
        )
    }

    pub(super) fn settle(&self, work: WorkId, result: Result<(), String>, cx: &mut App) {
        let name = self.name();
        match (result, self) {
            (Ok(()), _) => background::finish(work, format!("Switched to {name}"), cx),
            (Err(error), Pending::Create(_)) => {
                background::fail(work, format!("Couldn’t create branch {name}"), error, cx)
            }
            (Err(error), Pending::Checkout { .. }) => {
                background::fail(work, format!("Couldn’t switch to {name}"), error, cx)
            }
        }
    }
}

pub fn blocked_detail(pending: &Pending) -> String {
    match pending {
        Pending::Create(name) => format!(
            "Creating \u{201c}{name}\u{201d} would overwrite your local changes. Stash them for later, or commit them on this branch first."
        ),
        Pending::Checkout { name, .. } => format!(
            "Switching to \u{201c}{name}\u{201d} would overwrite your local changes. Stash them for later, or commit them on this branch first."
        ),
    }
}
