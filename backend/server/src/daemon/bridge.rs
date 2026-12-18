use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Instant;

use super::cli::{CliError, Place, runtime};
use super::endpoint;
use super::lifecycle::{self, held};
use super::service::{self, BridgeStart};
use super::start::{self, Launch, START_POLL, START_WITHIN};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::{
    BRIDGE_DETACHED_WARNING, BRIDGE_READY_LINE, Namespace, PROTOCOL_GENERATION,
};
use minicode_remote::remote_log::log_tail;

const COPY_BUFFER_BYTES: usize = 8 * 1024;

const DETACHED_EXPLANATION: &str = "; started a detached daemon, which ends with this SSH login \
                                    where the system kills user processes at logout";

pub(crate) fn bridge(place: &Place) -> Result<ExitCode, CliError> {
    if lifecycle::stop_requested(&place.data) {
        let refusal = lifecycle::stopped_refusal(&place.data);
        lifecycle::print_refusal(&refusal);
        return Err(CliError::Failed(refusal.message));
    }
    if held(&place.data.lock())? {
        if endpoint::read(&place.data).is_none() {
            wait_serving(place)?;
        }
        if let Some(record) = endpoint::read(&place.data)
            && record.protocol != PROTOCOL_GENERATION
        {
            let message = format!(
                "the running daemon speaks protocol {}, this bridge protocol \
                 {PROTOCOL_GENERATION}; stop it with `minicode-host stop` and run \
                 `minicode-host service install` from this build",
                record.protocol
            );
            let typed = BackendError::new(ErrorCode::Unsupported, message.clone())
                .with_reason("protocol_mismatch");
            if let Ok(json) = serde_json::to_string(&typed) {
                eprintln!("{json}");
            }
            return Err(CliError::Failed(message));
        }
    } else {
        start_daemon(place)?;
    }
    let to_daemon = connect(place)?;
    let from_daemon = to_daemon
        .try_clone()
        .map_err(|error| CliError::Failed(format!("cannot share the socket: {error}")))?;
    let mut stdout = io::stdout();
    stdout
        .write_all(BRIDGE_READY_LINE)
        .and_then(|()| stdout.flush())
        .map_err(|error| CliError::Failed(format!("cannot write to stdout: {error}")))?;

    let (ended, either_side) = mpsc::channel();
    let upstream = ended.clone();
    std::thread::spawn(move || {
        let _ = pipe(&mut io::stdin().lock(), &mut &to_daemon);
        let _ = upstream.send(());
    });
    std::thread::spawn(move || {
        let _ = pipe(&mut &from_daemon, &mut io::stdout());
        let _ = ended.send(());
    });
    let _ = either_side.recv();
    Ok(ExitCode::SUCCESS)
}

fn start_daemon(place: &Place) -> Result<(), CliError> {
    if place.namespace == Namespace::Prod {
        let runtime = runtime()?;
        let started = runtime
            .block_on(service::bridge_start(place))
            .map_err(|refused| {
                let error = refused.error;
                let reason = error.reason.as_deref().unwrap_or("service_start_failed");
                with_log(
                    place,
                    CliError::Failed(format!("{} ({reason})", error.message)),
                )
            })?;
        match started {
            BridgeStart::Running => return Ok(()),
            BridgeStart::Activated(_service_lock) => return wait_serving(place),
            BridgeStart::Absent => {}
        }
    }
    match start::launch(place) {
        Launch::Serving(_) => {
            eprintln!("{BRIDGE_DETACHED_WARNING}{DETACHED_EXPLANATION}");
            Ok(())
        }
        Launch::Fault(message) | Launch::Failed(message) => {
            Err(with_log(place, CliError::Failed(message)))
        }
    }
}

fn connect(place: &Place) -> Result<UnixStream, CliError> {
    let socket = place.data.socket();
    let deadline = Instant::now() + START_WITHIN;
    loop {
        match UnixStream::connect(&socket) {
            Ok(stream) => return Ok(stream),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(START_POLL);
            }
            Err(error) => {
                return Err(with_log(
                    place,
                    CliError::Failed(format!(
                        "cannot connect to {} within service_start_ms={}: {error}",
                        socket.display(),
                        START_WITHIN.as_millis()
                    )),
                ));
            }
        }
    }
}

fn wait_serving(place: &Place) -> Result<(), CliError> {
    let deadline = Instant::now() + START_WITHIN;
    loop {
        if endpoint::read(&place.data).is_some() && held(&place.data.lock())? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(with_log(
                place,
                CliError::Failed(format!(
                    "the starting daemon didn't serve within {} s \
                     (service_start_ms={}); see {}",
                    START_WITHIN.as_secs(),
                    START_WITHIN.as_millis(),
                    place.data.host_log().display()
                )),
            ));
        }
        std::thread::sleep(START_POLL);
    }
}

fn with_log(place: &Place, error: CliError) -> CliError {
    let path = place.data.host_log();
    let lines = log_tail(&path);
    if !lines.is_empty() {
        eprintln!("the last {} lines of {}:", lines.len(), path.display());
        for line in lines {
            eprintln!("host.log: {line}");
        }
    }
    error
}

fn pipe(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; COPY_BUFFER_BYTES];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        to.write_all(&buffer[..read])?;
        to.flush()?;
    }
}
