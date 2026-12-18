use std::sync::Arc;

use minicode_connection::link::{ConnectInfo, Link};
use minicode_connection::minicode_protocol::{Attrs, Method};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::MockServer;
use super::flow::until_open;

pub struct MockFault;

impl Method for MockFault {
    const NAME: &'static str = "mock.fault";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = Value;
    type Result = Value;
}

pub fn wire_error(code: &str, message: &str) -> Value {
    json!({ "code": code, "message": message, "retryable": false, "uncertain": false })
}

pub struct FaultControl {
    link: Link,
    handle: Handle,
}

impl FaultControl {
    pub fn open(handle: &Handle, server: &MockServer) -> FaultControl {
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let link = Link::spawn(handle, source, super::options());
        handle.block_on(until_open(&link));
        FaultControl {
            link,
            handle: handle.clone(),
        }
    }

    pub fn send(&self, params: Value) {
        let answer = self
            .handle
            .block_on(self.link.request::<MockFault>(params.clone()));
        if let Err(error) = answer {
            panic!("mock.fault {params}: {error}");
        }
    }
}

impl FaultControl {
    pub fn call<M: Method>(&self, params: M::Params) -> M::Result {
        self.handle
            .block_on(self.link.request::<M>(params))
            .unwrap_or_else(|error| panic!("{}: {error}", M::NAME))
    }
}

impl FaultControl {
    pub fn drop_link(&self) {
        self.send(json!({ "action": "drop" }));
    }

    pub fn refused_dials(&self) -> u64 {
        refused(self.call::<MockFault>(json!({ "action": "dials" })))
    }

    pub fn release_link(&self) -> u64 {
        refused(self.call::<MockFault>(json!({ "action": "release" })))
    }
}

fn refused(answer: Value) -> u64 {
    answer["refused"]
        .as_u64()
        .unwrap_or_else(|| panic!("mock.fault answers the refused dial count, not {answer}"))
}
