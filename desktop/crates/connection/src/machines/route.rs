use super::*;

#[derive(Clone)]
pub struct Route(Link);

impl PartialEq for Route {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_connection(&other.0) && self.0.env() == other.0.env()
    }
}

impl Machines {
    pub fn route(&self, id: &MachineId) -> Option<Route> {
        self.link(id).map(Route)
    }

    pub fn leads_to_its_machine(&self, id: &MachineId) -> bool {
        let bridge = self.bridges.get(id);
        if *id == MachineId::local() {
            return bridge.is_none() && self.displaced_local.as_ref() != Some(id);
        }
        if let Some(bridge) = bridge {
            return bridge.env == id.0;
        }
        self.links
            .get(id)
            .is_some_and(|link| link.answered_as(&id.0))
    }
}
