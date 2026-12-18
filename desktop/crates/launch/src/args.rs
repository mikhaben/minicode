use std::path::PathBuf;

use crate::parity::{Action, parity_state};

pub const REAL_DATA_ENV: &str = "MINICODE_NATIVE_REAL_DATA";
pub const DEBUG_REFUSAL: &str =
    "refusing to start: pass --data-root, debug builds never use the real config";

#[derive(Clone, Copy, Debug)]
pub struct AppIdentity {
    pub title: &'static str,
    pub data_folder: &'static str,
    pub last_window_quits: bool,
    pub app_owns_titlebar_drag: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockEndpoint {
    pub url: String,
    pub ticket: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screenshot {
    pub state: String,
    pub out: PathBuf,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub data_root: PathBuf,
    pub mock: Option<MockEndpoint>,
    pub platform_state: Option<String>,
    pub screenshot: Option<Screenshot>,
    pub drive: Option<PathBuf>,
    pub launch_probe: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug)]
pub struct Environment<'a> {
    pub debug_build: bool,
    pub real_data: Option<&'a str>,
    pub home: Option<&'a str>,
    pub xdg_config_home: Option<&'a str>,
}

fn platform_data_root(app: &AppIdentity, env: &Environment<'_>) -> Result<PathBuf, String> {
    let home = || {
        env.home
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                "HOME is not set, so there is no default data root; pass --data-root".to_owned()
            })
    };
    if cfg!(target_os = "macos") {
        return Ok(home()?
            .join("Library/Application Support")
            .join(app.data_folder));
    }
    let config = match env.xdg_config_home.filter(|path| path.starts_with('/')) {
        Some(path) => PathBuf::from(path),
        None => home()?.join(".config"),
    };
    Ok(config.join(app.data_folder))
}

pub fn parse(
    app: &AppIdentity,
    args: impl IntoIterator<Item = String>,
    env: &Environment<'_>,
) -> Result<Launch, String> {
    let mut data_root = None;
    let mut url = None;
    let mut ticket = None;
    let mut platform_state = None;
    let mut screenshot = None;
    let mut out = None;
    let mut drive = None;
    let mut launch_probe = None;
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--data-root" => &mut data_root,
            "--mock-url" => &mut url,
            "--ticket" => &mut ticket,
            "--platform-state" => &mut platform_state,
            "--screenshot" => &mut screenshot,
            "--out" => &mut out,
            "--drive" => &mut drive,
            "--launch-probe" => &mut launch_probe,
            other => {
                return Err(format!(
                    "unknown argument {other}; {} takes --data-root <dir>, --mock-url <ws url>, --ticket <hex>, --platform-state <id>, --screenshot <state id> --out <png>, --drive <workload.json> and --launch-probe <marks.json>",
                    app.title
                ));
            }
        };
        match args.next() {
            Some(value) if !value.is_empty() && !value.starts_with("--") => *slot = Some(value),
            _ => return Err(format!("{flag} needs a value")),
        }
    }
    let mock = match (url, ticket) {
        (Some(url), Some(ticket)) => Some(MockEndpoint { url, ticket }),
        (None, None) => None,
        _ => return Err("--mock-url and --ticket go together".to_owned()),
    };
    let screenshot = match (screenshot, out) {
        (Some(state), Some(out)) => Some(Screenshot {
            actions: parity_state(&state)?.actions,
            state,
            out: PathBuf::from(out),
        }),
        (None, None) => None,
        _ => return Err("--screenshot and --out go together".to_owned()),
    };
    if launch_probe.is_some() {
        if mock.is_none() {
            return Err(
                "--launch-probe needs --mock-url and --ticket for an isolated launch".to_owned(),
            );
        }
        if screenshot.is_some() || drive.is_some() {
            return Err("--launch-probe runs alone; drop --screenshot and --drive".to_owned());
        }
    }
    let data_root = match data_root {
        Some(path) => PathBuf::from(path),
        None if env.debug_build && env.real_data != Some("1") => {
            return Err(DEBUG_REFUSAL.to_owned());
        }
        None => platform_data_root(app, env)?,
    };
    Ok(Launch {
        data_root,
        mock,
        platform_state,
        screenshot,
        drive: drive.map(PathBuf::from),
        launch_probe: launch_probe.map(PathBuf::from),
    })
}

pub fn launch_or_exit(app: &AppIdentity) -> Launch {
    crate::marks::mark(crate::marks::MAIN);
    let real_data = std::env::var(REAL_DATA_ENV).ok();
    let home = std::env::var("HOME").ok();
    let xdg_config_home = std::env::var("XDG_CONFIG_HOME").ok();
    let env = Environment {
        debug_build: cfg!(debug_assertions),
        real_data: real_data.as_deref(),
        home: home.as_deref(),
        xdg_config_home: xdg_config_home.as_deref(),
    };
    match parse(app, std::env::args().skip(1), &env) {
        Ok(launch) => launch,
        Err(refusal) => {
            eprintln!("{refusal}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: AppIdentity = AppIdentity {
        title: "Minicode",
        data_folder: "com.minicode.native",
        last_window_quits: true,
        app_owns_titlebar_drag: true,
    };

    fn env(debug_build: bool, real_data: Option<&'static str>) -> Environment<'static> {
        Environment {
            debug_build,
            real_data,
            home: Some("/Users/someone"),
            xdg_config_home: None,
        }
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_debug_build_without_data_root_refuses() {
        assert_eq!(
            parse(&APP, args(&[]), &env(true, None)),
            Err(DEBUG_REFUSAL.to_owned())
        );
        assert_eq!(
            parse(&APP, args(&[]), &env(true, Some("0"))),
            Err(DEBUG_REFUSAL.to_owned())
        );
    }

    #[test]
    fn only_the_owner_variable_lets_a_debug_build_use_the_platform_folder() {
        let launch = parse(&APP, args(&[]), &env(true, Some("1"))).expect("owner run");
        assert!(
            launch.data_root.ends_with("com.minicode.native"),
            "{launch:?}"
        );
        assert!(launch.data_root.starts_with("/Users/someone"), "{launch:?}");
    }

    #[test]
    fn a_given_data_root_wins_and_the_mock_needs_both_flags() {
        let launch = parse(
            &APP,
            args(&[
                "--mock-url",
                "ws://127.0.0.1:5/ws",
                "--ticket",
                "ab",
                "--data-root",
                "/tmp/x",
            ]),
            &env(true, None),
        )
        .expect("parse");
        assert_eq!(launch.data_root, PathBuf::from("/tmp/x"));
        assert_eq!(
            launch.mock,
            Some(MockEndpoint {
                url: "ws://127.0.0.1:5/ws".into(),
                ticket: "ab".into()
            })
        );
        assert!(
            parse(
                &APP,
                args(&["--data-root", "/tmp/x", "--ticket", "ab"]),
                &env(true, None)
            )
            .is_err()
        );
        assert!(parse(&APP, args(&["--data-root", "--ticket"]), &env(true, None)).is_err());
        assert!(
            parse(
                &APP,
                args(&["--data-root", "/tmp/x", "--verbose"]),
                &env(true, None)
            )
            .is_err()
        );
    }

    #[test]
    fn app_flags_pass_through_and_screenshot_needs_out() {
        let launch = parse(
            &APP,
            args(&[
                "--data-root",
                "/tmp/x",
                "--platform-state",
                "offline",
                "--screenshot",
                "minibot-home",
                "--out",
                "/tmp/shot.png",
                "--drive",
                "/tmp/w.json",
            ]),
            &env(true, None),
        )
        .expect("parse");
        assert_eq!(launch.platform_state.as_deref(), Some("offline"));
        assert_eq!(
            launch.screenshot,
            Some(Screenshot {
                state: "minibot-home".into(),
                out: PathBuf::from("/tmp/shot.png"),
                actions: parity_state("minibot-home").expect("state").actions,
            })
        );
        assert_eq!(launch.drive, Some(PathBuf::from("/tmp/w.json")));
        assert_eq!(launch.launch_probe, None);
        assert!(
            parse(
                &APP,
                args(&["--data-root", "/tmp/x", "--screenshot", "s"]),
                &env(true, None)
            )
            .is_err()
        );
        assert!(
            parse(
                &APP,
                args(&["--data-root", "/tmp/x", "--out", "/tmp/a.png"]),
                &env(true, None)
            )
            .is_err()
        );
    }

    #[test]
    fn a_launch_probe_needs_the_mock_and_runs_without_screenshot_or_drive() {
        let mock = [
            "--data-root",
            "/tmp/x",
            "--mock-url",
            "ws://127.0.0.1:5/ws",
            "--ticket",
            "ab",
        ];
        let probe = |extra: &[&str]| {
            let mut list = mock.to_vec();
            list.extend_from_slice(extra);
            parse(&APP, args(&list), &env(false, None))
        };
        assert_eq!(
            probe(&["--launch-probe", "/tmp/marks.json"])
                .expect("an isolated probe")
                .launch_probe,
            Some(PathBuf::from("/tmp/marks.json"))
        );
        assert_eq!(
            parse(
                &APP,
                args(&["--launch-probe", "/tmp/marks.json"]),
                &env(false, None)
            ),
            Err("--launch-probe needs --mock-url and --ticket for an isolated launch".to_owned())
        );
        assert_eq!(
            probe(&[
                "--launch-probe",
                "/tmp/marks.json",
                "--drive",
                "/tmp/w.json"
            ]),
            Err("--launch-probe runs alone; drop --screenshot and --drive".to_owned())
        );
    }
}
