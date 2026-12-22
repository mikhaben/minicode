import {
  clampUsedPercent, groupSessions, isStaleRead, LOGIN_PROVIDERS, loginDisplayName, orderLogins, planLabel, providerLoginsView, readsUsage, resolveProjectAppearance, sessionDisplayTitle, staleReadText,
  type AccountsEntries, type ClockFormat, type HarnessId, type LoginProvider,
} from '@minicode/core';
import { hslToRgb, isHexColor } from '@minicode/theme';
import type { HostProject, LimitWindow, UsageReport } from '@minicode/protocol';
import { homeRowStatus, type HomeRow } from '../data/sessionIndex';

/** The large Sessions widget shows 6 rows; the rest is room for a push to move a session up (widgets plan, Decisions). */
export const WIDGET_SESSION_LIMIT = 12;

export type WidgetStatus = 'needs' | 'failed' | 'finished' | 'working';
export type WidgetMascot = { color: string; rest: readonly string[]; talk: readonly string[] };
export type WidgetSession = { machine: string; id: string; title: string; status: WidgetStatus; detail?: string; project?: string; mascot?: WidgetMascot; updatedAt: number };
export type WidgetWindow = { short: string; label: string; used: number; resetsAt?: number };
export type WidgetLogin = { id: string; provider: LoginProvider; name: string; letter: string; plan?: string; windows: WidgetWindow[]; note?: string };
export type WidgetMachine = { id: string; name: string; offline: boolean; logins: WidgetLogin[] };
export type WidgetSnapshot = { v: 1; writtenAt: number; working: string; paired: boolean; counts: Record<WidgetStatus, number>; sessions: WidgetSession[]; machines: WidgetMachine[] };

export type SnapshotMachine = {
  id: string; name: string; offline: boolean;
  rows: readonly HomeRow[]; projects: readonly HostProject[];
  accounts: AccountsEntries; usage: Readonly<Record<string, UsageReport>>; labels: Readonly<Record<string, string>>;
};
export type SnapshotInput = { now: number; clock: ClockFormat; working: string; machines: readonly SnapshotMachine[] };

const STATUS: Record<ReturnType<typeof homeRowStatus>, WidgetStatus | null> = {
  needs: 'needs', failed: 'failed', unseen: 'finished', working: 'working', sending: 'working', background: 'working', idle: null,
};
const WINDOW_ORDER: Record<LimitWindow['kind'], number> = { session: 0, weekly: 1, monthly: 2, modelWeekly: 3, unknown: 4 };

/**
 * The widgets' one record: the reachable machines' sessions in the app's priority order, or every
 * machine's last known sessions when none is reachable, which the widget draws grey; and each
 * machine's logins with their usage.
 */
export function buildWidgetSnapshot({ now, clock, working, machines }: SnapshotInput): WidgetSnapshot {
  const counts: Record<WidgetStatus, number> = { needs: 0, failed: 0, finished: 0, working: 0 };
  const online = machines.filter(machine => !machine.offline);
  const shown = online.length > 0 ? online : machines;
  const rows = shown.flatMap(machine => machine.rows);
  const projects = shown.flatMap(machine => machine.projects.map(project => ({ machine: machine.id, project })));
  const ordered = groupSessions([...rows], 'priority', projects, { pinned: false, status: homeRowStatus }).flatMap(group => group.rows);
  const sessions: WidgetSession[] = [];
  for (const row of ordered) {
    const status = STATUS[homeRowStatus(row)];
    if (!status) continue;
    counts[status]++;
    if (sessions.length < WIDGET_SESSION_LIMIT) sessions.push(widgetSession(row, status, projects.find(entry => entry.machine === row.machine && entry.project.id === row.session.projectId)?.project));
  }
  return {
    v: 1, writtenAt: now, working: hexColor(working), paired: machines.length > 0, counts, sessions,
    machines: machines.map(machine => ({
      id: machine.id, name: machine.name, offline: machine.offline,
      logins: widgetLogins(machine, now, clock),
    })),
  };
}

function widgetSession(row: HomeRow, status: WidgetStatus, project: HostProject | undefined): WidgetSession {
  const { session } = row;
  const appearance = resolveProjectAppearance(session.cwd, project);
  const detail = status === 'needs' ? session.attention?.title : status === 'failed' ? session.latestTurn?.error?.split('\n')[0] : undefined;
  return {
    machine: row.machine, id: session.id, title: sessionDisplayTitle(session.title, session.harness as HarnessId), status,
    ...(detail ? { detail } : {}),
    project: appearance.label,
    mascot: { color: hexColor(appearance.color), rest: appearance.mascot.rest, talk: appearance.mascot.talk },
    updatedAt: session.updatedAt,
  };
}

function widgetLogins(machine: SnapshotMachine, now: number, clock: ClockFormat): WidgetLogin[] {
  return LOGIN_PROVIDERS.filter(provider => provider !== 'antigravity').flatMap(provider => {
    const snapshot = machine.accounts[provider]?.snapshot;
    if (!snapshot) return [];
    const view = providerLoginsView(provider, snapshot, machine.usage, machine.labels);
    return orderLogins(view.logins).map(login => {
      const usage = readsUsage(provider, login, snapshot.places) ? login.usage : { kind: 'reading' as const };
      const stale = usage.kind === 'windows' && usage.failedRead && isStaleRead(usage.failedRead, now) ? usage.failedRead : null;
      const note = usage.kind === 'blocked' ? usage.message : stale ? staleReadText({ ...stale, retryAt: null }, now, clock) : undefined;
      const name = loginDisplayName(login, provider);
      const plan = planLabel(login.identity?.plan);
      return {
        id: login.id, provider, name, letter: name.charAt(0).toUpperCase(),
        ...(plan ? { plan } : {}),
        windows: usage.kind === 'windows' && !stale ? widgetWindows([...usage.windows].sort((a, b) => WINDOW_ORDER[a.kind] - WINDOW_ORDER[b.kind])) : [],
        ...(note ? { note } : {}),
      };
    });
  });
}

const WINDOW_WORD: Partial<Record<LimitWindow['kind'], string>> = { session: 'session', weekly: 'weekly', monthly: 'monthly' };

/**
 * A login's windows with the letters the widget prints before each value: `s`, `w`, `m`, or a model
 * window's first letter; the shortest prefix no earlier window took, so Sonnet beside a session
 * window reads `so`, and the letters also identify each ring.
 */
function widgetWindows(windows: readonly LimitWindow[]): WidgetWindow[] {
  const taken = new Set<string>();
  return windows.map((window, index) => {
    const word = (WINDOW_WORD[window.kind] ?? window.model ?? window.label).toLowerCase();
    const short = Array.from({ length: word.length }, (_, end) => word.slice(0, end + 1)).find(prefix => !taken.has(prefix)) ?? `${word}${index}`;
    taken.add(short);
    return { short, label: window.label, used: Math.round(clampUsedPercent(window.usedPercent)), ...(window.resetsAt == null ? {} : { resetsAt: window.resetsAt }) };
  });
}

/** The theme's and projects' CSS colors (`#rrggbb` or the rgb, rgba and hsl functions) as `#rrggbb`, the one form the widgets parse. */
export function hexColor(css: string): string {
  if (isHexColor(css)) return css.toLowerCase();
  const numbers = (css.match(/-?\d+(\.\d+)?/g) ?? []).map(Number);
  const hex = (r: number, g: number, b: number) => `#${[r, g, b].map(value => Math.round(value).toString(16).padStart(2, '0')).join('')}`;
  if (/^rgba?\(/.test(css) && numbers.length >= 3) return hex(numbers[0]!, numbers[1]!, numbers[2]!);
  if (/^hsla?\(/.test(css) && numbers.length >= 3) { const { r, g, b } = hslToRgb(numbers[0]!, numbers[1]!, numbers[2]!); return hex(r, g, b); }
  throw new Error(`Widget snapshot: unsupported color ${css}`);
}
