import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { AppState } from 'react-native';
import { host } from '@minicode/host';
import { appearanceColor, projectMascot, projectName, projectTitle } from '@minicode/core';
import { DEFAULT_APPEARANCE, clampAppearance, type Appearance } from '@minicode/theme';
import type { HostProject, ProjectUpdateParams } from '@minicode/protocol';
import { errorMessage } from '../app/types';
import type { MachineKey } from './machines';
import { useIndexValue, useSessionIndex } from './sessionIndex';
import { applyPrefsCheckpoint, checkpointPrefs, DEFAULT_PREFS, prefsSnapshot, subscribePrefs } from './prefs';
import { savePrefs } from './savePrefs';
import { toast } from '../ui/Toast';


/** The theme tint: this iPhone's own, kept in its prefs (root D17). */
const appearanceSnapshot = () => prefsSnapshot().prefs.appearance;
export function useAppearance(): Appearance { return useSyncExternalStore(subscribePrefs, appearanceSnapshot); }

/** A page-local draft. Gesture events only queue a render; persistence happens at interaction boundaries. */
export function useAppearanceEditor() {
  const [draft, setDraft] = useState(() => ({ appearance: appearanceSnapshot(), strength: prefsSnapshot().prefs.chatBackground.strength }));
  const latest = useRef(draft);
  const frame = useRef<number | undefined>(undefined);
  const saved = useRef(draft);
  const applied = useRef(draft);
  const savedBackground = useRef(prefsSnapshot().prefs.chatBackground);
  const flush = useCallback(() => {
    if (frame.current !== undefined) cancelAnimationFrame(frame.current);
    frame.current = undefined;
    setDraft(latest.current);
  }, []);
  const queue = useCallback(() => {
    if (frame.current === undefined) frame.current = requestAnimationFrame(flush);
  }, [flush]);
  const update = useCallback((change: Partial<Appearance>) => {
    const appearance = clampAppearance({ ...latest.current.appearance, ...change });
    if (Object.entries(appearance).every(([key, value]) => latest.current.appearance[key as keyof Appearance] === value)) return;
    latest.current = { ...latest.current, appearance };
    queue();
  }, [queue]);
  const strength = useCallback((value: number) => {
    if (latest.current.strength === value) return;
    latest.current = { ...latest.current, strength: value };
    queue();
  }, [queue]);
  const checkpoint = useCallback(() => {
    if (applied.current === latest.current) return true;
    if (saved.current === latest.current && savedBackground.current === prefsSnapshot().prefs.chatBackground) return true;
    const next = latest.current;
    const result = checkpointPrefs({
      appearance: next.appearance,
      ...(next.strength !== applied.current.strength ? { chatBackground: { ...prefsSnapshot().prefs.chatBackground, strength: next.strength } } : {}),
    });
    if (result !== true) { toast({ text: result }); return false; }
    saved.current = next;
    savedBackground.current = prefsSnapshot().prefs.chatBackground;
    return true;
  }, []);
  const apply = useCallback(() => {
    if (applied.current === latest.current || !checkpoint()) return;
    applyPrefsCheckpoint(latest.current.strength !== applied.current.strength ? ['appearance', 'chatBackground'] : ['appearance']);
    applied.current = latest.current;
  }, [checkpoint]);
  /** Settings › Appearance › Reset to defaults: every setting on the page. */
  const reset = useCallback(() => {
    const { chatBackground, orbStyle } = DEFAULT_PREFS;
    savePrefs({ chatBackground, orbStyle });
    update(DEFAULT_APPEARANCE);
    strength(chatBackground.strength);
    flush();
    checkpoint();
  }, [update, strength, flush, checkpoint]);
  useEffect(() => {
    const listener = AppState.addEventListener('change', state => { if (state !== 'active') checkpoint(); });
    return () => { listener.remove(); if (frame.current !== undefined) cancelAnimationFrame(frame.current); };
  }, [checkpoint]);
  return { appearance: draft.appearance, backgroundStrength: draft.strength, update, strength, checkpoint, apply, reset };
}

/** The project icons the desktop offers, by their wire ids (`ProjectIcon` in the desktop's appearance rules). */
export const PROJECT_ICON_IDS = ['code', 'globe', 'rocket', 'book', 'terminal', 'package', 'flask', 'database', 'phone', 'palette'] as const;
export type ProjectIconId = (typeof PROJECT_ICON_IDS)[number];

/** What marks a project in the apps: its mascot, its icon, or nothing. */
export type ProjectMark = { kind: 'none' } | { kind: 'mascot' } | { kind: 'icon'; icon: ProjectIconId } | { kind: 'logo'; projectId: string; revision: string };

export function projectMark(project: Pick<HostProject, 'identity' | 'icon'> & Partial<Pick<HostProject, 'id' | 'logoRevision'>> | undefined): ProjectMark {
  if (project?.identity === 'mascot') return { kind: 'mascot' };
  if (project?.identity === 'logo' && project.id !== undefined && project.logoRevision) return { kind: 'logo', projectId: project.id, revision: project.logoRevision };
  if (project?.identity === 'icon') return { kind: 'icon', icon: PROJECT_ICON_IDS.find(id => id === project.icon) ?? 'code' };
  return { kind: 'none' };
}

/** A project's mark, mascot, color and title: the ones its owner set on its machine (root D16), else the ones its folder name picks. */
export function projectAppearance(cwd: string, project: HostProject | undefined) {
  const name = projectName(cwd);
  return {
    mark: projectMark(project),
    mascot: projectMascot(name, project?.mascot),
    color: appearanceColor(project?.customColor ?? undefined, project?.colorIndex ?? undefined, name),
    label: project ? projectTitle(project) : name,
  };
}

/** A project's look on its machine, from that machine's project list (its `projects` topic, I2.3). */
export function useProjectAppearance(project: { cwd: string; machine: MachineKey }) {
  const index = useSessionIndex(project.machine);
  const found = useIndexValue(index, current => current.getProjects().find(item => item.cwd === project.cwd));
  return useMemo(() => projectAppearance(project.cwd, found), [project.cwd, found]);
}

/** What `projects.update` can change on a project. */
export type ProjectChange = Omit<ProjectUpdateParams, 'projectId'>;
const writes = new Map<MachineKey, Promise<boolean>>();
/**
 * Saves a change to a project on its machine with `projects.update`, in order per machine, so a
 * second pick waits for the first. The machine's `projects` topic brings the change. Resolves
 * false, after saying why, when the machine refused or the call failed.
 */
export function updateProject(machine: MachineKey, projectId: string, change: ProjectChange): Promise<boolean> {
  const write = (writes.get(machine) ?? Promise.resolve(true)).then(async () => {
    try {
      await host.call('projects.update', { projectId, ...change }, { env: machine });
      return true;
    } catch (error) { toast({ text: `Couldn't save the project: ${errorMessage(error)}` }); return false; }
  });
  writes.set(machine, write);
  return write;
}
