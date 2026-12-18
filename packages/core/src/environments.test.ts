import { expect, it } from "vitest";
import type { HostStatus } from "@minicode/host";
import { PROTOCOL_GENERATION, type Machine } from "@minicode/protocol";
import { deviceNameIssue, displayName, hasMachineChoice, initialMachine, machineStatusLabel, mergeEnvironments, peerStatusLabel, type Environment } from "./environments";

it("validates trimmed device names by code points, not UTF-16 units", () => {
  expect(deviceNameIssue(" \t\n ")).toEqual({ kind: "blank" });
  expect(deviceNameIssue("  Desk phone\t ")).toBeUndefined();
  for (const name of ["a\nb", "a\u0000b", "a\u0085b"]) {
    expect(deviceNameIssue(name)).toEqual({ kind: "control" });
  }
  expect(deviceNameIssue(`  ${"x".repeat(64)}  `)).toBeUndefined();
  expect(deviceNameIssue("x".repeat(65))).toEqual({ kind: "too-long", chars: 65 });
  expect(deviceNameIssue(`  ${"🐉".repeat(64)}  `)).toBeUndefined();
  expect(deviceNameIssue("🐉".repeat(65))).toEqual({ kind: "too-long", chars: 65 });
});

const open = { kind: "open" } as HostStatus;
const down: HostStatus = { kind: "failed", reason: "unpaired", message: "gone" };
function machine(environmentId: string, connection: Machine["connection"] = "connected"): Machine {
  return { id: `m-${environmentId}`, name: environmentId, environmentId, connection, createdAt: 1, target: "dev@host", ssh: { target: "dev@host" } } as Machine;
}

it("lists SSH machines, then paired daemons, a paired daemon replacing its SSH row in place", () => {
  const rows = mergeEnvironments(
    [machine("atlas"), machine("vm", "offline")],
    [{ environmentId: "peer", name: "m1", status: open }, { environmentId: "atlas", name: "atlas", baseUrl: "https://atlas.local:3785", status: down }],
    open,
  );
  expect(rows).toEqual([
    { environmentId: "atlas", name: "atlas", via: "paired", online: false, state: "disconnected" },
    { environmentId: "vm", name: "vm", via: "ssh", online: false, state: "offline" },
    { environmentId: "peer", name: "m1", via: "paired", online: true, state: "connected" },
  ]);
  expect(mergeEnvironments([machine("atlas")], [], down)[0]).toMatchObject({ online: false, state: "offline" });
});

it("maps peer and SSH connection states", () => {
  const peer = (status: HostStatus) => mergeEnvironments([], [{ environmentId: "p", name: "p", status }], open)[0].state;
  expect(peer({ kind: "connecting" })).toBe("connecting");
  expect(peer({ kind: "reconnecting", attempt: 1, lastError: { reason: "x", message: "x" }, nextRetryAt: null })).toBe("offline");
  expect(peer({ kind: "failed", reason: "environment_mismatch", message: "x" })).toBe("problem");
  const stuck: Machine = { ...machine("vm", "offline"), problem: { kind: "auth_refused", message: "Refused" } };
  expect(mergeEnvironments([stuck], [], open)[0].state).toBe("problem");
});

// Root D06. Defect: an SSH machine the user disconnected reads "Offline" in every machine list, as if it dropped by itself.
it("an SSH machine the user disconnected is disconnected, whatever problem it last had", () => {
  const disconnected: Machine = { ...machine("vm", "disconnected"), problem: { kind: "auth_refused", message: "Refused" } };
  expect(mergeEnvironments([disconnected], [], open)[0]).toMatchObject({ online: false, state: "disconnected" });
  expect(mergeEnvironments([machine("vm", "disconnected")], [], down)[0].state).toBe("disconnected");
});

const row = (environmentId: string, state: Environment["state"], via: Environment["via"] = "paired"): Environment =>
  ({ environmentId, name: environmentId, via, online: state === "connected", state });

// Defect: Settings opens on the project's offline machine instead of a machine it can read (E04).
it("initialMachine falls back from an offline preferred machine", () => {
  const rows = [row("peer", "connected"), row("vm", "offline", "ssh"), row("mac", "connected", "this")];
  expect(initialMachine(rows, "peer")?.environmentId).toBe("peer");
  expect(initialMachine(rows, "vm")?.environmentId).toBe("mac");
  expect(initialMachine(rows)?.environmentId).toBe("mac");
  expect(initialMachine([row("vm", "offline", "ssh"), row("mac", "problem", "this"), row("peer", "connected")], "vm")?.environmentId).toBe("peer");
  expect(initialMachine([row("vm", "offline", "ssh")], "vm")).toBeUndefined();
});

// Defect: a machine's own name is ignored, so a rename never reaches the labels.
it("displayName prefers the identity name, then the label, then the host name", () => {
  const base = row("env-1", "connected", "ssh");
  expect(displayName({ ...base, identityName: "Studio", hostName: "studio.local" })).toBe("Studio");
  expect(displayName({ ...base, name: "atlas", hostName: "studio.local" })).toBe("atlas");
  expect(displayName({ ...base, name: "", hostName: "studio.local" })).toBe("studio.local");
  expect(displayName({ ...base, name: "" })).toBe("env-1");
});

// D252. Defect: a paired machine is named by the address an older pairing saved while its host name is known.
it("displayName names a paired machine by its identity, then its host name, never the address", () => {
  const paired = { ...row("peer", "connected"), via: "paired" as const, name: "m1.tail1234.ts.net" };
  expect(displayName({ ...paired, hostName: "mac-pro.local" })).toBe("mac-pro.local");
  expect(displayName({ ...paired, identityName: "Studio", hostName: "mac-pro.local" })).toBe("Studio");
  expect(displayName({ ...row("vm", "connected", "ssh"), name: "atlas", hostName: "atlas.local" })).toBe("atlas");
});

it("hasMachineChoice needs two machines", () => {
  expect(hasMachineChoice([])).toBe(false);
  expect(hasMachineChoice([row("a", "connected")])).toBe(false);
  expect(hasMachineChoice([row("a", "connected"), row("b", "offline")])).toBe(true);
});

it("labels machine and paired daemon states", () => {
  expect(machineStatusLabel({ connection: "connected", protocol: PROTOCOL_GENERATION })).toBe("Connected");
  expect(machineStatusLabel({ connection: "connected", protocol: PROTOCOL_GENERATION + 1 })).toBe("Update required");
  expect(machineStatusLabel({ connection: "offline" })).toBe("Offline · reconnect to check access");
  expect(peerStatusLabel(open, "24h")).toBe("Connected");
  expect(peerStatusLabel({ kind: "reconnecting", attempt: 1, lastError: { reason: "x", message: "refused" }, nextRetryAt: null }, "24h")).toBe("Reconnecting: refused. Waiting for network");
  expect(peerStatusLabel(down, "24h")).toBe("Unpaired");
  // Defect: the retry time shown on the locale's clock instead of the user's.
  const retrying = { kind: "reconnecting", attempt: 2, lastError: { reason: "x", message: "refused" }, nextRetryAt: new Date(2026, 9, 12, 21, 5).getTime() } as const;
  expect(peerStatusLabel(retrying, "24h")).toBe("Reconnecting: refused. Retry at 21:05");
  // Defect: a shell error that ends its own sentence read "Retry the action.. Retry at …".
  const busy = { ...retrying, lastError: { reason: "busy", message: "Lifecycle lock is busy. Retry the action." } };
  expect(peerStatusLabel(busy, "24h")).toBe("Reconnecting: Lifecycle lock is busy. Retry the action. Retry at 21:05");
});
