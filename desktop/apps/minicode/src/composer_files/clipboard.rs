use std::rc::Rc;

use gpui::{App, AsyncApp, ClipboardItem, Global};
use minicode_connection::minicode_protocol::{
    blobs::BlobsRead, sessions::Attachment, workspace::FilesReadBytes,
};
use minicode_platform::SeparateItem;

use crate::machine::Machine;

pub struct SeparateItems(pub Rc<dyn Fn() -> Vec<SeparateItem>>);

impl Global for SeparateItems {}

impl SeparateItems {
    pub fn system() -> Self {
        Self(Rc::new(minicode_platform::separate_clipboard_items))
    }
}

pub(super) fn separate_items(cx: &App) -> Vec<SeparateItem> {
    cx.try_global::<SeparateItems>()
        .map(|items| (items.0)())
        .unwrap_or_default()
}

pub async fn copy_message(
    text: String,
    files: Vec<Attachment>,
    machine: Machine,
    cx: &AsyncApp,
) -> Result<ClipboardItem, String> {
    minicode_ui::draft_files::clipboard::copy_message(
        text,
        files,
        |params| cx.update(|cx| machine.request::<BlobsRead>(params, cx)),
        |params| cx.update(|cx| machine.request::<FilesReadBytes>(params, cx)),
    )
    .await
}
