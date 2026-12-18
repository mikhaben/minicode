use super::*;
use minicode_protocol::backend::NoParams;
use minicode_protocol::remote::{MachineConnection, MachinesTopic};

pub(super) async fn wait_until_online(link: &Link, env: &str) -> Result<(), CommandError> {
    let local = Link {
        env: None,
        ..link.clone()
    };
    let mut machines = local.subscribe::<MachinesTopic>(NoParams {})?;
    while let Some(step) = machines.next().await {
        match step? {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => {
                if data.iter().any(|machine| {
                    machine.environment_id == env
                        && machine.connection == MachineConnection::Connected
                }) {
                    return Ok(());
                }
            }
            Step::End { reason, .. } => {
                return Err(CommandError::Failed {
                    reason: "environment_recovery_ended".into(),
                    message: format!("Cannot follow {env}: machine updates ended with {reason:?}"),
                });
            }
            _ => {}
        }
    }
    Err(CommandError::Failed {
        reason: "environment_recovery_closed".into(),
        message: format!("Cannot follow {env}: machine updates closed"),
    })
}

pub(super) struct Serving {
    pub(super) environment_id: String,
    pub(super) build: Option<String>,
}

pub(super) fn keep_cursor_for(
    last_env: &mut Option<String>,
    cursor: &mut Option<String>,
    client: &Client,
) {
    let current = client.welcome().environment_id.as_str();
    if last_env.as_deref().is_some_and(|prev| prev != current) {
        *cursor = None;
    }
    *last_env = Some(current.to_owned());
}

pub(super) async fn serving(link: &Link, client: &Client) -> Serving {
    let Some(env) = link.env.as_deref() else {
        let welcome = client.welcome();
        return Serving {
            environment_id: welcome.environment_id.clone(),
            build: Some(welcome.build.clone()),
        };
    };
    Serving {
        environment_id: env.to_owned(),
        build: remote_build(link, env).await,
    }
}

async fn remote_build(link: &Link, env: &str) -> Option<String> {
    let local = Link {
        env: None,
        ..link.clone()
    };
    let mut machines = local.subscribe::<MachinesTopic>(NoParams {}).ok()?;
    match machines.next().await? {
        Ok(Step::Snapshot { data, .. }) => connected_build(&data, env),
        _ => None,
    }
}

pub(super) fn connected_build(
    machines: &[minicode_protocol::remote::Machine],
    env: &str,
) -> Option<String> {
    machines
        .iter()
        .find(|machine| {
            machine.environment_id == env && machine.connection == MachineConnection::Connected
        })
        .and_then(|machine| machine.build.clone())
}
