use super::*;
use minicode_protocol::backend::{BackendDescription, Platform};

const LOCAL_WITHIN: Duration = Duration::from_secs(3);

const MAC_TARGET: &str = "-apple-darwin";

pub(crate) fn supported() -> bool {
    std::env::consts::OS == "macos"
}

pub(crate) fn serves(target: &str) -> bool {
    target.ends_with(MAC_TARGET)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalHost(String);

impl LocalHost {
    pub(crate) fn parse(name: &str) -> Option<LocalHost> {
        let host = minicode_platform::bonjour_name(name)?;
        host.eq_ignore_ascii_case(name).then_some(LocalHost(host))
    }

    pub(crate) fn of(described: &BackendDescription) -> Option<LocalHost> {
        if described.platform != Platform::Darwin {
            return None;
        }
        described
            .local_host_name
            .as_deref()
            .and_then(LocalHost::parse)
            .or_else(|| LocalHost::parse(&described.host_name))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn ssh_options(&self) -> Vec<OsString> {
        let seconds = LOCAL_WITHIN.as_secs();
        [
            format!("ConnectTimeout={seconds}"),
            "StrictHostKeyChecking=yes".to_owned(),
            "VerifyHostKeyDNS=no".to_owned(),
            "UpdateHostKeys=no".to_owned(),
            "NoHostAuthenticationForLocalhost=no".to_owned(),
            "ProxyUseFdpass=no".to_owned(),
            format!("ProxyCommand=/usr/bin/nc -G {seconds} {} %p", self.0),
        ]
        .into_iter()
        .flat_map(|option| ["-o".into(), option.into()])
        .collect()
    }

    pub(super) fn may_replace(&self, config: &[u8]) -> bool {
        let config = String::from_utf8_lossy(config);
        let mut elsewhere = false;
        for line in config.lines() {
            let Some((key, value)) = line.trim().split_once(' ') else {
                continue;
            };
            match key.to_ascii_lowercase().as_str() {
                "proxycommand" | "proxyjump" if !value.eq_ignore_ascii_case("none") => {
                    return false;
                }
                "bindaddress" | "bindinterface" => return false,
                "hostname" => elsewhere = !value.eq_ignore_ascii_case(&self.0),
                _ => {}
            }
        }
        elsewhere
    }
}

impl SshError {
    pub(crate) fn unconfirmed(&self) -> Option<&str> {
        match &self.failure {
            SshFailure::Unconfirmed(why) => Some(why),
            _ => self.cleanup.as_deref(),
        }
    }
}

impl SshRunner {
    pub(crate) async fn spawn_local_bridge(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        host: &LocalHost,
        cancel: &CancellationToken,
    ) -> Result<Option<OpenedBridge>, SshError> {
        self.environment(connection, cancel).await?;
        let budget = cancel.child_token();
        let dial = self.dial_local(connection, target, host, &budget);
        tokio::pin!(dial);
        let late = tokio::select! {
            biased;
            dialed = &mut dial => return dialed,
            () = tokio::time::sleep(LOCAL_WITHIN) => {
                budget.cancel();
                dial.await
            }
        };
        late.map_err(|mut error| {
            if matches!(error.failure, SshFailure::Cancelled) && !cancel.is_cancelled() {
                error.failure = SshFailure::Io(format!(
                    "it wasn't open within remote_local_ms={}",
                    LOCAL_WITHIN.as_millis()
                ));
            }
            error
        })
    }

    async fn dial_local(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        host: &LocalHost,
        cancel: &CancellationToken,
    ) -> Result<Option<OpenedBridge>, SshError> {
        let config = self
            .start(connection, target, Mux::Config, None, None, cancel)
            .await?
            .run(Input::Empty, cancel)
            .await?;
        if config.exit.code != Some(0) || !host.may_replace(&config.stdout) {
            return Ok(None);
        }
        let bridge = bridge_command();
        self.start(
            connection,
            target,
            Mux::Local(host),
            Some(&bridge),
            None,
            cancel,
        )
        .await?
        .open(cancel)
        .await
        .map(Some)
    }
}
