use super::Gated;
use minicode_git::checkpoints::CheckpointError;
use minicode_protocol::checkpoints::{FileSource, UndoBlock};
use minicode_protocol::git::GitFileStatus;
use minicode_sessions::ports::CheckpointChanged;

use super::{Place, read_in, refusal, write_in};
use crate::support::pause;

mod integrity;
mod nested;
mod review;
