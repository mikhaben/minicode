mod rules;
pub mod schema;
mod svg;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

use serde_json::Value;

use crate::apply::{ChangedBlocks, append_block};
use minicode_protocol::sessions::{Block, Session};
use minicode_protocol::visuals::{SPEC_BYTES, VisualBlock, VisualSpec};

pub use svg::check_svg;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualError {
    pub path: String,
    pub message: String,
    pub limit: bool,
}

impl VisualError {
    pub fn invalid(path: &str, message: impl Into<String>) -> VisualError {
        VisualError {
            path: path.to_owned(),
            message: message.into(),
            limit: false,
        }
    }

    pub fn limit(path: &str, name: &str, max: u64, actual: u64) -> VisualError {
        VisualError {
            path: path.to_owned(),
            message: format!("too large: {name}={max}, asked for {actual}"),
            limit: true,
        }
    }
}

impl fmt::Display for VisualError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.path, self.message)
        }
    }
}

pub fn limit_name(path: &str, unit: &str) -> String {
    let key = path
        .rsplit('.')
        .next()
        .unwrap_or(path)
        .split('[')
        .next()
        .unwrap_or_default();
    let mut snake = String::from("visual_");
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            snake.push('_');
            snake.push(c.to_ascii_lowercase());
        } else {
            snake.push(c);
        }
    }
    if unit == "chars" || unit == "bytes" {
        snake.push('_');
        snake.push_str(unit);
    }
    snake
}

pub fn parse_spec(spec: &Value) -> Result<VisualSpec, VisualError> {
    let bytes = spec.to_string().len();
    if bytes > SPEC_BYTES {
        return Err(VisualError::limit(
            "",
            "visual_spec_bytes",
            SPEC_BYTES as u64,
            bytes as u64,
        ));
    }
    schema::walk(&schema::SPEC_SCHEMA, spec, "")?;
    let parsed: VisualSpec = serde_json::from_value(spec.clone())
        .map_err(|error| VisualError::invalid("", error.to_string()))?;
    rules::check(&parsed)?;
    Ok(parsed)
}

pub fn find_visual<'a>(session: &'a Session, id: &str) -> Option<(usize, &'a VisualBlock)> {
    session
        .blocks
        .iter()
        .enumerate()
        .find_map(|(index, block)| match &**block {
            Block::Visual(visual) if visual.id == id => Some((index, visual)),
            _ => None,
        })
}

pub fn show_visual(session: &mut Session, visual: VisualBlock) -> ChangedBlocks {
    if let Some((index, _)) = find_visual(session, &visual.id) {
        let id = visual.id.clone();
        session.blocks[index] = Arc::new(Block::Visual(visual));
        return ChangedBlocks {
            ids: vec![id],
            fields: false,
        };
    }
    append_block(session, Block::Visual(visual))
}
