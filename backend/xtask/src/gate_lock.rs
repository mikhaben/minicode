use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const LOCK_ENV: &str = "MINICODE_GATE_LOCK";
pub(crate) const HOLDER_ENV: &str = "MINICODE_GATE_LOCK_HOLDER";
pub(crate) const POLL: Duration = Duration::from_secs(1);

#[derive(Serialize, Deserialize)]
struct Holder {
    gate: String,
    worktree: String,
    pid: u32,
    since: String,
}

impl Holder {
    fn describe(&self) -> String {
        format!(
            "the {} gate in {} (pid {}, since {})",
            self.gate, self.worktree, self.pid, self.since
        )
    }
}

pub(crate) struct GateLock {
    path: PathBuf,
    record: Option<String>,
    holder: u32,
}

impl GateLock {
    pub(crate) fn holder(&self) -> u32 {
        self.holder
    }
}

impl Drop for GateLock {
    fn drop(&mut self) {
        if let Some(record) = &self.record
            && fs::read_to_string(&self.path).is_ok_and(|text| &text == record)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn lock_path(configured: Option<OsString>, tmpdir: Option<OsString>) -> PathBuf {
    let set = |value: Option<OsString>| value.filter(|value| !value.is_empty());
    set(configured).map_or_else(
        || PathBuf::from(set(tmpdir).unwrap_or_else(|| "/tmp".into())).join("minicode-gate.lock"),
        PathBuf::from,
    )
}

pub(crate) fn acquire(
    gate: &str,
    path: &Path,
    worktree: &Path,
    holder_env: Option<&str>,
    poll: Duration,
    log: &mut dyn FnMut(&str),
) -> Result<GateLock> {
    let pid = std::process::id();
    let record = serde_json::to_string(&Holder {
        gate: gate.to_owned(),
        worktree: worktree.display().to_string(),
        pid,
        since: jiff::Timestamp::now().to_string(),
    })?;
    let held = |record: String| GateLock {
        path: path.to_owned(),
        record: Some(record),
        holder: pid,
    };
    let mut reported_holder = None;
    let mut reported_claim = None;
    loop {
        if link_exclusive(path, &record)? {
            return Ok(held(record));
        }
        let Some((text, holder)) = read_lock(path)? else {
            continue;
        };
        if holder_env == Some(holder.pid.to_string().as_str()) {
            log(&format!(
                "{gate} gate: runs under {}, which holds the gate lock {}",
                holder.describe(),
                path.display()
            ));
            return Ok(GateLock {
                path: path.to_owned(),
                record: None,
                holder: holder.pid,
            });
        }
        if !process_alive(holder.pid) {
            match take_over(path, &text, &holder, &record)? {
                Takeover::Taken => {
                    log(&format!(
                        "{gate} gate: took over the gate lock {} from {}, which is no longer running",
                        path.display(),
                        holder.describe()
                    ));
                    return Ok(held(record));
                }
                Takeover::ClaimedBy(claim_text, claimer) => {
                    if reported_claim.as_ref() != Some(&claim_text) {
                        log(&format!(
                            "{gate} gate: waiting for {}, which is taking over the gate lock {} from {}",
                            claimer.describe(),
                            path.display(),
                            holder.describe()
                        ));
                        reported_claim = Some(claim_text);
                    }
                }
                Takeover::Moved => {}
            }
        } else if reported_holder.as_ref() != Some(&text) {
            log(&format!(
                "{gate} gate: waiting for {} to finish; gates share one machine and take the lock {} in turn",
                holder.describe(),
                path.display()
            ));
            reported_holder = Some(text);
        }
        std::thread::sleep(poll);
    }
}

enum Takeover {
    Taken,
    ClaimedBy(String, Holder),
    Moved,
}

pub(crate) fn takeover_claim(path: &Path, dead_text: &str) -> PathBuf {
    let digest = hex::encode(Sha256::digest(dead_text.as_bytes()));
    let mut claim = path.as_os_str().to_owned();
    claim.push(format!(".takeover-{}", &digest[..16]));
    PathBuf::from(claim)
}

fn take_over(path: &Path, dead_text: &str, dead: &Holder, record: &str) -> Result<Takeover> {
    let claim = takeover_claim(path, dead_text);
    if !link_exclusive(&claim, record)? {
        return match read_lock(&claim)? {
            Some((claim_text, claimer)) => {
                if !process_alive(claimer.pid)
                    && read_lock(path)?.is_some_and(|(current, _)| current == dead_text)
                {
                    bail!(
                        "gate lock {}: pid {} claimed the takeover from {} and is gone before finishing; delete {} and {} once no gate is running",
                        path.display(),
                        claimer.pid,
                        dead.describe(),
                        claim.display(),
                        path.display()
                    );
                }
                Ok(Takeover::ClaimedBy(claim_text, claimer))
            }
            None => Ok(Takeover::Moved),
        };
    }
    let outcome = replace_dead(path, dead_text, record);
    remove_if_present(&claim)?;
    outcome
}

fn replace_dead(path: &Path, dead_text: &str, record: &str) -> Result<Takeover> {
    if !read_lock(path)?.is_some_and(|(current, _)| current == dead_text) {
        return Ok(Takeover::Moved);
    }
    let file = staged(path, record)?;
    fs::rename(&file, path)
        .with_context(|| format!("replacing the gate lock {}", path.display()))?;
    Ok(Takeover::Taken)
}

fn staged(path: &Path, text: &str) -> Result<PathBuf> {
    let mut file = path.as_os_str().to_owned();
    file.push(format!(".{}.{}", std::process::id(), unique_suffix()));
    let file = PathBuf::from(file);
    fs::write(&file, text).with_context(|| format!("writing {}", file.display()))?;
    Ok(file)
}

fn link_exclusive(path: &Path, text: &str) -> Result<bool> {
    let file = staged(path, text)?;
    let linked = fs::hard_link(&file, path);
    remove_if_present(&file)?;
    match linked {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err).with_context(|| format!("linking {}", path.display())),
    }
}

fn read_lock(path: &Path) -> Result<Option<(String, Holder)>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
    };
    match serde_json::from_str::<Holder>(&text) {
        Ok(holder) => Ok(Some((text, holder))),
        Err(_) => bail!(
            "gate lock {} does not hold a gate record ({:?}); delete it once no gate is running",
            path.display(),
            text.chars().take(200).collect::<String>()
        ),
    }
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => {
            Err(err).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn process_alive(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return false;
    };
    match rustix::process::test_kill_process(pid) {
        Ok(()) => true,
        Err(err) => err == rustix::io::Errno::PERM,
    }
}

fn unique_suffix() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests;
