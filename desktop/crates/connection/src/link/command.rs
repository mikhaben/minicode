use super::*;
use minicode_client::RawRequest;
use minicode_kernel::CommandId;

impl Link {
    pub async fn request_raw(
        &self,
        method: &str,
        params: Value,
        command_id: Option<String>,
    ) -> Result<Value, CommandError> {
        let mut generation = None;
        loop {
            let (current, client) = self.client_after(generation, false).await?;
            generation = Some(current);
            let answer = client
                .request(RawRequest {
                    method: method.to_owned(),
                    params: params.clone(),
                    command_id: command_id.clone().map(CommandId),
                    env: self.env.clone(),
                })
                .await;
            match answer {
                Err(CallError::Disconnected { uncertain: false }) => continue,
                Err(CallError::Disconnected { uncertain: true })
                | Err(CallError::Server(WireError {
                    uncertain: true, ..
                })) if command_id.is_some() => {
                    let command_id = command_id.expect("an uncertain command has its captured id");
                    self.uncertain_map().insert(
                        command_id.clone(),
                        UncertainCommand {
                            command_id: command_id.clone(),
                            method: method.to_owned(),
                            params,
                            env: self.env.clone(),
                        },
                    );
                    return Err(CommandError::Uncertain { command_id });
                }
                Err(CallError::Disconnected { uncertain: true }) => {
                    return Err(CommandError::Failed {
                        reason: "disconnected".into(),
                        message: "The request disconnected before its answer arrived".into(),
                    });
                }
                Err(CallError::Server(error)) => {
                    if let Some(id) = &command_id {
                        self.uncertain_map().remove(id);
                    }
                    return Err(CommandError::Server(error));
                }
                Err(CallError::Protocol(message)) => return Err(CommandError::Protocol(message)),
                Ok(value) => {
                    if let Some(id) = &command_id {
                        self.uncertain_map().remove(id);
                    }
                    return Ok(value);
                }
            }
        }
    }

    pub async fn request_command<M: Method>(
        &self,
        command_id: String,
        params: M::Params,
    ) -> Result<M::Result, CommandError> {
        assert!(M::ATTRS.command, "{} is not a command", M::NAME);
        decode::<M>(
            self.request_raw(M::NAME, encode::<M>(params)?, Some(command_id))
                .await?,
        )
    }
}
