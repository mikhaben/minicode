#![allow(
    clippy::print_stdout,
    reason = "the tests read status lines from stdout"
)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod service;

use self::service::{service_manager, service_payload};

fn main() -> ExitCode {
    let mut argv = std::env::args_os();
    let invoked = argv.next();
    let args: Vec<OsString> = argv.collect();
    let file_name = invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name());
    if file_name == Some(std::ffi::OsStr::new("tailscale")) {
        tailscale(&args);
    }
    if let Some(tool) = file_name
        .and_then(|name| name.to_str())
        .filter(|name| ["launchctl", "systemctl", "loginctl"].contains(name))
    {
        service_manager(tool, &args);
    }
    if file_name == Some(std::ffi::OsStr::new("gh"))
        && args.first().is_some_and(|arg| arg == "release")
        && args.get(1).is_some_and(|arg| arg == "download")
    {
        release_download(&args);
    }
    if let Some((first, rest)) = args.split_first()
        && first == "service-payload"
    {
        service_payload(rest);
    }
    minicode_testkit::fake_bin::run_fake(invoked.as_deref(), &args)
}

fn release_download(args: &[OsString]) -> ! {
    use std::io::Write;
    assert!(
        minicode_kernel::testing::test_mode(),
        "fake gh requires test mode"
    );
    let arg = |flag: &str| -> PathBuf {
        PathBuf::from(
            args.get(
                args.iter()
                    .position(|arg| arg == flag)
                    .expect("download flag")
                    + 1,
            )
            .expect("download flag value"),
        )
    };
    let directory = arg("--dir");
    minicode_kernel::testing::require_contained(&directory).expect("isolated download directory");
    let source =
        PathBuf::from(std::env::var_os("MINICODE_FAKE_RELEASE_FILE").expect("release file"));
    minicode_kernel::testing::require_contained(&source).expect("isolated release source");
    let log = PathBuf::from(std::env::var_os("MINICODE_FAKE_RELEASE_LOG").expect("release log"));
    minicode_kernel::testing::require_contained(&log).expect("isolated release log");
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .expect("release log");
    writeln!(
        calls,
        "{}",
        serde_json::to_string(
            &args
                .iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
        )
        .expect("download args")
    )
    .expect("record download");
    std::fs::copy(source, directory.join(arg("--pattern"))).expect("fake release download");
    if let Some(socket) = std::env::var_os("MINICODE_FAKE_RELEASE_SOCKET") {
        use std::io::Read;
        let socket = PathBuf::from(socket);
        minicode_kernel::testing::require_contained(&socket).expect("isolated release socket");
        let mut stream = std::os::unix::net::UnixStream::connect(socket).expect("release signal");
        stream.write_all(b"ready\n").expect("release ready");
        let mut release = [0];
        stream.read_exact(&mut release).expect("release wait");
    }
    if let Ok(stderr) = std::env::var("MINICODE_FAKE_RELEASE_STDERR") {
        eprint!("{stderr}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn tailscale(args: &[OsString]) -> ! {
    use std::io::Write;
    assert!(
        minicode_kernel::testing::test_mode(),
        "fake tailscale requires test mode"
    );
    let cwd = std::env::current_dir().expect("fake tailscale cwd");
    minicode_kernel::testing::require_contained(&cwd).expect("isolated tailscale cwd");
    let args: Vec<_> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join("tailscale-calls.jsonl"))
        .expect("tailscale calls");
    writeln!(
        calls,
        "{}",
        serde_json::to_string(&args).expect("tailscale args")
    )
    .expect("record tailscale call");
    let config: serde_json::Value = serde_json::from_str(
        &std::env::var("MINICODE_FAKE_TAILSCALE").expect("tailscale scenario"),
    )
    .expect("tailscale scenario JSON");
    let command = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["status", "--json"] => "status",
        ["serve", "status", "--json"] => "serveStatus",
        ["serve", "--bg", "--https=443", _] => "serve",
        _ => panic!("unexpected fake tailscale args: {args:?}"),
    };
    if config["failCommand"] == command {
        eprint!("{}", config["stderr"].as_str().expect("failure stderr"));
        std::process::exit(1);
    }
    if config["macApp"] == true && std::env::var("TAILSCALE_BE_CLI").as_deref() != Ok("1") {
        println!(
            "The Tailscale GUI failed to start: The operation couldn’t be completed. (Tailscale.CLIError error 3.)"
        );
        std::process::exit(0);
    }
    if command != "serve" {
        let mut reply = match &config[command] {
            serde_json::Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        if reply.contains("{port}") {
            let endpoint = cwd.join("data/server/endpoint.json");
            minicode_kernel::testing::require_contained(&endpoint).expect("isolated endpoint");
            let endpoint: serde_json::Value =
                serde_json::from_slice(&std::fs::read(endpoint).expect("endpoint bytes"))
                    .expect("endpoint JSON");
            reply = reply.replace("{port}", &endpoint["port"].to_string());
        }
        println!("{reply}");
    }
    std::process::exit(0)
}
