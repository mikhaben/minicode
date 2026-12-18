use super::*;

pub fn rotation_accounts(snapshot: Option<&AccountsSnapshot>) -> Vec<&AccountView> {
    let mut distinct: Vec<&AccountView> = Vec::new();
    for account in snapshot
        .map(|snapshot| snapshot.accounts.as_slice())
        .unwrap_or_default()
    {
        match distinct.iter_mut().find(|known| known.id == account.id) {
            Some(known) => *known = account,
            None => distinct.push(account),
        }
    }
    distinct.sort_by_key(|account| account.place_ids.is_empty());
    distinct
}

pub fn rotation_control_issue(
    error: Option<&str>,
    snapshot: Option<&AccountsSnapshot>,
    unmanaged_note: &str,
) -> Option<String> {
    if let Some(error) = error.filter(|error| !error.is_empty()) {
        return Some(error.to_owned());
    }
    let Some(snapshot) = snapshot else {
        return Some("Loading accounts".to_owned());
    };
    match snapshot.manager.status {
        ManagerState::Managing => None,
        ManagerState::Initializing => Some("Preparing to manage credentials".to_owned()),
        ManagerState::ManagedElsewhere => Some(format!(
            "Credentials managed by {}",
            snapshot
                .manager
                .namespace
                .as_deref()
                .unwrap_or("another daemon")
        )),
        ManagerState::Unmanaged => Some(unmanaged_note.to_owned()),
        ManagerState::Unknown => Some("Credential manager unavailable".to_owned()),
    }
}

pub const UNMANAGED_ROTATION_NOTE: &str = "Turn on Manage credentials to edit auto-rotate";

pub fn rotation_status(rotation: Option<&AccountRotationView>) -> &'static str {
    let Some(rotation) = rotation else {
        return "Off";
    };
    match rotation.state {
        AccountRotationState::Off => "Off",
        AccountRotationState::Observing => "On",
        AccountRotationState::Waiting => {
            if rotation
                .error
                .as_deref()
                .is_some_and(|error| !error.is_empty())
            {
                "Waiting"
            } else {
                "Waiting for tools"
            }
        }
        AccountRotationState::Switching => "Switching login",
        AccountRotationState::Resuming => "Resuming conversations",
        AccountRotationState::Blocked => "Rotation blocked",
        AccountRotationState::Unknown => "Rotation status unavailable",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RotationLine {
    Off,
    On,
    #[serde(rename_all = "camelCase")]
    Switching {
        from_account_id: Option<String>,
        to_account_id: Option<String>,
        waiting: usize,
        resume_at: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Blocked {
        error: Option<String>,
        resume_at: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Waiting {
        error: String,
        resume_at: Option<i64>,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RotationLogin {
    pub account_id: String,
    pub included: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RotationRow {
    pub enabled: bool,
    pub line: RotationLine,
    pub logins: Vec<RotationLogin>,
}

fn switching(rotation: &AccountRotationView) -> RotationLine {
    RotationLine::Switching {
        from_account_id: rotation.from_account_id.clone(),
        to_account_id: rotation.to_account_id.clone(),
        waiting: rotation.blocked_sessions.len(),
        resume_at: rotation.next_resume_at,
    }
}

pub fn rotation_line(rotation: Option<&AccountRotationView>) -> RotationLine {
    let Some(rotation) = rotation else {
        return RotationLine::Off;
    };
    match rotation.state {
        AccountRotationState::Off => RotationLine::Off,
        AccountRotationState::Observing => RotationLine::On,
        AccountRotationState::Waiting => {
            match rotation.error.as_deref().filter(|error| !error.is_empty()) {
                Some(error) => RotationLine::Waiting {
                    error: error.to_owned(),
                    resume_at: rotation.next_resume_at,
                },
                None => switching(rotation),
            }
        }
        AccountRotationState::Switching | AccountRotationState::Resuming => switching(rotation),
        AccountRotationState::Blocked => RotationLine::Blocked {
            error: rotation.error.clone(),
            resume_at: rotation.next_resume_at,
        },
        AccountRotationState::Unknown => RotationLine::Unknown,
    }
}

pub fn rotation_row(snapshot: Option<&AccountsSnapshot>) -> Option<RotationRow> {
    let accounts = rotation_accounts(snapshot);
    if accounts.len() < 2 {
        return None;
    }
    let rotation = snapshot.and_then(|snapshot| snapshot.rotation.as_ref());
    let excluded = rotation
        .map(|rotation| rotation.excluded_account_ids.as_slice())
        .unwrap_or_default();
    Some(RotationRow {
        enabled: rotation.is_some_and(|rotation| rotation.enabled),
        line: rotation_line(rotation),
        logins: accounts
            .iter()
            .map(|account| RotationLogin {
                account_id: account.id.clone(),
                included: !excluded.contains(&account.id),
            })
            .collect(),
    })
}

pub fn rotation_line_text(
    line: &RotationLine,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let next = |resume_at: Option<i64>| {
        resume_at.map(|at| format!("next attempt {}", day_time_text(at, now, clock, tz, text)))
    };
    match line {
        RotationLine::Off => "Off".to_owned(),
        RotationLine::On => "On · moves to the next login when one runs out".to_owned(),
        RotationLine::Unknown => "Rotation status unavailable".to_owned(),
        RotationLine::Waiting { error, resume_at } => ["Waiting".to_owned(), error.clone()]
            .into_iter()
            .chain(next(*resume_at))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        RotationLine::Blocked { error, resume_at } => {
            let until = resume_at
                .map(|at| format!(" until {}", day_time_text(at, now, clock, tz, text)))
                .unwrap_or_default();
            format!(
                "{}{until}",
                error
                    .as_deref()
                    .filter(|error| !error.is_empty())
                    .unwrap_or("Every included login is out")
            )
        }
        RotationLine::Switching {
            waiting, resume_at, ..
        } => {
            let waits = (*waiting > 0).then(|| {
                format!(
                    "{waiting} {} for a tool",
                    if *waiting == 1 {
                        "chat waits"
                    } else {
                        "chats wait"
                    }
                )
            });
            waits
                .into_iter()
                .chain(next(*resume_at))
                .collect::<Vec<_>>()
                .join(" · ")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RotationSwap {
    Out,
    In,
}

pub fn rotation_swap(
    rotation: Option<&AccountRotationView>,
    account_id: &str,
) -> Option<RotationSwap> {
    let rotation = rotation.filter(|rotation| {
        matches!(
            rotation.state,
            AccountRotationState::Waiting
                | AccountRotationState::Switching
                | AccountRotationState::Resuming
        )
    })?;
    if rotation.from_account_id.as_deref() == Some(account_id) {
        Some(RotationSwap::Out)
    } else if rotation.to_account_id.as_deref() == Some(account_id) {
        Some(RotationSwap::In)
    } else {
        None
    }
}
