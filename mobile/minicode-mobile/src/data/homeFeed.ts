import { useCallback, useEffect, useRef, useSyncExternalStore } from 'react';
import { projectGroupKey } from '@minicode/core';
import type { HostProject } from '@minicode/protocol';
import type { MachineKey } from './machines';
import { getSessionIndex, holdSessionIndex, homeItems, watchSessionIndex, type FeedScope, type HomeItem, type HomeOrder, type HomeView, type SessionIndex } from './sessionIndex';


/**
 * The indexes of the machines Home follows, in the order given (I-D3): each is held while it is in
 * the list, so it keeps its lists across Chat and closes once its machine is disconnected or leaves
 * the list. The caller re-renders whenever one is replaced and, with `reads`, when a value `reads`
 * returns for an index is a different one, else whenever any index changes. `reads` names every
 * index value the caller's render reads, each the same object while it is unchanged.
 */
export function useFeedIndexes(machines: readonly MachineKey[], reads?: (index: SessionIndex) => readonly unknown[]): readonly SessionIndex[] {
  // Reads the registry on every render: the compiler would keep returning an index that closed.
  'use no memo';
  const list = machines.join('\n');
  useEffect(() => {
    const releases = list ? list.split('\n').map(holdSessionIndex) : [];
    return () => { for (const release of releases) release(); };
  }, [list]);
  const indexes = machines.map(getSessionIndex);
  // One subscription set per set of index objects: a replaced index gets a new serial, so its successor is followed.
  const serials = indexes.map(index => `${index.machineKey}\t${index.serial}`).join('\n');
  const subscribe = useCallback((listener: () => void) => {
    const stops = serials ? serials.split('\n').flatMap(entry => {
      const machine = entry.slice(0, entry.indexOf('\t'));
      return [getSessionIndex(machine).subscribe(listener), watchSessionIndex(machine, listener)];
    }) : [];
    return () => { for (const stop of stops) stop(); };
  }, [serials]);
  const seen = useRef<{ parts: readonly unknown[]; token: number }>({ parts: [], token: 0 });
  useSyncExternalStore(subscribe, () => {
    const parts = indexes.flatMap(index => [index.serial, ...(reads ? reads(index) : [index.getVersion()])]);
    const known = seen.current;
    if (parts.length !== known.parts.length || parts.some((part, at) => part !== known.parts[at])) seen.current = { parts, token: known.token + 1 };
    return seen.current.token;
  });
  return indexes;
}

let memo: { args: unknown[]; items: readonly HomeItem[] } | undefined;
/**
 * Home's items from the indexes of the machines it can reach (`homeItems`); the same array while
 * nothing it reads changed, its rows and projects included, so unchanged rows keep their objects
 * and skip their render (PC-2), and an index change that touches no row leaves the list as it is.
 */
export function feedItems(indexes: readonly SessionIndex[], view: HomeView, collapsed: ReadonlySet<string>, query: string, scope: FeedScope, include: ReadonlySet<string>, order?: HomeOrder, groupAcrossMachines = true): readonly HomeItem[] {
  const args: unknown[] = [view, collapsed, query, scope.machine, scope.projectId, include, order, groupAcrossMachines, ...indexes.flatMap(index => [index, index.getRowItems(false), index.getFlatRows(), index.getProjects()])];
  if (memo && memo.args.length === args.length && memo.args.every((value, position) => value === args[position])) return memo.items;
  const items = homeItems(indexes, { archived: false, view, collapsed, query, scope, include, groupAcrossMachines, ...(order ? { order } : {}) });
  memo = { args, items };
  return items;
}

export type FeedProjects = { list: readonly { machine: MachineKey; project: HostProject }[]; byKey: ReadonlyMap<string, HostProject> };
let projectsMemo: { args: unknown[]; projects: FeedProjects } | undefined;
/** The machines' projects in feed order, and by `projectGroupKey`; the same object while no list changed. */
export function feedProjects(indexes: readonly SessionIndex[]): FeedProjects {
  const args = indexes.flatMap(index => [index.machineKey, index.getProjects()]);
  if (projectsMemo && projectsMemo.args.length === args.length && projectsMemo.args.every((value, position) => value === args[position])) return projectsMemo.projects;
  const list = indexes.flatMap(index => index.getProjects().map(project => ({ machine: index.machineKey, project })));
  const projects = { list, byKey: new Map(list.map(entry => [projectGroupKey(entry.machine, entry.project.id), entry.project])) };
  projectsMemo = { args, projects };
  return projects;
}
