use serde::Deserialize;

use super::{HostConfig, HostError, ServiceTools, daemon};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticket {
    ticket: String,

    #[serde(rename = "expiresAt")]
    _expires_at: i64,
}

const EXIT_NOT_RUNNING: i32 = 69;

pub enum Attempt {
    Ticket(String),
    NotRunning,
}

pub fn mint(config: &HostConfig, tools: &dyn ServiceTools) -> Result<Attempt, HostError> {
    let output = tools.process(config, &["api", "call", "auth.ticket"])?;
    if output.status.code() == Some(EXIT_NOT_RUNNING) {
        return Ok(Attempt::NotRunning);
    }
    let output = daemon::check(output, "unavailable")?;
    let ticket: Ticket = serde_json::from_slice(&output.stdout).map_err(|error| {
        HostError::new(
            "unavailable",
            format!("Invalid auth.ticket result: {error}"),
        )
    })?;
    if ticket.ticket.is_empty() {
        return Err(HostError::new("unavailable", "Empty auth.ticket result"));
    }
    Ok(Attempt::Ticket(ticket.ticket))
}
