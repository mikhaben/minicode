import { host } from '@minicode/host';
import { postponeSessionPin, pinAlreadyResolved, respondSessionPin, type PinResponse } from '@minicode/core';
import { failureText } from '../../app/failure';
import type { MachineKey } from '../../data/machines';
import { toast } from '../../ui/Toast';
import { refreshPins } from './feed';


export type PinTarget = { machineKey: MachineKey; sessionId: string };

async function settle(target: PinTarget, write: () => Promise<void>): Promise<boolean> {
  try {
    await write();
    await refreshPins(target.machineKey, target.sessionId);
    return true;
  } catch (error) {
    void refreshPins(target.machineKey, target.sessionId);
    if (!pinAlreadyResolved(error)) toast({ text: failureText(error) });
    return false;
  }
}

export function respondPin(target: PinTarget, response: PinResponse): Promise<boolean> {
  return settle(target, () => respondSessionPin(host, response, { env: target.machineKey }));
}

export function postponePin(target: PinTarget, noteId: string): Promise<boolean> {
  return settle(target, () => postponeSessionPin(host, noteId, { env: target.machineKey }));
}
