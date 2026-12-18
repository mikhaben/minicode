import { describe, expect, test } from "vitest";
import { createConnector, type SocketLike } from "@minicode/host/connector";
import type { HostStatus } from "@minicode/host";
import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { bannerInfo, connectionLine, connectionTone, daemonState, environmentStatusKind, machineBanners, machineDuration, machineStatusKind, machineStatusText, machineStatusTitle, offlineCause, type ConnectionState } from "./machineStatus";

const NOW = Date.UTC(2026, 9, 30, 12);
describe("machine status vocabulary", () => {
  // Defect: a state reads differently on the two phones because one maps a host status to another word.
  test.each([
    [{ status: { kind: "open" } }, "online"],
    [{ status: { kind: "connecting" } }, "connecting"],
    [{ status: { kind: "reconnecting" } }, "reconnecting"],
    [{ status: { kind: "reconnecting" }, grace: true }, "reconnecting"],
    [{ status: { kind: "reconnecting" }, grace: false }, "offline"],
    [{ status: { kind: "connecting" }, grace: false }, "offline"],
    [{ status: { kind: "failed", reason: "unpaired" } }, "needs-pairing"],
    [{ status: { kind: "failed", reason: "environment_mismatch" } }, "needs-pairing"],
    [{ status: { kind: "failed", reason: "environment_offline" } }, "offline"],
    [{ status: { kind: "failed", reason: "protocol_mismatch" } }, "offline"],
  ] as const)("%j is %s", (connection, kind) => {
    expect(machineStatusKind(connection)).toBe(kind);
  });
  test.each([["connected", "online"], ["connecting", "connecting"], ["offline", "offline"], ["disconnected", "disconnected"], ["problem", "needs-pairing"]] as const)("environment %s is %s", (state, kind) => {
    expect(environmentStatusKind(state)).toBe(kind);
  });
  // Defect: uptime or last seen shows on a state it doesn't describe, or a missing time prints "undefined".
  test("the status line adds uptime only while online and last seen only while offline", () => {
    const startedAt = NOW - (3 * 86_400_000 + 2 * 3_600_000), lastSeen = NOW - 5 * 60_000;
    expect(machineStatusText("online", { startedAt, lastSeen, now: NOW })).toBe("Online · up 3 d 2 h");
    expect(machineStatusText("online", { now: NOW })).toBe("Online");
    expect(machineStatusText("offline", { startedAt, lastSeen, now: NOW })).toBe("Offline · last seen 5m ago");
    expect(machineStatusText("offline", { now: NOW })).toBe("Offline");
    for (const [kind, word] of [["connecting", "Connecting…"], ["reconnecting", "Reconnecting…"], ["disconnected", "Disconnected"], ["needs-pairing", "Needs pairing"]] as const) expect(machineStatusText(kind, { startedAt, lastSeen, now: NOW })).toBe(word);
  });
  test("sentences name the machine in the same state", () => {
    expect(machineStatusTitle("offline", "Atlas")).toBe("Atlas is offline");
    expect(machineStatusTitle("needs-pairing", "Atlas")).toBe("Atlas needs pairing");
    expect(machineStatusTitle("disconnected", "Atlas")).toBe("Disconnected from Atlas");
  });
  test.each([
    [-1000, "0 min"], [59_999, "0 min"], [60_000, "1 min"], [3_599_999, "59 min"],
    [3_600_000, "1 h 0 min"], [86_399_999, "23 h 59 min"], [86_400_000, "1 d 0 h"],
    [273_600_000, "3 d 4 h"],
  ])("formats uptime %i without seconds as %s", (milliseconds, expected) => {
    expect(machineDuration(milliseconds)).toBe(expected);
  });
});

const MINUTE = 60_000;
const IPHONE = { device: "iPhone" };
describe("banner copy for each state", () => {
  // Defect: banner copy drifts from the mockup, or a reset machine's Pair again pairs into the old entry.
  test("follows the mockup", () => {
    expect(bannerInfo("test-laptop", { kind: "offline", attempt: 3, lastSeen: 1_000, message: "x" }, 1_000 + 2 * MINUTE, IPHONE)).toEqual({ tone: "warn", title: "test-laptop is offline", detail: "Reconnecting · attempt 3 · last seen 2m ago", action: { kind: "retry", label: "Retry" } });
    expect(bannerInfo("test-laptop", { kind: "disconnected" }, 0, IPHONE)).toEqual({ tone: "info", title: "Disconnected from test-laptop", detail: "Sessions keep running on the machine.", action: { kind: "connect", label: "Connect" } });
    expect(bannerInfo("test-laptop", { kind: "reset" }, 0, IPHONE)).toMatchObject({ tone: "warn", action: { kind: "add", label: "Pair again" } });
    expect(bannerInfo("test-laptop", { kind: "unpaired" }, 0, { device: "Mac" })).toMatchObject({ detail: "test-laptop unpaired this Mac.", action: { kind: "pair" } });
    expect(bannerInfo("test-laptop", { kind: "connected" }, 0, IPHONE)).toBeUndefined();
    expect(bannerInfo("test-laptop", { kind: "connecting" }, 0, IPHONE)).toBeUndefined();
    expect(bannerInfo("test-laptop", { kind: "connecting", progress: "Reconnecting" }, 0, IPHONE)).toEqual({ tone: "info", title: "Reconnecting to test-laptop", busy: true });
    // Defect: an offline device reads "Reconnecting · attempt 1" while no attempt can run.
    expect(bannerInfo("test-laptop", { kind: "offline", attempt: 1, lastSeen: 1_000, network: false }, 1_000 + 2 * MINUTE, IPHONE)).toMatchObject({ detail: "Waiting for network · last seen 2m ago" });
  });
  // Defects: an SSH machine behind a down Mac offers a Retry that can't reach it, or its refused login has no Sign in.
  test("the desktop's own states", () => {
    expect(bannerInfo("netcup", { kind: "offline", through: "This Mac" }, 0, { device: "Mac" })).toEqual({ tone: "warn", title: "netcup is offline", detail: "Reached through This Mac" });
    expect(bannerInfo("netcup", { kind: "needs-sign-in" }, 0, { device: "Mac" })).toMatchObject({ tone: "warn", title: "netcup needs sign-in", action: { kind: "sign-in", label: "Sign in" } });
    expect(bannerInfo("netcup", { kind: "sign-in-refused" }, 0, { device: "Mac" })).toMatchObject({ title: "netcup refused sign-in", action: { kind: "sign-in" } });
    expect(bannerInfo("This Mac", { kind: "connecting", progress: "Updating" }, 0, { device: "Mac" })).toEqual({ tone: "info", title: "This Mac is updating", busy: true });
  });
  test("the short line uses the same words", () => {
    const mac = { device: "Mac" };
    expect(connectionLine({ kind: "connecting" }, 0, mac)).toBeUndefined();
    expect(connectionLine({ kind: "connected" }, 0, mac)).toBeUndefined();
    expect(connectionLine({ kind: "connecting", progress: "Reconnecting" }, 0, mac)).toEqual({ word: "Reconnecting…" });
    expect(connectionLine({ kind: "connecting", progress: "Updating" }, 0, mac)).toEqual({ word: "Updating…" });
    expect(connectionLine({ kind: "offline", lastSeen: NOW }, NOW + 2 * MINUTE, mac)).toEqual({ word: "Offline", detail: "last seen 2m ago", action: { kind: "retry", label: "Retry" } });
    expect(connectionLine({ kind: "offline", lastSeen: NOW, network: false }, NOW + 2 * MINUTE, mac)).toMatchObject({ word: "Offline", detail: "waiting for network · last seen 2m ago" });
    expect(connectionLine({ kind: "offline", through: "This Mac" }, 0, mac)).toEqual({ word: "Offline", detail: "reached through This Mac" });
    expect(connectionLine({ kind: "unpaired" }, 0, mac)).toEqual({ word: "Needs pairing", detail: "unpaired this Mac", action: { kind: "pair", label: "Pair again" } });
    expect(connectionLine({ kind: "disconnected" }, 0, mac)).toEqual({ word: "Disconnected", detail: "sessions keep running", action: { kind: "connect", label: "Connect" } });
    expect(connectionLine({ kind: "needs-sign-in" }, 0, mac)).toMatchObject({ word: "Needs sign-in" });
  });
  // Defect: a dot reads green while a machine reconnects, or red for a disconnect the user chose.
  test.each([[{ kind: "connected" }, "on"], [{ kind: "connecting" }, "pending"], [{ kind: "disconnected" }, "off"], [{ kind: "offline" }, "failed"], [{ kind: "reset" }, "failed"], [{ kind: "sign-in-refused" }, "failed"]] as const)("%j has tone %s", (state, tone) => {
    expect(connectionTone(state)).toBe(tone);
  });
});

describe("banners for several machines", () => {
  const at = (machine: string, state: ConnectionState) => ({ machine, name: machine, state });
  const offline = (lastSeen = NOW): ConnectionState => ({ kind: "offline", lastSeen, attempt: 4 });
  const blip: ConnectionState = { kind: "connecting", progress: "Reconnecting" };
  const banners = (...machines: ReturnType<typeof at>[]) => machineBanners(machines, NOW + 2 * MINUTE, IPHONE);
  test("none while each is reachable or in its quiet period", () => {
    expect(banners()).toEqual([]);
    expect(banners(at("A", { kind: "connected" }), at("B", { kind: "connecting" }))).toEqual([]);
  });
  // Defect: one machine in trouble gets a list card instead of today's card.
  test("one machine keeps its own card", () => {
    expect(banners(at("A", offline()), at("B", { kind: "connected" }))).toEqual([{ kind: "machine", machine: "A", info: bannerInfo("A", offline(), NOW + 2 * MINUTE, IPHONE) }]);
  });
  // Defect: a stack of spinner cards for one network blip.
  test("several inside their grace share one quiet card", () => {
    const [card] = banners(at("A", blip), at("B", blip), at("C", { kind: "connecting", progress: "Connecting" }));
    expect(card).toMatchObject({ kind: "group", info: { tone: "info", title: "3 machines aren’t connected", busy: true } });
    expect(banners(at("A", blip), at("B", blip))[0].info.title).toBe("Reconnecting to 2 machines");
  });
  // Defects: the count is wrong, a row loses its own action, or a retrying machine splits the card into singles.
  test("several in trouble share one card with a row each", () => {
    const [card] = banners(at("A", offline()), at("B", offline()));
    expect(card).toMatchObject({ kind: "group", info: { tone: "warn", title: "2 machines are offline" }, retryAll: ["A", "B"] });
    if (card.kind !== "group") throw new Error("expected a group");
    expect(card.rows).toEqual([
      { machine: "A", name: "A", word: "Offline", detail: "last seen 2m ago", action: { kind: "retry", label: "Retry" } },
      { machine: "B", name: "B", word: "Offline", detail: "last seen 2m ago", action: { kind: "retry", label: "Retry" } },
    ]);
    const mixed = banners(at("A", blip), at("B", offline()));
    expect(mixed).toMatchObject([{ kind: "group", info: { tone: "warn", title: "2 machines aren’t connected" }, rows: [{ machine: "A", busy: true, word: "Reconnecting…" }, { machine: "B", word: "Offline" }] }]);
    expect(mixed[0]).not.toHaveProperty("retryAll");
  });
  // Addendum 2026-11-02. Defect: Retry all redials a machine that needs Connect or Pair again, which needs a deliberate act.
  test("Retry all covers exactly the machines whose action is Retry", () => {
    const [card] = banners(at("A", offline()), at("B", { kind: "unpaired" }), at("C", offline()), at("D", { kind: "disconnected" }));
    expect(card).toMatchObject({ kind: "group", info: { tone: "warn", title: "4 machines aren’t connected" }, retryAll: ["A", "C"] });
    expect(banners(at("A", offline()), at("B", { kind: "unpaired" }))[0]).not.toHaveProperty("retryAll");
  });
  // Defect: machines each disconnected on purpose read as a warning.
  test("machines disconnected on purpose stay neutral", () => {
    expect(banners(at("A", { kind: "disconnected" }), at("B", { kind: "disconnected" }))).toMatchObject([{ info: { tone: "info", title: "Disconnected from 2 machines" } }]);
  });
  // Defects: one card per machine while the phone has no network, each with a Retry that can't help.
  test("without network one card is about the phone", () => {
    const waiting: ConnectionState = { kind: "offline", lastSeen: NOW, network: false };
    expect(banners(at("A", waiting), at("B", waiting), at("C", blip))).toEqual([{ kind: "device", info: { tone: "warn", title: "This iPhone is offline", detail: "Waiting for network" } }]);
    // A machine that needs pairing still needs it once the network is back.
    expect(banners(at("A", waiting), at("B", { kind: "unpaired" }))).toEqual([
      { kind: "device", info: { tone: "warn", title: "This iPhone is offline", detail: "Waiting for network" } },
      { kind: "machine", machine: "B", info: bannerInfo("B", { kind: "unpaired" }, NOW + 2 * MINUTE, IPHONE) },
    ]);
  });
  test("a listed machine in its quiet period after Retry stays a busy row of the card", () => {
    const listed = new Set(["A", "B"]);
    const quiet: ConnectionState = { kind: "connecting" };
    const options = { ...IPHONE, listed };
    const retried = machineBanners([at("A", quiet), at("B", offline())], NOW + 2 * MINUTE, options);
    expect(retried).toMatchObject([{ kind: "group", info: { tone: "warn", title: "2 machines aren’t connected" }, rows: [{ machine: "A", busy: true, word: "Connecting…" }, { machine: "B", word: "Offline" }] }]);
    const all = machineBanners([at("A", quiet), at("B", quiet)], NOW + 2 * MINUTE, options);
    expect(all).toMatchObject([{ kind: "group", info: { tone: "info", title: "Connecting to 2 machines", busy: true } }]);
    expect(machineBanners([at("A", quiet), at("B", offline())], NOW + 2 * MINUTE, { ...IPHONE, listed: new Set(["B"]) })).toMatchObject([{ kind: "machine", machine: "B" }]);
  });
  // Review M4. Defect: the desktop folds its machines into a card that names the computer, whose own
  // daemon is connected, and drops that daemon's own outage with its Retry.
  test("without the device card each machine waiting for network is a row of its own", () => {
    const waiting: ConnectionState = { kind: "offline", lastSeen: NOW, network: false };
    const [card] = machineBanners([at("This Mac", offline()), at("A", waiting), at("B", waiting)], NOW + 2 * MINUTE, { device: "Mac", deviceCard: false });
    expect(card).toMatchObject({ kind: "group", info: { tone: "warn", title: "3 machines are offline" } });
    if (card.kind !== "group") throw new Error("expected a group");
    expect(card.rows.map(row => [row.machine, row.detail])).toEqual([["This Mac", "last seen 2m ago"], ["A", "waiting for network · last seen 2m ago"], ["B", "waiting for network · last seen 2m ago"]]);
    expect(machineBanners([at("A", waiting)], NOW + 2 * MINUTE, { device: "Mac", deviceCard: false })).toMatchObject([{ kind: "machine", machine: "A", info: { title: "A is offline", detail: "Waiting for network · last seen 2m ago" } }]);
  });
  // Defect: a long or repeated machine name is cut or merged, so two machines named alike read as one.
  test("rows keep every name whole and apart", () => {
    const long = "example-mac-pro-with-a-very-long-host-name.local";
    const [card] = machineBanners([{ machine: "a", name: long, state: offline() }, { machine: "b", name: "Atlas", state: offline() }, { machine: "c", name: "Atlas", state: offline() }], NOW + 2 * MINUTE, IPHONE);
    if (card.kind !== "group") throw new Error("expected a group");
    expect(card.rows.map(row => [row.machine, row.name])).toEqual([["a", long], ["b", "Atlas"], ["c", "Atlas"]]);
  });
});

describe("why a machine past its grace is unreachable", () => {
  const failing = (reason: string): HostStatus => ({ kind: "reconnecting", attempt: 4, lastError: { reason, message: "dial failed" }, nextRetryAt: null });
  const past = (reason: string, address?: string) => daemonState({ status: failing(reason), grace: false, slow: false, network: true, lastSeen: NOW - 2 * MINUTE }, address === undefined ? {} : { address });
  test("a gateway answer without the daemon says to start its backend instead of calling an awake machine offline, and keeps Retry", () => {
    expect(bannerInfo("Atlas", past("gateway"), NOW, IPHONE)).toEqual({ tone: "warn", title: "Atlas’s backend isn’t running", detail: "Start it on that machine.", action: { kind: "retry", label: "Retry" } });
    expect(connectionLine(past("gateway"), NOW, IPHONE)).toEqual({ word: "Offline", detail: "backend isn’t running · last seen 2m ago", action: { kind: "retry", label: "Retry" } });
  });
  test.each(["http://100.101.7.9:3785", "https://atlas.tail1234.ts.net"])("no answer at the tailnet address %s suggests Tailscale on this device, which was never hinted", (address) => {
    expect(bannerInfo("Atlas", past("unreachable", address), NOW, IPHONE)).toEqual({ tone: "warn", title: "Can’t reach Atlas", detail: "Check that Tailscale is connected on this iPhone.", action: { kind: "retry", label: "Retry" } });
    expect(bannerInfo("Atlas", past("unreachable", address), NOW, { device: "phone" })?.detail).toBe("Check that Tailscale is connected on this phone.");
    expect(connectionLine(past("unreachable", address), NOW, IPHONE)?.detail).toBe("check Tailscale · last seen 2m ago");
  });
  test("no answer elsewhere says it can't reach the machine, with the usual detail and no Tailscale hint", () => {
    expect(bannerInfo("Atlas", past("unreachable", "http://192.168.1.20:3785"), NOW, IPHONE)).toEqual({ tone: "warn", title: "Can’t reach Atlas", detail: "Reconnecting · attempt 4 · last seen 2m ago", action: { kind: "retry", label: "Retry" } });
    expect(bannerInfo("Atlas", past("unreachable"), NOW, IPHONE)?.title).toBe("Can’t reach Atlas");
    expect(connectionLine(past("unreachable", "http://192.168.1.20:3785"), NOW, IPHONE)?.detail).toBe("last seen 2m ago");
  });
  test("every other cause reads as today, and a cause never hides an update, a bridge, no network or a saved copy", () => {
    expect(bannerInfo("Atlas", past("closed", "http://100.101.7.9:3785"), NOW, IPHONE)).toMatchObject({ title: "Atlas is offline", detail: "Reconnecting · attempt 4 · last seen 2m ago" });
    expect(bannerInfo("Atlas", past("timeout", "http://100.101.7.9:3785"), NOW, IPHONE)?.title).toBe("Atlas is offline");
    expect(bannerInfo("Atlas", past("gateway"), NOW, { ...IPHONE, savedAt: NOW - MINUTE })).toMatchObject({ title: "Atlas is offline", detail: "Last updated 1m ago" });
    const waiting = daemonState({ status: failing("unreachable"), grace: false, slow: false, network: false }, { address: "http://100.101.7.9:3785" });
    expect(bannerInfo("Atlas", waiting, NOW, IPHONE)).toMatchObject({ title: "Atlas is offline", detail: "Waiting for network" });
    expect(connectionLine(waiting, NOW, IPHONE)?.detail).toBe("waiting for network");
    expect(bannerInfo("Atlas", { kind: "offline", cause: "gateway", through: "Studio" }, NOW, IPHONE)).toMatchObject({ title: "Atlas is offline", detail: "Reached through Studio" });
    expect(bannerInfo("Atlas", { kind: "offline", cause: "gateway", update: "backend", message: "Update it" }, NOW, IPHONE)).toMatchObject({ title: "Can’t connect to Atlas", detail: "Update it" });
    expect(offlineCause("Atlas", { kind: "connecting", progress: "Reconnecting" }, IPHONE)).toBeUndefined();
  });
});

describe("a version the machine refuses", () => {
  const MAC = { device: "Mac" };
  async function refusedBy(refuse: (socket: SyntheticSocket) => void): Promise<HostStatus> {
    let socket: SyntheticSocket | undefined;
    const connector = createConnector({ connectInfo: async () => ({ url: "wss://studio.test/ws", ticket: "ticket" }), openSocket: () => (socket = syntheticSocket()), client: { id: "status-test", name: "Status test", kind: "mobile", app: "minibot" }, features: ["gateway-stream-v1"] });
    for (let tick = 0; tick < 10 && !socket; tick++) await Promise.resolve();
    if (!socket) throw new Error("the connector never dialed");
    socket.open(); refuse(socket);
    const status = connector.status; connector.close();
    return status;
  }
  const projected = (status: HostStatus) => daemonState({ status, grace: false, slow: false, network: true });
  test.each([
    ["a newer daemon's bye", (socket: SyntheticSocket) => socket.frame({ t: "bye", reason: "protocol_mismatch", message: "raw", supported: [PROTOCOL_GENERATION + 1] }), "This app is older than this machine's backend. Install the latest app.", undefined, "update this app"],
    ["a newer daemon's welcome", (socket: SyntheticSocket) => socket.frame({ t: "welcome", protocol: PROTOCOL_GENERATION + 1, bootId: "b", environmentId: "e", namespace: "dev", build: "b", methods: [], topics: [], capabilities: [] }), "This app is older than this machine's backend. Install the latest app.", undefined, "update this app"],
    ["an older daemon's bye", (socket: SyntheticSocket) => socket.frame({ t: "bye", reason: "protocol_mismatch", message: "raw", supported: [PROTOCOL_GENERATION - 1] }), "This machine's backend is older than this app. Update the backend on that machine.", "retry", "update its backend"],
    ["a close without a bye", (socket: SyntheticSocket) => socket.drop(4426), "This app and this machine's backend are incompatible versions. Update both.", "retry", "update the app and its backend"],
  ] as const)("%s keeps the connector's words and offers Retry only when updating that machine can help", async (_name, refuse, detail, action, line) => {
    const state = projected(await refusedBy(refuse));
    const info = bannerInfo("Studio", state, NOW, MAC);
    expect(info).toMatchObject({ tone: "warn", title: "Can’t connect to Studio", detail });
    expect(info?.action?.kind).toBe(action);
    expect(connectionLine(state, NOW, MAC)).toEqual({ word: "Offline", detail: line, ...(action ? { action: { kind: "retry", label: "Retry" } } : {}) });
  });
  test("this Mac's own newer service, refused before any socket, asks for the latest app and offers no Retry", () => {
    const state = projected({ kind: "failed", reason: "app_outdated", message: "Installed build 0.3.0 (protocol 2) is newer than bundled 0.1.0 (protocol 1). Update this app; the shared service will not be downgraded." });
    expect(bannerInfo("This Mac", state, NOW, MAC)).toEqual({ tone: "warn", title: "Can’t connect to This Mac", detail: "Installed build 0.3.0 (protocol 2) is newer than bundled 0.1.0 (protocol 1). Update this app; the shared service will not be downgraded." });
  });
  test("an ordinary failure still reads offline with Retry", () => {
    expect(bannerInfo("Studio", projected({ kind: "failed", reason: "environment_offline", message: "Not reachable right now" }), NOW, MAC)).toEqual({ tone: "warn", title: "Studio is offline", detail: "Not reachable right now", action: { kind: "retry", label: "Retry" } });
  });
});

type SyntheticSocket = SocketLike & { open(): void; frame(value: unknown): void; drop(code: number): void };
function syntheticSocket(): SyntheticSocket {
  const socket: SyntheticSocket = {
    binaryType: "arraybuffer", readyState: 0, onopen: null, onmessage: null, onclose: null, onerror: null,
    send() {}, close() { socket.readyState = 3; socket.onclose?.({ code: 1000, reason: "closed" }); },
    open() { socket.readyState = 1; socket.onopen?.(); },
    frame(value) { socket.onmessage?.({ data: JSON.stringify(value) }); },
    drop(code) { socket.readyState = 3; socket.onclose?.({ code, reason: "dropped" }); },
  };
  return socket;
}
