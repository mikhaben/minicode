import type { HostStatus, Subscription, SubscriptionHandlers, TopicParams, TopicSnapshot } from "@minicode/host";
import { PROTOCOL_GENERATION, type Machine, type TopicName } from "@minicode/protocol";
import { formatClock, type ClockFormat } from "./time";

/** The backend's device-name limit, in Unicode code points; machine names have a separate limit. */
export const DEVICE_NAME_CHARS = 64;

type DeviceNameIssue = { kind: "blank" } | { kind: "control" } | { kind: "too-long"; chars: number };

/** Why a trimmed device name is unusable; callers own wording and empty-name reset policies. */
export function deviceNameIssue(name: string): DeviceNameIssue | undefined {
  const trimmed = name.trim();
  if (!trimmed) return { kind: "blank" };
  if (/\p{Cc}/u.test(trimmed)) return { kind: "control" };
  const chars = [...trimmed].length;
  return chars > DEVICE_NAME_CHARS ? { kind: "too-long", chars } : undefined;
}

export type MachineState = "connected" | "connecting" | "offline" | "disconnected" | "problem";

/** A machine this client can reach: this computer's daemon, one of its SSH machines, or a paired daemon. */
export type Environment = {
  environmentId: string;
  /** The SSH label, or the name the machine gave in its pairing answer (D252). */
  name: string;
  via: "ssh" | "paired" | "this";
  /** Subscriptions reopen when this turns true. */
  online: boolean;
  state: MachineState;
  identityName?: string; hostName?: string; icon?: string; trouble?: boolean;
};

/**
 * How a per-machine core store subscribes: the app passes a function that reopens a subscription
 * ended `environment_offline` once its machine is back (part 2 F-D2). `env` undefined is this computer.
 */
export type MachineSubscribe = <T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T> & SavedHandler<T>, env?: string) => Subscription;
export type SavedHandler<T extends TopicName> = { saved?(value: TopicSnapshot<T>, savedAt: number): void };

/** A paired daemon the client holds a connection to. */
export type PeerStatus = { environmentId: string; name: string; baseUrl?: string; status: HostStatus };

/**
 * SSH machines then paired daemons, one row per environment. A paired daemon replaces the
 * SSH row of the same environment, since the direct connection is the one used. An SSH
 * machine is online only while it is connected and so is the daemon in front of it; one the
 * user disconnected is disconnected (root D06).
 */
export function mergeEnvironments(machines: readonly Machine[], peers: readonly PeerStatus[], hostStatus: HostStatus): Environment[] {
  const rows = new Map<string, Environment>();
  for (const machine of machines) {
    const online = machine.connection === "connected" && hostStatus.kind === "open";
    rows.set(machine.environmentId, {
      environmentId: machine.environmentId, name: machine.name, via: "ssh", online,
      state: online ? "connected" : machine.connection === "disconnected" ? "disconnected" : hostStatus.kind === "open" && machine.problem ? "problem" : "offline",
    });
  }
  for (const peer of peers) rows.set(peer.environmentId, {
    environmentId: peer.environmentId, name: peer.name, via: "paired",
    online: peer.status.kind === "open", state: hostMachineState(peer.status),
  });
  return [...rows.values()];
}

/** A daemon this client connects to: retrying is offline, unpaired by the machine is disconnected, any other stop is a problem. */
export function hostMachineState(status: HostStatus): MachineState {
  if (status.kind === "open") return "connected";
  if (status.kind === "connecting") return "connecting";
  if (status.kind === "reconnecting") return "offline";
  return status.reason === "unpaired" ? "disconnected" : "problem";
}

/**
 * The machine's own name, then the SSH label the user chose, or for a paired machine its host name
 * before the name its pairing answered, which is the address when the machine's host name is empty (D252).
 */
export function displayName(environment: Environment): string {
  const named = environment.via === "paired" ? environment.hostName || environment.name : environment.name || environment.hostName;
  return environment.identityName || named || environment.environmentId;
}

export function hasMachineChoice(environments: readonly Environment[]): boolean { return environments.length >= 2; }

/** The preferred machine while it is connected, else this computer, else the first connected machine (E04). */
export function initialMachine(environments: readonly Environment[], preferred?: string): Environment | undefined {
  const connected = environments.filter(environment => environment.state === "connected");
  return connected.find(environment => environment.environmentId === preferred)
    ?? connected.find(environment => environment.via === "this")
    ?? connected[0];
}

export function machineStatusLabel(machine: Pick<Machine, "connection" | "protocol">): string {
  if (machine.connection !== "connected") return "Offline · reconnect to check access";
  return machine.protocol !== PROTOCOL_GENERATION ? "Update required" : "Connected";
}

export function peerStatusLabel(status: HostStatus, clock: ClockFormat): string {
  if (status.kind === "open") return "Connected";
  if (status.kind === "connecting") return "Connecting";
  if (status.kind === "reconnecting") return `Reconnecting: ${status.lastError.message.replace(/[.!?]$/, "")}. ${status.nextRetryAt === null ? "Waiting for network" : `Retry at ${formatClock(status.nextRetryAt, clock)}`}`;
  return status.reason === "unpaired" ? "Unpaired" : status.message;
}
