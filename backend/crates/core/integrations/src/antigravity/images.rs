use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use minicode_harness::api::{
    GeneratedImage, GeneratedMediaSink, HarnessEvent, HarnessSignal, MediaSink, SavedImage,
    TurnOutcome,
};
use minicode_kernel::{EnvMap, SessionId, lock};
use minicode_platform::fs::open_regular;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const GENERATED_IMAGE_BYTES: u64 = 25 * 1024 * 1024;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
const JPEG_SIGNATURE: [u8; 3] = [0xff, 0xd8, 0xff];

#[derive(Clone, Copy, PartialEq, Eq)]
struct DirIdentity {
    dev: u64,
    ino: u64,
}

enum Baseline {
    Missing,
    Ready {
        identity: DirIdentity,
        entries: HashSet<OsString>,
    },
    Invalid(String),
}

pub(super) struct ImageTracker {
    brain_dir: Option<PathBuf>,
    media: Option<(Arc<dyn GeneratedMediaSink>, SessionId)>,
    turn_before: Mutex<Option<(PathBuf, Baseline)>>,
}

impl ImageTracker {
    pub(super) fn new(env: &EnvMap, media: MediaSink, session_id: SessionId) -> Self {
        Self {
            brain_dir: brain_dir(env),
            media: media.map(|sink| (sink, session_id)),
            turn_before: Mutex::new(None),
        }
    }

    pub(super) async fn begin_turn(&self, acp_session: &str) {
        let Some(dir) = self
            .brain_dir
            .as_deref()
            .and_then(|brain| conversation_dir(brain, acp_session))
        else {
            self.clear_turn();
            return;
        };
        let before = snapshot_dir(dir.clone()).await;
        *lock(&self.turn_before) = Some((dir, before));
    }

    pub(super) fn clear_turn(&self) {
        *lock(&self.turn_before) = None;
    }

    pub(super) async fn finish_turn(
        &self,
        outbox: &mut Vec<HarnessSignal>,
        stop: &CancellationToken,
    ) {
        let Some(settled_at) = outbox
            .iter()
            .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        else {
            return;
        };
        let completed = matches!(
            &outbox[settled_at],
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed,
            }
        );
        let before = lock(&self.turn_before).take();
        if !completed {
            return;
        }
        let Some((dir, before)) = before else {
            return;
        };
        let emitted = collect_new_images(dir, before, self.media.as_ref(), stop).await;
        if !emitted.is_empty() {
            outbox.splice(settled_at..settled_at, emitted);
        }
    }
}

pub(super) fn brain_dir(env: &EnvMap) -> Option<PathBuf> {
    let home = env
        .0
        .get(OsStr::new("HOME"))
        .filter(|value| !value.is_empty())
        .map(Path::new);
    let cli_dir = match home {
        Some(home) => super::ACCOUNT_FOLDER.resolve(env, home),
        None => super::ACCOUNT_FOLDER.named(env, Path::new(""))?,
    };
    Some(cli_dir.join("brain"))
}

pub(super) fn conversation_dir(brain: &Path, session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty()
        || matches!(session_id, "." | "..")
        || session_id.contains(['/', '\\', '\0'])
    {
        return None;
    }
    Some(brain.join(session_id))
}

async fn snapshot_dir(dir: PathBuf) -> Baseline {
    tokio::task::spawn_blocking(move || read_baseline(&dir))
        .await
        .unwrap_or_else(|error| {
            Baseline::Invalid(format!("could not list conversation folder: {error}"))
        })
}

fn inspect_conversation_dir(dir: &Path) -> Result<Option<DirIdentity>, String> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not inspect conversation folder: {error}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("conversation folder is not a regular directory".into());
    }
    Ok(Some(DirIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    }))
}

fn read_baseline(dir: &Path) -> Baseline {
    let identity = match inspect_conversation_dir(dir) {
        Ok(Some(identity)) => identity,
        Ok(None) => return Baseline::Missing,
        Err(reason) => return Baseline::Invalid(reason),
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Baseline::Missing,
        Err(error) => {
            return Baseline::Invalid(format!("could not list conversation folder: {error}"));
        }
    };
    let mut names = HashSet::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                names.insert(entry.file_name());
            }
            Err(error) => {
                return Baseline::Invalid(format!("could not list conversation folder: {error}"));
            }
        }
    }
    Baseline::Ready {
        identity,
        entries: names,
    }
}

fn list_new_entries(dir: &Path, baseline: Baseline) -> Result<Vec<(OsString, PathBuf)>, String> {
    let (expected_identity, before) = match baseline {
        Baseline::Invalid(reason) => return Err(reason),
        Baseline::Missing => (None, HashSet::new()),
        Baseline::Ready { identity, entries } => (Some(identity), entries),
    };
    let Some(current_identity) = inspect_conversation_dir(dir)? else {
        return Ok(Vec::new());
    };
    if let Some(previous) = expected_identity
        && previous != current_identity
    {
        return Err("conversation folder was replaced during the turn".into());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("could not list conversation folder: {error}")),
    };
    let mut fresh = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("could not list conversation folder: {error}"))?;
        let name = entry.file_name();
        if before.contains(&name) || name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_symlink() || !kind.is_file() => continue,
            Ok(_) => fresh.push((name, entry.path())),
            Err(_) => {
                let raw_name = name.to_string_lossy();
                if has_image_extension(&raw_name) {
                    fresh.push((name, entry.path()));
                }
            }
        }
    }
    fresh.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(fresh)
}

enum Candidate {
    Skip,
    Error(String),
    Image {
        raw_name: String,
        display_name: String,
        bytes: Vec<u8>,
    },
}

fn read_candidate(path: &Path, raw_name: String) -> Candidate {
    let mut file = match open_regular(path) {
        Ok(Some(file)) => file,
        Ok(None) => return Candidate::Skip,
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Candidate::Skip,
        Err(error) => {
            return if has_image_extension(&raw_name) {
                Candidate::Error(format!("{raw_name}: {error}"))
            } else {
                Candidate::Skip
            };
        }
    };
    let mut header = Vec::with_capacity(12);
    while header.len() < 12 {
        let mut buf = [0u8; 12];
        let want = 12 - header.len();
        match file.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => header.extend_from_slice(&buf[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return if has_image_extension(&raw_name) {
                    Candidate::Error(format!("{raw_name}: {error}"))
                } else {
                    Candidate::Skip
                };
            }
        }
    }
    let Some(ext) = sniff_extension(&header) else {
        return if has_image_extension(&raw_name) {
            Candidate::Error(format!("{raw_name}: unsupported or unreadable image data"))
        } else {
            Candidate::Skip
        };
    };
    match file.metadata() {
        Ok(meta) if meta.len() > GENERATED_IMAGE_BYTES => {
            return Candidate::Error(format!(
                "generated_image_bytes={GENERATED_IMAGE_BYTES}, asked for {}",
                meta.len()
            ));
        }
        Err(error) => return Candidate::Error(format!("{raw_name}: {error}")),
        Ok(_) => {}
    }
    let mut bytes = header;
    let remaining = GENERATED_IMAGE_BYTES - bytes.len() as u64 + 1;
    if let Err(error) = file.take(remaining).read_to_end(&mut bytes) {
        return Candidate::Error(format!("{raw_name}: {error}"));
    }
    if bytes.len() as u64 > GENERATED_IMAGE_BYTES {
        return Candidate::Error(format!(
            "generated_image_bytes={GENERATED_IMAGE_BYTES}, asked for {}",
            bytes.len()
        ));
    }
    let display_name = normalize_display_name(&raw_name, ext);
    Candidate::Image {
        raw_name,
        display_name,
        bytes,
    }
}

async fn collect_new_images(
    dir: PathBuf,
    before: Baseline,
    media: Option<&(Arc<dyn GeneratedMediaSink>, SessionId)>,
    stop: &CancellationToken,
) -> Vec<HarnessSignal> {
    if stop.is_cancelled() {
        return Vec::new();
    }
    let listed = tokio::task::spawn_blocking(move || list_new_entries(&dir, before))
        .await
        .unwrap_or_else(|error| Err(format!("could not list conversation folder: {error}")));
    let entries = match listed {
        Ok(entries) => entries,
        Err(reason) => return vec![image_error(&reason)],
    };
    if entries.is_empty() {
        return Vec::new();
    }
    let mut signals = Vec::new();
    let mut saved_blobs = Vec::new();
    for (name, path) in entries {
        if stop.is_cancelled() {
            discard_saved(media, &saved_blobs).await;
            return Vec::new();
        }
        let raw_name = name.to_string_lossy().into_owned();
        let candidate = tokio::task::spawn_blocking(move || read_candidate(&path, raw_name))
            .await
            .unwrap_or_else(|error| Candidate::Error(error.to_string()));
        if stop.is_cancelled() {
            discard_saved(media, &saved_blobs).await;
            return Vec::new();
        }
        match candidate {
            Candidate::Skip => {}
            Candidate::Error(reason) => signals.push(image_error(&reason)),
            Candidate::Image {
                raw_name,
                display_name,
                bytes,
            } => {
                let Some((sink, session_id)) = media else {
                    signals.push(image_error(
                        "this session has no place to save generated images",
                    ));
                    continue;
                };
                let mut saving: JoinHandle<Result<SavedImage, String>> = {
                    let (sink, session_id, name) =
                        (Arc::clone(sink), session_id.clone(), display_name.clone());
                    tokio::spawn(
                        async move { sink.save_image_bytes(&session_id, bytes, &name).await },
                    )
                };
                let saved = tokio::select! {
                    biased;
                    () = stop.cancelled() => {
                        let sink = Arc::clone(sink);
                        let session_id = session_id.clone();
                        tokio::spawn(async move {
                            if let Ok(Ok(saved)) = saving.await {
                                sink.discard(&session_id, &[saved.blob_id]).await;
                            }
                        });
                        discard_saved(media, &saved_blobs).await;
                        return Vec::new();
                    }
                    joined = &mut saving => joined.unwrap_or_else(|error| Err(error.to_string())),
                };
                match saved {
                    Ok(saved) => {
                        saved_blobs.push(saved.blob_id.clone());
                        signals.push(HarnessSignal::Event(HarnessEvent::ImageGenerated {
                            item_id: format!("agy-image-{raw_name}"),
                            name: display_name,
                            alt: None,
                            image: GeneratedImage::Saved {
                                blob_id: saved.blob_id,
                                mime_type: saved.mime_type.to_owned(),
                                size: saved.size,
                            },
                        }));
                    }
                    Err(reason) => signals.push(image_error(&reason)),
                }
            }
        }
    }
    signals
}

async fn discard_saved(
    media: Option<&(Arc<dyn GeneratedMediaSink>, SessionId)>,
    blob_ids: &[String],
) {
    if let Some((sink, session_id)) = media
        && !blob_ids.is_empty()
    {
        sink.discard(session_id, blob_ids).await;
    }
}

fn image_error(reason: &str) -> HarnessSignal {
    HarnessSignal::Event(HarnessEvent::Error {
        message: format!("Could not save generated image: {reason}"),
        continues: true,
        auth_required: false,
        unavailable: None,
    })
}

fn sniff_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        Some("png")
    } else if bytes.starts_with(&JPEG_SIGNATURE) {
        Some("jpg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif"
    )
}

fn has_image_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| is_image_extension(ext))
}

fn normalize_display_name(raw_name: &str, ext: &str) -> String {
    let base = match raw_name.rsplit_once('.') {
        Some((stem, suffix)) if !stem.is_empty() && is_image_extension(suffix) => stem,
        _ => raw_name,
    };
    format!("{base}.{ext}")
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use async_trait::async_trait;

    use super::*;

    const JPEG: [u8; 6] = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10];
    const WEBP: &[u8] = b"RIFF\x12\x00\x00\x00WEBPVP8 ";

    #[derive(Debug, Default)]
    struct StubMedia {
        saved: Mutex<Vec<(String, String, Vec<u8>)>>,
    }

    #[async_trait]
    impl GeneratedMediaSink for StubMedia {
        async fn save_image(
            &self,
            _session_id: &SessionId,
            _data: &str,
            _name: &str,
        ) -> Result<SavedImage, String> {
            Err("unexpected base64 call".into())
        }

        async fn save_image_bytes(
            &self,
            session_id: &SessionId,
            bytes: Vec<u8>,
            name: &str,
        ) -> Result<SavedImage, String> {
            let mime_type = match sniff_extension(&bytes) {
                Some("png") => "image/png",
                Some("jpg") => "image/jpeg",
                Some("webp") => "image/webp",
                _ => return Err("not an image".into()),
            };
            let size = bytes.len() as u64;
            let mut saved = lock(&self.saved);
            saved.push((session_id.0.clone(), name.to_owned(), bytes));
            Ok(SavedImage {
                blob_id: format!("blob-{}", saved.len()),
                mime_type,
                size,
            })
        }

        async fn discard(&self, _session_id: &SessionId, _blob_ids: &[String]) {}
    }

    fn env_with_home(home: &Path) -> EnvMap {
        let mut env = EnvMap::default();
        env.0.insert("HOME".into(), home.as_os_str().to_owned());
        env
    }

    fn errors_of(signals: &[HarnessSignal]) -> Vec<&str> {
        signals
            .iter()
            .filter_map(|signal| match signal {
                HarnessSignal::Event(HarnessEvent::Error {
                    message,
                    continues: true,
                    ..
                }) => Some(message.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn brain_dir_follows_override_and_conversation_dir_rejects_traversal() {
        let mut env = env_with_home(Path::new("/home/u"));
        assert_eq!(
            brain_dir(&env),
            Some(PathBuf::from("/home/u/.gemini/antigravity-cli/brain"))
        );
        env.0
            .insert("ANTIGRAVITY_APP_DATA_DIR".into(), "/custom/agy".into());
        assert_eq!(brain_dir(&env), Some(PathBuf::from("/custom/agy/brain")));

        let brain = Path::new("/custom/agy/brain");
        assert_eq!(
            conversation_dir(brain, "conv-1"),
            Some(PathBuf::from("/custom/agy/brain/conv-1"))
        );
        for bad in ["", ".", "..", "../escape", "a/b", "a\\b", "a\0b"] {
            assert_eq!(conversation_dir(brain, bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn tracker_emits_only_new_top_level_regular_images_and_sniffs_format() {
        let temp = tempfile::tempdir().expect("tempdir");
        let conv = temp.path().join(".gemini/antigravity-cli/brain/conv_1");
        std::fs::create_dir_all(conv.join("scratch")).expect("scratch");
        std::fs::create_dir_all(conv.join(".user_uploaded")).expect("hidden dir");
        std::fs::write(conv.join("existing.jpg"), JPEG).expect("existing");

        let env = env_with_home(temp.path());
        let media = Arc::new(StubMedia::default());
        let tracker = ImageTracker::new(&env, Some(media.clone()), SessionId("s1".into()));

        tracker.begin_turn("conv_1").await;
        std::fs::write(conv.join("circle.png"), JPEG).expect("wrong ext jpeg");
        std::fs::write(conv.join("diagram.webp"), WEBP).expect("webp");
        std::fs::write(conv.join("plan.md"), b"# Plan\n").expect("markdown");
        std::fs::write(conv.join(".hidden.jpg"), JPEG).expect("hidden file");
        std::fs::write(conv.join("scratch/nested.jpg"), JPEG).expect("nested");
        std::fs::write(conv.join(".user_uploaded/up.jpg"), JPEG).expect("uploaded");
        let outside = temp.path().join("outside.jpg");
        std::fs::write(&outside, JPEG).expect("outside");
        std::os::unix::fs::symlink(&outside, conv.join("link.jpg")).expect("symlink");

        let mut outbox = vec![
            HarnessSignal::Event(HarnessEvent::MessageCompleted),
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed,
            },
        ];
        tracker
            .finish_turn(&mut outbox, &CancellationToken::new())
            .await;

        assert!(matches!(
            outbox.last(),
            Some(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed
            })
        ));
        let images: Vec<(&str, &str)> = outbox
            .iter()
            .filter_map(|signal| match signal {
                HarnessSignal::Event(HarnessEvent::ImageGenerated {
                    name,
                    image: GeneratedImage::Saved { mime_type, .. },
                    ..
                }) => Some((name.as_str(), mime_type.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            images,
            [("circle.jpg", "image/jpeg"), ("diagram.webp", "image/webp")]
        );

        tracker.begin_turn("conv_1").await;
        let mut second = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut second, &CancellationToken::new())
            .await;
        assert_eq!(second.len(), 1);
    }

    #[tokio::test]
    async fn unreadable_oversized_or_corrupt_image_reports_error_without_failing_turn() {
        let temp = tempfile::tempdir().expect("tempdir");
        let conv = temp.path().join(".gemini/antigravity-cli/brain/conv_2");
        std::fs::create_dir_all(&conv).expect("conv");

        let env = env_with_home(temp.path());
        let media = Arc::new(StubMedia::default());
        let tracker = ImageTracker::new(&env, Some(media), SessionId("s2".into()));

        tracker.begin_turn("conv_2").await;
        let locked = conv.join("locked.jpg");
        std::fs::write(&locked, JPEG).expect("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");

        let big = conv.join("too_big.jpg");
        let big_file = std::fs::File::create(&big).expect("big");
        {
            use std::io::Write;
            (&big_file).write_all(&JPEG).expect("header");
        }
        big_file
            .set_len(GENERATED_IMAGE_BYTES + 1)
            .expect("sparse big");

        std::fs::write(conv.join("corrupt.jpg"), b"not an image").expect("corrupt");
        std::fs::write(conv.join("notes.md"), b"# Not an image").expect("notes");

        let mut outbox = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut outbox, &CancellationToken::new())
            .await;
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));

        let errors = errors_of(&outbox);
        assert_eq!(errors.len(), 3, "{errors:#?}");
        assert!(
            errors
                .iter()
                .any(|msg| msg.starts_with("Could not save generated image: locked.jpg:")),
            "{errors:#?}"
        );
        assert!(
            errors
                .iter()
                .any(|msg| msg.contains("generated_image_bytes=26214400")),
            "{errors:#?}"
        );
        assert!(
            errors
                .iter()
                .any(|msg| msg.contains("corrupt.jpg: unsupported or unreadable image data")),
            "{errors:#?}"
        );
        assert!(matches!(
            outbox.last(),
            Some(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed
            })
        ));
    }

    #[tokio::test]
    async fn images_are_read_and_saved_one_at_a_time() {
        #[derive(Debug)]
        struct DeleteNextOnFirstSave {
            second_path: PathBuf,
            saved: Mutex<Vec<String>>,
        }

        #[async_trait]
        impl GeneratedMediaSink for DeleteNextOnFirstSave {
            async fn save_image(
                &self,
                _session_id: &SessionId,
                _data: &str,
                _name: &str,
            ) -> Result<SavedImage, String> {
                Err("unexpected".into())
            }

            async fn save_image_bytes(
                &self,
                _session_id: &SessionId,
                bytes: Vec<u8>,
                name: &str,
            ) -> Result<SavedImage, String> {
                let mut saved = lock(&self.saved);
                saved.push(name.to_owned());
                if saved.len() == 1 {
                    let _ = std::fs::remove_file(&self.second_path);
                }
                Ok(SavedImage {
                    blob_id: format!("blob-{}", saved.len()),
                    mime_type: "image/jpeg",
                    size: bytes.len() as u64,
                })
            }

            async fn discard(&self, _session_id: &SessionId, _blob_ids: &[String]) {}
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let conv = temp
            .path()
            .join(".gemini/antigravity-cli/brain/conv_stream");
        std::fs::create_dir_all(&conv).expect("conv");

        let env = env_with_home(temp.path());
        let media = Arc::new(DeleteNextOnFirstSave {
            second_path: conv.join("b.jpg"),
            saved: Mutex::new(Vec::new()),
        });
        let tracker = ImageTracker::new(&env, Some(media.clone()), SessionId("s3".into()));

        tracker.begin_turn("conv_stream").await;
        std::fs::write(conv.join("a.jpg"), JPEG).expect("a");
        std::fs::write(conv.join("b.jpg"), JPEG).expect("b");

        let mut outbox = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut outbox, &CancellationToken::new())
            .await;

        assert_eq!(*lock(&media.saved), ["a.jpg"]);
        assert!(errors_of(&outbox).is_empty(), "{outbox:#?}");
    }

    #[tokio::test]
    async fn symlinked_or_replaced_conversation_folder_skips_sweep_with_one_error() {
        let temp = tempfile::tempdir().expect("tempdir");
        let brain = temp.path().join(".gemini/antigravity-cli/brain");
        std::fs::create_dir_all(&brain).expect("brain");

        let real = temp.path().join("real-target");
        std::fs::create_dir_all(&real).expect("real");
        std::os::unix::fs::symlink(&real, brain.join("conv_link")).expect("symlink");

        let env = env_with_home(temp.path());
        let media = Arc::new(StubMedia::default());
        let tracker = ImageTracker::new(&env, Some(media.clone()), SessionId("s4".into()));

        tracker.begin_turn("conv_link").await;
        std::fs::write(real.join("pic.jpg"), JPEG).expect("pic");
        let mut linked_out = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut linked_out, &CancellationToken::new())
            .await;
        assert_eq!(errors_of(&linked_out).len(), 1, "{linked_out:#?}");
        assert!(errors_of(&linked_out)[0].contains("not a regular directory"));
        assert!(lock(&media.saved).is_empty());

        let conv = brain.join("conv_swap");
        std::fs::create_dir_all(&conv).expect("conv_swap");
        tracker.begin_turn("conv_swap").await;
        std::fs::rename(&conv, brain.join("conv_swap_old")).expect("rename");
        std::fs::create_dir_all(&conv).expect("recreate");
        std::fs::write(conv.join("pic.jpg"), JPEG).expect("pic");

        let mut swapped_out = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut swapped_out, &CancellationToken::new())
            .await;
        assert_eq!(errors_of(&swapped_out).len(), 1, "{swapped_out:#?}");
        assert!(errors_of(&swapped_out)[0].contains("replaced during the turn"));
        assert!(lock(&media.saved).is_empty());
    }

    #[tokio::test]
    async fn listing_failure_at_snapshot_or_sweep_skips_sweep_with_one_error() {
        let temp = tempfile::tempdir().expect("tempdir");
        let brain = temp.path().join(".gemini/antigravity-cli/brain");
        let conv = brain.join("conv_perm");
        std::fs::create_dir_all(&conv).expect("conv_perm");
        std::fs::write(conv.join("old.jpg"), JPEG).expect("old");

        let env = env_with_home(temp.path());
        let media = Arc::new(StubMedia::default());
        let tracker = ImageTracker::new(&env, Some(media.clone()), SessionId("s5".into()));

        std::fs::set_permissions(&conv, std::fs::Permissions::from_mode(0o000)).expect("lock");
        tracker.begin_turn("conv_perm").await;
        std::fs::set_permissions(&conv, std::fs::Permissions::from_mode(0o700)).expect("unlock");
        let mut snap_out = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut snap_out, &CancellationToken::new())
            .await;
        assert_eq!(errors_of(&snap_out).len(), 1, "{snap_out:#?}");
        assert!(errors_of(&snap_out)[0].contains("could not list conversation folder"));
        assert!(lock(&media.saved).is_empty());

        tracker.begin_turn("conv_perm").await;
        std::fs::set_permissions(&conv, std::fs::Permissions::from_mode(0o000)).expect("lock");
        let mut sweep_out = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut sweep_out, &CancellationToken::new())
            .await;
        let _ = std::fs::set_permissions(&conv, std::fs::Permissions::from_mode(0o700));
        assert_eq!(errors_of(&sweep_out).len(), 1, "{sweep_out:#?}");
        assert!(errors_of(&sweep_out)[0].contains("could not list conversation folder"));
        assert!(lock(&media.saved).is_empty());
    }
}
