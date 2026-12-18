use std::time::{Duration, Instant};

use gpui::{Context, Window};
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use minicode_syntax::editor::EditorLanguage;

use super::{Workspace, decks, drive_failed, new_file_tab};
use crate::drive::{self, EditorOpen};

const LINE: &str = "    const value = compute(alpha, beta, gamma); // 60 columns\n";
const POLL: Duration = Duration::from_millis(200);

impl Workspace {
    pub(super) fn start_editor_open(
        &mut self,
        workload: EditorOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cfg!(debug_assertions) {
            drive_failed(
                "editor-open requires a release build; build minicode-native with --release",
            );
        }
        let machine = self
            .machine
            .clone()
            .unwrap_or_else(|| drive_failed("editor-open needs its mock machine"));
        let cwd = self
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.is_none())
            .map(|project| project.cwd.clone())
            .unwrap_or_else(|| drive_failed("editor-open needs the mock project"));
        let path = format!("{cwd}/src/perf-editor-open.ts");
        let mut content = LINE.repeat(workload.file_bytes / LINE.len());
        content.push_str(&" ".repeat(workload.file_bytes - content.len()));
        let write = machine.request::<FilesWriteText>(
            WriteTextParams {
                path: path.clone(),
                content,
                expected: None,
            },
            cx,
        );
        self._driving = Some(cx.spawn_in(window, async move |workspace, cx| {
            write.await.unwrap_or_else(|error| drive_failed(&format!("cannot seed editor-open: {error}")));
            let Ok((started, id)) = workspace.update_in(cx, |workspace, window, cx| {
                let file = new_file_tab(decks::new_id(), &path, &cwd, false, None, None);
                let id = file.id.clone();
                let started = Instant::now();
                workspace.decks.open_file(file, true);
                workspace.show_active(window, cx);
                (started, id)
            }) else { return; };
            loop {
                let Ok(ready) = workspace.update(cx, |workspace, cx| {
                    let Some((pane, _)) = workspace.editors.get(&id) else { return Err("the file tab has no editor pane"); };
                    let pane = pane.read(cx);
                    if let Some(error) = pane.failure() { drive_failed(&format!("editor-open: {error}")); }
                    let Some(editor) = pane.editor() else { return Err("the file is still loading"); };
                    let editor = editor.read(cx);
                    if editor.language() != Some(EditorLanguage::TypeScript) || editor.doc().len() != workload.file_bytes {
                        drive_failed(&format!("editor-open loaded {:?} with {} bytes; expected TypeScript with {} bytes", editor.language(), editor.doc().len(), workload.file_bytes));
                    }
                    match (editor.first_painted_at(), editor.highlighted_at()) {
                        (Some(painted), Some(highlighted)) => Ok((painted, highlighted)),
                        (None, _) => Err("the editor has not painted"),
                        (Some(_), None) => Err("the highlighting is not applied"),
                    }
                }) else { return; };
                match ready {
                    Ok((painted, highlighted)) => {
                        eprintln!("{}", drive::log_line(started.elapsed(), "editor_open", &format!(
                            "first_paint_ms={:.3} highlight_complete_ms={:.3} file_bytes={} language=typescript profile=release",
                            painted.duration_since(started).as_secs_f64() * 1000.,
                            highlighted.duration_since(started).as_secs_f64() * 1000.,
                            workload.file_bytes,
                        )));
                        let _ = cx.update(|_, cx| cx.quit());
                        return;
                    }
                    Err(stage) if started.elapsed().as_secs_f64() > workload.timeout_s => {
                        drive_failed(&format!("editor-open exceeded {} s without first paint and completed highlighting: {stage}; elapsed {} s", workload.timeout_s, started.elapsed().as_secs_f64()));
                    }
                    Err(_) => {}
                }
                cx.background_executor().timer(POLL).await;
            }
        }));
    }
}
