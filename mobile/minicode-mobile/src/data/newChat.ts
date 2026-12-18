import { useCallback, useSyncExternalStore } from 'react';
import { HARNESSES, backendSettingLoaded, newChatAccess, newModelSelection, readBackendSetting, resolveModelAvailability, subscribeBackendSetting, type AccessMode, type ModelAvailabilityInput, type ModelPreference } from '@minicode/core';
import type { MachineKey } from './machines';
import { useBackendSetting } from './settings';

const CHOICE_KEYS = ['models.defaults', 'models.lastUsed', 'models.pickerHidden'] as const;

export function useNewChat(machine: MachineKey, facts: Pick<ModelAvailabilityInput, 'catalog' | 'pending' | 'readErrors' | 'connection'>, picks: readonly ModelPreference[] = []) {
  const [defaults] = useBackendSetting('models.defaults', machine);
  const [lastUsed] = useBackendSetting('models.lastUsed', machine);
  const [pickerHidden] = useBackendSetting('models.pickerHidden', machine);
  const ready = useSyncExternalStore(useCallback(listener => {
    const subscriptions = CHOICE_KEYS.map(key => subscribeBackendSetting(key, listener, machine));
    return () => subscriptions.forEach(unsubscribe => unsubscribe());
  }, [machine]), () => CHOICE_KEYS.every(key => backendSettingLoaded(key, machine)));
  const selection = newModelSelection(defaults, lastUsed, picks);
  return { decision: resolveModelAvailability({ ...facts, pending: ready ? facts.pending : HARNESSES, hidden: pickerHidden, defaultIds: defaults.defaultModels, selection }).selection, preferred: selection.preferred };
}

export type ModelPick = { harness: string; model: string; modelSettings: Record<string, string> };

/**
 * Records a model or effort pick in `models.lastUsed` of the machine the session runs on, so that
 * machine's next new chat starts with it (root D13); `models.defaults` is never touched.
 */
export function useLastUsedPick(machine: MachineKey): (pick: ModelPick) => void {
  const [, save] = useBackendSetting('models.lastUsed', machine);
  return useCallback((pick: ModelPick) => {
    const previous = readBackendSetting('models.lastUsed', machine);
    save({
      ...(previous.runtimeMode ? { runtimeMode: previous.runtimeMode } : {}),
      harness: pick.harness, model: pick.model, settingsByHarness: { ...previous.settingsByHarness, [pick.harness]: pick.modelSettings },
    });
  }, [machine, save]);
}

/** The access a new chat on `machine` starts with: its New chats access, else the last picked (D251). */
export function useNewChatAccess(machine: MachineKey): AccessMode {
  const [defaults] = useBackendSetting('models.defaults', machine);
  const [lastUsed] = useBackendSetting('models.lastUsed', machine);
  return newChatAccess(defaults, lastUsed);
}

/** Records an access pick in `models.lastUsed` of the machine, which new chats there reuse (D251). */
export function useLastAccessPick(machine: MachineKey): (mode: AccessMode) => void {
  const [, save] = useBackendSetting('models.lastUsed', machine);
  return useCallback((runtimeMode: AccessMode) => save({ ...readBackendSetting('models.lastUsed', machine), runtimeMode }), [machine, save]);
}
