export const STYLE_STATES_PATH: string;

export interface Bounds {
  X: number;
  Y: number;
  Width: number;
  Height: number;
}

export interface ProbedWindow {
  pid: number;
  owner: string;
  bounds: Bounds;
}

export interface ParityState {
  id: string;
  app: string;
  platform: string;
  family?: string;
  deferred?: { phase: string };
}

export interface NamedRegion {
  name: string;
  rect: unknown;
}

export type WindowProbeRunner = (program: string, args: string[], options: { timeoutMs: number }) => Promise<{ code: number | null; stderr: string }>;

export function loadStyleStates(states: readonly ParityState[], path?: string): { picked: { state: ParityState; surface: string }[]; masks: Record<string, unknown> };
export function capturedExecutables(stdout: string): Record<string, string>;
export function onDisplay(bounds: Bounds, displays: readonly Bounds[]): boolean;
export function ownWindows(listed: { windows: readonly ProbedWindow[]; displays: readonly Bounds[] }, table: string, root?: number): (ProbedWindow & { shown: boolean })[];
export function prepareWindowProbe(cache: string, options?: { source?: string; run?: WindowProbeRunner }): Promise<{ probe: string; cached: boolean; warmupMs: number }>;
export function namedRegions(state: ParityState, families: Record<string, { regions: NamedRegion[] }>): NamedRegion[];
export function recompareFlat(dir: string): unknown;
