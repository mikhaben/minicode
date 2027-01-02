# Jobs, machine health, remote agents and simulators

Minicode owns one job queue per machine. Local jobs run as leases under `minicode-cli`, so the caller's environment, terminal and sandbox apply. Remote jobs, remote subagents and remote iOS simulators run on another connected machine over the existing SSH bridge when both that machine and the project allow them.

## Where the code lives

- Wire types and methods: `backend/crates/core/protocol/src/jobs.rs` (`jobs-v1` capability), `backend/crates/core/protocol/src/devices.rs`, `backend/crates/core/protocol/src/remote_agents.rs` (`remote-agents-v1` capability)
- Queue, store, snapshots, workspaces, log, files, origin, runner and simulators: `backend/crates/features/jobs/`, `backend/crates/features/jobs/src/devices.rs`, `backend/crates/features/jobs/src/devices/{lifecycle,tool}.rs`
- Remote subagents (links, outbox, checkouts, change return, origin and runner): `backend/crates/workflows/remote-agents/`
- Daemon ports and adapters: `backend/server/src/daemon/adapters/jobs.rs`, `backend/server/src/daemon/adapters/remote_agents.rs`, `backend/server/src/daemon/adapters/machines.rs`
- CLI entry points: `backend/server/src/agent_cli/jobs.rs`, `backend/server/src/agent_cli/jobs/{commands,connect,output,remote}.rs`, `backend/server/src/agent_cli/devices.rs`, `backend/crates/core/platform/src/process/{held,relay}.rs`
- Machine health actions (`machines list`, `machines status`): `backend/crates/workflows/agents/src/machines.rs`
- Desktop Jobs, Overview Jobs tab, device preview and Machines settings: `desktop/apps/minicode/src/jobs/`, `desktop/apps/minicode/src/session_view/jobs.rs`, `desktop/apps/minicode/src/overview/jobs.rs`, `desktop/apps/minicode/src/jobs/device.rs`, `desktop/apps/minicode/src/settings/machines/jobs.rs`
- Phone Jobs screen and shared helpers: `packages/core/src/jobs.ts`, `packages/client/src/jobs.ts`, `mobile/minicode-mobile/src/screens/JobsPage.tsx`, `mobile/minicode-mobile/src/features/jobs/`, `mobile/minicode-mobile/src/data/jobs.ts`
- Phone chat jobs pill and sheet: `mobile/minicode-mobile/src/chat/AgentBubble.tsx`, `mobile/minicode-mobile/src/sheets/JobsSheet.tsx`
- Battery and idle-sleep assertions: `backend/crates/core/platform/src/power.rs`

## Desktop Jobs

- Open Jobs in the rail, below Search until you [move it](sessions.md#sub-features), or search for a job in Spotlight. Filter by machine to see its slots and queue. The sidebar is one list without group headers: running jobs first, then waiting jobs in queue order, then finished jobs, newest first. A stopped job has a gray mark.
- Scroll down to see the daemon's retained finished jobs. The daemon keeps the latest 200 finished jobs per machine once acknowledged and delivered, and keeps pending records until those steps finish. Jobs has no separate archive or retention setting.
- A conversation's Overview has a Jobs tab when the conversation or its subagents have jobs. It uses the same rows and order as the Jobs page; a row's tooltip also names the subagent that started the job. Select a row to open the Jobs page with that job selected, on the machine that owns it. Finished jobs stay while the daemon still reports them among the machine's 30 most recent.
- While any of these jobs runs or waits, the Overview pill shows a blue Jobs icon, the active count in blue and the total, such as `2/11`, and its running border, as it does for agents. With none active it shows only the total.
- The tab includes descendants on the session's machine and remote children whose machines are directly connected. It matches each remote child by machine and session ID. Agent status stays in Agents, and checkout controls remain on the Jobs page.
- Stop and Unqueue appear on hover or keyboard focus. Unqueue sends a stop request even if the job starts while the request is in flight. The daemon's result determines whether the job was removed from the queue, is stopping, or already finished.
- Job details link to the source session and use its usual Copy session ID action. The inspector shows the machine, job timing, folder, and available outcome, lock, and commit information. Captured local and remote output can be searched or copied. Jobs without captured local output point to the source session or terminal.

## Phone Jobs page

- Open a machine and tap Jobs for every job on it, in the same rows, order and gaps as the [chat's jobs sheet](#phone-chat-jobs). A job sent to another machine names that machine in gray. Remote agents and their checkout controls follow the list.
- The machine's own page shows its job slots with the queue length, its battery, and the slots of machines connected to it, while it is connected. A machine without a battery has no Battery row.

## Phone chat jobs

- A chat whose session or subagents have jobs floats a Jobs pill beside its Agents pill. The corner badge is the total in gray. While jobs run or wait, the icon turns blue with the active count beside it. The Agents pill counts the same way.
- Tap the pill for the jobs sheet: the same jobs and order as the desktop Overview tab, with a gap between running, waiting and finished jobs, each with its title, the subagent that started it in gray, which shortens first, and a status dot always at the right: blue working, green passed, red failed, gray stopped or offline. A waiting job shows its place in the queue, like `#12`, in gray instead of the dot. Tap a row to open the job's page, which has Stop.
- Jobs of remote subagents appear when their machine is paired with the phone.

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
- Job logs rotate across two 32 MiB segments; `minicode-cli jobs logs <id> --tail 40` caps output at 16 KiB. Origin advances saved remote log offsets only over contiguous persisted bytes and reopens from the last persisted offset on append failure or gap; runner finishes or cancels its log writer before EOF and records any gap warning in the job result. Remote CLI reconnect and subscription waits stay bounded by active stop and post-end log deadlines.
- Staged remote uploads require a verified runner reply for completion and fail fast through fatal-transfer cleanup if a part ends early; runner upload idle timers refresh only when committed bytes advance or verify.
- When the caller connects a local job's stdout or stderr to a pipe, that output is copied to the job log, so the Jobs screens and `minicode-cli jobs logs` can show it. Any other destination, such as a terminal, a regular file, a socket or `/dev/null`, goes to the command unchanged and is not recorded, so a redirected file stays seekable and reports its own write errors. A finished job with nothing recorded shows "No output captured." on the phone.
- The caller still gets the same bytes on the same stream. `minicode-cli jobs run` starts one relay process per captured stream, or a single one when stdout and stderr are the same pipe, which keeps their order. The relay runs in its own process group and outlives the CLI, so Ctrl-C or a killed CLI does not break the command's output, and a background process the command left behind can still write to the caller.
- The CLI sends output to the daemon with `jobs.log.append` and buffers up to 8 MiB. If the log falls further behind, the oldest waiting bytes are dropped and a line in the log says how many are missing. After the command ends, the CLI waits up to 5 s for the last bytes, then says on stderr if the log is short. If a connection drops while the job remains running, the CLI can resend the pending chunk without storing it twice. A daemon restart can end a session-owned job as lost.
- Local job wrappers track the live descendant tree while the root runs and clean up surviving descendants on interrupted exits including process-group `SIGINT`.
- `--collect <glob>` copies regular files inside the workspace before releasing the slot, up to `job_files_bytes` (256 MiB) and `job_files_count` (20,000), refusing links, devices and secrets.
- Detached remote jobs (`--detach`) return `{jobId}` immediately and deliver one `JobSender` outcome message (title, machine, outcome, commit, duration; no log or command line) to the starting session unless archived or deleted.
- When the user stops a job or removes it from the queue, the session that ran it gets one `JobSender` message saying so. It says whether the job had started, and for how long it ran. This covers local jobs and attached and detached remote jobs, and a detached job still sends only one message. Stops by an agent, `--timeout`, `--max-wait` or the battery floor send nothing extra, and neither does a stop that arrives after the command has finished by itself. If a job's result is lost after the user asked to stop it, the message says that. The daemon saves each owed message with the job, retries a failed delivery, and resumes after a restart. An idle session starts a turn for the message, a running turn is steered, and an archived or deleted session gets nothing. Code: `backend/crates/features/jobs/src/service/notice.rs`.
- Remote subagents (`sessions start --on <machine>`) require a `full-access` caller allowed to start children, project consent for that machine, and `agents.acceptRemote` enabled on the runner (off by default). Only `on`, `prompt`, `name`, `harness`, `model`, `effort` and `modelSettings` are accepted with `--on`.
- Each runner enforces `agents.remoteLimit` (1..=8, default 1) on every turn and caps linked worktrees at `remote_agent_checkouts` (3) per project under `<data>/agents/checkouts/<workspaceKey>/<slot>`. Remote children inherit access, run with `agentMode: Off` and `remote_child: true`, and count toward the origin's 20 live children and depth 3 limits.
- When a remote child's turn settles, the runner snapshots its worktree, validates every commit since start against secret and machine-local rules and `job_bundle_bytes`, and the origin fetches the bundle into `mc/<machine>/<short id>` without touching HEAD, index or working files. The outcome names the branch, start commit, changed file count and takeover command (`git diff --binary <start>..<branch> | git apply` for dirty starts, or `git merge`/`git cherry-pick` for clean starts).
- Freeing a remote worktree requires its latest work to be returned with no process left, or an explicit user `sessions archive --force` / discard (refused for agents). Completed discards persist their release result on the runner tombstone and replay it without re-running destructive Git cleanup; cleanup checks every Git command and retains dirty worktrees for a new user decision if interrupted. Slot reuse freezes the old session with `checkout_released` and re-checks activity and unreturned changes before replacing the slot, undoing the freeze if either changed. Children with unreturned work are kept out of auto-archive.

## Simulators (`minicode-cli devices`)

- Commands (fixed action list with checked arguments; never passes arbitrary tool flags):
  - `minicode-cli devices list [--on <machine>]`
  - `minicode-cli devices open [--on <machine>] --id <udid>` (reuses an existing simulator; never creates one; reopening the same UDID by the same session returns the existing lease)
  - `minicode-cli devices launch --device <handle> --app <bundleId> [--relaunch]` (runs `agent-device open <bundleId>` before tree or input; 5 min timeout for first-run XCTest build)
  - `minicode-cli devices screenshot --device <handle> [--out <path>]` (uses `xcrun simctl io <udid> screenshot --type=png`, always writes a PNG file and returns path and size)
  - `minicode-cli devices tap|press|type|swipe|tree --device <handle> ...`
  - `minicode-cli devices install --device <handle> --job <jobId> --path <collected path>` (installs strictly from the runner's stored collected files of `<jobId>` via `simctl install`, never the workspace; pairs with `jobs run --on <machine> --collect <glob> --keep-remote`)
  - `minicode-cli devices close --device <handle>`
- Consents: remote simulator control requires `simulators.acceptRemote` enabled on the runner (off by default; toggle in **Settings → Connections**), a `full-access` session, and project permission for that machine. Full-access and project permission are re-checked on every agent action; `close` stays allowed even if consent or the switch is later turned off.
- Exclusivity and release: one simulator is open per runner at a time (`device_held` names the holder); it takes no job slot so the holder can run builds concurrently. A lease releases on `close`, when the owning session is archived or deleted (idle sessions between turns keep it), after 30 minutes of owner inactivity (UI screenshots do not extend inactivity), or when the runner daemon starts. Release shuts the simulator down only after affirmative proof that `open` booted it; an interrupted or timed-out boot releases its lease and reports uncertainty without shutting the simulator down.
- Tool installation: `agent-device` must be installed on the machine that runs simulators; Minicode does not install it and resolves it from the user's login-shell `PATH` with `AGENT_DEVICE_NO_UPDATE_NOTIFIER=1` and a private `AGENT_DEVICE_STATE_DIR` (`0700`) under `<data>/jobs/agent-device-state`.
- Desktop preview (`desktop/apps/minicode/src/jobs/device.rs`): shows the open device's latest screenshot in the Jobs sidebar when its machine is in scope and in its holding session's job details, polling 2 s after each screenshot completes (never overlapping) and stopping when hidden.

## Using a remote subagent

- Use a remote child for a self-contained task that runs its own builds on the other machine.
- Run `minicode-cli machines list` and then `minicode-cli machines status --name <machine>` first to confirm ready harnesses, active child count and limit, and free disk space.
- Name in the brief what the child must verify on that machine, and take over its work with the exact Git command its outcome reports.

## Setting up another machine to run remote jobs and subagents

These steps set up another Mac. A Linux server needs the project's build tools, SSH access with a key and the [Linux build tools](../../DEV.md#set-up-linux-machines) on this Mac. Prepare the machine before sending builds to it:

1. **System and toolchain**: install a supported macOS release and matching Xcode version, open Xcode once to finish component setup, and install the project's build tools (Rust/Cargo, Node/pnpm, or whatever the project runs).
2. **Remote Login with an SSH key**: enable System Settings → General → Sharing → Remote Login, and authorize an SSH key from this Mac (`~/.ssh/authorized_keys`). Agents cannot type a password for SSH.
3. **Power and session**: keep a user account logged in on the other Mac, keep it on power with the lid open (or configured to stay awake on power), and leave at least 25 GiB of free disk space for the runner's reserve and warm workspaces.
4. **Connect the machine**: in Minicode on this Mac, open **Settings → Connections** and choose **Add a machine** to connect over SSH.
5. **Let agents use it**: when the setup finishes, the window asks "Let agents on this Mac use it?". **Yes** turns on **Accept jobs** and **Accept agents** there and allows every project this Mac has at that moment. **No**, or closing the window, changes nothing. To change it later, or to allow a project added afterwards:
   - Select the other machine in **Settings → Connections** and turn on **Accept jobs** (and set **Slots**, typically `1` on a 16 GiB Mac). For remote subagents, also turn on **Accept agents** and set the **Agent limit** (default `1`).
   - Install and sign in to each coding-agent harness on that machine yourself. Minicode copies no login, skill or setting; a remote child uses that machine's own environment.
   - Under **Allowed projects**, turn on each project that may send jobs to that machine. Allowing a project sends that repository's full committed Git history to the other machine's mirror (`<data>/jobs/repos/<key>.git`), whatever it contains.
6. **Machine-only files**: if a build needs a file that stays off Git on that machine (such as a `.env`), place it in `<data>/jobs/local-files/<workspaceKey>/` on the other Mac. The runner copies those files into the warm workspace before each job, so `--fresh` and workspace cleanup preserve them.
