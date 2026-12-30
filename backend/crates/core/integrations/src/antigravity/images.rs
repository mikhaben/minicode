use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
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

pub(super) struct ImageTracker {
    brain_dir: Option<PathBuf>,
    media: Option<(Arc<dyn GeneratedMediaSink>, SessionId)>,
    turn_before: Mutex<Option<(PathBuf, HashSet<OsString>)>>,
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
        let before = snapshot_entries(dir.clone()).await;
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

async fn snapshot_entries(dir: PathBuf) -> HashSet<OsString> {
    tokio::task::spawn_blocking(move || read_entry_names(&dir))
        .await
        .unwrap_or_default()
}

fn read_entry_names(dir: &Path) -> HashSet<OsString> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return HashSet::new();
    };
    entries.flatten().map(|entry| entry.file_name()).collect()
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

fn scan_new_images(dir: &Path, before: &HashSet<OsString>) -> Vec<Candidate> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut fresh: Vec<(OsString, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            if before.contains(&name) || name.as_encoded_bytes().starts_with(b".") {
                return None;
            }
            let kind = entry.file_type().ok()?;
            if kind.is_symlink() || !kind.is_file() {
                return None;
            }
            Some((name, entry.path()))
        })
        .collect();
    fresh.sort_by(|left, right| left.0.cmp(&right.0));
    fresh
        .into_iter()
        .filter_map(|(name, path)| {
            let raw_name = name.to_string_lossy().into_owned();
            match read_candidate(&path, raw_name) {
                Candidate::Skip => None,
                other => Some(other),
            }
        })
        .collect()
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
        return Candidate::Skip;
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
    before: HashSet<OsString>,
    media: Option<&(Arc<dyn GeneratedMediaSink>, SessionId)>,
    stop: &CancellationToken,
) -> Vec<HarnessSignal> {
    let candidates = tokio::task::spawn_blocking(move || scan_new_images(&dir, &before))
        .await
        .unwrap_or_default();
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut signals = Vec::with_capacity(candidates.len());
    let mut saved_blobs = Vec::new();
    for candidate in candidates {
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

    #[test]
    fn brain_dir_follows_override_and_conversation_dir_rejects_traversal() {
        let mut env = EnvMap::default();
        env.0.insert("HOME".into(), "/home/u".into());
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

        let mut env = EnvMap::default();
        env.0
            .insert("HOME".into(), temp.path().as_os_str().to_owned());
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
    async fn unreadable_or_oversized_image_reports_error_without_failing_turn() {
        let temp = tempfile::tempdir().expect("tempdir");
        let conv = temp.path().join(".gemini/antigravity-cli/brain/conv_2");
        std::fs::create_dir_all(&conv).expect("conv");

        let mut env = EnvMap::default();
        env.0
            .insert("HOME".into(), temp.path().as_os_str().to_owned());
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

        let mut outbox = vec![HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }];
        tracker
            .finish_turn(&mut outbox, &CancellationToken::new())
            .await;
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600));

        let errors: Vec<&str> = outbox
            .iter()
            .filter_map(|signal| match signal {
                HarnessSignal::Event(HarnessEvent::Error {
                    message,
                    continues: true,
                    ..
                }) => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 2, "{errors:#?}");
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
        assert!(matches!(
            outbox.last(),
            Some(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Completed
            })
        ));
    }
}
