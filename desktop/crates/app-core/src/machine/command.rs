use super::*;
use minicode_connection::machines::PreparedCommand;

impl Machine {
    pub fn prepare_command<M: Method>(
        &self,
        params: M::Params,
        cx: &App,
    ) -> PreparedCommand<M::Result> {
        self.machines
            .read(cx)
            .prepare_command::<M>(&self.id, params, cx)
    }
}
