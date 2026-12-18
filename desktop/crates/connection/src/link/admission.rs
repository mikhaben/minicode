use minicode_protocol::DEVICE_UPGRADE;

use super::*;
use crate::{connect_url, connect_with_device_token};

pub(super) async fn dial(
    source: &dyn ConnectInfoSource,
    options: &ClientOptions,
    direct: &mut bool,
) -> Result<Client, Ending> {
    if *direct && let Some(credential) = source.device_credential() {
        *direct = false;
        let credential = credential
            .await
            .map_err(|error| retried_over_a_ticket(info_ending(error)))?;
        let client = connect_with_device_token(&credential.url, &credential.token, options.clone())
            .await
            .map_err(|failure| retried_over_a_ticket(failure_ending(failure)))?;
        *direct = true;
        return Ok(client);
    }
    let info = source.connect_info().await.map_err(info_ending)?;
    let client = connect_url(&info.url, &info.ticket, options.clone())
        .await
        .map_err(failure_ending)?;
    *direct = admits_device_upgrade(client.welcome());
    Ok(client)
}

fn retried_over_a_ticket(ending: Ending) -> Ending {
    match ending {
        Ending::Fail { message, .. } => Ending::Retry {
            reason: "disconnected".into(),
            message,
        },
        retry => retry,
    }
}

fn admits_device_upgrade(welcome: &Welcome) -> bool {
    welcome
        .capabilities
        .iter()
        .any(|capability| capability == DEVICE_UPGRADE)
}

#[cfg(test)]
mod tests {
    use minicode_protocol::PROTOCOL_GENERATION;

    use super::*;

    #[test]
    fn a_failed_direct_dial_retries_and_never_reads_as_unpaired_or_forbidden() {
        for failure in [
            ConnectFailure::Unpaired("websocket upgrade failed: HTTP error: 401".into()),
            ConnectFailure::Forbidden("websocket upgrade failed: HTTP error: 403".into()),
            ConnectFailure::Connect(ConnectError::Refused {
                reason: ByeReason::Revoked,
                message: "revoked".into(),
                supported: Vec::new(),
            }),
        ] {
            assert!(matches!(
                retried_over_a_ticket(failure_ending(failure)),
                Ending::Retry { reason, .. } if reason == "disconnected"
            ));
        }
        assert_eq!(
            retried_over_a_ticket(failure_ending(ConnectFailure::Connect(
                ConnectError::NotRunning
            ))),
            failure_ending(ConnectFailure::Connect(ConnectError::NotRunning)),
        );
        let refused = InfoError::Refused(ConnectRefusal {
            reason: RefusalReason::Unpaired,
            message: "no credential".into(),
        });
        assert!(matches!(
            retried_over_a_ticket(info_ending(refused)),
            Ending::Retry { .. }
        ));
    }

    fn welcome(capabilities: &[&str]) -> Welcome {
        serde_json::from_value(serde_json::json!({
            "protocol": PROTOCOL_GENERATION,
            "bootId": "boot",
            "environmentId": "env",
            "namespace": "dev",
            "build": "test",
            "methods": [],
            "topics": [],
            "capabilities": capabilities,
        }))
        .expect("a welcome")
    }

    #[test]
    fn only_a_welcome_naming_device_upgrade_lets_the_next_dial_skip_the_ticket() {
        assert!(admits_device_upgrade(&welcome(&[
            "deflate-v1",
            DEVICE_UPGRADE
        ])));
        assert!(!admits_device_upgrade(&welcome(&["deflate-v1"])));
        assert!(!admits_device_upgrade(&welcome(&[])));
    }
}
