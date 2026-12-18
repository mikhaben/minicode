/** One entry of a machine's history on this phone (root D08); `actor` says who disconnected. */
export type MachineEvent = { event: "paired" | "disconnected" | "accessEnded"; actor?: "this" | "machine"; at: number };

/** Events kept per machine, newest first: the backend's `device_events_per_device=50` (root D08). */
export const MACHINE_HISTORY = 50;
/** Events per page (owner request 2026-10-29, D118): a page fills about two iPhone screens of rows. */
export const HISTORY_PAGE = 20;

export function withMachineEvent(history: readonly MachineEvent[], event: MachineEvent): readonly MachineEvent[] {
  return [event, ...history].slice(0, MACHINE_HISTORY);
}

const EVENT: Readonly<Record<MachineEvent["event"], string>> = { paired: "Paired", disconnected: "Disconnected", accessEnded: "Access ended" };
/** `device` is how this phone calls itself: "this iPhone", "this phone". */
export function machineEventTitle(event: MachineEvent, machine: string, device: string): string {
  if (event.event !== "disconnected" || !event.actor) return EVENT[event.event];
  return `Disconnected by ${event.actor === "this" ? device : machine}`;
}
