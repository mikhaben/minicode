import type { ChildProcessByStdio } from "node:child_process";
import type { Readable, Writable } from "node:stream";

export const STOP_GRACE_MS: number;
export const KILL_WAIT_MS: number;

export interface GroupOptions {
  cwd?: string;
  env?: NodeJS.ProcessEnv;
  output?: "pipe" | "inherit" | "ignore";
}

export interface LaunchedGroup {
  child: ChildProcessByStdio<Writable, Readable | null, Readable | null>;
  group: number | undefined;
  exited: Promise<{ code: number | null; signal: NodeJS.Signals | null }>;
  running(): boolean;
  stop(): Promise<void>;
}

export interface GroupRun {
  code: number | null;
  stdout: string;
  stderr: string;
  output: string;
  timedOut: boolean;
  aborted: boolean;
  group: number | undefined;
}

export function groupAlive(group: number): boolean;
export function groupMembers(group: number): string;
export function launchGroup(program: string, args: readonly string[], options?: GroupOptions): LaunchedGroup;
export function runGroup(program: string, args: readonly string[], options?: GroupOptions & { timeoutMs?: number; signal?: AbortSignal }): Promise<GroupRun>;
