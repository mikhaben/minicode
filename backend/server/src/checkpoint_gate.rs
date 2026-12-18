use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

use minicode_harness::api::GATE_BUDGET;
use serde_json::{Value, json};

pub const NAME: &str = "checkpoint-gate";

pub fn main(args: Vec<OsString>) -> ExitCode {
    let phase = args
        .iter()
        .position(|arg| arg == "--phase")
        .and_then(|at| args.get(at + 1))
        .and_then(|phase| phase.to_str())
        .unwrap_or_default()
        .to_owned();
    let _ = forward(&phase);
    ExitCode::SUCCESS
}

fn forward(phase: &str) -> std::io::Result<()> {
    let Some(socket) = std::env::var_os("MINICODE_GATE_SOCKET").map(PathBuf::from) else {
        return Ok(());
    };
    let token = std::fs::read_to_string(socket.with_extension("token"))?;
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let input: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let mut request = json!({"token": token.trim(), "phase": phase, "input": input}).to_string();
    request.push('\n');
    let mut stream = UnixStream::connect(&socket)?;
    stream.set_write_timeout(Some(GATE_BUDGET))?;
    stream.set_read_timeout(Some(GATE_BUDGET))?;
    stream.write_all(request.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(())
}
