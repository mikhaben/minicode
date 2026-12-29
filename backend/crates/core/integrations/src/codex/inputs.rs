use super::core::{Effects, Out};
use minicode_harness::api::{HarnessSignal, InputWrite};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Inputs {
    pub supported: bool,
    pending: HashMap<String, Pending>,
}

struct Pending {
    turn: String,
    request: Option<u64>,
    uncertain: bool,
}

pub(super) fn supported(init: &Value) -> bool {
    let Some((_, version)) = init["userAgent"]
        .as_str()
        .and_then(|ua| ua.split_whitespace().next())
        .and_then(|prefix| prefix.split_once('/'))
    else {
        return false;
    };
    let mut parts = version.split('.').map(|part| part.parse::<u64>());
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    (major, minor, patch) >= (0, 145, 0)
}

fn signal(fx: &mut Effects, id: &str, state: &str) {
    fx.out.push(Out::Signal(HarnessSignal::InputLifecycle {
        id: id.to_owned(),
        state: state.to_owned(),
    }));
}

impl Inputs {
    pub fn write(
        &mut self,
        rpc: &RpcClient,
        id: String,
        turn: String,
        mut params: Value,
    ) -> InputWrite {
        params["clientUserMessageId"] = json!(id);
        let entry = self.pending.entry(id.clone());
        let std::collections::hash_map::Entry::Vacant(slot) = entry else {
            return InputWrite::Written;
        };
        let pending = slot.insert(Pending {
            turn,
            request: None,
            uncertain: false,
        });
        match rpc.call_in_order("turn/steer", params) {
            Ok(request) => {
                pending.request = Some(request);
                InputWrite::Written
            }
            Err(error) => {
                self.pending.remove(&id);
                InputWrite::Refused {
                    reason: error.to_string(),
                }
            }
        }
    }

    pub fn reply(&mut self, request: u64, result: Result<Value, RpcError>, fx: &mut Effects) {
        let Some((id, input)) = self
            .pending
            .iter_mut()
            .find(|(_, p)| p.request == Some(request))
        else {
            return;
        };
        input.request = None;
        match result {
            Err(RpcError::Remote {
                code: Some(-32602..=-32600),
                ..
            }) => {
                let id = id.clone();
                self.pending.remove(&id);
                signal(fx, &id, "declined");
            }
            _ if input.uncertain => {}
            Ok(reply) if reply["turnId"] == input.turn => signal(fx, id, "queued"),
            _ => {
                input.uncertain = true;
                signal(fx, id, "completed");
            }
        }
    }

    pub fn record(&mut self, turn: &str, id: &str, fx: &mut Effects) {
        if self.pending.get(id).is_some_and(|p| p.turn == turn) {
            self.pending.remove(id);
            signal(fx, id, "started");
        }
    }

    pub fn settle(&mut self, fx: &mut Effects) {
        for (id, input) in &mut self.pending {
            if !input.uncertain {
                signal(fx, id, "completed");
                input.uncertain = true;
            }
        }
    }
}
