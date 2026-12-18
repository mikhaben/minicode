use super::*;

pub struct PreparedCommand<R> {
    pub command_id: String,
    pub answer: Task<Result<R, CommandError>>,
}

impl Machines {
    pub fn prepare_command<M: Method>(
        &self,
        id: &MachineId,
        params: M::Params,
        cx: &App,
    ) -> PreparedCommand<M::Result> {
        assert!(M::ATTRS.command, "{} is not a command", M::NAME);
        let command_id = uuid::Uuid::new_v4().to_string();
        let sent = command_id.clone();
        let answer = self.on_runtime(id, cx, move |link| async move {
            link.request_command::<M>(sent, params).await
        });
        PreparedCommand { command_id, answer }
    }
}
