# Jobs, machine health, remote agents and simulators

Minicode owns one job queue per machine. Local jobs run as leases under `minicode-cli`, so the caller's environment, terminal and sandbox apply. Remote jobs, remote subagents and remote iOS simulators run on another connected machine over the existing SSH bridge when both that machine and the project allow them.

## Where the code lives

- Wire types and methods: `backend/crates/core/protocol/src/jobs.rs` (`jobs-v1` capability), `backend/crates/core/protocol/src/remote_agents.rs` (`remote-agents-v1` capability)
- Queue, store, snapshots, workspaces, log, files, origin and runner: `backend/crates/features/jobs/`
- Remote subagents (links, outbox, checkouts, change return, origin and runner): `backend/crates/workflows/remote-agents/`
- Daemon ports and adapters: `backend/server/src/daemon/adapters/jobs.rs`, `backend/server/src/daemon/adapters/remote_agents.rs`, `backend/server/src/daemon/adapters/machines.rs`
- CLI entry points: `backend/server/src/agent_cli/jobs.rs`, `backend/server/src/agent_cli/jobs/{commands,connect,remote}.rs`, `backend/crates/core/platform/src/process/held.rs`
- Machine health actions (`machines list`, `machines status`): `backend/crates/workflows/agents/src/machines.rs`
- Settings controls on the Machines page: `desktop/apps/minicode/src/settings/machines/jobs.rs`
- Battery and idle-sleep assertions: `backend/crates/core/platform/src/power.rs`

## Rules and limits

- Slots default to one per 12 GiB of memory (clamped to 1..=3). `jobs.slots` overrides them from 0 (paused) to 16.
- Admission is oldest `seq` first. A waiter blocked on a named lock closes all of its requested locks to later waiters so multi-lock jobs cannot starve.
- Minicode gates use `--lock minicode-gate` so a second gate waits in the queue without holding a slot.
- `jobs.battery` sets `start` and `stop` floors in one write (`stop <= start`). Charging does not bypass either floor. An unreadable battery blocks admission and continues an already-running job with one warning.
- `MINICODE_JOB_ID` enables nested local runs without taking a second slot; nested `--lock` is refused (`nested_lock`). The daemon strips `MINICODE_JOB_ID` from harnesses it starts.
- Sessions with waiting or running jobs stay exempt from idle parking until their jobs end.
- Session secrets are renewed for each harness process and revoked when the process drops. `jobs.*` accepts a live process secret; `agent.call` still requires an active turn.
- Remote jobs require a live session in `full-access` mode, a connected machine advertising `jobs-v1` with `jobs.acceptRemote` enabled, and the calling project allowed for that machine in `jobs.project.set`.
- Runner transfer methods (`jobs.source.have`, `jobs.start`, `jobs.source.put`, `jobs.ack`) accept only a bridged daemon connection with an explicit app and no grant.
- Snapshots use a temporary Git index and deterministic `commit-tree` without touching HEAD, branches or the working index. Staged or unstaged secrets (`.env*` except `.env.example`, `*.pem`, `*.p12`, `*.key`, `*.mobileprovision`, `id_rsa*`, `id_ed25519*`, `credentials*.json`, `google-services*.json`), submodules, Git LFS pointers and bundles over `job_bundle_bytes` (1 GiB) are refused.
- Remote arguments rewrite checkout and `--include` paths to the runner workspace, allow system prefixes (`/bin`, `/sbin`, `/usr`, `/opt/homebrew`, `/System`, `/Library/Developer`, `/Applications`, `/dev`), and refuse other local paths (`local_paths`). `--env NAME` forwards only named non-secret variables; `--inline-env` without `--env` fails with `env_not_sent`.
- Runner logs rotate across two 32 MiB segments; `minicode-cli jobs logs <id> --tail 40` caps output at 16 KiB.
- `--collect <glob>` copies regular files inside the workspace before releasing the slot, up to `job_files_bytes` (256 MiB) and `job_files_count` (20,000), refusing links, devices and secrets.
- Detached remote jobs (`--detach`) return `{jobId}` immediately and deliver one `JobSender` outcome message (title, machine, outcome, commit, duration; no log or command line) to the starting session unless archived or deleted.
- Remote subagents (`sessions start --on <machine>`) require a `full-access` caller allowed to start children, project consent for that machine, and `agents.acceptRemote` enabled on the runner (off by default). Only `on`, `prompt`, `name`, `harness`, `model`, `effort` and `modelSettings` are accepted with `--on`.
- Each runner enforces `agents.remoteLimit` (1..=8, default 1) on every turn and caps linked worktrees at `remote_agent_checkouts` (3) per project under `<data>/agents/checkouts/<workspaceKey>/<slot>`. Remote children inherit access, run with `agentMode: Off` and `remote_child: true`, and count toward the origin's 20 live children and depth 3 limits.
- When a remote child's turn settles, the runner snapshots its worktree, validates every commit since start against secret and machine-local rules and `job_bundle_bytes`, and the origin fetches the bundle into `mc/<machine>/<short id>` without touching HEAD, index or working files. The outcome names the branch, start commit, changed file count and takeover command (`git diff --binary <start>..<branch> | git apply` for dirty starts, or `git merge`/`git cherry-pick` for clean starts).
- Freeing a remote worktree requires its latest work to be returned with no process left, or an explicit user `sessions archive --force` (refused for agents). Children with unreturned work are kept out of auto-archive; reused worktrees mark the old session `checkout_released`.

## Using a remote subagent

- Use a remote child for a self-contained task that runs its own builds on the other machine.
- Check `minicode-cli machines status <name>` first to confirm ready harnesses, active child count and limit, and free disk space.
- Name in the brief what the child must verify on that machine, and take over its work with the exact Git command its outcome reports.

## Setting up another Mac to run remote jobs and subagents

Prepare the other Mac before sending builds to it:

1. **System and toolchain**: install a supported macOS release and matching Xcode version, open Xcode once to finish component setup, and install the project's build tools (Rust/Cargo, Node/pnpm, or whatever the project runs).
2. **Remote Login with an SSH key**: enable System Settings → General → Sharing → Remote Login, and authorize an SSH key from this Mac (`~/.ssh/authorized_keys`). Agents cannot type a password for SSH.
3. **Power and session**: keep a user account logged in on the other Mac, keep it on power with the lid open (or configured to stay awake on power), and leave at least 25 GiB of free disk space for the runner's reserve and warm workspaces.
4. **Connect the machine**: in Minicode on this Mac, open **Settings → Connections** and choose **Add a machine** to connect over SSH.
5. **Enable the two consents**:
   - Select the other machine in **Settings → Connections** and turn on **Accept jobs** (and set **Slots**, typically `1` on a 16 GiB Mac). For remote subagents, also turn on **Accept agents** and set the **Agent limit** (default `1`).
   - Install and sign in to each coding-agent harness on that machine yourself. Minicode copies no login, skill or setting; a remote child uses that machine's own environment.
   - Under **Allowed projects**, turn on each project that may send jobs to that machine. Allowing a project sends that repository's full committed Git history to the other machine's mirror (`<data>/jobs/repos/<key>.git`), whatever it contains.
6. **Machine-only files**: if a build needs a file that stays off Git on that machine (such as a `.env`), place it in `<data>/jobs/local-files/<workspaceKey>/` on the other Mac. The runner copies those files into the warm workspace before each job, so `--fresh` and workspace cleanup preserve them.
