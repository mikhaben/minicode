# Jobs, machine health, remote agents and simulators

Minicode owns one job queue per machine. Local jobs run as leases under `minicode-cli`, so the caller's environment, terminal and sandbox apply. Remote jobs, remote subagents and remote iOS simulators run on connected machines over the existing SSH bridge when both the runner and the project allow them.

## Where the code lives

- Wire types and methods: `backend/crates/core/protocol/src/jobs.rs` (`jobs-v1` capability)
- Queue, store, battery and recovery: `backend/crates/features/jobs/`
- Daemon ports and adapters: `backend/server/src/daemon/adapters/jobs.rs`, `backend/server/src/daemon/adapters/machines.rs`
- CLI entry points: `backend/server/src/agent_cli/jobs.rs`, `backend/crates/core/platform/src/process/held.rs`
- Machine health actions (`machines list`, `machines status`): `backend/crates/workflows/agents/src/machines.rs`
- Battery and idle-sleep assertions: `backend/crates/core/platform/src/power.rs`

## Rules and limits

- Slots default to one per 12 GiB of memory (clamped to 1..=3). `jobs.slots` overrides them from 0 (paused) to 16.
- Admission is oldest `seq` first. A waiter blocked on a named lock closes all of its requested locks to later waiters so multi-lock jobs cannot starve.
- Minicode gates use `--lock minicode-gate` so a second gate waits in the queue without holding a slot.
- `jobs.battery` sets `start` and `stop` floors in one write (`stop <= start`). An unreadable battery blocks admission and continues an already-running job with one warning.
- `MINICODE_JOB_ID` enables nested local runs without taking a second slot; nested `--lock` is refused (`nested_lock`). The daemon strips `MINICODE_JOB_ID` from harnesses it starts.
- Sessions with waiting or running jobs stay exempt from idle parking until their jobs end.
- Session secrets are renewed for each harness process and revoked when the process drops. `jobs.*` accepts a live process secret; `agent.call` still requires an active turn.
