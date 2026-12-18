impl super::Live {
    pub fn settings_connection(
        &self,
    ) -> Option<(
        gpui::Entity<minicode_connection::machines::Machines>,
        minicode_connection::machines::MachineId,
    )> {
        match &self.sink {
            Some(super::Sink::Machines { machines, id }) => Some((machines.clone(), id.clone())),
            #[cfg(test)]
            Some(super::Sink::Recorded(_)) => None,
            None => None,
        }
    }
}
