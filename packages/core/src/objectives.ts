import type { HostDataSource } from "@minicode/host";
import type { CommandReceipt } from "@minicode/protocol";

// Backend sessions/src/command.rs OBJECTIVES_COUNT and OBJECTIVES_CHARS (C7 policy and Claude hook headroom).
export const OBJECTIVE_LIMITS = { count: 20, totalChars: 8000 } as const;

export function normalizeObjective(text: string): string {
  return text.replace(/\r\n?/g, "\n").replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

export function objectivesLimitError(texts: readonly string[]): string | null {
  const normalized = texts.map(normalizeObjective);
  if (normalized.some((text) => !text)) return "objective text is empty";
  if (normalized.length > OBJECTIVE_LIMITS.count) return `objectives_count=${OBJECTIVE_LIMITS.count}, asked for ${normalized.length}`;
  const chars = normalized.reduce((total, text) => total + Array.from(text).length, 0);
  return chars > OBJECTIVE_LIMITS.totalChars ? `objectives_chars=${OBJECTIVE_LIMITS.totalChars}, asked for ${chars}` : null;
}

export function addObjective(host: HostDataSource, sessionId: string, text: string, env?: string, commandId?: string): Promise<CommandReceipt> {
  return host.call("sessions.addObjective", { sessionId, text: normalizeObjective(text) }, { env, commandId });
}

export function updateObjective(host: HostDataSource, sessionId: string, objectiveId: string, text: string, env?: string, commandId?: string): Promise<CommandReceipt> {
  return host.call("sessions.updateObjective", { sessionId, objectiveId, text: normalizeObjective(text) }, { env, commandId });
}

export function removeObjective(host: HostDataSource, sessionId: string, objectiveId: string, env?: string): Promise<CommandReceipt> {
  return host.call("sessions.removeObjective", { sessionId, objectiveId }, { env });
}
