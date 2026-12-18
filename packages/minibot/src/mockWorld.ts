import type { ClientOptions } from "@minicode/client";
import type { AccountProvider, AccountsSnapshot, BackendStatus, DeviceView, DevicesListed, EndReason, HostSession, MethodName, SessionSync, TopicName, Topics, UsageResult, UsageTopicParams, WireError } from "@minicode/protocol";
import { binaryStringBytes, uploadBlob } from "@minicode/core";
import { ACCOUNT_PREVIEW_STATES, accountPreviewFixtures, accountPreviewUsage } from "./demoAccounts";
import { AGENT_REPORT_SAMPLES, agentReportOverlay } from "./demoAgentReports";
import { turnErrorSample } from "./demoTurnErrors";
import { PREVIEW_IMAGE_URI, PREVIEW_SCENARIOS } from "./fixtures";

type Host = ClientOptions["host"];
export type MockWorldHandlers<T extends TopicName> = {
  snapshot(data: Topics[T]["snapshot"], cursor: string): void;
  event(data: Topics[T]["event"], cursor: string): void;
  end?(reason: EndReason, resumeCursor?: string): void;
  error?(error: WireError): void;
  output?(offset: number, bytes: Uint8Array): void;
  replay?(bytes: Uint8Array): void;
};
export type MockWorldSubscription = { close(): void; restart(): void; input(bytes: Uint8Array, frame: { seq: number } | { reply: true }): void };
export type MockWorldOverlay = {
  subscribe(topic: string, params: unknown, handlers: MockWorldHandlers<"session">, forward: (handlers: MockWorldHandlers<"session">) => MockWorldSubscription): MockWorldSubscription | undefined;
  call(method: string, params: unknown, commandId?: string): unknown;
};
export type MockWorldHome = { sessionId: string; projectId: string };
export type MockWorldMachineId = "atlas" | "boreal" | "this-mac";
export type MockWorldMachine = {
  environmentId: MockWorldMachineId;
  scenario: "demo" | "empty" | "stress" | "agents";
  app: "minibot";
  accounts?: Partial<Record<AccountProvider, AccountsSnapshot>>;
};
export type MockWorld = {
  home?: MockWorldHome;
  subscribe<T extends TopicName>(environmentId: string, topic: T, params: Topics[T]["params"], handlers: MockWorldHandlers<T>, forward: (handlers: MockWorldHandlers<T>) => MockWorldSubscription): MockWorldSubscription;
  call(environmentId: string, method: MethodName, params: unknown, commandId: string | undefined, forward: () => Promise<unknown>): Promise<unknown>;
  lostReceipt(method: MethodName): boolean;
};
export type MockWorldSetup = {
  state: string;
  machines: readonly MockWorldMachine[];
  playback: number;
  appOverlay: boolean;
  start(hosts: Readonly<Partial<Record<MockWorldMachineId, Host>>>, overlay?: (home: MockWorldHome) => MockWorldOverlay): Promise<MockWorld>;
};

const OVERVIEW_STATES = ["machines-three", "machines-one", "machines-many-devices", "machines-connecting", "machines-failed"];
const LOCAL_DAEMON_STATES = ["local-running", "local-ready", "local-pending", "local-available", "local-older", "local-refused"];

export const MOCK_WORLD_STATES = [
  ...PREVIEW_SCENARIOS, "home", "turn-error", "no-machines", "conversation-loading", "offline-no-cache", "cached-offline", "saved-offline", "forbidden", "not-found",
  "uncertain", "uncertain-archive", "queued", "long-reply", "long-feed", "read-only-child", "long", "streaming", "agents", "approval", "attachments", "received-attachments", "upload-partial",
  "accounts", "accounts-empty", "accounts-loading", "accounts-error", "archives-empty", "archives-loading", "archives-offline", "startup-loading", "startup-error",
  ...ACCOUNT_PREVIEW_STATES,
  ...AGENT_REPORT_SAMPLES.map(kind => `agent-report-${kind}` as const),
  "notifications-prompt", "notifications-denied", "notifications-unsupported",
  ...OVERVIEW_STATES, "machines-unpaired", "local-absent", "local-stopped", "local-starting", "local-running", "local-failed", "local-failed-home", "local-ready", "local-pending", "local-available", "local-older", "local-outdated", "local-refused",
] as const;
export const MOCK_WORLD_OVERLAY_FAMILIES = ["subagents", "agent-status", "background"] as const;

function overlayFamily(state: string): typeof MOCK_WORLD_OVERLAY_FAMILIES[number] | undefined {
  return MOCK_WORLD_OVERLAY_FAMILIES.find(family => state === family || state.startsWith(`${family}-`));
}

export class UnknownMockWorldState extends Error {
  constructor(readonly state: string) {
    super(`unknown minibot state ${state}; known: ${[...MOCK_WORLD_STATES, ...MOCK_WORLD_OVERLAY_FAMILIES.map(family => `${family}[-<sample>]`)].join(", ")}`);
    this.name = "UnknownMockWorldState";
  }
}

const HOME_AGENT = { harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" } as const;
const OPEN_WAIT_MS = 10_000;

function opened(host: Host): Promise<void> {
  if (host.status.kind === "open") return Promise.resolve();
  return new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => { stop(); reject(new Error(`Protocol fixture did not open within ${OPEN_WAIT_MS}ms`)); }, OPEN_WAIT_MS);
    const stop = host.onStatus(status => { if (status.kind === "open") { clearTimeout(timer); stop(); resolve(); } });
  });
}

function never(handlers: { end?(reason: EndReason): void }, reason?: EndReason): MockWorldSubscription {
  let closed = false;
  if (reason) void Promise.resolve().then(() => { if (!closed) handlers.end?.(reason); });
  return { close() { closed = true; }, restart() {}, input() {} };
}

function projected<V, H extends { snapshot(data: V, cursor: string): void; event(data: V, cursor: string): void }>(handlers: H, project: (value: V) => V): H {
  return { ...handlers, snapshot: (value, cursor) => handlers.snapshot(project(value), cursor), event: (value, cursor) => handlers.event(project(value), cursor) };
}

/** States whose browser parity runs onboarding in the app; a client that cannot (the wire mock's native apps) starts them onboarded. */
export const FIRST_RUN_STATES = ["home", "uncertain", "streaming", "approval"] as const;
export const UPLOAD_PARTIAL_FAILURE = "Synthetic upload failure after the first chunk";
export type MockWorldOptions = { onboardFirstRun?: boolean; onboardedHome?: boolean };

export function mockWorld(state: string, options: MockWorldOptions = {}): MockWorldSetup {
  const family = overlayFamily(state);
  if (!family && !(MOCK_WORLD_STATES as readonly string[]).includes(state)) throw new UnknownMockWorldState(state);
  const overview = OVERVIEW_STATES.includes(state);
  const accountPreview = (ACCOUNT_PREVIEW_STATES as readonly string[]).includes(state) ? accountPreviewFixtures(state) : undefined;
  const emptyWorld = state === "empty" || state === "archives-empty" || state === "accounts-empty";
  const machines: MockWorldMachine[] = [
    { environmentId: "atlas", scenario: state === "long" || state === "long-values" ? "stress" : emptyWorld || state.startsWith("agent-status-") ? "empty" : "agents", app: "minibot", ...(accountPreview ? { accounts: accountPreview.accounts } : {}) },
    { environmentId: "boreal", scenario: emptyWorld ? "empty" : "demo", app: "minibot" },
    ...(overview || LOCAL_DAEMON_STATES.includes(state) ? [{ environmentId: "this-mac", scenario: "demo", app: "minibot" } as const] : []),
  ];
  const reportKind = AGENT_REPORT_SAMPLES.find(kind => state === `agent-report-${kind}`);
  return {
    state, machines, playback: state === "streaming" ? 4 : 1, appOverlay: family !== undefined,
    async start(hosts, overlayFor) {
      const atlas = hosts.atlas, local = hosts["this-mac"];
      if (!atlas) throw new Error("mock world needs the atlas machine");
      if (family && !overlayFor) throw new Error(`minibot state ${state} needs the MiniBot desktop's ${family} overlay`);
      const onboard = async () => {
        const home = await atlas.call("minibot.home.ensure", HOME_AGENT);
        await atlas.call("minibot.profile.update", { onboarded: true });
        return { sessionId: home.sessionId, projectId: home.projectId };
      };
      if (accountPreview) {
        await atlas.call("settings.set", { key: "accounts.labels", value: accountPreview.labels });
        await onboard();
        if (state === "accounts-several" || state === "accounts-signing") await atlas.call("accounts.rotation.set", { kind: "provider", provider: "claude", enabled: true });
        if (state === "accounts-signing") await atlas.call("accounts.signin.start", { provider: "claude", flow: "code" });
      }
      let home: MockWorldHome | undefined;
      if (state === "turn-error" || state === "long-reply" || state === "long-feed" || state === "queued" || state === "upload-partial") await onboard();
      if (options.onboardedHome || (options.onboardFirstRun && (FIRST_RUN_STATES as readonly string[]).includes(state))) home = await onboard();
      if (state === "attachments" || state === "received-attachments" || family || reportKind) await opened(atlas);
      let overlay: MockWorldOverlay | undefined;
      if (family && overlayFor) { home = await onboard(); overlay = overlayFor(home); }
      if (reportKind) { home = await onboard(); overlay = agentReportOverlay(reportKind, home.sessionId, home.projectId, Date.now() - 10_000); }
      if (state === "attachments" || state === "received-attachments") {
        const imageBytes = atob(PREVIEW_IMAGE_URI.split(",")[1]);
        const image = await uploadBlob(atlas, binaryStringBytes(imageBytes), { name: "sample-landscape.png", mimeType: "image/png" });
        const bytes = binaryStringBytes("Synthetic phone upload");
        const file = await uploadBlob(atlas, bytes, { name: "phone-upload.txt", mimeType: "text/plain" });
        await atlas.call("sessions.send", { sessionId: "session-rich", text: "Sample photo and file from the preview source", attachments: [
          { ...image, kind: "image", name: "sample-landscape.png", mimeType: "image/png", size: imageBytes.length },
          { ...file, kind: "file", name: "phone-upload.txt", mimeType: "text/plain", size: bytes.size },
        ] });
      }
      if (local && overview) await local.call("backend.identity.set", { name: "This Mac", icon: "laptop" });
      let fault = state === "uncertain" || state === "uncertain-archive";
      return {
        home,
        subscribe(environmentId, topic, params, handlers, forward) {
          const as = <K extends TopicName>(_topic: K) => handlers as unknown as MockWorldHandlers<K>;
          const through = <K extends TopicName>(typed: MockWorldHandlers<K>) => forward(typed as unknown as MockWorldHandlers<typeof topic>);
          if (topic === "backend.status" && state === "local-pending")
            return through(projected(as("backend.status"), (value: BackendStatus) => ({ ...value, running: { total: 2, kinds: { session: 2 } } })));
          if (topic === "session" && state === "turn-error")
            return through(projected(as("session"), (sync: SessionSync) => sync.kind === "snapshot" ? { ...sync, value: turnErrorSample(sync.value) } : sync));
          if (topic === "usage" && accountPreview && environmentId === "atlas") {
            const source = (params as UsageTopicParams).source;
            return through(projected(as("usage"), (value: UsageResult | null) => accountPreviewUsage(state, accountPreview.accounts.claude, source, value, Date.now())));
          }
          const sampled = environmentId === "atlas" ? overlay?.subscribe(topic, params, as("session"), session => through(session)) : undefined;
          if (sampled) return sampled;
          if ((topic === "session" && (state === "loading" || state === "conversation-loading")) || (topic === "projects" && state === "archives-loading") || ((topic === "accounts" || topic === "usage") && state === "accounts-loading")) return never(handlers);
          const refusal: EndReason | undefined = topic === "session" ? state === "forbidden" || state === "permission-denied" ? "forbidden" : state === "not-found" ? "not_found" : undefined : topic === "accounts" && state === "accounts-error" ? "forbidden" : undefined;
          if (refusal) return never(handlers, refusal);
          if (topic === "session" && state === "queued")
            return through(projected(as("session"), (data: SessionSync) => data.kind === "snapshot" || data.kind === "delta" ? { ...data, value: { ...data.value, session: { ...data.value.session, queuedMessages: [{ id: "preview-queued", text: "After this run, summarize the findings.", attachments: [] }], queueStatus: "paused" as const } } } : data));
          if (topic === "session" && (state === "long-reply" || state === "long-feed")) {
            const blocks = state === "long-feed" ? LONG_FEED : LONG_REPLY;
            return through(projected(as("session"), (data: SessionSync) => (data.kind === "snapshot" || data.kind === "delta") && !data.value.session.blocks?.length ? { ...data, value: { ...data.value, session: { ...data.value.session, blocks } } } : data));
          }
          if (topic === "accounts" && state === "long-values")
            return through(projected(as("accounts"), (data: AccountsSnapshot) => ({ ...data, accounts: data.accounts.map(row => ({ ...row, identity: { ...row.identity, email: "preview-account-with-a-deliberately-long-email@example.invalid", plan: "Default_claude_max_20x" } })) })));
          if (topic === "session" && state === "background")
            return through(projected(as("session"), (sync: SessionSync) => sync.kind === "snapshot" || sync.kind === "delta" ? { ...sync, value: { ...sync.value, session: { ...sync.value.session, harness: "opencode", model: "opencode:synthetic" } } } : sync));
          if (topic === "auth.devices") {
            const samples: DeviceView[] = state === "machines-many-devices" && environmentId === "this-mac" ? Array.from({ length: 9 }, (_, index) => ({ deviceId: `synthetic-device-${index}`, app: index < 6 ? "minibot" : "minicode", name: `Sample ${index % 2 ? "iPhone" : "Mac"} ${index + 1}`, kind: index % 2 ? "mobile" : "desktop", createdAt: -86_400_000, lastSeenAt: -index * 60_000, online: index < 3 })) : environmentId === "atlas" && state !== "empty" ? [
              { deviceId: "synthetic-atlas", app: "minibot", name: "Mini Mac", kind: "desktop", createdAt: -604_800_000, lastSeenAt: 0, online: true },
              { deviceId: "synthetic-mini-phone", app: "minibot", name: "Sample iPhone", kind: "mobile", createdAt: 0, lastSeenAt: 0, online: true },
              { deviceId: "synthetic-minicode-mac", app: "minicode", name: "Sample MacBook", kind: "desktop", createdAt: -86_400_000, lastSeenAt: -7_200_000 },
            ] : [];
            const now = Date.now(), dated = (device: DeviceView): DeviceView => ({ ...device, createdAt: now + device.createdAt, lastSeenAt: now + device.lastSeenAt, ...(device.expiresAt != null ? { expiresAt: now + device.expiresAt } : {}) });
            return through(projected(as("auth.devices"), (value: DevicesListed) => ({ devices: [...samples, ...value.devices].map(dated) })));
          }
          if (topic === "usage" && state === "accounts")
            return through(projected(as("usage"), (value: UsageResult | null) => value?.kind === "fetch" ? { ...value, usage: { ...value.usage, failure: { reason: "providerError" as const, message: "Synthetic latest read failed; these are the last served windows" } } } : value));
          return forward(handlers);
        },
        async call(environmentId, method, params, commandId, forward) {
          if (state === "accounts-failed" && method === "accounts.activate") throw new Error("This login refreshes within 2 min; try again after it has.");
          if (state === "upload-partial" && method === "blobs.upload" && (params as { offset: number }).offset > 0) throw new Error(UPLOAD_PARTIAL_FAILURE);
          const sampled = environmentId === "atlas" ? overlay?.call(method, params, commandId) : undefined;
          if (sampled) return sampled;
          return forward();
        },
        lostReceipt(method) {
          if (!fault || !(state === "uncertain" ? method === "sessions.send" || method === "sessions.steer" || method === "sessions.queue" : method === "sessions.update")) return false;
          fault = false;
          return true;
        },
      };
    },
  };
}

const REFERENCE_ROWS = [
  ["audio", 25, "Mixers, waveform views and sample libraries", "Sound lab"],
  ["desktop-tools", 20, "Window layouts, file pickers and menu bar samples", "Field Notes"],
  ["game-tools", 19, "Tilesets, scene editors and export scripts", "Island Workshop"],
  ["workspaces", 15, "Tabbed editors, terminal layouts and project switchers", "Workshop Desk"],
  ["metrics", 11, "Counters, histograms and resource monitors", "Studio dashboard"],
  ["web-tests", 11, "Browser smoke tests and accessibility fixtures", "Trail Planner"],
  ["cli-tools", 11, "Argument parsers, file walkers and status formatters", "Build toolkit"],
  ["plugins", 11, "Extension examples, small add-ons and configuration samples", "Workshop Desk"],
  ["layout", 10, "Grid layouts, type scales and color palettes", "Field Notes"],
  ["batch-jobs", 8, "Scheduled reports, retry queues and log readers", "Studio dashboard"],
  ["recipes", 6, "Build recipes and packaging examples", "Build toolkit"],
  ["illustration", 6, "Vector tools, sprites and icon sets", "Island Workshop"],
  ["chat-ui", 3, "Message lists and rich text examples", "Workshop Desk"],
  ["budgeting", 3, "Expense tables, charts and receipt importers", "Studio dashboard"],
] as const;
const REFERENCES = "cd /Users/sample/Examples/reference-library";
const REFERENCE_REPLY = ["The sample library at `~/Examples/reference-library` holds about 160 reference repositories in 14 categories. `MAP.md` is the index.", "",
  "| Category | Count | What’s in it | Collected for |", "| --- | ---: | --- | --- |", ...REFERENCE_ROWS.map(row => `| ${row.join(" | ")} |`), "",
  "Where to start:", "", "- **Audio** and **illustration** show reusable media tools.", "- **CLI tools** includes short programs you can try in isolation.", "- Two repos in **workspaces** have no line in `MAP.md` yet.", "",
  "To list one category:", "", "```sh", "cd ~/Examples/reference-library", "ls -1 cli-tools__refs # flagkit  pathwalker  statusline  …", "```", "",
  "- [x] Done task", "- [ ] Next task with a longer description that can wrap onto another line.", "",
  "> [!NOTE]\n> A note callout.", "", "> [!TIP]\n> A useful tip.", "", "> [!IMPORTANT]\n> Keep this in mind.", "",
  "> [!WARNING]\n> Check before proceeding.", "", "> [!CAUTION]\n> This cannot be undone.", "",
  "| Command | Purpose | Example |", "| --- | --- | --- |",
  "| `dt jobs` | Inspect scheduled tasks without breaking the command pill | `dt jobs list --all --include-paused --verbose` |",
  "| `pnpm --filter @minicode/minibot-pc typecheck` | Check the desktop app | `heavy -- pnpm --filter @minicode/minibot-pc typecheck` |"].join("\n");
const user = (id: string, text: string) => ({ id, role: "user", text, turn: { runId: `run-${id}`, state: "settled" } });
const LONG_REPLY = [
  user("lr-1", "Good morning."), { id: "lr-1-a", role: "assistant", text: "Morning, Alex. What are we working on?" },
  user("lr-2", "What’s in the reference library?"),
  { id: "lr-2-read", role: "tool", kind: "read", title: "Read AGENTS.md", status: "completed" },
  { id: "lr-2-run-1", role: "tool", kind: "execute", title: `${REFERENCES} && for d in *__refs; do echo "$d ($(ls -1 $d | wc -l | tr -d ' '))"; done; echo; wc -l MAP.md`, status: "completed" },
  { id: "lr-2-run-2", role: "tool", kind: "execute", title: `${REFERENCES} && grep -E '^## |^\\| \`?[A-Za-z]' MAP.md | grep -v '^| Folder' | cut -c1-140`, status: "completed" },
  { id: "lr-2-run-3", role: "tool", kind: "execute", title: `${REFERENCES} && for d in *__refs; do for r in $(ls -1 $d); do grep -q "^| $r |" MAP.md || echo "unmapped: $d/$r"; done; done`, status: "completed" },
  { id: "lr-2-a", role: "assistant", text: REFERENCE_REPLY },
  user("lr-3", "Which repos aren’t in MAP.md?"), { id: "lr-3-a", role: "assistant", text: "Two, both in **workspaces**: `tabbench` and `shellgrid`. I added them to `MAP.md`." },
] as unknown as HostSession["session"]["blocks"];
const LONG_FEED = Array.from({ length: 40 }, (_, round) => (LONG_REPLY as unknown as readonly { id: string; turn?: { runId: string } }[]).map(block => ({ ...block, id: `${block.id}-${round}`, ...(block.turn && { turn: { ...block.turn, runId: `${block.turn.runId}-${round}` } }) }))).flat() as unknown as HostSession["session"]["blocks"];
