import type { Environment } from "./environments";
import type { DeviceKind } from "@minicode/protocol";

/** Icon ids a machine or a paired device can carry in its identity; clients map each id to their own glyph. */
export const MACHINE_ICONS = ["laptop", "computer", "phone", "server", "cloud", "home", "work", "office", "cpu", "database", "game", "coffee", "travel", "rocket", "satellite", "atom"] as const;
export type MachineIconName = (typeof MACHINE_ICONS)[number];

/** The icon for a machine without one, or with an id this client doesn't know. */
export function defaultMachineIcon(kind: Environment["via"]): MachineIconName {
  return kind === "ssh" ? "server" : "laptop";
}

/** The machine icon a paired device without one shows: `phone` for a phone app; the others draw their kind's glyph. */
export const defaultDeviceIcon = (kind: DeviceKind): MachineIconName | undefined => (kind === "mobile" ? "phone" : undefined);

/** Whether `id` is one of the shared icon ids this build draws. */
export const isMachineIcon = (id: string | null | undefined): id is MachineIconName => (MACHINE_ICONS as readonly string[]).includes(id ?? "");
