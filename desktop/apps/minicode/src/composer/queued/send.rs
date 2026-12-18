use super::*;
use minicode_connection::minicode_protocol::sessions::{CommandReceipt, SendingMessage};

pub(super) struct Sent {
    pub id: String,
    pub revision: u64,
    pub returned: bool,
}

impl From<&CommandReceipt> for Sent {
    fn from(receipt: &CommandReceipt) -> Self {
        Self {
            id: receipt.command_id.clone(),
            revision: receipt.revision,
            returned: false,
        }
    }
}

impl Queue {
    pub(super) fn sync_new_send(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let Some(sent) = &edit.new_send else { return };
        if sent.returned || self.source.revision < sent.revision {
            return;
        }
        if let Some(held) = self
            .source
            .session
            .sending
            .iter()
            .find(|held| held.id == sent.id)
        {
            let edit = self.edit.as_mut().expect("pending queued edit");
            edit.saving = held.refused.is_none();
            edit.error = held.refused.as_ref().map(|error| error.message.clone());
        } else if self
            .source
            .session
            .blocks
            .iter()
            .any(|block| block.id() == sent.id)
            || self
                .source
                .session
                .queued_messages
                .iter()
                .any(|row| row.id == sent.id)
        {
            self.close_edit(cx);
        } else {
            let edit = self.edit.as_mut().expect("returned queued edit");
            edit.new_send.as_mut().expect("pending send").returned = true;
            edit.saving = false;
            edit.error = None;
        }
    }
}

impl Composer {
    pub(in crate::composer) fn queued_send_taken_back(
        &mut self,
        message: &SendingMessage,
        restore: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(queue) = self.backend_queue.queue.clone() else {
            return false;
        };
        let ours = queue
            .read(cx)
            .edit
            .as_ref()
            .and_then(|edit| edit.new_send.as_ref())
            .is_some_and(|sent| sent.id == message.id);
        if !ours {
            return false;
        }
        queue.update(cx, |queue, cx| {
            if restore {
                let edit = queue.edit.as_mut().expect("returned edit");
                edit.new_send.as_mut().expect("returned send").returned = true;
                edit.saving = false;
                edit.error = None;
            } else {
                queue.close_edit(cx);
            }
            queue.sync_edit(cx);
            cx.notify();
        });
        true
    }
}
