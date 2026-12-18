use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

pub const UNKNOWN_EDITOR: &str = "Unknown external editor.";
pub const LOGIN_SHELL_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalEditor {
    pub id: &'static str,
    pub name: &'static str,
}

struct EditorDefinition {
    id: &'static str,
    name: &'static str,
    commands: &'static [&'static str],
    mac_apps: &'static [&'static str],
}

const EDITORS: &[EditorDefinition] = &[
    EditorDefinition {
        id: "vscode",
        name: "Visual Studio Code",
        commands: &["code"],
        mac_apps: &["Visual Studio Code.app"],
    },
    EditorDefinition {
        id: "vscode-insiders",
        name: "Visual Studio Code Insiders",
        commands: &["code-insiders"],
        mac_apps: &["Visual Studio Code - Insiders.app"],
    },
    EditorDefinition {
        id: "vscodium",
        name: "VSCodium",
        commands: &["codium"],
        mac_apps: &["VSCodium.app"],
    },
    EditorDefinition {
        id: "cursor",
        name: "Cursor",
        commands: &["cursor"],
        mac_apps: &["Cursor.app"],
    },
    EditorDefinition {
        id: "zed",
        name: "Zed",
        commands: &["zed"],
        mac_apps: &["Zed.app", "Zed Preview.app"],
    },
    EditorDefinition {
        id: "windsurf",
        name: "Windsurf",
        commands: &["windsurf"],
        mac_apps: &["Windsurf.app"],
    },
    EditorDefinition {
        id: "sublime-text",
        name: "Sublime Text",
        commands: &["subl", "sublime_text"],
        mac_apps: &["Sublime Text.app"],
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launcher {
    Command(PathBuf),
    MacApp(PathBuf),
}

#[derive(Clone, Debug)]
pub struct EditorProbe {
    pub app_roots: Vec<PathBuf>,
    pub search_path: String,
}

impl EditorProbe {
    pub fn system() -> Self {
        let home = std::env::home_dir();
        let app_roots = if cfg!(target_os = "macos") {
            home.iter()
                .map(|home| home.join("Applications"))
                .chain([PathBuf::from("/Applications")])
                .collect()
        } else {
            Vec::new()
        };
        Self {
            app_roots,
            search_path: gui_search_path(),
        }
    }

    fn resolve(&self, editor: &EditorDefinition) -> Option<Launcher> {
        let app = editor.mac_apps.iter().find_map(|name| {
            self.app_roots
                .iter()
                .map(|root| root.join(name))
                .find(|path| path.is_dir())
        });
        if let Some(app) = app {
            return Some(Launcher::MacApp(app));
        }
        editor
            .commands
            .iter()
            .find_map(|command| which_in_path(&self.search_path, command))
            .map(Launcher::Command)
    }

    pub fn installed(&self) -> Vec<ExternalEditor> {
        EDITORS
            .iter()
            .filter(|editor| self.resolve(editor).is_some())
            .map(|editor| ExternalEditor {
                id: editor.id,
                name: editor.name,
            })
            .collect()
    }

    pub fn launch_command(&self, editor_id: &str, folder: &Path) -> Result<Command, String> {
        let editor = EDITORS
            .iter()
            .find(|editor| editor.id == editor_id)
            .ok_or_else(|| UNKNOWN_EDITOR.to_owned())?;
        if !folder.is_dir() {
            return Err(format!("{} is not a folder.", folder.display()));
        }
        let launcher = self
            .resolve(editor)
            .ok_or_else(|| format!("{} is no longer installed.", editor.name))?;
        let mut command = match launcher {
            Launcher::MacApp(app) => {
                let mut command = Command::new("/usr/bin/open");
                command.arg("-a").arg(app).arg(folder);
                command
            }
            Launcher::Command(program) => {
                let mut command = Command::new(program);
                command.arg(folder);
                command
            }
        };
        command
            .env("PATH", &self.search_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        Ok(command)
    }
}

pub fn editor_name(editor_id: &str) -> Option<&'static str> {
    EDITORS
        .iter()
        .find(|editor| editor.id == editor_id)
        .map(|editor| editor.name)
}

pub fn installed_editors() -> Vec<ExternalEditor> {
    EditorProbe::system().installed()
}

pub fn open_in_editor(editor_id: &str, folder: &Path) -> Result<(), String> {
    let mut command = EditorProbe::system().launch_command(editor_id, folder)?;
    let name = editor_name(editor_id).unwrap_or(editor_id);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not open {name}: {error}"))
}

pub fn which_in_path(path: &str, name: &str) -> Option<PathBuf> {
    std::env::split_paths(std::ffi::OsStr::new(path)).find_map(|dir| {
        if dir.as_os_str().is_empty() {
            return None;
        }
        let candidate = dir.join(name);
        is_executable_file(&candidate).then_some(candidate)
    })
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

pub fn gui_search_path() -> String {
    gui_search_path_from(
        login_shell_path(),
        std::env::home_dir(),
        std::env::var("PATH").ok(),
    )
}

pub fn gui_search_path_from(
    login_path: Option<String>,
    home: Option<PathBuf>,
    existing: Option<String>,
) -> String {
    let mut parts: Vec<PathBuf> = Vec::new();
    if let Some(path) = login_path {
        parts.extend(std::env::split_paths(&path));
    }
    if let Some(existing) = existing {
        parts.extend(std::env::split_paths(&existing));
    }
    if let Some(home) = home {
        for dir in [
            ".local/bin",
            ".cargo/bin",
            ".claude/local",
            ".local/share/claude",
            ".opencode/bin",
            ".npm-global/bin",
            ".bun/bin",
        ] {
            parts.push(home.join(dir));
        }
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        parts.push(dir.into());
    }
    if cfg!(target_os = "linux") {
        parts.push("/snap/bin".into());
    }
    std::env::join_paths(parts)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

static LOGIN_SHELL_PATH: OnceLock<Option<String>> = OnceLock::new();

fn login_shell_path() -> Option<String> {
    LOGIN_SHELL_PATH.get_or_init(load_login_shell_path).clone()
}

fn load_login_shell_path() -> Option<String> {
    use std::os::unix::process::CommandExt;
    let shell = std::env::var("SHELL").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "/bin/zsh".into()
        } else {
            "/bin/bash".into()
        }
    });
    let child = Command::new(shell)
        .args(["-lic", "printf 'PATH=%s\\n' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let group = child.id();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(child.wait_with_output());
    });
    match receive.recv_timeout(LOGIN_SHELL_DEADLINE) {
        Ok(Ok(output)) if output.status.success() => login_shell_path_output(&output.stdout),
        Ok(_) => None,
        Err(_) => {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{group}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            None
        }
    }
}

pub fn login_shell_path_output(stdout: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("PATH="))
        .rfind(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, b"#!/bin/sh\n").expect("a synthetic binary");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        path
    }

    fn probe(apps: &Path, bin: &Path) -> EditorProbe {
        EditorProbe {
            app_roots: vec![apps.to_owned()],
            search_path: bin.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn editor_ids_and_names_are_unique_and_each_has_a_command() {
        let mut ids = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for editor in EDITORS {
            assert!(ids.insert(editor.id), "{}", editor.id);
            assert!(names.insert(editor.name), "{}", editor.name);
            assert!(!editor.commands.is_empty());
        }
    }

    #[test]
    fn an_editor_is_found_by_its_app_bundle_or_its_command_in_list_order() {
        let (apps, bin) = (
            tempfile::tempdir().expect("a temp dir"),
            tempfile::tempdir().expect("a temp dir"),
        );
        std::fs::create_dir(apps.path().join("Zed Preview.app")).expect("set up");
        executable(bin.path(), "subl");
        executable(bin.path(), "code");
        std::fs::write(bin.path().join("cursor"), b"not executable").expect("set up");
        let ids: Vec<_> = probe(apps.path(), bin.path())
            .installed()
            .iter()
            .map(|editor| editor.id)
            .collect();
        assert_eq!(ids, ["vscode", "zed", "sublime-text"]);
    }

    #[test]
    fn an_app_bundle_opens_through_open_and_a_command_runs_with_the_folder() {
        let (apps, bin, folder) = (
            tempfile::tempdir().expect("a temp dir"),
            tempfile::tempdir().expect("a temp dir"),
            tempfile::tempdir().expect("a temp dir"),
        );
        std::fs::create_dir(apps.path().join("Cursor.app")).expect("set up");
        let code = executable(bin.path(), "code");
        let probe = probe(apps.path(), bin.path());
        let args = |command: &Command| {
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let cursor = probe
            .launch_command("cursor", folder.path())
            .expect("set up");
        assert_eq!(cursor.get_program(), "/usr/bin/open");
        assert_eq!(
            args(&cursor),
            [
                "-a".to_owned(),
                apps.path()
                    .join("Cursor.app")
                    .to_string_lossy()
                    .into_owned(),
                folder.path().to_string_lossy().into_owned(),
            ]
        );
        let vscode = probe
            .launch_command("vscode", folder.path())
            .expect("set up");
        assert_eq!(vscode.get_program(), code.as_os_str());
        assert_eq!(
            args(&vscode),
            [folder.path().to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn a_launch_refuses_an_unknown_editor_a_missing_folder_and_a_removed_editor() {
        let (apps, bin, folder) = (
            tempfile::tempdir().expect("a temp dir"),
            tempfile::tempdir().expect("a temp dir"),
            tempfile::tempdir().expect("a temp dir"),
        );
        let probe = probe(apps.path(), bin.path());
        let error = |id: &str, path: &Path| probe.launch_command(id, path).expect_err("refused");
        assert_eq!(error("not-an-editor", folder.path()), UNKNOWN_EDITOR);
        let gone = folder.path().join("gone");
        assert_eq!(
            error("zed", &gone),
            format!("{} is not a folder.", gone.display())
        );
        assert_eq!(error("zed", folder.path()), "Zed is no longer installed.");
    }

    #[test]
    fn shell_startup_output_cannot_become_part_of_the_editor_path() {
        assert_eq!(
            login_shell_path_output(b"Shell startup message\nPATH=/fixture/bin:/usr/bin\n"),
            Some("/fixture/bin:/usr/bin".into())
        );
        assert_eq!(
            login_shell_path_output(b"Shell startup message\nPATH=\n"),
            None
        );
    }

    #[test]
    fn the_login_path_comes_first_then_the_inherited_one_then_fixed_dirs() {
        let path = gui_search_path_from(
            Some("/custom/bin:/usr/bin".into()),
            Some("/tmp/home".into()),
            Some("/inherited/bin".into()),
        );
        let parts: Vec<&str> = path.split(':').collect();
        let at = |dir: &str| parts.iter().position(|part| *part == dir).expect("set up");
        assert_eq!(parts[0], "/custom/bin");
        assert!(at("/custom/bin") < at("/inherited/bin"));
        assert!(at("/inherited/bin") < at("/tmp/home/.local/bin"));
        assert!(at("/tmp/home/.local/bin") < at("/opt/homebrew/bin"));
        let fallback = gui_search_path_from(None, None, Some("/opt/mise/shims".into()));
        assert!(fallback.starts_with("/opt/mise/shims:"));
    }
}
