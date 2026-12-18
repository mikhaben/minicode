import type { HostStatus } from "@minicode/host";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { CONNECTING_SHOWN_AFTER_MS, CONNECTING_SHOWN_FOR_MS, createConnectionGrace, RECONNECT_GRACE_MS } from "./machineConnection";
import { daemonState, rowDaemonState, shownDaemonState } from "./machineStatus";

const OPEN = { kind: "open", welcome: {} } as HostStatus;
const RECONNECTING: HostStatus = { kind: "reconnecting", attempt: 2, lastError: { reason: "closed", message: "Connection closed" }, nextRetryAt: null };

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

describe("a connection's grace", () => {
  test("a drop is quiet for two seconds, reconnecting until the grace ends, then offline", () => {
    const onChange = vi.fn();
    const grace = createConnectionGrace(OPEN, { network: true, onChange, lastHeard: () => 5_000 });
    grace.update(RECONNECTING);
    expect(daemonState(grace.connection)).toEqual({ kind: "connecting" });
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 1);
    expect(daemonState(grace.connection)).toEqual({ kind: "connecting" });
    vi.advanceTimersByTime(1);
    expect(daemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Reconnecting" });
    vi.advanceTimersByTime(RECONNECT_GRACE_MS - CONNECTING_SHOWN_AFTER_MS - 1);
    expect(grace.connection.grace).toBe(true);
    vi.advanceTimersByTime(1);
    expect(daemonState(grace.connection)).toEqual({ kind: "offline", lastSeen: 5_000, attempt: 2, message: "Connection closed" });
    expect(onChange).toHaveBeenCalledTimes(2);
  });
  test("a reconnect that opens within two seconds shows nothing: the requested upper bound for feedback", () => {
    const grace = createConnectionGrace(OPEN, { network: true, onChange: () => {} });
    grace.update(RECONNECTING);
    vi.advanceTimersByTime(1_999);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connecting" });
    expect(rowDaemonState(grace.connection)).toEqual({ kind: "connected" });
    grace.update(OPEN);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connected" });
    expect(CONNECTING_SHOWN_AFTER_MS).toBe(2_000);
    expect(CONNECTING_SHOWN_FOR_MS).toBe(2_000);
    expect(RECONNECT_GRACE_MS).toBe(10_000);
  });
  test("a shown reconnecting notice stays two seconds after the link opens, while the link already counts as connected", () => {
    const onChange = vi.fn();
    const grace = createConnectionGrace(OPEN, { network: true, onChange, lastHeard: () => 5_000 });
    grace.update(RECONNECTING);
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS + 500);
    grace.update(OPEN);
    expect(daemonState(grace.connection)).toEqual({ kind: "connected" });
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Reconnecting" });
    vi.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS - 501);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Reconnecting" });
    vi.advanceTimersByTime(1);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connected" });
    expect(onChange).toHaveBeenCalledTimes(2);
  });
  test("a notice shown two seconds or more ends with the open", () => {
    const grace = createConnectionGrace({ kind: "connecting" }, { network: true, onChange: () => {} });
    grace.start();
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS + CONNECTING_SHOWN_FOR_MS);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Connecting" });
    grace.update(OPEN);
    expect(shownDaemonState(grace.connection)).toEqual({ kind: "connected" });
  });
  test("a machine row not yet heard from in this run has no state for two seconds, then reads Connecting…, and Online once open", () => {
    const grace = createConnectionGrace({ kind: "connecting" }, { network: true, onChange: () => {} });
    grace.start();
    expect(rowDaemonState(grace.connection)).toBeUndefined();
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS - 1);
    expect(rowDaemonState(grace.connection)).toBeUndefined();
    vi.advanceTimersByTime(1);
    expect(rowDaemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Connecting" });
    const opened = createConnectionGrace({ kind: "connecting" }, { network: true, onChange: () => {} });
    opened.start();
    opened.update(OPEN);
    expect(rowDaemonState(opened.connection)).toEqual({ kind: "connected" });
  });
  test("a machine row whose dial began after a grace ran out keeps reading offline until the notice is due", () => {
    const grace = createConnectionGrace(OPEN, { network: true, onChange: () => {}, lastHeard: () => 5_000 });
    grace.update(RECONNECTING);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS);
    grace.start();
    expect(rowDaemonState(grace.connection)).toEqual({ kind: "offline", lastSeen: 5_000, attempt: 2, message: "Connection closed" });
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS);
    expect(rowDaemonState(grace.connection)).toEqual({ kind: "connecting", progress: "Reconnecting" });
    grace.update(OPEN);
    vi.advanceTimersByTime(CONNECTING_SHOWN_FOR_MS);
    grace.update(RECONNECTING);
    expect(rowDaemonState(grace.connection)).toEqual({ kind: "connected" });
  });
  // Defect: the backoff's own retries during an outage restart the grace, so the warning never stays.
  test("the backoff's retries after the grace do not start another", () => {
    const grace = createConnectionGrace(OPEN, { network: true, onChange: () => {} });
    grace.update(RECONNECTING);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS);
    grace.update({ kind: "connecting" });
    grace.update(RECONNECTING);
    expect(grace.connection.grace).toBe(false);
  });
  // Defects: a first connect skips its grace, or one already running is extended by Retry.
  test("start opens a grace once, and only for a dial", () => {
    const onChange = vi.fn();
    const grace = createConnectionGrace({ kind: "connecting" }, { network: true, onChange });
    expect(grace.start()).toBe(true);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS / 2);
    expect(grace.start()).toBe(false);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS / 2);
    expect(daemonState(grace.connection)).toEqual({ kind: "offline" });
    expect(createConnectionGrace(OPEN, { network: true, onChange }).start()).toBe(false);
  });
  // Defect: an app away when the grace is due shows the warning on return before redialing.
  test("a held grace stays on past its deadline, and restart gives a fresh one", () => {
    let held = true;
    const grace = createConnectionGrace(OPEN, { network: true, onChange: () => {}, held: () => held });
    grace.update(RECONNECTING);
    vi.advanceTimersByTime(RECONNECT_GRACE_MS * 2);
    expect(grace.connection.grace).toBe(true);
    held = false;
    grace.restart();
    vi.advanceTimersByTime(RECONNECT_GRACE_MS - 1);
    expect(grace.connection.grace).toBe(true);
    vi.advanceTimersByTime(1);
    expect(grace.connection.grace).toBe(false);
  });
  // Defect: an offline machine without network reads "Reconnecting · attempt n" while no attempt can run.
  test("without network the offline state says so", () => {
    const grace = createConnectionGrace(OPEN, { network: true, onChange: () => {} });
    grace.setNetwork(false);
    grace.update(RECONNECTING);
    expect(rowDaemonState(grace.connection)).toMatchObject({ kind: "offline", network: false });
    vi.advanceTimersByTime(CONNECTING_SHOWN_AFTER_MS);
    expect(shownDaemonState(grace.connection)).toMatchObject({ kind: "offline", network: false });
    expect(daemonState(grace.connection)).toMatchObject({ kind: "offline", network: false });
  });
  // Defect: a stopped grace still fires and announces a change for a machine that left.
  test("stop clears its timers", () => {
    const onChange = vi.fn();
    const grace = createConnectionGrace(OPEN, { network: true, onChange });
    grace.update(RECONNECTING);
    grace.stop();
    vi.advanceTimersByTime(RECONNECT_GRACE_MS);
    expect(onChange).not.toHaveBeenCalled();
  });
});
