import { PROTOCOL_MISMATCH_TEXT } from "@minicode/host";
import { formatAgo } from "./time";
import type { MachineState } from "./environments";
import type { MachineConnection } from "./machineConnection";
import { isTailnetAddress } from "./tailnet";

/** One machine's connection as both phones name it; a refused or failed connection is `offline`, with its reason shown beside the word. */
export type MachineStatusKind = "online" | "connecting" | "reconnecting" | "offline" | "disconnected" | "needs-pairing" | "needs-sign-in" | "sign-in-refused";

export const MACHINE_STATUS_WORD: Readonly<Record<MachineStatusKind, string>> = {
  online: "Online", connecting: "Connecting…", reconnecting: "Reconnecting…", offline: "Offline", disconnected: "Disconnected", "needs-pairing": "Needs pairing",
  "needs-sign-in": "Needs sign-in", "sign-in-refused": "Sign-in refused",
};

const ENVIRONMENT_STATUS: Readonly<Record<MachineState, MachineStatusKind>> = {
  connected: "online", connecting: "connecting", offline: "offline", disconnected: "disconnected", problem: "needs-pairing",
};
export function environmentStatusKind(state: MachineState): MachineStatusKind { return ENVIRONMENT_STATUS[state]; }

/**
 * A paired machine's kind from its connection. `grace` is the native runtime's window after a connect or drop;
 * once it has passed, a machine still dialing counts as offline. Without native connection data the status decides alone.
 */
export function machineStatusKind({ status, grace }: { status: { kind: string; reason?: string }; grace?: boolean }): MachineStatusKind {
  if (status.kind === "open") return "online";
  if (status.kind === "failed") return status.reason === "unpaired" || status.reason === "environment_mismatch" ? "needs-pairing" : "offline";
  if (grace === false) return "offline";
  return status.kind === "reconnecting" ? "reconnecting" : "connecting";
}

/** "3 d 2 h", "4 h 12 min", "7 min". */
export function machineDuration(milliseconds: number): string {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  return seconds >= 86400 ? `${Math.floor(seconds / 86400)} d ${Math.floor(seconds % 86400 / 3600)} h` : seconds >= 3600 ? `${Math.floor(seconds / 3600)} h ${Math.floor(seconds % 3600 / 60)} min` : `${Math.floor(seconds / 60)} min`;
}

/** A machine's Status line: "Online · up 3 d 2 h", "Offline · last seen 5m ago", or the word alone. */
export function machineStatusText(kind: MachineStatusKind, { startedAt, lastSeen, now }: { startedAt?: number; lastSeen?: number; now: number }): string {
  const word = MACHINE_STATUS_WORD[kind];
  if (kind === "online" && startedAt !== undefined) return `${word} · up ${machineDuration(now - startedAt)}`;
  if (kind === "offline" && lastSeen !== undefined) return `${word} · last seen ${formatAgo(lastSeen, now, "compact")}`;
  return word;
}

/** A banner or gate's sentence for the same state, naming the machine. */
export function machineStatusTitle(kind: MachineStatusKind, name: string): string {
  switch (kind) {
    case "online": return `${name} is online`;
    case "connecting": return `Connecting to ${name}`;
    case "reconnecting": return `Reconnecting to ${name}`;
    case "offline": return `${name} is offline`;
    case "disconnected": return `Disconnected from ${name}`;
    case "needs-pairing": return `${name} needs pairing`;
    case "needs-sign-in": return `${name} needs sign-in`;
    case "sign-in-refused": return `${name} refused sign-in`;
  }
}

/**
 * How one machine's connection is doing, as banners, the desktop's rail, chip and notice, and the
 * phone's machine pages show it. `progress` names a dial that has gone `CONNECTING_SHOWN_AFTER_MS`
 * without opening (`Updating` is this computer's backend during an update this app started);
 * `network` false is an offline machine the device has no network to reach; `through` names the
 * machine an SSH machine is reached through while that one is down. `update` is a machine that
 * refused this app's version, naming what must update first. `needs-sign-in` and
 * `sign-in-refused` are an SSH machine's refused logins.
 */
export type ConnectionState =
  | { kind: "connected" | "disconnected" | "unpaired" | "reset" | "needs-sign-in" | "sign-in-refused" }
  | { kind: "connecting"; progress?: "Checking" | "Connecting" | "Reconnecting" | "Updating" }
  | { kind: "offline"; attempt?: number; lastSeen?: number; message?: string; network?: false; through?: string; update?: "app" | "backend" | "both"; cause?: OfflineCause };

export type OfflineCause = "gateway" | "unreachable" | "tailnet";
function causeOf(reason: string, address: string | undefined): OfflineCause | undefined {
  if (reason === "gateway") return "gateway";
  if (reason !== "unreachable") return undefined;
  return address !== undefined && isTailnetAddress(address) ? "tailnet" : "unreachable";
}

function updateOf(status: { reason: string; message: string }): "app" | "backend" | "both" | undefined {
  if (status.reason === "app_outdated") return "app";
  if (status.reason !== "protocol_mismatch") return undefined;
  return status.message === PROTOCOL_MISMATCH_TEXT.app ? "app" : status.message === PROTOCOL_MISMATCH_TEXT.backend ? "backend" : "both";
}

/**
 * A daemon's state from its connection: connecting during a connect's or reconnect's grace
 * (`RECONNECT_GRACE_MS`), Reconnecting once it was open before; offline once a dial outlasts it.
 */
export function daemonState(connection: MachineConnection, options: { address?: string } = {}): ConnectionState {
  const { status } = connection;
  if (status.kind === "open") return { kind: "connected" };
  if (connection.network && connection.grace) return connection.slow ? { kind: "connecting", progress: connection.lastSeen === undefined ? "Connecting" : "Reconnecting" } : { kind: "connecting" };
  const offline = { kind: "offline" as const, ...(connection.lastSeen === undefined ? {} : { lastSeen: connection.lastSeen }), ...(connection.network ? {} : { network: false as const }) };
  if (status.kind === "connecting") return offline;
  if (status.kind === "reconnecting") {
    const cause = causeOf(status.lastError.reason, options.address);
    return { ...offline, attempt: status.attempt, message: status.lastError.message, ...(cause ? { cause } : {}) };
  }
  if (status.reason === "unpaired") return { kind: "unpaired" };
  if (status.reason === "environment_mismatch") return { kind: "reset" };
  const update = updateOf(status);
  return { ...offline, message: status.message, ...(update ? { update } : {}) };
}

export const quietDial = (connection: MachineConnection) => connection.network && connection.grace && !connection.slow;

export function shownDaemonState(connection: MachineConnection, options: { address?: string } = {}): ConnectionState {
  if (connection.checking) return { kind: "connecting", progress: "Checking" };
  if (connection.network && connection.slow) return { kind: "connecting", progress: connection.lastSeen === undefined ? "Connecting" : "Reconnecting" };
  return daemonState(connection, options);
}

export function rowDaemonState(connection: MachineConnection, options: { address?: string } = {}): ConnectionState | undefined {
  if (!quietDial(connection)) return shownDaemonState(connection, options);
  if (connection.lapsed) return daemonState({ ...connection, grace: false }, options);
  return connection.lastSeen === undefined ? undefined : { kind: "connected" };
}

const CONNECTION_STATUS_KIND: Readonly<Record<ConnectionState["kind"], MachineStatusKind>> = {
  connected: "online", connecting: "connecting", disconnected: "disconnected", offline: "offline", unpaired: "needs-pairing", reset: "needs-pairing",
  "needs-sign-in": "needs-sign-in", "sign-in-refused": "sign-in-refused",
};
export function connectionStatusKind(state: ConnectionState): MachineStatusKind {
  return state.kind === "connecting" && (state.progress === "Reconnecting" || state.progress === "Updating") ? "reconnecting" : CONNECTION_STATUS_KIND[state.kind];
}
/** The state's word: "Offline", "Reconnecting…", "Updating…". */
export function connectionWord(state: ConnectionState): string {
  if (state.kind === "connecting" && state.progress === "Checking") return "Checking connection…";
  return state.kind === "connecting" && state.progress === "Updating" ? "Updating…" : MACHINE_STATUS_WORD[connectionStatusKind(state)];
}
export function connectionShown(state: ConnectionState): boolean {
  return state.kind !== "connected" && !(state.kind === "connecting" && state.progress === undefined);
}

/** `pair` pairs the machine again into its entry; `add` pairs a reset machine, a new environment at the same address, which replaces its entry. */
export type BannerAction = "connect" | "retry" | "pair" | "add" | "sign-in" | "reload";
export type BannerInfo = { tone: "warn" | "info"; title: string; detail?: string; busy?: true; action?: { kind: BannerAction; label: string } };
export const RESET_TEXT = "This machine was reset. Pair it again.";
const ACTIONS: Readonly<Record<BannerAction, { kind: BannerAction; label: string }>> = {
  connect: { kind: "connect", label: "Connect" }, retry: { kind: "retry", label: "Retry" }, pair: { kind: "pair", label: "Pair again" },
  add: { kind: "add", label: "Pair again" }, "sign-in": { kind: "sign-in", label: "Sign in" }, reload: { kind: "reload", label: "Retry" },
};
/** What the state asks of the user: nothing while it connects or while its bridge is down. */
function stateAction(state: ConnectionState): BannerAction | undefined {
  switch (state.kind) {
    case "disconnected": return "connect";
    case "offline": return state.through === undefined && state.update !== "app" ? "retry" : undefined;
    case "unpaired": return "pair";
    case "reset": return "add";
    case "needs-sign-in": case "sign-in-refused": return "sign-in";
    default: return undefined;
  }
}
const UPDATE_LINE = { app: "update this app", backend: "update its backend", both: "update the app and its backend" } as const;

function shownCause(state: ConnectionState, savedAt?: number): OfflineCause | undefined {
  if (state.kind !== "offline" || state.update || state.through !== undefined || state.network === false || savedAt !== undefined) return undefined;
  return state.cause;
}
const CAUSE_LINE: Readonly<Record<OfflineCause, string | undefined>> = { gateway: "backend isn’t running", tailnet: "check Tailscale", unreachable: undefined };

export function offlineCause(name: string, state: ConnectionState, options: { device: string; savedAt?: number }): { title: string; detail?: string } | undefined {
  switch (shownCause(state, options.savedAt)) {
    case "gateway": return { title: `${name}’s backend isn’t running`, detail: "Start it on that machine." };
    case "tailnet": return { title: `Can’t reach ${name}`, detail: `Check that Tailscale is connected on this ${options.device}.` };
    case "unreachable": return { title: `Can’t reach ${name}` };
    case undefined: return undefined;
  }
}
const seenText = (lastSeen: number | undefined, now: number) => lastSeen === undefined ? "" : ` · last seen ${formatAgo(lastSeen, now, "compact")}`;

export function bannerInfo(name: string, state: ConnectionState, now: number, options: { device: string; savedAt?: number }): BannerInfo | undefined {
  const action = stateAction(state);
  const withAction = (info: BannerInfo): BannerInfo => action ? { ...info, action: ACTIONS[action] } : info;
  switch (state.kind) {
    case "connecting":
      if (state.progress === undefined) return undefined;
      if (state.progress === "Checking") return { tone: "info", title: `Checking connection to ${name}`, busy: true };
      return { tone: "info", title: state.progress === "Updating" ? `${name} is updating` : machineStatusTitle(connectionStatusKind(state), name), busy: true };
    case "disconnected": return withAction({ tone: "info", title: machineStatusTitle("disconnected", name), detail: "Sessions keep running on the machine." });
    case "offline": {
      if (state.update) return withAction({ tone: "warn", title: `Can’t connect to ${name}`, detail: state.message });
      const cause = offlineCause(name, state, options);
      const seen = seenText(state.lastSeen, now);
      const detail = cause?.detail ?? (options.savedAt !== undefined ? `Last updated ${formatAgo(options.savedAt, now, "compact")}`
        : state.through !== undefined ? `Reached through ${state.through}`
        : state.network === false ? `Waiting for network${seen}`
        : state.attempt === undefined ? state.message ?? "Not reachable" : `Reconnecting · attempt ${state.attempt}${seen}`);
      return withAction({ tone: "warn", title: cause?.title ?? machineStatusTitle("offline", name), detail });
    }
    case "unpaired": return withAction({ tone: "warn", title: machineStatusTitle("needs-pairing", name), detail: `${name} unpaired this ${options.device}.` });
    case "reset": return withAction({ tone: "warn", title: machineStatusTitle("needs-pairing", name), detail: RESET_TEXT });
    case "needs-sign-in": return withAction({ tone: "warn", title: machineStatusTitle("needs-sign-in", name), detail: "SSH asks for a password." });
    case "sign-in-refused": return withAction({ tone: "warn", title: machineStatusTitle("sign-in-refused", name), detail: "SSH refused the key. Check it in Connections." });
    case "connected": return undefined;
  }
}

/**
 * The state in a few words beside a machine's name, where its rail header, menu row or banner row
 * has one line: the word, a short detail and the action. Undefined while there is nothing to show.
 */
export function connectionLine(state: ConnectionState, now: number, options: { device: string }): { word: string; detail?: string; action?: { kind: BannerAction; label: string } } | undefined {
  if (!connectionShown(state)) return undefined;
  const action = stateAction(state);
  const detail = (() => {
    switch (state.kind) {
      case "offline": {
        if (state.update) return UPDATE_LINE[state.update];
        if (state.through !== undefined) return `reached through ${state.through}`;
        const seen = state.lastSeen === undefined ? undefined : `last seen ${formatAgo(state.lastSeen, now, "compact")}`;
        const cause = shownCause(state);
        const words = state.network === false ? "waiting for network" : cause && CAUSE_LINE[cause];
        return [words, seen].filter(Boolean).join(" · ");
      }
      case "disconnected": return "sessions keep running";
      case "unpaired": return `unpaired this ${options.device}`;
      case "reset": return "this machine was reset";
      case "needs-sign-in": return "SSH asks for a password";
      case "sign-in-refused": return "SSH refused the key";
      default: return undefined;
    }
  })();
  return { word: connectionWord(state), ...(detail ? { detail } : {}), ...(action ? { action: ACTIONS[action] } : {}) };
}

/** One machine a combined banner lists: its name, state word, short detail and action. */
export type MachineBannerRow = { machine: string; name: string; word: string; detail?: string; busy?: true; action?: { kind: BannerAction; label: string } };
/** One banner: a single machine's card, the device's own card, or one card listing several machines. */
export type MachineBanner =
  | { kind: "machine"; machine: string; info: BannerInfo }
  | { kind: "device"; info: BannerInfo }
  | { kind: "group"; info: BannerInfo; rows: MachineBannerRow[]; retryAll?: readonly string[] };

const GROUP_TITLE: Partial<Record<MachineStatusKind, (count: number) => string>> = {
  connecting: count => `Connecting to ${count} machines`,
  reconnecting: count => `Reconnecting to ${count} machines`,
  offline: count => `${count} machines are offline`,
  disconnected: count => `Disconnected from ${count} machines`,
  "needs-pairing": count => `${count} machines need pairing`,
  "needs-sign-in": count => `${count} machines need sign-in`,
};

export function machineBanners(
  machines: readonly { machine: string; name: string; state: ConnectionState }[],
  now: number,
  options: { device: string; savedAt?: number; listed?: ReadonlySet<string>; deviceCard?: false },
): MachineBanner[] {
  const visible = machines.filter(entry => connectionShown(entry.state));
  const quiet = machines.filter(entry => entry.state.kind === "connecting" && !connectionShown(entry.state) && options.listed?.has(entry.machine));
  const held = visible.length + quiet.length >= 2 ? quiet : [];
  const shown = machines.filter(entry => visible.includes(entry) || held.includes(entry));
  const waiting = options.deviceCard === false ? [] : shown.filter(entry => entry.state.kind === "offline" && entry.state.network === false);
  const device: MachineBanner[] = waiting.length ? [{ kind: "device", info: { tone: "warn", title: `This ${options.device} is offline`, detail: "Waiting for network" } }] : [];
  const offline = waiting.length > 0;
  // Without network every machine still dialing only waits for it too.
  const rest = shown.filter(entry => !waiting.includes(entry) && !(offline && (entry.state.kind === "connecting" || entry.state.kind === "offline")));
  if (rest.length === 0) return device;
  if (rest.length === 1) {
    const [only] = rest;
    const info = bannerInfo(only.name, only.state, now, options);
    return info ? [...device, { kind: "machine", machine: only.machine, info }] : device;
  }
  const rows: MachineBannerRow[] = rest.map(entry => {
    const line = connectionLine(entry.state, now, options) ?? { word: connectionWord(entry.state) };
    return { machine: entry.machine, name: entry.name, word: line.word, ...(line.detail ? { detail: line.detail } : {}), ...(entry.state.kind === "connecting" ? { busy: true as const } : {}), ...(line.action ? { action: line.action } : {}) };
  });
  const kinds = new Set(rest.map(entry => connectionStatusKind(entry.state)));
  const [kind] = kinds;
  const title = kinds.size === 1 && GROUP_TITLE[kind] ? GROUP_TITLE[kind](rest.length) : `${rest.length} machines aren’t connected`;
  if (rest.every(entry => entry.state.kind === "connecting")) return [...device, { kind: "group", info: { tone: "info", title, busy: true }, rows }];
  const tone = rest.some(entry => bannerInfo(entry.name, entry.state, now, options)?.tone === "warn") ? "warn" : "info";
  const retrying = rows.filter(row => row.action?.kind === "retry").map(row => row.machine);
  return [...device, { kind: "group", info: { tone, title }, rows, ...(retrying.length >= 2 ? { retryAll: retrying } : {}) }];
}

/** A status dot's color: green while live, yellow while getting there, red when it can't answer, grey when off. */
export type ConnectionTone = "on" | "pending" | "failed" | "off";
/** A machine's dot: connecting is on its way, disconnected is the user's choice, every other trouble can't answer. */
export function connectionTone(state: ConnectionState): ConnectionTone {
  switch (state.kind) {
    case "connected": return "on";
    case "connecting": return "pending";
    case "disconnected": return "off";
    case "offline": case "unpaired": case "reset": case "needs-sign-in": case "sign-in-refused": return "failed";
  }
}
