use crate::api::{CallEnd, EditGate, EditReceipt, GateCall};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOp {
    Before(GateCall),
    After {
        call_id: String,
        receipts: Vec<EditReceipt>,
    },
    Closed {
        call_id: String,
        end: CallEnd,
    },
    Granted(String),
    Receipts(Vec<EditReceipt>),
    None,
}

pub async fn run(edits: &dyn EditGate, op: GateOp) {
    match op {
        GateOp::Before(call) => edits.before(call).await,
        GateOp::After { call_id, receipts } => edits.after(&call_id, receipts).await,
        GateOp::Closed { call_id, end } => edits.closed(&call_id, end).await,
        GateOp::Granted(call_id) => edits.granted(&call_id).await,
        GateOp::Receipts(receipts) => edits.receipts(receipts).await,
        GateOp::None => {}
    }
}

pub fn patch_paths(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|line| {
            [
                "*** Add File: ",
                "*** Update File: ",
                "*** Delete File: ",
                "*** Move to: ",
            ]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        })
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .collect()
}
