use crate::PeerError;

pub const RESERVED_ENVIRONMENT: &str = "local";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedEnvironment;

impl std::fmt::Display for ReservedEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "This machine reports the environment ID \"{RESERVED_ENVIRONMENT}\", which is reserved for this computer, so it can't be connected"
        )
    }
}

impl std::error::Error for ReservedEnvironment {}

impl From<ReservedEnvironment> for PeerError {
    fn from(refused: ReservedEnvironment) -> Self {
        Self::new("reserved_environment", refused.to_string())
    }
}

pub fn refuse_reserved(environment_id: &str) -> Result<(), ReservedEnvironment> {
    if environment_id == RESERVED_ENVIRONMENT {
        return Err(ReservedEnvironment);
    }
    Ok(())
}
