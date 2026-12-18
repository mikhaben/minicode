import type { AgentTurnView } from "./sessionTurns";
import { formatClock, formatElapsed, type ClockFormat } from "./time";
import { stoppedBeforeSending } from "./transcript";

export type TurnFoot = { worked: string; finished?: string };

export function turnFoot(turn: AgentTurnView, clock: ClockFormat): TurnFoot | undefined {
  if (turn.state === "running" || turn.continues || turn.durationMs == null) return undefined;
  if (stoppedBeforeSending(turn.user?.turn) || (turn.compact && !turn.copyText)) return undefined;
  const elapsed = formatElapsed(turn.durationMs);
  return {
    worked: elapsed ? `Worked for ${elapsed}` : "Worked",
    ...(turn.startedAt == null ? {} : { finished: formatClock(turn.startedAt + turn.durationMs, clock) }),
  };
}
