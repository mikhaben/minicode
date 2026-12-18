import type { HostStatus } from "@minicode/host";
import { PROTOCOL_GENERATION } from "@minicode/protocol";
import { buildLabel, type MachineRelease } from "./backendLabels";

export type DebugMachine = {
  name: string; environmentId: string; baseUrl: string; state: string; status: HostStatus; system?: string | undefined;
  lastEvent?: { event: string; at: number } | undefined;
};

function connectionLines(status: HostStatus): string[] {
  switch (status.kind) {
    case "open": {
      const { welcome } = status;
      return ["Connection: open", `Backend: ${buildLabel(welcome, welcome.build)}`, `Build id: ${welcome.build}`, `Protocol: ${welcome.protocol}`, `Namespace: ${welcome.namespace}`, `Boot id: ${welcome.bootId}`, ...(welcome.connectionId ? [`Connection id: ${welcome.connectionId}`] : [])];
    }
    case "connecting": return ["Connection: connecting"];
    case "reconnecting": return [`Connection: reconnecting, attempt ${status.attempt}: ${status.lastError.reason}: ${status.lastError.message}`];
    case "failed": return [`Connection: failed: ${status.reason}: ${status.message}`];
  }
}

/** The text a phone's Copy debug info puts on the clipboard: this app and what it knows of each machine. It takes no credentials, so none can reach it. */
export function debugInfoText(info: { app: string; release: MachineRelease | undefined; platform: string; device: string | undefined; at: number; machines: readonly DebugMachine[] }): string {
  return [
    [`App: ${info.app} ${buildLabel(info.release, null) ?? "(no build stamp)"}`, `Protocol: ${PROTOCOL_GENERATION}`, `Platform: ${info.platform}`, ...(info.device ? [`Device: ${info.device}`] : []), `Copied: ${new Date(info.at).toISOString()}`],
    ...info.machines.map(machine => [
      `Machine: ${machine.name}`, `Id: ${machine.environmentId}`, `Address: ${machine.baseUrl}`, `State: ${machine.state}`,
      ...(machine.system ? [`System: ${machine.system}`] : []),
      ...connectionLines(machine.status),
      ...(machine.lastEvent ? [`Last event: ${machine.lastEvent.event} at ${new Date(machine.lastEvent.at).toISOString()}`] : []),
    ]),
  ].map(lines => lines.join("\n")).join("\n\n");
}
