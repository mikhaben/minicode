import type { HostSession } from "@minicode/protocol";

export type TurnGate = "approval" | "answer";
export interface TurnStage {
  readonly session: HostSession;
  readonly runId: string;
  readonly now: number;
  readonly choice: string | undefined;
  write(relative: string, content: string): void;
}
export interface TurnStep {
  readonly wait: number;
  readonly streams?: true;
  play(stage: TurnStage): TurnGate | undefined;
}
export type TurnScript = readonly TurnStep[];
