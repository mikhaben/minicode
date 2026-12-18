use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::BackendError;
use minicode_protocol::sessions::{HostProject, ProjectLogo, ProjectLogoType};
use sha2::{Digest, Sha256};

use crate::error::OrganizationError;

pub(crate) const LOGO_BYTES: u64 = 2 * 1024 * 1024;

const REVISION_CHARS: usize = 16;

const FORMATS: [(ProjectLogoType, &str); 5] = [
    (ProjectLogoType::Png, "png"),
    (ProjectLogoType::Jpeg, "jpg"),
    (ProjectLogoType::Gif, "gif"),
    (ProjectLogoType::Webp, "webp"),
    (ProjectLogoType::Svg, "svg"),
];

#[derive(Clone, Debug)]
pub(crate) struct ProjectLogos {
    root: PathBuf,
    writes: Arc<Mutex<()>>,
}

struct Stored {
    revision: String,
    format: ProjectLogoType,
    path: PathBuf,
}

impl ProjectLogos {
    pub(crate) fn new(root: PathBuf) -> ProjectLogos {
        ProjectLogos {
            root,
            writes: Arc::default(),
        }
    }

    fn folder(&self, app: &str, project_id: &str) -> PathBuf {
        self.root.join(app).join(project_id)
    }

    fn stored(&self, app: &str, project_id: &str) -> Result<Option<Stored>, OrganizationError> {
        let folder = self.folder(app, project_id);
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_failure(&folder, &error)),
        };
        for entry in entries {
            let path = entry.map_err(|error| io_failure(&folder, &error))?.path();
            if let Some(stored) = stored_file(&path) {
                return Ok(Some(stored));
            }
        }
        Ok(None)
    }

    pub(crate) fn decorate(
        &self,
        app: &str,
        projects: &mut [HostProject],
    ) -> Result<(), OrganizationError> {
        for project in projects {
            self.decorate_one(app, project)?;
        }
        Ok(())
    }

    pub(crate) fn decorate_one(
        &self,
        app: &str,
        project: &mut HostProject,
    ) -> Result<(), OrganizationError> {
        project.logo_revision = self.stored(app, &project.id)?.map(|stored| stored.revision);
        Ok(())
    }

    pub(crate) fn set(
        &self,
        app: &str,
        project_id: &str,
        format: ProjectLogoType,
        data: &str,
    ) -> Result<(), OrganizationError> {
        let bytes = decode(format, data)?;
        let _writing = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let digest = hex::encode(Sha256::digest(&bytes));
        let revision = &digest[..REVISION_CHARS];
        let folder = self.folder(app, project_id);
        fs::create_dir_all(&folder).map_err(|error| io_failure(&folder, &error))?;
        let name = format!("{revision}.{}", extension(format));
        let staged = folder.join(format!(".{name}.partial"));
        fs::write(&staged, &bytes).map_err(|error| io_failure(&staged, &error))?;
        let target = folder.join(&name);
        fs::rename(&staged, &target).map_err(|error| io_failure(&target, &error))?;
        let entries = fs::read_dir(&folder).map_err(|error| io_failure(&folder, &error))?;
        for entry in entries {
            let path = entry.map_err(|error| io_failure(&folder, &error))?.path();
            if path != target {
                remove_file(&path)?;
            }
        }
        Ok(())
    }

    pub(crate) fn get(
        &self,
        app: &str,
        project_id: &str,
    ) -> Result<ProjectLogo, OrganizationError> {
        let Some(stored) = self.stored(app, project_id)? else {
            return Err(OrganizationError::LogoNotFound(project_id.to_owned()));
        };
        let bytes = fs::read(&stored.path).map_err(|error| io_failure(&stored.path, &error))?;
        Ok(ProjectLogo {
            revision: stored.revision,
            content_type: stored.format,
            data: STANDARD.encode(bytes),
        })
    }

    pub(crate) fn clear(&self, app: &str, project_id: &str) -> Result<(), OrganizationError> {
        let _writing = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = self.folder(app, project_id);
        match fs::remove_dir_all(&folder) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_failure(&folder, &error)),
        }
    }
}

fn extension(format: ProjectLogoType) -> &'static str {
    FORMATS
        .iter()
        .find(|(known, _)| *known == format)
        .map_or("bin", |(_, extension)| extension)
}

fn stored_file(path: &Path) -> Option<Stored> {
    let revision = path.file_stem()?.to_str()?;
    let extension = path.extension()?.to_str()?;
    let format = FORMATS.iter().find(|(_, known)| *known == extension)?.0;
    (revision.len() == REVISION_CHARS && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| Stored {
            revision: revision.to_owned(),
            format,
            path: path.to_owned(),
        })
}

fn decode(format: ProjectLogoType, data: &str) -> Result<Vec<u8>, OrganizationError> {
    if format == ProjectLogoType::Unknown {
        return Err(invalid_logo(
            "A project logo must be image/png, image/jpeg, image/gif, image/webp or image/svg+xml.",
        ));
    }
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count() as u64;
    let declared = (data.len() as u64 / 4 * 3).saturating_sub(padding);
    if declared > LOGO_BYTES {
        return Err(too_large(declared));
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| invalid_logo("A project logo must be standard base64."))?;
    if bytes.len() as u64 > LOGO_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    if !is_format(format, &bytes) {
        return Err(invalid_logo(
            "A project logo must be a PNG, JPEG, GIF, WebP or SVG image of its content type.",
        ));
    }
    Ok(bytes)
}

fn is_format(format: ProjectLogoType, bytes: &[u8]) -> bool {
    match format {
        ProjectLogoType::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        ProjectLogoType::Jpeg => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        ProjectLogoType::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        ProjectLogoType::Webp => {
            bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
        }
        ProjectLogoType::Svg => std::str::from_utf8(bytes).is_ok_and(|text| text.contains("<svg")),
        ProjectLogoType::Unknown => false,
    }
}

fn too_large(actual: u64) -> OrganizationError {
    OrganizationError::Wire(
        BackendError::limit(
            LimitExceeded {
                name: "logo_bytes",
                limit: LOGO_BYTES,
                actual,
            },
            "A project logo is too large:",
        )
        .with_reason("invalid_logo"),
    )
}

fn invalid_logo(message: &str) -> OrganizationError {
    OrganizationError::Wire(
        BackendError::new(minicode_kernel::error::ErrorCode::BadRequest, message)
            .with_reason("invalid_logo"),
    )
}

fn remove_file(path: &Path) -> Result<(), OrganizationError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_failure(path, &error)),
    }
}

fn io_failure(path: &Path, error: &std::io::Error) -> OrganizationError {
    OrganizationError::Wire(BackendError::new(
        minicode_kernel::error::ErrorCode::Internal,
        format!(
            "cannot keep the project logo at {}: {error}",
            path.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"/>"#;

    fn logos() -> (tempfile::TempDir, ProjectLogos) {
        let root = tempfile::tempdir().expect("isolated logos");
        let logos = ProjectLogos::new(root.path().join("project-logos"));
        (root, logos)
    }

    #[test]
    fn a_new_logo_replaces_the_old_one_and_names_its_revision_and_format() {
        let (_root, logos) = logos();
        logos
            .set("minicode", "p", ProjectLogoType::Svg, &STANDARD.encode(SVG))
            .expect("first logo");
        let first = logos.get("minicode", "p").expect("stored logo");
        let png = b"\x89PNG\r\n\x1a\nrest";
        logos
            .set("minicode", "p", ProjectLogoType::Png, &STANDARD.encode(png))
            .expect("second logo");
        let second = logos.get("minicode", "p").expect("replaced logo");
        assert_ne!(first.revision, second.revision);
        assert_eq!(second.content_type, ProjectLogoType::Png);
        assert_eq!(STANDARD.decode(second.data).expect("base64"), png);
        assert_eq!(
            fs::read_dir(logos.folder("minicode", "p"))
                .expect("folder")
                .count(),
            1
        );
        let mut project = HostProject {
            id: "p".into(),
            ..HostProject::default()
        };
        logos.decorate_one("minicode", &mut project).expect("read");
        assert_eq!(project.logo_revision, Some(second.revision));
    }

    #[test]
    fn concurrent_logo_sets_for_one_project_leave_one_logo() {
        let (_root, logos) = logos();
        for round in 0..50 {
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let setters: Vec<_> = (0..2)
                .map(|setter| {
                    let logos = logos.clone();
                    let barrier = barrier.clone();
                    let svg = format!("<svg data-round=\"{round}\" data-setter=\"{setter}\"/>");
                    std::thread::spawn(move || {
                        barrier.wait();
                        logos.set("minicode", "p", ProjectLogoType::Svg, &STANDARD.encode(svg))
                    })
                })
                .collect();
            for setter in setters {
                setter.join().unwrap().expect("each set succeeds");
            }
            let names: Vec<_> = fs::read_dir(logos.folder("minicode", "p"))
                .expect("folder")
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(names.len(), 1, "round {round}: {names:?}");
            logos.get("minicode", "p").expect("one logo stays");
        }
    }

    #[test]
    fn logos_belong_to_one_app_and_clearing_one_leaves_the_others() {
        let (_root, logos) = logos();
        let svg = STANDARD.encode(SVG);
        logos
            .set("minicode", "p", ProjectLogoType::Svg, &svg)
            .expect("minicode logo");
        logos
            .set("minicode", "q", ProjectLogoType::Svg, &svg)
            .expect("other logo");
        assert!(matches!(
            logos.get("minibot", "p"),
            Err(OrganizationError::LogoNotFound(_))
        ));
        logos.clear("minicode", "p").expect("clear");
        logos.clear("minicode", "p").expect("clear twice");
        assert!(logos.get("minicode", "p").is_err());
        assert!(logos.get("minicode", "q").is_ok());
    }

    #[test]
    fn an_oversized_logo_names_the_limit_and_its_size() {
        let (_root, logos) = logos();
        let mut svg = SVG.to_vec();
        svg.resize(LOGO_BYTES as usize + 1, b' ');
        let error = BackendError::from(
            logos
                .set(
                    "minicode",
                    "p",
                    ProjectLogoType::Svg,
                    &STANDARD.encode(&svg),
                )
                .expect_err("over the limit"),
        );
        assert_eq!(error.code, minicode_kernel::error::ErrorCode::LimitExceeded);
        assert!(
            error.message.ends_with(&format!(
                "logo_bytes={LOGO_BYTES}, asked for {}",
                LOGO_BYTES + 1
            )),
            "{}",
            error.message
        );
        assert!(logos.get("minicode", "p").is_err());
    }

    #[test]
    fn data_that_is_not_an_image_of_its_type_is_refused() {
        let (_root, logos) = logos();
        for (format, data) in [
            (ProjectLogoType::Png, STANDARD.encode(SVG)),
            (ProjectLogoType::Svg, STANDARD.encode(b"plain text")),
            (ProjectLogoType::Svg, "not base64!".to_owned()),
        ] {
            let error = BackendError::from(
                logos
                    .set("minicode", "p", format, &data)
                    .expect_err("refused"),
            );
            assert_eq!(error.code, minicode_kernel::error::ErrorCode::BadRequest);
            assert_eq!(error.reason.as_deref(), Some("invalid_logo"));
        }
    }
}
