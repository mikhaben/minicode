import { host } from '@minicode/host';
import { draftFromAutomation, viewAutomation, type Automation, type AutomationDraft } from '@minicode/core';
import { errorMessage } from '../../app/types';
import type { MachineKey } from '../../data/machines';
import { toUpsert } from './model';
import { acceptAutomation } from './store';


export type Saved = { ok: true; automation: Automation } | { ok: false; message: string };
/**
 * Saves a definition on its machine (D81); a refusal comes back as the backend's own message.
 * `mustExist` makes the machine refuse rather than re-create an automation deleted meanwhile.
 */
async function saveAutomation(machine: MachineKey, draft: AutomationDraft): Promise<Saved> {
  try {
    const saved = await host.call('automations.upsert', { automation: toUpsert(draft), mustExist: draft.id !== undefined }, { env: machine });
    const automation = viewAutomation(saved);
    acceptAutomation(machine, automation);
    return { ok: true, automation };
  } catch (error) { return { ok: false, message: errorMessage(error) }; }
}
/** The page's switch: one upsert of the saved definition with `enabled` flipped (D81). */
export function setAutomationEnabled(machine: MachineKey, automation: Automation, enabled: boolean): Promise<Saved> {
  return saveAutomation(machine, { ...draftFromAutomation(automation), enabled });
}
export async function deleteAutomation(machine: MachineKey, id: string): Promise<string | undefined> {
  try { await host.call('automations.delete', { id }, { env: machine }); return undefined; } catch (error) { return errorMessage(error); }
}
