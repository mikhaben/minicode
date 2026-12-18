use std::process::ExitCode;

use minicode_protocol::push::{PushStatus, PushStatusParams};
use minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
};
use serde_json::json;

use super::cli::{CliError, Place, PushCommand, out, runtime};
use super::lifecycle::cli_options;
use super::pair::{connect_as, failed, local_time};

pub(crate) fn run(place: &Place, command: PushCommand) -> Result<ExitCode, CliError> {
    runtime()?.block_on(async {
        let mut options = cli_options("push");
        options.app = None;
        let client = connect_as(place, options).await?;
        match command {
            PushCommand::Status => {
                let values = client
                    .call::<SettingsGet>(SettingsGetParams {
                        keys: vec![SettingKey::NotificationsPush],
                    })
                    .await
                    .map_err(failed)?
                    .values;
                let [SettingChange::NotificationsPush(on)] = values[..] else {
                    return Err(CliError::Failed(
                        "the daemon didn't report notifications.push".to_owned(),
                    ));
                };
                out(&format!("phone alerts: {}", if on { "on" } else { "off" }));
                let phones = client
                    .call::<PushStatus>(PushStatusParams { app: None })
                    .await
                    .map_err(failed)?
                    .phones;
                if phones.is_empty() {
                    out("no phones registered");
                }
                for phone in phones {
                    let mut line = format!(
                        "{}  {}  registered {}",
                        phone.name,
                        phone.app,
                        local_time(phone.updated_at)?
                    );
                    let alerts = [
                        ("attention", phone.alerts.attention),
                        ("finished", phone.alerts.finished),
                        ("automations", phone.alerts.automations),
                    ];
                    let on: Vec<&str> = alerts
                        .iter()
                        .filter(|(_, on)| *on)
                        .map(|(name, _)| *name)
                        .collect();
                    line.push_str(&format!("  alerts: {}", on.join(", ")));
                    if let Some(error) = phone.last_error {
                        line.push_str(&format!("  last error: {error}"));
                    }
                    out(&line);
                }
            }
            PushCommand::On | PushCommand::Off => {
                let on = matches!(command, PushCommand::On);
                client
                    .call::<SettingsSet>(SettingsSetParams {
                        key: SettingKey::NotificationsPush,
                        value: json!(on),
                    })
                    .await
                    .map_err(failed)?;
                out(&format!("phone alerts: {}", if on { "on" } else { "off" }));
            }
        }
        Ok(ExitCode::SUCCESS)
    })
}
