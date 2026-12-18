import type { Methods, MinibotHome, MinibotHomeEnsureParams, MinibotProfile } from "@minicode/protocol";

export const MACHINE_KEY = "minibot.machine.v1";
export const MINIBOT_NAME_CHARS = 64;

export function minibotNameProblem(name: string): string | undefined {
  const chars = [...name.trim()].length;
  return chars > MINIBOT_NAME_CHARS ? `The MiniBot name is too long: minibot_name_chars=${MINIBOT_NAME_CHARS}, asked for ${chars}` : undefined;
}

export interface MachinePreference { read(): Promise<string | null>; write(environmentId: string | null): Promise<void> }
/** `preparing`: onboarded, while an ensure makes the home again (the topic serves no `home` until it exists). */
export type HomeState =
  | { kind: "onboarding"; profile: MinibotProfile; home: MinibotHome | null }
  | { kind: "preparing"; profile: MinibotProfile }
  | { kind: "ready"; profile: MinibotProfile; home: MinibotHome };
/** The longest "Always keep in mind" text the daemon stores: its `minibot_keep_in_mind_chars` (backend D354). */
export const KEEP_IN_MIND_CHARS = 4000;
/** The text's length as the daemon counts it: Unicode scalar values once trailing whitespace is trimmed. */
export const keepInMindChars = (text: string) => [...text.trimEnd()].length;
export type AgentChoice = Pick<MinibotHomeEnsureParams, "harness" | "model" | "modelSettings" | "runtimeMode">;
export type MinibotCall = <M extends "minibot.home.ensure" | "minibot.profile.update" | "sessions.markSeen">(
  method: M, params: Methods[M]["params"], environmentId: string, signal?: AbortSignal) => Promise<Methods[M]["result"]>;

export function homeState(profile: MinibotProfile): HomeState {
  if (!profile.onboarded) return { kind: "onboarding", profile, home: profile.home ?? null };
  return profile.home ? { kind: "ready", profile, home: profile.home } : { kind: "preparing", profile };
}
/** The saved machine while it is still listed, else the first listed one; the desktop lists This Mac first (D-MACHINE). */
export function resolveMachine(chosen: string | null, listed: readonly string[]): string | null {
  return chosen !== null && listed.includes(chosen) ? chosen : listed[0] ?? null;
}
