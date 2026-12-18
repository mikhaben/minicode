import type { BackendIdentityParams, DeviceIdentity } from "@minicode/protocol";
import { DEVICE_NAME_CHARS, deviceNameIssue } from "./environments";

/** The backend's machine-name limit, in Unicode code points: `name_chars=100` (backend `crates/core/runtime/src/backend/meta.rs`, `name_change`). */
export const MACHINE_NAME_CHARS = 100;

/** The parts of a machine's or device's identity the user changed; for a machine an empty `name` clears it. */
export type MachineIdentityChange = { name?: string; icon?: string };

/** `backend.identity.set` params for `change`: only the fields that changed, so an icon pick never writes the shown label as the name; an empty name clears it. */
export function machineIdentityParams(change: MachineIdentityChange): BackendIdentityParams {
  const name = change.name?.trim();
  return {
    ...(name === undefined ? {} : name ? { name } : { clearName: true }),
    ...(change.icon === undefined ? {} : { icon: change.icon }),
  };
}

/** Why the backend would refuse `name` for a machine; an empty name is accepted and clears it. */
export function machineNameProblem(name: string): string | undefined {
  const trimmed = name.trim();
  if (/\p{Cc}/u.test(trimmed)) return "A machine name can't hold a control character.";
  const chars = [...trimmed].length;
  return chars > MACHINE_NAME_CHARS ? `A machine name is too long: name_chars=${MACHINE_NAME_CHARS}, asked for ${chars}` : undefined;
}

/** Why the backend would refuse `name` as a device name, trimmed (`invalid_device_name`), or undefined when it takes it. */
export function deviceNameProblem(name: string): string | undefined {
  const issue = deviceNameIssue(name);
  if (!issue) return undefined;
  if (issue.kind === "blank") return "A device name can't be blank.";
  if (issue.kind === "control") return "A device name can't hold a control character.";
  return `A device name is too long: device_name_chars=${DEVICE_NAME_CHARS}, asked for ${issue.chars}`;
}

/** This device's identity after the user's `change`, stamped `now` so it wins over every machine's copy (backend D252); throws why the name would be refused. */
export function editDeviceIdentity(current: DeviceIdentity, change: MachineIdentityChange, now: number): DeviceIdentity {
  const name = change.name === undefined ? current.name : change.name.trim();
  const problem = deviceNameProblem(name);
  if (problem) throw new Error(problem);
  const icon = change.icon ?? current.icon;
  return { name, ...(icon ? { icon } : {}), updatedAt: now };
}

/** A machine's copy of this device's identity when it is newer and usable, as after a rename made there (backend D252); otherwise undefined. */
export function adoptDeviceIdentity(current: DeviceIdentity, remote: DeviceIdentity): DeviceIdentity | undefined {
  const updatedAt = remote.updatedAt ?? 0;
  if (updatedAt <= (current.updatedAt ?? 0) || deviceNameProblem(remote.name)) return undefined;
  return { name: remote.name.trim(), ...(remote.icon ? { icon: remote.icon } : {}), updatedAt };
}
