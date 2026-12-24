mod access;
mod approvals;
mod apps;
mod delivery;
mod devices;
mod discarded;
mod dot;
mod events;
mod fallback;
mod folders;
mod forges;
mod options;
mod reminders;
mod routing;
mod run_turns;
mod shutdown;
mod status;
mod targets;
mod worktrees;

pub(crate) use targets::DIRECT;

fn half_an_hour_from_now() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    (now.as_secs() / 60 + 30) % 60
}
