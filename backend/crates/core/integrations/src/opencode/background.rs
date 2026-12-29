use minicode_harness::api::HarnessError;

use super::api::describe;
use super::events::Stream;
use super::v2::V2;

pub(super) fn between_turns(
    exited: bool,
    stream: &mut Stream,
) -> Result<Option<Vec<String>>, HarnessError> {
    if exited {
        return Err(HarnessError::Closed);
    }
    if stream.accepted() {
        return Ok(None);
    }
    let running: Vec<(String, String)> = stream
        .subagents
        .iter()
        .filter(|(_, call)| {
            stream
                .background
                .get(*call)
                .is_some_and(|(_, agent)| *agent)
        })
        .map(|(child, call)| (child.clone(), call.clone()))
        .collect();
    Ok(Some(
        running
            .into_iter()
            .filter(|(child, call)| stream.stop_native(child, call).is_ok())
            .map(|(child, _)| child)
            .collect(),
    ))
}

pub(super) async fn stop(api: &V2, children: Vec<String>) -> Result<(), HarnessError> {
    if children.is_empty() {
        return Ok(());
    }
    if !api.native_stop_supported() {
        return Err(HarnessError::Unsupported {
            operation: "stop_background_subagents",
        });
    }
    let mut refused = Vec::new();
    for child in &children {
        match api.abort(child).await {
            Ok(true) => {}
            Ok(false) => refused.push(format!("{child}: no active execution to interrupt")),
            Err(error) => refused.push(format!("{child}: {}", describe(&error))),
        }
    }
    if refused.is_empty() {
        return Ok(());
    }
    Err(HarnessError::Protocol {
        message: format!(
            "OpenCode didn't take the Stop of its background subagents: {}",
            refused.join("; ")
        ),
    })
}
