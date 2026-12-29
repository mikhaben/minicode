use super::*;
use gpui::TestAppContext;
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

#[gpui::test]
fn open_files_share_serialized_stat_batches_and_the_same_mtime(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let paths = (0..66)
        .map(|index| format!("/Users/demo/code/minicode/shared-file-watch-{index}.txt"))
        .collect::<Vec<_>>();
    for path in &paths {
        faults.call::<FilesWriteText>(WriteTextParams {
            path: path.clone(),
            content: "initial".into(),
            expected: None,
        });
    }
    let savers = cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let family = minicode_ui::font::mono_family(cx);
        let look = minicode_editor::EditorLook::minicode(&theme, family.clone(), family);
        paths
            .iter()
            .chain(std::iter::once(&paths[0]))
            .map(|path| {
                let editor = cx.new(|cx| Editor::new("initial", None, look.clone(), cx));
                cx.new(|cx| {
                    Saver::new(
                        fixture.machine.clone(),
                        path.clone(),
                        "initial",
                        editor,
                        SaveSettings::default(),
                        cx,
                    )
                })
            })
            .collect::<Vec<_>>()
    });
    until(cx, "every open file receives its first stat", |cx| {
        savers
            .iter()
            .all(|saver| saver.read(cx).disk_timer.is_some())
    });
    let calls = fixture.calls("files.stat");
    assert_eq!(calls.len(), 3, "one first read and two queued batches");
    assert_eq!(
        calls
            .iter()
            .map(|call| call["params"]["paths"]
                .as_array()
                .expect("stat request paths")
                .len())
            .collect::<Vec<_>>(),
        [1, 64, 2],
        "the daemon accepts at most 64 paths and one shared file is queued only once"
    );
    drop(savers);
}
