import { createContext, useContext, useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import { slashTextParts, type SlashKinds, type SlashTextPart } from '@minicode/core';
import { catalogKinds, commandsCatalog, preloadCommands, type CommandsSheetProps } from '../sheets/AttachSheets';

export type CommandKindsStore = { get(): SlashKinds; subscribe(listener: () => void): () => void };

function commandKindsStore(catalog: CommandsSheetProps | undefined): CommandKindsStore & { load(): () => void } {
  let kinds: SlashKinds = catalog ? catalogKinds(catalog, []) : new Map();
  const listeners = new Set<() => void>();
  return {
    get: () => kinds,
    subscribe: listener => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    load: () => {
      if (!catalog) return () => {};
      let live = true;
      const release = preloadCommands(catalog);
      commandsCatalog(catalog).then(skills => {
        if (!live) return;
        kinds = catalogKinds(catalog, skills);
        for (const listener of listeners) listener();
      }, () => {});
      return () => { live = false; release(); };
    },
  };
}

export const CommandKindsContext = createContext<CommandKindsStore>(commandKindsStore(undefined));

export function useCommandKindsStore(machine: string, scope: { sessionId: string } | { projectId: string }): CommandKindsStore {
  const sessionId = 'sessionId' in scope ? scope.sessionId : undefined;
  const projectId = 'projectId' in scope ? scope.projectId : undefined;
  const store = useMemo(() => commandKindsStore(sessionId !== undefined ? { machine, sessionId } : { machine, projectId: projectId ?? '' }),
    [machine, sessionId, projectId]);
  useEffect(() => store.load(), [store]);
  return store;
}

function sameSlashParts(a: readonly SlashTextPart[], b: readonly SlashTextPart[]): boolean {
  return a.length === b.length && a.every((part, index) => part.text === b[index]!.text && part.kind === b[index]!.kind);
}

export function useSlashParts(text: string): readonly SlashTextPart[] {
  const store = useContext(CommandKindsContext);
  const memo = useRef<{ text: string; kinds: SlashKinds; parts: SlashTextPart[] }>(undefined);
  const getSnapshot = () => {
    const kinds = store.get();
    const last = memo.current;
    if (last && last.text === text && last.kinds === kinds) return last.parts;
    const next = slashTextParts(text, kinds);
    const parts = last && last.text === text && sameSlashParts(last.parts, next) ? last.parts : next;
    memo.current = { text, kinds, parts };
    return parts;
  };
  return useSyncExternalStore(store.subscribe, getSnapshot);
}
