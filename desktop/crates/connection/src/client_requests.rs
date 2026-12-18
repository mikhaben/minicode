use std::collections::BTreeSet;

use minicode_protocol::backend::{ClientReply, PendingClientRequest, PendingClientRequests};
use minicode_protocol::{ErrorCode, WireError};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub request_id: String,
    serial: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub ticket: Ticket,
    pub kind: String,
    pub params: Value,
    pub expires_at: i64,
    pub refused: Option<WireError>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Respond {
    pub ticket: Ticket,
    pub reply: ClientReply,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Run(Run),
    Respond(Respond),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Running,
    Answering,
    Failing,
}

struct Entry {
    data: PendingClientRequest,
    serial: u64,
    phase: Phase,
    refused: Option<WireError>,
}

pub struct ClientRequests {
    handlers: BTreeSet<String>,
    requests: Vec<Entry>,
    open: bool,
    serial: u64,
}

impl Default for ClientRequests {
    fn default() -> Self {
        Self::new()
    }
}

pub fn is_refusal(error: &WireError) -> bool {
    error.code == ErrorCode::BadRequest || error.reason.as_deref() == Some("invalid_result")
}

impl ClientRequests {
    pub fn new() -> Self {
        Self {
            handlers: BTreeSet::new(),
            requests: Vec::new(),
            open: true,
            serial: 0,
        }
    }

    pub fn handle(&mut self, kind: &str, now: i64) -> Vec<Effect> {
        self.handlers.insert(kind.to_owned());
        let ids: Vec<String> = self
            .requests
            .iter()
            .filter(|entry| entry.data.kind == kind)
            .map(|entry| entry.data.request_id.clone())
            .collect();
        ids.iter()
            .filter_map(|id| self.answer(id, now))
            .map(Effect::Run)
            .collect()
    }

    pub fn unhandle(&mut self, kind: &str) {
        self.handlers.remove(kind);
    }

    pub fn update(&mut self, value: PendingClientRequests, now: i64) -> Vec<Effect> {
        self.requests.retain(|entry| {
            value
                .requests
                .iter()
                .any(|request| request.request_id == entry.data.request_id)
        });
        let mut effects = Vec::new();
        for data in value.requests {
            let id = data.request_id.clone();
            if self.position(&id).is_none() {
                self.serial += 1;
                self.requests.push(Entry {
                    data,
                    serial: self.serial,
                    phase: Phase::Idle,
                    refused: None,
                });
            }
            effects.extend(self.answer(&id, now).map(Effect::Run));
        }
        effects
    }

    pub fn handled(
        &mut self,
        ticket: &Ticket,
        outcome: Result<Value, WireError>,
    ) -> Option<Effect> {
        let entry = self.live(ticket)?;
        let reply = match outcome {
            Ok(result) => {
                entry.phase = Phase::Answering;
                ClientReply::Result(result)
            }
            Err(error) => {
                entry.phase = Phase::Failing;
                ClientReply::Error(error)
            }
        };
        Some(Effect::Respond(Respond {
            ticket: ticket.clone(),
            reply,
        }))
    }

    pub fn responded(
        &mut self,
        ticket: &Ticket,
        outcome: Result<(), WireError>,
        now: i64,
    ) -> Vec<Effect> {
        let Some(entry) = self.live(ticket) else {
            return Vec::new();
        };
        match (entry.phase, outcome) {
            (Phase::Answering, Err(error)) if is_refusal(&error) => {
                entry.refused = Some(error);
                entry.phase = Phase::Idle;
                self.answer(&ticket.request_id, now)
                    .map(Effect::Run)
                    .into_iter()
                    .collect()
            }
            _ => {
                self.requests
                    .retain(|entry| entry.data.request_id != ticket.request_id);
                Vec::new()
            }
        }
    }

    pub fn release(&mut self, ticket: &Ticket) {
        if let Some(entry) = self.live(ticket) {
            entry.phase = Phase::Idle;
        }
    }

    pub fn dropped(&mut self) {
        self.open = false;
        self.requests.clear();
    }

    pub fn opened(&mut self, now: i64) -> Vec<Effect> {
        self.open = true;
        let ids: Vec<String> = self
            .requests
            .iter()
            .map(|entry| entry.data.request_id.clone())
            .collect();
        ids.iter()
            .filter_map(|id| self.answer(id, now))
            .map(Effect::Run)
            .collect()
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.requests
            .iter()
            .position(|entry| entry.data.request_id == id)
    }

    fn live(&mut self, ticket: &Ticket) -> Option<&mut Entry> {
        if !self.open {
            return None;
        }
        self.requests.iter_mut().find(|entry| {
            entry.data.request_id == ticket.request_id && entry.serial == ticket.serial
        })
    }

    fn answer(&mut self, id: &str, now: i64) -> Option<Run> {
        let open = self.open;
        let index = self.position(id)?;
        let entry = &mut self.requests[index];
        if !open
            || entry.phase != Phase::Idle
            || !self.handlers.contains(&entry.data.kind)
            || entry.data.expires_at <= now
        {
            return None;
        }
        entry.phase = Phase::Running;
        Some(Run {
            ticket: Ticket {
                request_id: entry.data.request_id.clone(),
                serial: entry.serial,
            },
            kind: entry.data.kind.clone(),
            params: entry.data.params.clone(),
            expires_at: entry.data.expires_at,
            refused: entry.refused.clone(),
        })
    }
}
