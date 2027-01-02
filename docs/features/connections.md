# Connection recovery

Both native desktops ask the local daemon to retry waiting SSH connections when their window
gains focus or becomes visible. On macOS, returning network reachability also asks for a retry.
Paired machines follow network availability and wake signals independently of the local daemon.
A desktop peer link dials first with its device token on the upgrade, skipping the ticket
request; after a direct dial ends before its welcome, whether it failed or a stale-path restart or
an offline report cancelled it, it dials with a ticket, and goes direct again
only once a ticket welcome names `device-upgrade-v1`. Peer connections preserve their remote WS or
WSS origin; WSS uses the same platform certificate verifier as pairing HTTP, with no
certificate-verification bypass.

## Sub-features

- `presentation`: Minicode's session header filters machines with an icon button, highlighted while a machine filter is active. Its new-chat workspace pill contains Run on; existing-session composers have no machine chip. Switching the new-chat machine prefers the same repository, then the same project name, then the first available project. iPhone uses its existing machine picker with the same selection rule.

- `ssh-return` retries waiting automatic SSH connections through the local primary.
- `local-service-state` observes and controls both desktops' shared daemon, including install,
  repair, Start, Stop, Restart and confirmed updates.
- `wake-cleanup` releases signal subscriptions when the last bound window closes.
- `peer-return` parks offline peer dials and resumes them on network return. An open peer is probed
  rather than immediately discarded by an offline report.
- `peer-wake` probes peers on network return, system wake, or the first five-second tick after a
  gap longer than fifteen seconds. A dial at least two seconds old restarts on a short wake.
- `socket-liveness` probes a source or peer after ten seconds without an inbound frame, allowing
  six seconds for any inbound frame. A probe deadline delayed more than three periods by a pause
  grants another full deadline without sending another ping.

## How a user gets there

Minicode's Connections page and MiniBot's local service controls read the shared local controller.
Minicode can install on connect; MiniBot's first local Install and Start is explicit.
Both apps start an installed stopped or failed service on connect when no Stop request is held,
using `service start` without `--clear-stop`.
A connect reads the service status once and, outside the development namespace, asks for its
ticket while that read runs; the ticket is used only when the read leaves the service untouched,
and the controller adopts that read instead of reading again. Minicode starts this connect before
its window opens.

### Local service states

Both pages use the backend's [service-status contract](../../backend/docs/protocol.md#service-status),
not their own files or inferred startup state.

| State | Minicode Connections | MiniBot Machines |
| --- | --- | --- |
| `not_installed` | Install and Start; Repair and Start when damage is reported | Install and Start; Repair and Start when damage is reported |
| `stopped` | Start; Update when a newer candidate exists | Start; Update when a newer candidate exists |
| `starting` | Starting…; no action button, or Restart while `overdue` | Starting…; no action button, or Restart while `overdue` |
| `failed` | Try again with the fault detail; Update for a newer or unordered candidate | Start with the fault detail |
| `running` | Restart and Stop; Update for a newer or unordered candidate | Restart and Stop; Update for a newer or unordered candidate |

While the service is not running, the controller probes every two seconds, even if its connection
never opens. A probe starts a status read only when none is in flight. Link transitions and completed
actions refresh the candidate too. A successful read clears a read error, but does not by itself
dismiss a failed action: its message and Retry remain until another action, a read failure or an
observed state change. Running work makes a newer candidate Update ready; Minicode's action is
Update now. A failed or rolled-back install of the bundled candidate shows Update not installed
with the recorded message and an explicit update action. The sidebar's update button, in both the
expanded rail and the collapsed column, stays after such a failure as Update failed with a red dot
at its top-right corner, and opens Settings → Connections like the other update states.

On Minicode desktop, the busy Updating button, CLI update notices, the sidebar's update button while it updates and the
offline pane's Installing and Updating buttons draw the selected orb style's 2D flat `Updating` orb instead
of a spinner or the download icon. The SSH setup dialog
draws flat `Updating` on the current step, a check (`Updated`) on finished steps and a red cross
(`UpdateFailed`) on the step that failed; `minicode-ui`'s `orb` module owns these states.

Closing the SSH setup dialog, or Settings, leaves the setup running. A top-right notice shows its
current step, offers Stop, and stays with the reason and Retry when it fails. A machine update or
reconnect also continues after its page closes and reports there.

Automatic replacement waits for running work. Update asks for confirmation before interrupting
that work, accepting an unordered build or crossing a signing-identity change. Confirmation can
proceed across that identity change; [macOS installation](../../DEV.md#install-on-macos) explains
the permission cost.
When comparing helper identities, an unreadable identity counts as changed and requires confirmation.
MiniBot treats a running or starting daemon as installed for its controls even when the backend
reports damaged installation metadata.
When another service command holds the lock or the daemon is still starting, an automatic install
over another protocol generation retries the connection instead of showing Backend is a different
version. It connects once the other install or startup finishes. Over its own generation, the app
connects at once without waiting for the install.

### Service record owners

The desktop calls its bundled backend binary for status and actions. It does not write these records.
Paths below are relative to the machine's daemon namespace unless stated otherwise.

| Record | Writer |
| --- | --- |
| `server/lock`, `server/endpoint.json` | The serving daemon holds the lock and publishes the endpoint when its listeners are ready. It removes the endpoint on clean exit. |
| `server/boot.json` | The booting daemon writes its pid, phase and the time it entered that phase before opening the store and starting modules, and removes the record when ready or exiting. |
| `server/stop-request` | Backend lifecycle commands record or explicitly clear the user's shared Stop. |
| `server/fault.json`, `server/starts.json` | The backend records startup refusal and consecutive failed starts; successful startup and explicit recovery clear the applicable failure state. |
| `current/version.json`, `runtime/`, `bin/minicode-host` | The backend installer stages and activates the installed build and writes its launcher. |
| `runtime-good` | A daemon running from `current/` records its runtime once it publishes its endpoint, so the record follows the serving build even when an install was interrupted; the installer records it again after the build answers. A development run from a build folder never writes it. |
| `server/last-install.json` | The backend installer writes the [install outcome](../../backend/docs/protocol.md#the-login-service). |
| `~/.minicode/service.lock` and the login-service unit | Backend service commands own serialization and registration. |

On iPhone, Settings > Machines has a bug icon in its header that copies the machine debug report. A checkmark replaces it for two seconds after a successful copy; no in-page debug row remains. Add a machine sits at the bottom of the page, and each machine's jobs open from that machine's own page. [MachinesPage tests](../../mobile/minicode-mobile/src/screens/MachinesPage.test.tsx) exercise that feedback with a mocked clipboard.

Both phones keep routine dials quiet. The [shared grace](../../packages/core/src/machineConnection.ts) says nothing for the first two seconds of a connect or reconnect, then shows Connecting or Reconnecting; a shown notice stays at least two seconds, even past the open, and the offline warning still comes at ten seconds. During the quiet two seconds a machine row keeps the word it had before the dial: Online, or Offline for a dial that began after an earlier grace ran out. A machine not yet heard from in this run shows no word and a neutral dot until it opens or its notice is due. Resyncing and a saved copy wait the same two seconds and stay the same two. Pairing, reset, sign-in, update, device offline, Disconnected and full-page states show at once.

Both desktops use the same two-second delay and minimum display time through the [native grace](../../desktop/crates/client/src/rules/machine_status.rs). During a quiet dial a machine row shows no word, and a machine not yet heard from in this run shows none either. A notice, once shown, stays at least two seconds on both desktops, for this machine and every other one: displays read `shown_daemon_state`, and the state without that hold is named `unheld_daemon_state` so a screen does not pick it up by mistake.

When Minicode loses a remote machine, its projects and session rows stay in the rail, dimmed. Opening one of those rows shows the offline pane, and nothing that needs the machine works until it returns. The [saved remote lists](../../desktop/apps/minicode/src/workspace/remote_lists.rs) keep the same rows on disk under `cache/remote-lists/<environment id>.json`, or `cache/remote-lists-dev/` in the development namespace, as the peer store does, so a restart while the machine is unreachable draws them too. Minicode batches changes for two seconds and saves them in the background. Windows share a [write index](../../desktop/apps/minicode/src/workspace/remote_lists_index.rs) to skip identical snapshots and serialize saves to the same file. On macOS, large lists can reuse unchanged data from a copy of the previous file. Quitting with an unsaved batch leaves the previous snapshot until the next live update. Removing the machine, or unpairing it, clears the rail in every window and deletes the file at once, and a write that was due or under way does not bring it back; files of machines that went away while the app was closed are deleted once the machine list has loaded and the peer list's last load succeeded, even with no peers. When the machine returns, each list reopens through the [link's per-open params](../../desktop/crates/connection/src/link/reopen.rs), which name the rows the rail holds. A list step that left the link but was dropped with its route before the rail applied it makes that reopen send no `known`, so the full list comes back. They go only to the build that served those rows; for an SSH machine that is its build in the `machines` topic, and with no build there the reopen sends its cursor only. MiniBot desktop resumes its side list the same way. Minicode saves this computer's projects and lists the same way in `.local.json` in that folder, with the daemon's environment id; the sweep and an unreadable file never delete it. At launch they draw before the live lists and are replaced by them, and their rows go out as `known` only when the connected daemon's environment id matches and its build served them.

On iPhone the [floating banner overlay](../../mobile/minicode-mobile/src/ui/ConnectionBanner.tsx) draws connection and sync notices without moving content: slow dials show a pill, and offline, pairing, sign-in or update states show cards, always at the same vertical position directly below the header across Home, Chat and other screens. While Home or an open Chat catches up or quietly refreshes with no floating banner visible, the same small native spinner ([SyncSpinner](../../mobile/minicode-mobile/src/ui/SyncSpinner.tsx)) turns ahead of the project or parent subtitle in [ScopeLabel](../../mobile/minicode-mobile/src/ui/ScopeLabel.tsx) and [ChatHeader](../../mobile/minicode-mobile/src/chat/ChatHeader.tsx), staying still under Reduce Motion and hiding as soon as the screen lands or a floating banner appears; Home's [catch-up rule](../../mobile/minicode-mobile/src/features/home/catchUp.ts) waits for a fresh ping answer and a live list, even after a short background return, then washes changed row statuses. Top-anchored chat bubbles shift below the measured banner overlay while a banner is visible and return once it clears. At most one transient pill shows, and a machine banner takes priority. An offline gateway error says the backend is not running; no answer says the machine cannot be reached and suggests Tailscale at a tailnet address. An empty unreachable page uses the same cause words instead of a floating card. A project, session or pins list that the open machine ended shows a card naming the machine and the cause in words, with Retry, which subscribes it again; a page with no rows to show says it instead. Home with no rows stops loading once every machine that can answer has listed; one that cannot keeps its floating card. A list waiting for its machine, before its token loads at launch or across Disconnect and Connect, reports nothing: the [project streams](../../packages/client/src/projects.ts) publish no failure for `environment_offline` and resume when the machine opens. [failure](../../mobile/minicode-mobile/src/app/failure.ts) words every list failure.

On the MiniBot phone [ConnectionCorner](../../mobile/minibot-mobile/src/live/ConnectionCorner.tsx) draws delayed connecting and resyncing notices, with no completion tick. Warnings use [MachineIsland](../../mobile/minibot-mobile/src/live/MachineIsland.tsx) with their action; warnings hide the casual notice. They float without moving content except in a short conversation, whose first message stays clear of the island. A conversation that can take a queued message keeps its normal composer placeholder and status line while the machine is unreachable. Read only on the status line and Machine offline in the composer show only where nothing can be sent: a machine that needs the user, an archived conversation, or a saved copy of one that cannot take a message. A failed feed shows Conversation unavailable with Retry only where useful; a kept copy waiting for its machine shows no failure card. A chat list the open machine ended shows the island on Chats with Retry, and a line in the side chats sheet, worded by [listFailureCopy](../../packages/minibot/src/copy.ts). [connectionNotices](../../mobile/minibot-mobile/src/live/connectionNotices.ts) and the shared [floatingBanners](../../packages/ui-native/src/floatingBanners.ts) own screen declarations, priority and the resync notice's timing; their source owns animation.

Both phones read their paired machines' tokens from the Keychain at launch, and their machines connect only after that read. The tokens are kept `WHEN_UNLOCKED_THIS_DEVICE_ONLY`, so iOS refuses the read while the phone is locked, as when it starts the app in the background; that refusal shows no error and changes no saved machine. Any other read failure shows on the machine list. Until a read succeeds, returning to the foreground tries again. If a read is already in flight, one retry waits and runs only if that read fails: [loadUntilRead](../../packages/platform-native/src/credentials.ts) owns the retry for Minicode's [App](../../mobile/minicode-mobile/App.tsx) and MiniBot's [connections](../../mobile/minibot-mobile/src/app/connections.ts). Proof: the [credential tests](../../packages/platform-native/src/credentials.test.ts), Minicode's [machine list tests](../../mobile/minicode-mobile/src/data/machineList.test.ts) and MiniBot's [connection tests](../../mobile/minibot-mobile/src/app/connections.test.ts), each with an injected locked read.

Each machine's daemon reports its disk on `backend.status` (`storage`, see the [protocol](../../backend/docs/protocol.md)). Every app shows a notice per connected machine at low (below 25 GiB) and critical (below 2 GiB), worded by the shared [storageNotice](../../packages/core/src/machineStorage.ts) and its Rust twin [storage_notice](../../desktop/crates/client/src/rules/machine_storage.rs), e.g. "1.4 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue." A critical notice cannot be dismissed; a low one is dismissed, in every window, until that machine's daemon boots again. No notice shows at ok, when the level is unknown, or while the machine isn't connected. Minicode desktop stacks them under the connection notices ([machine_states_storage](../../desktop/apps/minicode/src/workspace/machine_states_storage.rs)); MiniBot desktop shows a disk island when no connection island is up ([island](../../desktop/apps/minibot/src/island.rs)); the Minicode phone adds disk cards to its [ConnectionBanner](../../mobile/minicode-mobile/src/ui/ConnectionBanner.tsx); the MiniBot phone subscribes per connected machine in [machineDisks](../../mobile/minibot-mobile/src/live/machineDisks.ts) and shows the island in ConnectionCorner when no connection or failure island is up. Minicode desktop's own saves (saved machine lists, folders, and every device setting: layout widths and toggles, the rail, session order, filters, open tabs, machine names) report a failure as a keyed notice that the next successful save of the same thing clears; a save that failed because this Mac's disk is full logs a line and shows one "This Mac’s disk is full" notice instead, hidden while the local daemon already reports critical.

After a cold launch with no network, both phones draw what each machine last sent: projects, session rows and pins; settings, accounts, usage, model catalogs and the machine description; MiniBot's profile; and composer drafts. [createDiskCaches](../../packages/platform-native/src/diskCaches.ts) keeps lists (64 MiB budget, oldest evicted) and values in the cache directory, one file per machine, and drafts in the documents directory. A burst of saves reaches disk two seconds after its first save, or at once when the app leaves the foreground. The [client helpers](../../packages/client/src/caches.ts) show saved data as stale until the machine answers; a saved list never proves a session gone, and a saved value never enables an action that needs the machine. A project stream resumes with its saved cursor. Disconnect, unpair and every launch delete the data of machines that are not paired, Minicode's drafts in memory included; a launch that cannot read the paired-machine list deletes nothing. The [disk cache tests](../../packages/platform-native/src/diskCaches.test.ts) cover damaged files, torn writes, the budget and machine isolation; the [Minicode offline tests](../../mobile/minicode-mobile/src/chat/offline.test.tsx), [draft tests](../../mobile/minicode-mobile/src/chat/drafts.test.tsx) and [MiniBot cache tests](../../mobile/minibot-mobile/src/app/source.cache.test.tsx) relaunch over a fake file system and an unreachable synthetic machine.

A message sent to an existing conversation while its machine connects, reconnects, or catches up with a retained conversation becomes a queued send. So does one sent while an open socket waits for the answer to a check, as after a return from the background, and one sent while an earlier message to the same conversation is still queued, held or on its way, so a later message never overtakes it. [queuedSends](../../packages/client/src/queuedSends.ts) saves it as one file in the documents directory before the chat shows it as the user's message, marked queued, with Cancel. When the machine opens, a conversation's first queued message is sent only if the fresh session list shows the run id and status it saw when queued; the messages queued behind it, including any added while it is on its way, follow in order, each after the one before it was accepted. Nothing is sent while the socket check is pending: a healthy answer releases the message against the list the phone already holds, and a dropped socket makes it wait for a fresh list. A message queued after that chain ends, or behind a first message that was not accepted, is compared with the fresh list like a first one. Otherwise all of that conversation's queued messages are held with Send and Discard, and a session missing from every fresh list deletes them. The file is rewritten as sent before the call, so a message that may have reached a socket never goes again on its own: it shows as unconfirmed with a retry under the same command id for 30 days, then Discard only. Cancel and Discard put the text back into an empty composer; a refusal stays until dismissed. Queueing a message also saves that conversation's transcript at once, and a transcript holding a queued or unanswered message is never evicted by newer ones or the byte cap, so after a relaunch without the machine the conversation opens with its content and the message. Disconnect and unpair delete the machine's queued sends, and Minicode's disconnect confirmation counts them with the drafts it deletes. A machine that needs the user, a new session and a new side chat still need an open machine. Proof is in the [shared tests](../../packages/client/src/queuedSends.test.ts), Minicode's [command tests](../../mobile/minicode-mobile/src/data/commands.test.ts) and [composer tests](../../mobile/minicode-mobile/src/chat/Composer.test.tsx), the [host runtime test](../../mobile/minicode-mobile/src/app/hostRuntime.test.ts) of the socket check, MiniBot's [conversation tests](../../mobile/minibot-mobile/src/live/Conversation.test.tsx), and the [wire case](../../packages/host/wire/wire.test.ts) that sends a command id again after its answer was lost and reads one user block.

The phone removes an accepted send's local copy when the conversation reaches its receipt revision. This covers opening the chat after the daemon has already sent the queued message under its turn ID. The [Minicode offline test](../../mobile/minicode-mobile/src/chat/offline.test.tsx) reopens the chat after compaction and queue drain.

- Return to a Minicode workspace window, Quick Composer popup or MiniBot's main window.
- Restore a hidden window.
- On macOS, reconnect a network that was unavailable while the app was running.
- Resume after sleep, or wait for a quiet connection to become unresponsive.

On both phones, a dropped conversation stays stale until its feed answers on the new socket. A fresh session list can release a queued message while the transcript catches up. A message sent after the transcript answers but before the list is fresh queues behind any message still waiting, instead of going ahead of it. On desktop, Minicode holds a text message entered during the first conversation load. Both desktops also hold one ordinary message while the machine is not open, or while its open socket waits for a health probe's answer. The [recovery task](../../desktop/crates/connection/src/recovery.rs) reports the probe, and after two seconds the native grace shows Checking connection. A healthy answer sends the held message once against the conversation already shown. A socket the probe drops waits for the conversation to answer on the new socket. Either way, a message whose conversation changed run or status, or ended, stays in the draft with a notice and is not sent. MiniBot keeps the draft for another decision if its target, run or status changed.

A phone probes its paired daemon on foreground return or a network-path change; on foreground return from under a minute away it races a replacement dial after 150 ms so a live socket keeps its subscriptions while a dead socket reconnects without waiting out the three-second probe deadline. An unanswered probe shows “Checking connection” after two seconds. A reply clears it. A missed deadline starts reconnection, and a send that waited for the probe goes over the recovered socket. The phone checks even if its network disappeared during suspension. An idle foreground socket with no network event still uses ten seconds of silence followed by a six-second probe.

On a network-path change the phone's [connector](../../packages/host/src/connector/connector.ts) treats a connection by how far it got, in the foreground and in a background widget refresh alike. One waiting out its backoff redials at once. A dial whose socket has not opened two seconds after it started, or has had no welcome two seconds after it opened, is replaced, unless a second dial racing it is younger than that. A younger dial stays; if its socket has opened, its welcome must arrive within three seconds of the change, and further changes never extend that. So a dial that took several seconds to open while the VPN came up keeps its socket when the VPN then reports its new path. Returning to the foreground redials a waiting connection too, but leaves a dial in flight alone. Proof: the [liveness tests](../../packages/host/src/connector/liveness.test.ts), [dial tests](../../packages/host/src/connector/dial.test.ts) and the background refresh case in the [phone connection tests](../../packages/platform-native/src/connections.test.ts).

## Local connections between trusted devices

### Phones

1. On the Mac running the daemon, enable **Allow local connections** under Settings → Connections → This Mac → Phones in Minicode, or Settings → Machines → This Mac in MiniBot. This permission belongs to the Mac and covers both phone apps. A Mac can receive local connections only on a private IPv4 Wi-Fi or Ethernet subnet.
2. Connect the phone once through its usual Tailscale or HTTPS address while the Mac has a local route. If already connected, reopen the phone app to get a new handshake. Pair new devices through the usual QR code. Allow Local Network access on iOS.
3. Reopen the phone app on the same network with the original route unavailable. Projects and chats should still load. Leave Wi-Fi with the saved route available and the phone should recover there. The daemon log marks a local `connection.opened` with `via=lan`.

The [daemon](../../backend/server/src/transport/lan.rs) tells a paired phone which address and certificate to expect. The [native adapter](../../packages/platform-native/src/lanSocket.ts) verifies the certificate before sending a device token. A changed certificate, denied permission or a network that isolates clients sends the phone back to its saved address. After certificate replacement the phone needs one successful connection through that address to learn the new certificate. Turning permission off closes local phone connections and leaves pairing intact.

When a connection opens or needs replacing after a short sleep, the phone gives the local address a 150 ms head start. An immediate failure starts the saved connection right away. A working connection stays open. If the Mac temporarily loses its network while permission stays on, the phone keeps its verified route for the next attempt.

### SSH between Macs

Add the remote Mac once through its normal SSH address. The [keeper](../../backend/crates/features/remote/src/setup/keeper.rs) learns its Bonjour name over a verified bridge. On subsequent automatic connections, including Connect, it can use that name with the original SSH host identity. It leaves healthy links alone. Local SSH requires noninteractive login, a known host key and the same SSH port. A held password, configured proxy, jump host or bound interface keeps the saved route. The phone permission does not control SSH.

To check recovery, connect a saved Mac on the same LAN with its normal route unavailable. Check for `remote.reconnect` with outcome `local` and open a project. Move off the LAN and restore the original route. When the old link goes down, the keeper should reconnect through the saved address. Setup, Reconnect and Update still use that address. Automatic installs wait for a verified connection over it.

The [phone tests](../../packages/host/src/connector/lan.test.ts), [listener tests](../../backend/server/tests/it/transport/lan.rs) and [SSH tests](../../backend/server/tests/it/remote/keeper_local.rs) cover failure, cancellation and identity changes with isolated peers.

## Remote job consents

On the Connections / Machines page, each machine exposes **Accept jobs**, **Slots**, **Accept agents**, **Agent limit** (1 to 8, default 1), **Allowed projects** (for remote machines, showing the machine-local files path beside each allowed project), and a live list of its active and recent jobs with **Stop**. Both **Accept jobs** and **Accept agents** default off. The Mac app adds machines over SSH only; a finished setup asks whether agents on this Mac may use the new machine, and **Yes** turns on both consents and allows every current local project ([allow_agents](../../desktop/apps/minicode/src/settings/machines/allow_agents.rs)). Setting up a remote machine notes that the user installs and signs in to coding-agent harnesses on that machine themselves — Minicode copies no login, skill or setting. See [Jobs](jobs.md#setting-up-another-machine-to-run-remote-jobs-and-subagents) for the full remote-machine setup checklist.

## Resuming what a client already holds

A client that holds a project's session rows can reopen `sessions.list` naming them in `known`. The daemon then answers that nothing changed, or sends only the rows that changed and the ids that left the list, so a reconnect costs about as much as what moved. Value topics such as settings, accounts and model catalogs, and the reads `backend.describe` and `models.list`, work the same way through `have`: a client that sends the `digest` it was given gets `unchanged` instead of the value again. A digest survives a daemon restart; the description changes with every start because it names the boot. A subscription or read that sends neither gets exactly what it got before, and the daemon lists `value-unchanged-v1` in its capabilities. Through an SSH bridge `known` reaches the other machine untouched, while `have` is answered only by the daemon the client is connected to. The frame shapes and rules are in [the protocol document](../../backend/docs/protocol.md#subscriptions).

The [list resume](../../backend/crates/core/sessions/src/topics.rs) compares held revisions with the current rows. The [shared digest and frame text](../../backend/crates/core/runtime/src/topic.rs) serve both value topics and the list cursor. The transport's [subscriptions](../../backend/server/src/transport/subscription.rs) and [reads](../../backend/server/src/transport/dispatch.rs) decide who gets a digest. Each connection's `connection.ended` log record counts frames and bytes in both directions, after compression, in the [outbound writer](../../backend/server/src/transport/outbound.rs), so the owner's log shows what a reconnect cost.

Proof: the [list resume unit tests](../../backend/crates/core/sessions/src/topics.rs), the [list through the transport](../../backend/server/tests/it/sessions/list_resume.rs) and [across a bridge](../../backend/server/tests/it/remote/gateway.rs), [value digests](../../backend/server/tests/it/transport/subscriptions.rs), [describe and settings across a restart](../../backend/server/tests/it/backend/describe.rs), [`models.list`](../../backend/server/tests/it/sessions/catalog.rs) and [traffic counts](../../backend/server/tests/it/transport/traffic.rs).

On a connect or reconnect the phones reopen subscriptions across four priority tiers in [subscriptions](../../packages/host/src/connector/subscriptions.ts): the active conversation first (tier 0), then the project catalog and active projects' session lists and pins ordered newest-first (tier 1), then secondary topics (tier 2), and archived projects and background topics last (tier 3). The daemon's [outbound queue](../../backend/server/src/transport/outbound_queue.rs) mirrors those tiers, keeps arbitrary read responses out of the control lane, splits mobile frames into 64 KiB parts, flushes high-priority frames incrementally and offloads deflate compression onto producer tasks; its SQLite reader pool reserves interactive headroom so list bursts cannot starve session reads. The phones also send what they hold. Each [project stream](../../packages/client/src/projects.ts) builds `known` from the rows it holds when the list opens, live-event rows included, and applies `changed` as upserts and removes (including active `openAsk`/`scheduledResumeAt` fields on a cursor mismatch and full-array fallback when only non-revision fields cleared; a cleared ask or schedule combined with another row's revision change settles on the next live event or full resync). [Cached values](../../packages/client/src/caches.ts), the project catalog and pins persist their digest in `listCache` and send it as `have`, keeping what they hold on `unchanged`, which confirms them as a snapshot does; each saved list keeps the build that served its rows, so after a daemon update a list the new build has not answered reopens with its cursor only; `backend.describe` and `models.list` go through the host's `read` with `have`. An `unchanged` read for a digest the phone no longer holds reads the value again. On iOS the [native socket](../../packages/platform-native/src/socket.ts) inflates compressed frames in [Swift](../../packages/platform-native/ios/DeflateText.swift); Android, and any frame Swift refuses, use the JavaScript decoder. Proof: the [connector tests](../../packages/host/src/connector/subscriptions.test.ts), the [native connection tests](../../packages/platform-native/src/connections.test.ts) through a fake socket, the [list tests](../../packages/client/src/lists.test.ts), and the [wire case](../../packages/host/wire/wire.test.ts) that reopens a phone's lists and values against the real daemon and prints both connections' frames and bytes.

Rows held at the same revision can read differently on another daemon build, so `known` holds only for the build that served those rows. For a bridged machine that is the machine's own build in the `machines` topic, not the build in the local daemon's welcome.

## Where it lives

- Minicode's [composer segment](../../desktop/apps/minicode/src/composer/machine_chip.rs), [machine retargeting](../../desktop/apps/minicode/src/workspace/composer_bar.rs), and iPhone [NewSessionScreen](../../mobile/minicode-mobile/src/screens/NewSessionScreen.tsx) use the shared project-selection rule. The machine filter remains in the existing header menu.
- [install](../../desktop/crates/connection/src/connectivity.rs): shared signal routing and ownership.
- [subscribe](../../desktop/crates/connection/src/connectivity/macos.rs): macOS network path monitor.
- [Recovery](../../desktop/crates/connection/src/recovery.rs): shared per-link probes and injected clocks.
- [LocalController](../../desktop/crates/connection/src/local.rs): local service observations,
  action dispatch and refresh for both desktops.
- [Lifecycle](../../desktop/crates/desktop-service/src/lifecycle.rs#L69): bundled-backend calls for
  local service actions, install policy and update confirmation.
- [run](../../desktop/crates/connection/src/link/runtime.rs): offline gating and stale dial replacement.
- [remote](../../backend/crates/core/client/src/remote.rs): ticket or device-token admission and platform-verified TLS.
- [dial](../../desktop/crates/connection/src/link/admission.rs): a peer link's direct dial and its ticket fallback.
- [main_shell](../../desktop/apps/minicode/src/app.rs): Minicode workspace bindings.
- [install_connectivity](../../desktop/apps/minibot/src/app.rs): MiniBot main-window binding.
- [present](../../desktop/apps/minicode/src/quick_composer/panel.rs): Quick Composer popup binding and teardown.

## How to prove it

Preconditions: an isolated daemon fixture with a waiting automatic SSH connection, not a real SSH
machine. UI driving and cleanup follow [TESTING.md](../../test/TESTING.md).

- With two synthetic machines, create a new chat and switch Run on: a matching repository wins over a matching name, then the first listed project is the fallback. The desktop's `workspace::flow::mock::composer_bar::` cases preserve draft text/files while switching; phone `NewSessionScreen.test.tsx` checks its existing machine picker. Open an existing desktop session and verify there is no machine segment in its composer.
- Focus the app's window. The daemon receives `machines.retry` with empty parameters and no remote
  environment. Its waiting automatic connection tries again without waiting for its backoff.
- Hide and restore that window. The daemon receives another retry, without a focus/visibility throttle.
- On macOS, report offline then online reachability. Exactly one retry follows that transition;
  repeated reports of the same network state do not add retries.
- Release the last bound window. Further injected signals send no requests.
- Open Quick Composer, focus it, then hide and reopen it. Each visible popup owns its binding;
  closing it directly or dismissing it releases that binding without closing the main connection.
- Press Stop, quit and reopen Minicode, then open MiniBot. Both remain stopped until Start is
  pressed on that machine; an isolated SSH bridge also refuses to start it. An offline network
  never gates the local loopback connection.
- Start from each isolated status fixture and check the controls in the state table. Damage offers
  Repair and Start; a confirmed repair reaches Running. A starting service that reports a fault
  becomes failed on the shared probe cadence without a user action.
- Launch over an isolated stopped service with an older runtime. After connect installs the bundle
  and opens the link, status reports running with the same candidate. Hold a service command's
  lock: the controller rereads after the busy refusal instead of retaining a failed state.
  The [controller tests](../../desktop/crates/connection/tests/local.rs) cover these transitions,
  stale reads, retained action errors and action busy state; the [lifecycle tests](../../desktop/crates/connection/tests/lifecycle.rs)
  cover both apps sharing one daemon, explicit first setup, Stop persistence and generation replacement.
- Keep a status read in flight across a probe tick: the probe does not replace it. Fail an action
  and let unchanged status reads complete: its message and Retry remain. Change the observed
  service state: the action failure clears.
- The isolated remote seams check that reconnect and first setup omit `--interrupt-work` and
  `--allow-unordered`, while Update includes both. [run_setup](../../backend/crates/features/remote/src/setup/install.rs#L151)
  records `UpdatePending` when a pending install still links; the seam tests do not assert that end
  state. A busy cross-generation automatic update parks as Update required after one installer
  call; desktop attach retries it and an idle install accepts the next bridge. The
  [remote seam tests](../../backend/crates/features/remote/src/setup_update.rs) also check that a saved
  explicit mismatch parks on job release and keeps the pending-work message. They inject results
  and do not execute SSH or the upload end to end.
- The [identity admission seams](../../backend/crates/features/remote/src/setup_identity_tests.rs)
  check that only an automatic cross-generation install passes the saved environment id, in both
  script forms. Equal identity proceeds; a different identity blocks backoff with the saved-machine
  refusal; unknown identity or malformed refusal data parks as Update required. All terminal
  outcomes prevent another upload in this daemon run. Linked automatic updates and the user's
  setup, reconnect and Update omit the identity flag. These tests inject installer results;
  they do not prove the remote installer's database check or stage cleanup end to end.
- A paired machine stays parked offline and dials immediately on network return. A quiet open
  connection receives `backend.ping`; unrelated inbound traffic answers that probe too.
- A peer probe that receives no frame for six seconds reconnects with reason `unresponsive`.
- A late sleep tick wakes only peers. Releasing the last window stops that ticker and its signal
  subscriptions; each link's liveness remains owned by the connection until it disconnects.
- A paired host URL outside the loopback shape connects with its device token on the upgrade and
  makes no ticket request. Against a daemon that refuses that upgrade, the next dial connects with
  a single-use ticket. An invalid ticket is refused as unpaired. An untrusted WSS certificate is
  not accepted.

The [disk notice tests](../../desktop/apps/minicode/src/workspace/machine_states_storage_tests.rs) drive low, dismiss-per-boot, critical and ok, an ENOSPC cache write and a refused one; [diskBanner](../../mobile/minicode-mobile/src/ui/diskBanner.test.tsx), the MiniBot corner tests and the island tests cover the other apps, and the `machine-storage/notice` vector keeps TypeScript and Rust wording equal. `capture_low_and_full_disk_notices` in the visuals capture saves both desktop notices. The daemon side is `flow::agents::storage_full` with a synthetic `free-space` file in the test root.

MiniBot's [corner tests](../../mobile/minibot-mobile/src/live/ConnectionCorner.test.tsx) drive the chip, the island and the failure card per screen over a synthetic machine; they do not prove the motion on a device.

The [grace tests](../../packages/core/src/machineConnection.test.ts) pin the two-second delay and minimum display time with fake timers; the [calm notice tests](../../packages/ui-native/src/floatingBanners.test.tsx) pin the same for resync notices. On iPhone, the [catch-up tests](../../mobile/minicode-mobile/src/features/home/catchUp.test.tsx) drive launch, a short return and a drop over a synthetic machine whose ping answer they hold; they do not prove the rise or the wash on a device.

Automated: [synthetic signals and wire assertions](../../desktop/crates/connection/tests/connectivity.rs)
exercise both app identities against the isolated mock server. They do not toggle the owner's network.
Their controlled-clock cases cover peer parking, return probes, idle probes, scheduling pauses,
stale dials and ticker teardown. The [peer-origin regression](../../desktop/crates/connection/tests/probe.rs)
dials the isolated mock through `localhost`; backend client unit tests pin WSS request routing and
platform-verifier selection, not a live TLS handshake.
The [device-upgrade link tests](../../desktop/crates/connection/tests/device_upgrade.rs) run a
link through an admitted direct dial, a refused one and the return to direct dials after a ticket
welcome that names the capability; the daemon's side is in its
[upgrade tests](../../backend/server/tests/it/transport/device_upgrade.rs).
The [list reopen tests](../../desktop/crates/connection/tests/link.rs) drop a link through a proxy, delete a session that arrived by live event while it is down, and read the reopen's `known`; a bridged case checks that rows from another build reopen without it. The [saved list tests](../../desktop/apps/minicode/src/workspace/remote_lists_tests.rs) drop the mock's remote machine, restart a workspace while it is away, delete one of its sessions while both workspaces' lists wait to reopen, then check that each reopen names the rows held and that the deleted row leaves both rails, and finally remove the machine. They also drop the route while a rename or a delete waits unapplied and check that the reopen names only the rail's rows and that the rail ends equal to the daemon's list; remove an SSH machine in a window opened after an empty peer list loaded, and after a peer store error followed by a successful load; count one write for fifty list changes inside two seconds; and sweep one namespace's files while the other's stay. The [grace tests](../../desktop/crates/client/tests/connection_grace.rs) pin the desktop timings, and the `machine-status/timings` vector fails when TypeScript and Rust disagree. `capture_an_unreachable_machines_rows_dimmed_in_the_rail` in the [visuals capture](../../desktop/apps/minicode/src/workspace/visuals_capture_tests.rs) saves the rail before and after the drop.
The [popup lifecycle test](../../desktop/apps/minicode/src/quick_composer/tests.rs) drives the real
Quick Composer popup over GPUI test windows with an injected source and an isolated mock server.
This feature has no screenshot assertion; wire frames are its proof.

## Gotchas

- A shared Stop holds against both apps' automatic connects and SSH bridges. The remote card says
  "Stopped on that machine. Start it there."; retrying the bridge does not lift it.
- Until the first public release, both desktop apps and every machine's daemon must come from the
  same release. Update every desktop before it reconnects or sets up a machine on the current
  layout: an incompatible older desktop can install its older build when that machine is down.
- A pre-release desktop-only Stop is not a backend Stop request. Confirm the desired Stop again
  after installing the current service on an existing machine.
- A damaged local install is not repaired automatically. Once it is down, use Repair and Start.
  Database resets are manual and follow [Reset daemon data](../../DEV.md#reset-daemon-data).
- A non-retryable refusal to replace a local daemon of another protocol generation shows Backend
  is a different version with Update and the reason, rather than repeatedly redialing.
- Running local service observations are not routinely polled. Every non-running state is
  rechecked; unrelated machine notifications do not trigger another read.
- Linux supports GPUI focus and visibility events, but GPUI exposes no network reachability source.
  Linux network return alone does not send this hint.
- `local` is the desktops' own key for this computer, and daemons use random UUIDs, so both desktops
  [refuse](../../desktop/crates/desktop-peers/src/reserved.rs) a remote machine that reports `local`
  as its environment ID. Pairing fails with that reason. A saved one is never connected or deleted:
  Minicode's Connections page says why, and MiniBot leaves it out.
- The SSH retry hint goes only to the local daemon, not paired peers or SSH bridges. Permanently
  parked and disconnected machines stay unchanged; a stopped machine's normal backoff can retry
  its bridge without starting its daemon. [Remote update rules](../../backend/docs/protocol.md#machines)
  distinguish the user's Update from reconnect, first setup and automatic updates.
- An SSH machine busy on another protocol generation shows Update required with Update, including
  in auto mode. Its keeper waits for reconnect or desktop attach rather than uploading on backoff.
  Only Update confirms interruption and an unordered build; reconnect and first setup leave work
  running. [Source-build limits](../../backend/DEV.md#building-the-payload-locally) cover stampless builds.
- When Reconnect needs a typed password and meets that busy mismatch, its failed job retains the
  work refusal and the saved machine stays at Update required. Update prompts for the password
  in its own job. First setup fails with the same work message but saves no machine.
- An automatic cross-generation install checks the saved environment id before changing the
  remote outside its upload stage. A different identity is remembered through desktop attach:
  the next mismatch restores the same different-machine message without uploading. Explicit
  setup, reconnect, Update, saving or removing the machine clears that memory. An unreadable or
  missing identity shows Update required. Both refusals consume the automatic attempt for this
  daemon run. The user's Update keeps its existing behavior.
- A failed hint is ignored, leaving the daemon's normal reconnect schedule in place.
- A Linux peer still has idle probes and the sleep-gap ticker, but no network-availability gating
  without a reachability signal source. Focus and visible-window events wake both source and peers.
- The phones follow the same dial rule in [createConnector](../../packages/host/src/connector/connector.ts),
  where a direct dial's failure shows only as a socket error or close before open. A failed ticket
  request names its cause in the status's `lastError.reason`: `unreachable`, `timeout` or
  `gateway`. The phone's offline card reads that cause, so a renamed reason silently drops the
  Tailscale and backend-not-running lines.
- A peer's device token goes on the upgrade only to the socket of the origin its ticket request
  uses. A refused direct upgrade never reads as unpaired, since an older daemon answers it 401;
  only the ticket request's own refusal ends a pairing.
