use std::path::Path;
use std::sync::Arc;

use gpui::{App, Global};
use minicode_platform::external_editor::{self, ExternalEditor};

type CopyFile = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
type ListEditors = Arc<dyn Fn() -> Vec<ExternalEditor> + Send + Sync>;
type OpenEditor = Arc<dyn Fn(&str, &Path) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct DesktopOs {
    pub copy_file: CopyFile,
    pub list_editors: ListEditors,
    pub open_editor: OpenEditor,
}

impl Global for DesktopOs {}

impl DesktopOs {
    pub fn system() -> Self {
        Self {
            copy_file: Arc::new(minicode_platform::copy_file_to_pasteboard),
            list_editors: Arc::new(external_editor::installed_editors),
            open_editor: Arc::new(external_editor::open_in_editor),
        }
    }

    pub fn of(cx: &App) -> Self {
        cx.global::<DesktopOs>().clone()
    }
}
