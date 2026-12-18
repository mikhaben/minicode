use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, Global};
use minicode_app_client::rules::blobs::encode_base64;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, ProjectLogoParams, ProjectLogoSetParams, ProjectLogoType, ProjectsLogoGet,
};

use crate::machine::Machine;
use crate::scope::Scope;

pub const LOGO_LIMIT: u64 = 2 * 1024 * 1024;

const FORMATS: [(ProjectLogoType, &str); 6] = [
    (ProjectLogoType::Png, "png"),
    (ProjectLogoType::Jpeg, "jpg"),
    (ProjectLogoType::Jpeg, "jpeg"),
    (ProjectLogoType::Gif, "gif"),
    (ProjectLogoType::Webp, "webp"),
    (ProjectLogoType::Svg, "svg"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Reading,
    Read(PathBuf),
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    revision: String,
    shown: Shown,
}

pub struct LogoCache {
    directory: PathBuf,
    known: HashMap<String, Known>,
}

#[derive(Clone)]
pub struct ProjectLogos(pub Rc<RefCell<LogoCache>>);

impl Global for ProjectLogos {}

pub fn init(root: &Path, cx: &mut App) {
    cx.set_global(ProjectLogos(Rc::new(RefCell::new(LogoCache {
        directory: root.join("cache").join("project-logos"),
        known: HashMap::new(),
    }))));
}

fn is_revision(revision: &str) -> bool {
    revision.len() == 16
        && revision
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl LogoCache {
    #[cfg(test)]
    fn cached(&self, revision: &str) -> Option<PathBuf> {
        cached_in(&self.directory, revision)
    }
}

fn cached_in(directory: &Path, revision: &str) -> Option<PathBuf> {
    if !is_revision(revision) {
        return None;
    }
    FORMATS
        .iter()
        .map(|(_, extension)| directory.join(format!("{revision}.{extension}")))
        .find(|path| path.is_file())
}

pub fn shown(project: &str, cx: &App) -> Option<Shown> {
    let logos = cx.try_global::<ProjectLogos>()?.0.borrow();
    Some(logos.known.get(project)?.shown.clone())
}

#[cfg(test)]
pub fn seed(project: &str, file: PathBuf, cx: &App) {
    cx.global::<ProjectLogos>().0.borrow_mut().known.insert(
        project.to_owned(),
        Known {
            revision: String::new(),
            shown: Shown::Read(file),
        },
    );
}

pub fn follow(machine: &Machine, scope: &Scope, projects: &[HostProject], cx: &mut App) {
    let Some(logos) = cx.try_global::<ProjectLogos>().cloned() else {
        return;
    };
    for project in projects {
        let cwd = scope.path(&project.cwd);
        let cwd = cwd.as_str();
        let mut cache = logos.0.borrow_mut();
        let Some(revision) = project.logo_revision.as_deref() else {
            cache.known.remove(cwd);
            continue;
        };
        if !is_revision(revision) {
            cache.known.insert(
                cwd.to_owned(),
                Known {
                    revision: revision.to_owned(),
                    shown: Shown::Failed,
                },
            );
            continue;
        }
        if cache
            .known
            .get(cwd)
            .is_some_and(|known| known.revision == revision && known.shown != Shown::Failed)
        {
            continue;
        }
        let directory = cache.directory.clone();
        cache.known.insert(
            cwd.to_owned(),
            Known {
                revision: revision.to_owned(),
                shown: Shown::Reading,
            },
        );
        drop(cache);
        read_or_cached(
            &logos,
            machine,
            directory,
            cwd.to_owned(),
            project.id.clone(),
            revision.to_owned(),
            cx,
        );
    }
}

fn read_or_cached(
    logos: &ProjectLogos,
    machine: &Machine,
    directory: PathBuf,
    project: String,
    project_id: String,
    revision: String,
    cx: &mut App,
) {
    let logos = logos.clone();
    let machine = machine.clone();
    cx.spawn(async move |cx| {
        let lookup_dir = directory.clone();
        let lookup_rev = revision.clone();
        let cached = cx
            .background_executor()
            .spawn(async move { cached_in(&lookup_dir, &lookup_rev) })
            .await;
        if let Some(path) = cached {
            cx.update(|cx| {
                let mut cache = logos.0.borrow_mut();
                if let Some(known) = cache.known.get_mut(&project)
                    && known.revision == revision
                {
                    known.shown = Shown::Read(path);
                }
                drop(cache);
                cx.refresh_windows();
            });
            return;
        }
        let request = cx.update(|cx| {
            machine.request::<ProjectsLogoGet>(
                ProjectLogoParams {
                    project_id,
                    app: None,
                },
                cx,
            )
        });
        let written = match request.await {
            Ok(logo) if logo.revision == revision => {
                cx.background_executor()
                    .spawn(async move {
                        write(&directory, &logo.revision, logo.content_type, &logo.data)
                    })
                    .await
            }
            Ok(logo) => Err(format!(
                "Project logo {revision} was replaced by {} before it was read",
                logo.revision
            )),
            Err(error) => Err(format!("Reading the project logo failed: {error}")),
        };
        cx.update(|cx| {
            let mut cache = logos.0.borrow_mut();
            let shown = written.map_or_else(
                |error| {
                    eprintln!("{error}");
                    Shown::Failed
                },
                Shown::Read,
            );
            if let Some(known) = cache.known.get_mut(&project)
                && known.revision == revision
            {
                known.shown = shown;
            }
            drop(cache);
            cx.refresh_windows();
        });
    })
    .detach();
}

fn write(
    directory: &Path,
    revision: &str,
    format: ProjectLogoType,
    data: &str,
) -> Result<PathBuf, String> {
    if !is_revision(revision) {
        return Err(format!(
            "Project logo revision {revision:?} is not 16 lowercase hex digits, so it names no file."
        ));
    }
    let extension = FORMATS
        .iter()
        .find(|(known, _)| *known == format)
        .map(|(_, extension)| extension)
        .ok_or_else(|| {
            format!("Project logo {revision} has an image type this app cannot draw.")
        })?;
    let bytes = crate::link_preview::decode_base64(data)
        .ok_or_else(|| "The machine sent a project logo that is not base64.".to_owned())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Cannot create {}: {error}", directory.display()))?;
    let path = directory.join(format!("{revision}.{extension}"));
    let staged = directory.join(format!(".{revision}.{extension}.partial"));
    fs::write(&staged, bytes)
        .map_err(|error| format!("Cannot save project logo {}: {error}", staged.display()))?;
    fs::rename(&staged, &path)
        .map_err(|error| format!("Cannot save project logo {}: {error}", path.display()))?;
    Ok(path)
}

pub fn upload(source: &Path, project_id: String) -> Result<ProjectLogoSetParams, String> {
    let name = source.file_name().map_or_else(
        || source.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut file = fs::File::open(source)
        .map_err(|error| format!("Cannot read logo {}: {error}", source.display()))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err(format!("{name} is not a file. Choose an image."));
    }
    let limit = super::logo_image::SOURCE_LIMIT;
    if metadata.len() > limit {
        return Err(size_error(&name, metadata.len()));
    }
    let mut bytes = Vec::new();
    Read::take(&mut file, limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read logo {}: {error}", source.display()))?;
    if bytes.len() as u64 > limit {
        return Err(size_error(&name, bytes.len() as u64));
    }
    let (content_type, prepared) = super::logo_image::prepare(&name, bytes)?;
    Ok(ProjectLogoSetParams {
        project_id,
        content_type,
        data: encode_base64(&prepared),
        app: None,
    })
}

fn size_error(name: &str, bytes: u64) -> String {
    use super::logo_image::{SOURCE_LIMIT, megabytes};
    format!(
        "{name} is {}; a logo image can be up to {}. Choose a smaller image.",
        megabytes(bytes),
        megabytes(SOURCE_LIMIT)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_judges_the_file_by_its_contents_not_its_name() {
        let root = tempfile::tempdir().expect("isolated logo upload");
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#;
        let named_png = root.path().join("logo.png");
        fs::write(&named_png, svg).expect("synthetic logo");
        let params = upload(&named_png, "p".into()).expect("upload");
        assert_eq!(params.content_type, ProjectLogoType::Svg);
        assert_eq!(
            crate::link_preview::decode_base64(&params.data).expect("base64"),
            svg
        );
        let pdf = root.path().join("brand.png");
        fs::write(&pdf, b"%PDF-1.7 synthetic").expect("synthetic pdf");
        assert_eq!(
            upload(&pdf, "p".into()).expect_err("a PDF named .png"),
            "brand.png is a PDF. Choose a PNG, JPG, WebP, GIF or SVG image."
        );
    }

    #[test]
    fn a_file_over_the_source_limit_names_its_size_and_the_limit() {
        let root = tempfile::tempdir().expect("isolated logo size");
        let path = root.path().join("big.png");
        let limit = crate::project_appearance::logo_image::SOURCE_LIMIT;
        fs::write(&path, vec![0; limit as usize + 5 * 1024 * 1024])
            .expect("oversized synthetic logo");
        assert_eq!(
            upload(&path, "p".into()).expect_err("over the limit"),
            "big.png is 25.0 MB; a logo image can be up to 20.0 MB. Choose a smaller image."
        );
    }

    #[test]
    fn a_read_logo_is_kept_by_revision_and_reused_from_disk() {
        let root = tempfile::tempdir().expect("isolated logo cache");
        let directory = root.path().join("project-logo-cache");
        let path = write(
            &directory,
            "0123456789abcdef",
            ProjectLogoType::Svg,
            &encode_base64(b"<svg/>"),
        )
        .expect("written");
        assert_eq!(fs::read(&path).expect("file"), b"<svg/>");
        let cache = LogoCache {
            directory,
            known: HashMap::new(),
        };
        assert_eq!(cache.cached("0123456789abcdef"), Some(path));
        assert_eq!(cache.cached("fedcba9876543210"), None);
    }

    #[test]
    fn only_a_daemon_revision_of_16_lowercase_hex_digits_names_a_logo_file() {
        assert!(is_revision("0123456789abcdef"));
        for revision in [
            "",
            "0123456789abcde",
            "0123456789abcdef0",
            "0123456789ABCDEF",
            "../../escape0000",
            "0123456789abcde/",
        ] {
            assert!(!is_revision(revision), "{revision:?}");
        }
    }

    #[test]
    fn a_revision_that_is_a_path_is_neither_written_nor_read_from_disk() {
        let root = tempfile::tempdir().expect("isolated logo cache");
        let directory = root.path().join("cache").join("project-logos");
        fs::create_dir_all(&directory).expect("cache folder");
        fs::write(root.path().join("escape.svg"), b"<svg/>").expect("file outside the cache");
        let error = write(
            &directory,
            "../../written",
            ProjectLogoType::Svg,
            &encode_base64(b"<svg/>"),
        )
        .expect_err("a path is no revision");
        assert_eq!(
            error,
            "Project logo revision \"../../written\" is not 16 lowercase hex digits, so it names no file."
        );
        assert!(!root.path().join("written.svg").exists());
        let cache = LogoCache {
            directory,
            known: HashMap::new(),
        };
        assert_eq!(cache.cached("../../escape"), None);
    }

    #[gpui::test]
    fn a_project_whose_revision_is_a_path_shows_a_failed_logo_without_reading_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        use minicode_connection::machines::{MachineId, Machines};
        let root = tempfile::tempdir().expect("isolated logo cache");
        fs::write(root.path().join("escape.svg"), b"<svg/>").expect("file outside the cache");
        let runtime = minicode_connection::runtime().expect("disconnected runtime");
        cx.update(|cx| init(root.path(), cx));
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        let project = HostProject {
            id: "p".into(),
            cwd: "/project".into(),
            logo_revision: Some("../../escape".into()),
            ..HostProject::default()
        };
        cx.update(|cx| {
            follow(&machine, &Scope::default(), &[project], cx);
            assert_eq!(shown("/project", cx), Some(Shown::Failed));
        });
    }

    #[test]
    fn a_logo_of_an_image_type_this_app_does_not_know_fails_without_a_file() {
        let root = tempfile::tempdir().expect("isolated logo cache");
        let directory = root.path().join("project-logo-cache");
        let error = write(
            &directory,
            "0123456789abcdef",
            ProjectLogoType::Unknown,
            &encode_base64(b"\0\0\0\x1cftypavif"),
        )
        .expect_err("an unknown type is not drawn");
        assert_eq!(
            error,
            "Project logo 0123456789abcdef has an image type this app cannot draw."
        );
        assert!(!directory.exists());
    }
}
