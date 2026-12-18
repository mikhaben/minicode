use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::manifest::{MANIFEST_FILE, Manifest, digest, parse};

pub(crate) const LISTED_FOLDERS: usize = 256;
pub(crate) const MANIFEST_BYTES: u64 = 65_536;

#[derive(Debug, Clone)]
pub(crate) struct Found {
    pub folder_name: String,
    pub root: PathBuf,
    pub manifest: Result<Manifest, String>,
    pub digest: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Scan {
    pub found: Vec<Found>,
    pub truncated: bool,
}

fn too_large(actual: u64) -> String {
    format!("{MANIFEST_FILE} is too large: manifest_bytes={MANIFEST_BYTES}, asked for {actual}")
}

fn unreadable(error: &io::Error) -> String {
    format!("{MANIFEST_FILE} can't be read: {error}")
}

fn manifest_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!("{MANIFEST_FILE} is missing from the folder"));
        }
        Err(error) => return Err(unreadable(&error)),
    };
    if !meta.is_file() {
        return Err(format!("{MANIFEST_FILE} isn't a regular file"));
    }
    if meta.len() > MANIFEST_BYTES {
        return Err(too_large(meta.len()));
    }
    let file = std::fs::File::open(path).map_err(|error| unreadable(&error))?;
    let mut bytes = Vec::new();
    file.take(MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(&error))?;
    if bytes.len() as u64 > MANIFEST_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

pub(crate) fn read_plugin(root: &Path, folder_name: &str) -> Found {
    let (manifest, digest) = match manifest_bytes(&root.join(MANIFEST_FILE)) {
        Ok(bytes) => {
            let manifest = parse(folder_name, &bytes);
            let digest = if manifest.is_ok() {
                digest(&bytes)
            } else {
                String::new()
            };
            (manifest, digest)
        }
        Err(problem) => (Err(problem), String::new()),
    };
    Found {
        folder_name: folder_name.to_owned(),
        root: root.to_owned(),
        manifest,
        digest,
    }
}

pub(crate) fn scan(folder: &Path) -> io::Result<Scan> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Scan::default()),
        Err(error) => return Err(error),
    };
    let mut folders = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if !std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let Some(name) = path.file_name() else {
            continue;
        };
        folders.push((name.to_string_lossy().into_owned(), path));
    }
    folders.sort_by(|left, right| left.0.cmp(&right.0));
    let truncated = folders.len() > LISTED_FOLDERS;
    folders.truncate(LISTED_FOLDERS);
    Ok(Scan {
        found: folders
            .iter()
            .map(|(name, root)| read_plugin(root, name))
            .collect(),
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(folder: &Path, name: &str, manifest: &str) {
        let root = folder.join(name);
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(MANIFEST_FILE), manifest).unwrap();
    }

    #[test]
    fn a_missing_folder_lists_nothing_and_folders_list_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let missing = scan(&dir.path().join("plugins")).unwrap();
        assert!(missing.found.is_empty() && !missing.truncated);
        let valid = r#"{"schemaVersion":1,"id":"b","name":"B","version":"1","badges":[{"key":"k","command":["./k"]}]}"#;
        plugin(dir.path(), "b", valid);
        plugin(dir.path(), "a", "{");
        std::fs::create_dir(dir.path().join("c")).unwrap();
        std::fs::write(dir.path().join("loose.json"), "{}").unwrap();
        let listed = scan(dir.path()).unwrap();
        let names: Vec<&str> = listed
            .found
            .iter()
            .map(|found| found.folder_name.as_str())
            .collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert!(listed.found[0].manifest.is_err() && listed.found[0].digest.is_empty());
        assert_eq!(listed.found[1].digest, digest(valid.as_bytes()));
        assert!(
            listed.found[2]
                .manifest
                .as_ref()
                .unwrap_err()
                .contains("missing")
        );
    }

    #[test]
    fn a_manifest_over_the_cap_or_not_a_file_is_a_problem_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let padded = format!("{{\"id\":\"big\"{}}}", " ".repeat(65_536));
        plugin(dir.path(), "big", &padded);
        let big = read_plugin(&dir.path().join("big"), "big");
        let problem = big.manifest.unwrap_err();
        assert!(
            problem.contains(&format!("manifest_bytes=65536, asked for {}", padded.len())),
            "{problem}"
        );
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(folder.join(MANIFEST_FILE)).unwrap();
        let problem = read_plugin(&folder, "folder").manifest.unwrap_err();
        assert!(problem.contains("isn't a regular file"), "{problem}");
        assert!(big.digest.is_empty());
    }

    #[test]
    fn more_than_256_folders_list_the_first_256_and_say_so() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..=LISTED_FOLDERS {
            std::fs::create_dir(dir.path().join(format!("p{index:03}"))).unwrap();
        }
        let listed = scan(dir.path()).unwrap();
        assert_eq!(listed.found.len(), LISTED_FOLDERS);
        assert!(listed.truncated);
        assert_eq!(listed.found[0].folder_name, "p000");
    }
}
