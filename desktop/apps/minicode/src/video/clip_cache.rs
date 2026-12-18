use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Global};

use crate::video::Video;

pub const CLIPS_FOLDER: &str = "inbox-videos";

fn extension(mime: &str) -> &'static str {
    match mime {
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        _ => "mp4",
    }
}

pub fn clip_name(video: &Video) -> String {
    let mut hasher = DefaultHasher::new();
    video.bytes.hash(&mut hasher);
    format!(
        "{:016x}-{}.{}",
        hasher.finish(),
        video.bytes.len(),
        extension(video.mime)
    )
}

fn not_saved(path: &Path, error: &std::io::Error) -> String {
    format!("Couldn’t save this video to {}: {error}", path.display())
}

pub fn cached_clip(dir: &Path, video: &Video) -> Result<PathBuf, String> {
    let path = dir.join(clip_name(video));
    if fs::read(&path).is_ok_and(|kept| kept[..] == video.bytes[..]) {
        return Ok(path);
    }
    fs::create_dir_all(dir).map_err(|error| not_saved(dir, &error))?;
    let partial = path.with_extension("partial");
    fs::write(&partial, &video.bytes[..])
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|error| not_saved(&path, &error))?;
    Ok(path)
}

struct ClipsForgottenOnQuit;

impl Global for ClipsForgottenOnQuit {}

fn forget_on_quit(dir: PathBuf, cx: &mut App) {
    if cx.has_global::<ClipsForgottenOnQuit>() {
        return;
    }
    cx.set_global(ClipsForgottenOnQuit);
    cx.on_app_quit(move |_| {
        let _gone = fs::remove_dir_all(&dir);
        async {}
    })
    .detach();
}

pub fn open_cached(
    dir: PathBuf,
    video: Video,
    open: impl FnOnce(&Path, &mut App) + 'static,
    failed: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) {
    forget_on_quit(dir.clone(), cx);
    let saved = cx.background_spawn(async move { cached_clip(&dir, &video) });
    cx.spawn(async move |cx| {
        let saved = saved.await;
        cx.update(|cx| match saved {
            Ok(path) => open(&path, cx),
            Err(reason) => failed(reason, cx),
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::MetadataExt;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui::TestAppContext;

    use super::*;

    fn video(bytes: &[u8], mime: &'static str) -> Video {
        Video {
            bytes: Arc::from(bytes.to_vec()),
            mime,
        }
    }

    #[test]
    fn a_clip_is_named_by_its_content_and_kind_and_a_second_save_reuses_it() {
        let root = tempfile::tempdir().expect("an isolated cache");
        let dir = root.path().join(CLIPS_FOLDER);
        let clip = video(b"first clip", "video/mp4");
        assert_eq!(
            clip_name(&clip),
            clip_name(&video(b"first clip", "video/mp4"))
        );
        assert_ne!(
            clip_name(&clip),
            clip_name(&video(b"other clip", "video/mp4"))
        );
        assert!(
            clip_name(&clip).ends_with("-10.mp4"),
            "{}",
            clip_name(&clip)
        );
        assert!(clip_name(&video(b"x", "video/quicktime")).ends_with(".mov"));
        assert!(clip_name(&video(b"x", "video/webm")).ends_with(".webm"));
        let saved = cached_clip(&dir, &clip).expect("saved");
        assert_eq!(saved, dir.join(clip_name(&clip)));
        assert_eq!(fs::read(&saved).expect("written"), b"first clip");
        let inode = |path: &Path| fs::metadata(path).expect("a file").ino();
        let written = inode(&saved);
        assert_eq!(cached_clip(&dir, &clip).expect("reused"), saved);
        assert_eq!(
            inode(&saved),
            written,
            "a second press reuses the file instead of writing it again"
        );
        assert_eq!(fs::read_dir(&dir).expect("listed").count(), 1);
    }

    #[test]
    fn a_kept_file_that_differs_is_written_again() {
        let root = tempfile::tempdir().expect("an isolated cache");
        let clip = video(b"the real clip", "video/mp4");
        let path = root.path().join(clip_name(&clip));
        fs::write(&path, b"something else").expect("a stale file");
        assert_eq!(cached_clip(root.path(), &clip).expect("saved"), path);
        assert_eq!(fs::read(&path).expect("rewritten"), b"the real clip");
    }

    #[gpui::test]
    fn pressing_opens_the_saved_clip_and_quitting_forgets_it(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("an isolated cache");
        let dir = root.path().join(CLIPS_FOLDER);
        let opened = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
        let failures = Rc::new(RefCell::new(Vec::<String>::new()));
        for _ in 0..2 {
            let (opened, failures) = (opened.clone(), failures.clone());
            let target = dir.clone();
            cx.update(|cx| {
                open_cached(
                    target,
                    video(b"clip", "video/webm"),
                    move |path, _| opened.borrow_mut().push(path.to_owned()),
                    move |reason, _| failures.borrow_mut().push(reason),
                    cx,
                )
            });
            cx.run_until_parked();
        }
        let expected = dir.join(clip_name(&video(b"clip", "video/webm")));
        assert_eq!(*opened.borrow(), vec![expected.clone(), expected.clone()]);
        assert!(failures.borrow().is_empty());
        assert!(expected.exists());
        cx.quit();
        assert!(!dir.exists(), "quitting deletes the saved clips");
    }

    #[gpui::test]
    fn a_clip_that_cannot_be_saved_reports_why_and_opens_nothing(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("an isolated cache");
        let blocked = root.path().join("not-a-folder");
        fs::write(&blocked, b"a file where the folder goes").expect("a blocking file");
        let opened = Rc::new(RefCell::new(0));
        let failures = Rc::new(RefCell::new(Vec::<String>::new()));
        let (counted, reported) = (opened.clone(), failures.clone());
        cx.update(|cx| {
            open_cached(
                blocked.join(CLIPS_FOLDER),
                video(b"clip", "video/mp4"),
                move |_, _| *counted.borrow_mut() += 1,
                move |reason, _| reported.borrow_mut().push(reason),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(*opened.borrow(), 0);
        let failures = failures.borrow();
        assert_eq!(failures.len(), 1);
        assert!(
            failures[0].starts_with("Couldn’t save this video to ")
                && failures[0].contains("not-a-folder"),
            "{failures:?}"
        );
    }
}
