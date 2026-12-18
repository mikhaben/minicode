use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use minicode_kernel::EnvMap;
use minicode_platform::process::binaries::is_executable;

pub(crate) const TEST_SHELL_ENV: &str = "MINICODE_TERMINAL_SHELL";

const LOGIN_SHELLS: [&str; 4] = ["zsh", "bash", "sh", "fish"];

const INTERPRETERS: [&str; 7] = ["node", "nodejs", "python", "python3", "ruby", "deno", "bun"];

const SHELL_NAMES: [&str; 12] = [
    "zsh",
    "bash",
    "sh",
    "fish",
    "nu",
    "dash",
    "ksh",
    "tcsh",
    "zsh5",
    "cmd",
    "powershell",
    "pwsh",
];

pub(crate) fn login_args(shell: &Path) -> Vec<OsString> {
    let name = shell.file_name().and_then(OsStr::to_str).unwrap_or("");
    if LOGIN_SHELLS.contains(&name) {
        vec![OsString::from("-l")]
    } else {
        Vec::new()
    }
}

const DEFAULT_SHELLS: [&str; 3] = ["/bin/zsh", "/bin/bash", "/bin/sh"];

pub(crate) fn default_shell(
    env_shell: Option<&OsStr>,
    account_shell: Option<PathBuf>,
) -> Option<PathBuf> {
    env_shell
        .filter(|shell| !shell.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(account_shell)
        .chain(DEFAULT_SHELLS.iter().map(PathBuf::from))
        .find(|shell| {
            let refused = matches!(
                shell.file_name().and_then(OsStr::to_str),
                None | Some("nologin" | "false")
            );
            !refused && is_executable(shell)
        })
}

pub(crate) fn shell_env(
    base: &EnvMap,
    extra: Option<&BTreeMap<String, String>>,
    path: Option<&OsStr>,
    home: &Path,
    cwd: &Path,
) -> EnvMap {
    let mut env = base.clone();
    if let Some(extra) = extra {
        for (key, value) in extra {
            env.0.insert(key.into(), value.into());
        }
    }
    if let Some(path) = path {
        env.0.insert("PATH".into(), path.to_owned());
    }
    for (key, value) in [
        ("HOME", home.as_os_str()),
        ("PWD", cwd.as_os_str()),
        ("TERM", OsStr::new("xterm-256color")),
        ("COLORTERM", OsStr::new("truecolor")),
        ("COLORFGBG", OsStr::new("15;0")),
        ("TERM_PROGRAM", OsStr::new("Minicode")),
    ] {
        env.0.insert(key.into(), value.to_owned());
    }
    if !env.0.contains_key(OsStr::new("LANG")) && !env.0.contains_key(OsStr::new("LC_ALL")) {
        env.0.insert("LANG".into(), "en_US.UTF-8".into());
    }
    env
}

pub(crate) fn foreground_label(args: &str) -> Option<String> {
    let mut words = args.split_whitespace();
    let program = words.next()?;
    let name = |word: &str| -> String {
        let base = Path::new(word)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(word);
        let base = base.strip_prefix('-').unwrap_or(base);
        match base.len().checked_sub(4) {
            Some(cut) if base.is_char_boundary(cut) && base[cut..].eq_ignore_ascii_case(".exe") => {
                base[..cut].to_owned()
            }
            _ => base.to_owned(),
        }
    };
    let program_name = name(program);
    let label = if INTERPRETERS.contains(&program_name.to_lowercase().as_str()) {
        match words.find(|word| !word.starts_with('-')) {
            Some(script) => Path::new(script)
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or(script)
                .to_owned(),
            None => program_name,
        }
    } else {
        program_name
    };
    (!label.is_empty() && !SHELL_NAMES.contains(&label.to_lowercase().as_str())).then_some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_login_shells_with_dash_l() {
        for shell in ["/bin/zsh", "/usr/bin/fish", "/bin/bash", "/bin/sh"] {
            assert_eq!(login_args(Path::new(shell)), ["-l"], "{shell}");
        }
        assert!(login_args(Path::new("/opt/fake-shell")).is_empty());
    }

    fn fake_executable(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn default_shell_takes_the_first_usable_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let env_shell = fake_executable(dir.path(), "env-shell", 0o755);
        let account = fake_executable(dir.path(), "account-shell", 0o755);
        let plain = fake_executable(dir.path(), "plain-file", 0o644);
        let nologin = fake_executable(dir.path(), "nologin", 0o755);
        let missing = dir.path().join("missing");

        assert_eq!(
            default_shell(Some(env_shell.as_os_str()), Some(account.clone())),
            Some(env_shell.clone())
        );
        for refused in [
            Some(OsStr::new("")),
            Some(plain.as_os_str()),
            Some(nologin.as_os_str()),
            Some(missing.as_os_str()),
            None,
        ] {
            assert_eq!(
                default_shell(refused, Some(account.clone())),
                Some(account.clone()),
                "{refused:?}"
            );
        }
        assert_ne!(default_shell(None, Some(nologin.clone())), Some(nologin));
    }

    #[test]
    fn names_the_foreground_job() {
        for (args, label) in [
            ("cargo build", Some("cargo")),
            ("node /usr/local/bin/npm run build", Some("npm")),
            ("node devserver.js", Some("devserver.js")),
            ("python3 -u manage.py runserver", Some("manage.py")),
            ("-zsh", None),
            ("/bin/bash -l", None),
            ("", None),
        ] {
            assert_eq!(foreground_label(args).as_deref(), label, "{args}");
        }
    }

    #[test]
    fn gives_the_shell_its_environment() {
        let base = EnvMap(
            [("PATH", "/bundled/bin:/usr/bin"), ("KEEP", "1")]
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        );
        let extra = BTreeMap::from([("EXTRA".to_owned(), "2".to_owned())]);
        let env = shell_env(
            &base,
            Some(&extra),
            Some(OsStr::new("/login/bin:/usr/bin")),
            Path::new("/home/fixture"),
            Path::new("/work"),
        );
        let get = |key: &str| env.0.get(OsStr::new(key)).cloned();
        assert_eq!(get("PATH"), Some("/login/bin:/usr/bin".into()));
        assert_eq!(get("KEEP"), Some("1".into()));
        assert_eq!(get("EXTRA"), Some("2".into()));
        assert_eq!(get("HOME"), Some("/home/fixture".into()));
        assert_eq!(get("PWD"), Some("/work".into()));
        assert_eq!(get("TERM"), Some("xterm-256color".into()));
        assert_eq!(get("COLORTERM"), Some("truecolor".into()));
        assert_eq!(get("COLORFGBG"), Some("15;0".into()));
        assert_eq!(get("TERM_PROGRAM"), Some("Minicode".into()));
        assert_eq!(get("LANG"), Some("en_US.UTF-8".into()));

        for (key, value) in [("LANG", "de_DE.UTF-8"), ("LC_ALL", "C")] {
            let mut base = EnvMap::default();
            base.0.insert(key.into(), value.into());
            let env = shell_env(&base, None, None, Path::new("/h"), Path::new("/w"));
            assert_eq!(env.0.get(OsStr::new(key)), Some(&OsString::from(value)));
            let other = if key == "LANG" { "LC_ALL" } else { "LANG" };
            assert_eq!(env.0.get(OsStr::new(other)), None);
        }
    }
}
