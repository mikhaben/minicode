import type { MachineKey } from './machines';
import { Lru } from './storeKit';
import { OFFLINE_TRANSCRIPTS } from './transcriptCache';

/**
 * Laid-out turn heights per session, so a chat opened again sizes its first
 * window from what it measured rather than from a guess. Policy: as many entries as the offline cache keeps sessions
 * (`OFFLINE_TRANSCRIPTS`), the chats a reopen is most likely to paint; a few numbers per turn each.
 */
const sessions = new Lru<string, Map<string, number>>(OFFLINE_TRANSCRIPTS.count);

/** The session's turn heights by turn id, made on first use; the transcript writes them as it lays rows out. */
export function turnHeights(machineKey: MachineKey, sessionId: string): Map<string, number> {
  const key = `${machineKey}\n${sessionId}`;
  let heights = sessions.get(key);
  if (!heights) { heights = new Map(); sessions.set(key, heights); }
  return heights;
}
/** Forgets a disconnected machine's heights, or every machine's. */
export function forgetTurnHeights(machine?: MachineKey): void {
  for (const key of [...sessions.keys()]) if (machine === undefined || key.startsWith(`${machine}\n`)) sessions.delete(key);
}
