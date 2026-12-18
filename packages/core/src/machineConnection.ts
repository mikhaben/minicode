import type { HostStatus } from "@minicode/host";

/**
 * Owner policy (2026-10-12): a machine that is connecting or reconnecting shows a spinner for at
 * most this long; only one still unreachable after it gets the offline warning.
 */
export const RECONNECT_GRACE_MS = 10_000;
export const CONNECTING_SHOWN_AFTER_MS = 2_000;
export const CONNECTING_SHOWN_FOR_MS = 2_000;

/**
 * One machine's connection: its connector's status, when the machine was last heard from before
 * its open connection dropped (D15), `grace` from the start of a connect or reconnect until it
 * opens or `RECONNECT_GRACE_MS` pass, `slow` once that grace has run `CONNECTING_SHOWN_AFTER_MS`
 * without the connection opening, and `network` false while the device has no network.
 */
export type MachineConnection = { status: HostStatus; lastSeen?: number; grace: boolean; slow: boolean; checking?: boolean; lapsed?: true; network: boolean };

export type ConnectionGrace = {
  readonly connection: MachineConnection;
  /** Follows a new status: a drop starts a grace, the backoff's own retries during an outage do not. The caller announces the change. */
  update(status: HostStatus): void;
  /** Starts a grace for a machine that is dialing; one already running keeps its deadline. Announces and answers whether it started one. */
  start(): boolean;
  /** Replaces any grace with a fresh one, as after a return from the background. */
  restart(): boolean;
  /** The device's connectivity; the caller announces the change. */
  setNetwork(online: boolean): void;
  setProbing(pending: boolean): void;
  stop(): void;
};

/**
 * The grace rules for one machine's connection, shared by every app's connection runtime.
 * `onChange` hears what the timers and `start` change; `held` keeps a due grace on while the
 * app is away (iOS runs a suspended app's timers late), so the return starts a fresh one;
 * `lastHeard` is when the connection last heard the machine, at the moment it drops.
 */
export function createConnectionGrace(status: HostStatus, options: { network: boolean; onChange(): void; held?(): boolean; lastHeard?(): number | undefined }): ConnectionGrace {
  let connection: MachineConnection = { status, grace: false, slow: false, network: options.network };
  let graceTimer: ReturnType<typeof setTimeout> | undefined;
  let slowTimer: ReturnType<typeof setTimeout> | undefined;
  let shownTimer: ReturnType<typeof setTimeout> | undefined;
  let checkingTimer: ReturnType<typeof setTimeout> | undefined;
  let slowSince = 0;
  const clear = () => {
    for (const timer of [graceTimer, slowTimer, shownTimer, checkingTimer]) if (timer !== undefined) clearTimeout(timer);
    graceTimer = slowTimer = shownTimer = checkingTimer = undefined;
  };
  const arm = () => {
    if (graceTimer !== undefined) return;
    slowTimer = setTimeout(() => {
      slowTimer = undefined;
      if (!connection.grace || connection.slow) return;
      slowSince = Date.now();
      connection = { ...connection, slow: true };
      options.onChange();
    }, CONNECTING_SHOWN_AFTER_MS);
    graceTimer = setTimeout(() => {
      graceTimer = undefined;
      if (!connection.grace || options.held?.()) return;
      connection = { ...connection, grace: false, slow: false, lapsed: true };
      options.onChange();
    }, RECONNECT_GRACE_MS);
  };
  const keepShown = () => {
    shownTimer = setTimeout(() => {
      shownTimer = undefined;
      if (connection.grace || !connection.slow) return;
      connection = { ...connection, slow: false };
      options.onChange();
    }, slowSince + CONNECTING_SHOWN_FOR_MS - Date.now());
  };
  const start = () => {
    const kind = connection.status.kind;
    if (connection.grace || kind === "open" || kind === "failed") return false;
    connection = { ...connection, grace: true, slow: false };
    arm();
    options.onChange();
    return true;
  };
  return {
    get connection() { return connection; },
    update(next) {
      const wasOpen = connection.status.kind === "open";
      if (checkingTimer !== undefined) clearTimeout(checkingTimer);
      checkingTimer = undefined;
      if (connection.checking) slowSince = Date.now();
      const lastSeen = next.kind !== "open" && wasOpen ? options.lastHeard?.() ?? Date.now() : connection.lastSeen;
      const grace = next.kind !== "open" && next.kind !== "failed" && (wasOpen || connection.grace);
      const shown = next.kind === "open" && connection.slow && Date.now() - slowSince < CONNECTING_SHOWN_FOR_MS;
      if (!grace) clear();
      connection = {
        status: next, grace, slow: shown || (grace && !!(connection.slow || connection.checking)), network: connection.network,
        ...(lastSeen === undefined ? {} : { lastSeen }), ...(next.kind !== "open" && connection.lapsed ? { lapsed: true as const } : {}),
      };
      if (grace) arm();
      if (shown) keepShown();
    },
    start,
    restart() {
      clear();
      connection = { ...connection, grace: false, slow: false };
      return start();
    },
    setNetwork(online) { if (online !== connection.network) connection = { ...connection, network: online }; },
    setProbing(pending) {
      if (checkingTimer !== undefined) clearTimeout(checkingTimer);
      checkingTimer = undefined;
      if (pending && connection.status.kind === "open") {
        checkingTimer = setTimeout(() => {
          connection = { ...connection, checking: true };
          options.onChange();
        }, CONNECTING_SHOWN_AFTER_MS);
      } else if (connection.checking) {
        connection = { ...connection, checking: false };
        options.onChange();
      }
    },
    stop: clear,
  };
}

/** Whether two `connectionOf` answers name the same connection: the same parts, each the same value or object. */
export const sameConnection = (a: readonly unknown[], b: readonly unknown[]) =>
  a.length === b.length && a.every((part, index) => Object.is(part, b[index]));
