use std::io::Read;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

pub(crate) const RUN_ENV: &str = "MINICODE_TEST_RUN";

const SETTLE: Duration = Duration::from_secs(5);

const POLL: Duration = Duration::from_millis(100);

pub(crate) fn run_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut bytes))
        .context("reading /dev/urandom")?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

pub(crate) fn check(run_id: &str) -> Result<bool> {
    let needle = format!("{RUN_ENV}={run_id}");
    let deadline = Instant::now() + SETTLE;
    loop {
        let orphans = scan(&needle)?;
        if orphans.is_empty() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            for (pid, command) in orphans {
                println!("orphans: {pid} {command}");
            }
            return Ok(false);
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(target_os = "macos")]
fn scan(needle: &str) -> Result<Vec<(u32, String)>> {
    let listing = std::process::Command::new("/bin/ps")
        .args(["-axEww", "-o", "pid=,command="])
        .output()
        .context("running /bin/ps")?;
    let mut found = Vec::new();
    for line in String::from_utf8_lossy(&listing.stdout).lines() {
        let mut words = line.split_whitespace();
        let Some(pid) = words.next().and_then(|pid| pid.parse::<u32>().ok()) else {
            continue;
        };
        if words.any(|word| word == needle) {
            found.push((pid, command_of(pid)));
        }
    }
    Ok(found)
}

#[cfg(target_os = "macos")]
fn command_of(pid: u32) -> String {
    std::process::Command::new("/bin/ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .ok()
        .filter(|command| !command.is_empty())
        .unwrap_or_else(|| "?".to_owned())
}

#[cfg(target_os = "linux")]
fn scan(needle: &str) -> Result<Vec<(u32, String)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").context("reading /proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let Ok(environ) = std::fs::read(entry.path().join("environ")) else {
            continue;
        };
        if !environ
            .split(|byte| *byte == 0)
            .any(|var| var == needle.as_bytes())
        {
            continue;
        }
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let command = cmdline
            .split(|byte| *byte == 0)
            .filter(|word| !word.is_empty())
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        found.push((pid, command));
    }
    Ok(found)
}
