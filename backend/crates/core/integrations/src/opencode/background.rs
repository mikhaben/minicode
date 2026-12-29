use minicode_harness::api::HarnessError;

use super::api::describe;
use super::events::Stream;
use super::v2::V2;

pub(super) struct Target {
    child: String,
    key: String,
}

pub(super) fn between_turns(
    exited: bool,
    stream: &mut Stream,
) -> Result<Option<Vec<Target>>, HarnessError> {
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
        .filter_map(|(child, _)| {
            stream
                .child_execution(child)
                .map(|key| (child.clone(), key))
        })
        .collect();
    Ok(Some(
        running
            .into_iter()
            .filter(|(child, call)| stream.stop_background(child, call).is_ok())
            .map(|(child, key)| Target { child, key })
            .collect(),
    ))
}

pub(super) async fn stop(
    api: &V2,
    children: Vec<Target>,
    refused_stop: impl Fn(&str),
) -> Result<(), HarnessError> {
    if children.is_empty() {
        return Ok(());
    }
    if !api.native_stop_supported() {
        return Err(HarnessError::Unsupported {
            operation: "stop_background_subagents",
        });
    }
    let mut refused = Vec::new();
    for Target { child, key } in &children {
        match api.abort(child).await {
            Ok(true) => continue,
            Ok(false) => refused.push(format!("{child}: no active execution to interrupt")),
            Err(error) => refused.push(format!("{child}: {}", describe(&error))),
        }
        refused_stop(key);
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
