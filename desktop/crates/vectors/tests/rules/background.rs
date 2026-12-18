use std::sync::Arc;

use minicode_minibot_logic::rules::activity::background_command_rows;
use minicode_protocol::sessions::{Block, NativeAgent};
use serde_json::{Value, json};

use super::super::{call_state_name, optional_typed, pure_cases, typed, view_json};

pub fn rows(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let blocks: Vec<Arc<Block>> = typed(&input["blocks"], "blocks")?;
        let native: Option<Vec<NativeAgent>> =
            optional_typed(&input["nativeAgents"], "native agents")?;
        Ok(Value::Array(
            background_command_rows(&blocks, native.as_deref())
                .iter()
                .map(|row| {
                    json!({
                        "id": row.id,
                        "title": row.title,
                        "state": call_state_name(row.state),
                        "view": view_json(&row.view),
                    })
                })
                .collect(),
        ))
    })
}
