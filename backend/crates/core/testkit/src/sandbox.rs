use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use minicode_kernel::EnvMap;

const RUN_ENV: &str = "MINICODE_TEST_RUN";

pub struct Sandbox {
    root: tempfile::TempDir,
    home: PathBuf,
}

impl Default for Sandbox {
    fn default() -> Sandbox {
        Sandbox::new()
    }
}

impl Sandbox {
    pub fn new() -> Sandbox {
        Self::new_in(Path::new("/tmp"))
    }

    pub fn new_in(parent: &Path) -> Sandbox {
        let root = tempfile::Builder::new()
            .prefix("mc")
            .tempdir_in(parent)
            .expect("create the sandbox root");
        let home = root.path().join("home");
        std::fs::create_dir(&home).expect("create the sandbox HOME");
        std::fs::create_dir(root.path().join("tmp")).expect("create the sandbox TMPDIR");
        Sandbox { root, home }
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn env(&self) -> EnvMap {
        let mut env = EnvMap::default();
        let mut set = |key: &str, value: &OsStr| {
            env.0.insert(OsString::from(key), value.to_owned());
        };
        set("HOME", self.home.as_os_str());
        set("PATH", OsStr::new("/usr/bin:/bin"));
        set("SHELL", OsStr::new("/bin/sh"));
        set("LANG", OsStr::new("C.UTF-8"));
        set("TMPDIR", self.root().join("tmp").as_os_str());
        set("MINICODE_TEST", OsStr::new("1"));
        set("MINICODE_TEST_ROOT", self.root().as_os_str());
        if let Some(run) = std::env::var_os(RUN_ENV) {
            set(RUN_ENV, &run);
        }
        env
    }

    pub fn isolated_git(&self) -> Vec<(String, OsString)> {
        let binary = PathBuf::from("/usr/bin/git");
        let metadata = std::fs::metadata(&binary)
            .expect("setup blocker: /usr/bin/git must exist on the check host");
        use std::os::unix::fs::PermissionsExt;
        assert!(
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
            "setup blocker: /usr/bin/git must be executable"
        );
        let dir = self.root().join("git-isolation");
        let (hooks, templates) = (dir.join("hooks"), dir.join("templates"));
        for folder in [&hooks, &templates] {
            std::fs::create_dir_all(folder).expect("create a Git isolation folder");
        }
        let config = dir.join("gitconfig");
        std::fs::write(&config, b"").expect("write the empty Git config");
        let mut vars: Vec<(String, OsString)> = vec![
            ("MINICODE_GIT_BINARY".into(), binary.into_os_string()),
            ("GIT_CONFIG_GLOBAL".into(), config.clone().into_os_string()),
            ("GIT_CONFIG_SYSTEM".into(), config.into_os_string()),
            ("GIT_TEMPLATE_DIR".into(), templates.into_os_string()),
        ];
        for (key, value) in [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_ALLOW_PROTOCOL", "file"),
            ("GIT_AUTHOR_NAME", "Runner fixture"),
            ("GIT_AUTHOR_EMAIL", "runner@example.invalid"),
            ("GIT_COMMITTER_NAME", "Runner fixture"),
            ("GIT_COMMITTER_EMAIL", "runner@example.invalid"),
        ] {
            vars.push((key.into(), value.into()));
        }
        let settings: [(&str, OsString); 7] = [
            ("core.hooksPath", hooks.into_os_string()),
            ("commit.gpgSign", "false".into()),
            ("tag.gpgSign", "false".into()),
            ("credential.helper", "".into()),
            ("protocol.allow", "never".into()),
            ("protocol.file.allow", "always".into()),
            ("init.defaultBranch", "main".into()),
        ];
        vars.push(("GIT_CONFIG_COUNT".into(), settings.len().to_string().into()));
        for (index, (key, value)) in settings.into_iter().enumerate() {
            vars.push((format!("GIT_CONFIG_KEY_{index}"), key.into()));
            vars.push((format!("GIT_CONFIG_VALUE_{index}"), value));
        }
        vars
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(&self.env().0)
            .current_dir(self.root());
        command
    }
}

const ROOTED_ENV: &str = "MINICODE_TEST_ROOTED";

pub fn rooted(test: &str, run: impl FnOnce(&Path)) {
    if std::env::var_os(ROOTED_ENV).is_some() {
        run(&minicode_kernel::testing::test_root().expect("the child's test root"));
        return;
    }
    let sandbox = Sandbox::new();
    let output = sandbox
        .command(std::env::current_exe().expect("the test binary"))
        .args(["--exact", test, "--nocapture"])
        .env(ROOTED_ENV, "1")
        .output()
        .expect("run the test in its own root");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
