import { forgetBackendSettings } from '@minicode/core';
import { purgeMachinePreviewMedia, sweepPreviewMedia } from '@minicode/platform-native';
import { machineCaches, machineDataDisposed, nativeClient } from './clientRuntime';
import { forgetNativeAccounts } from '../app/sourceRuntime';
import { deleteBlobFiles, disposeBlobCache } from './blobCache';
import { deleteProjectLogos } from './projectLogos';
import type { MachineKey } from './machines';
import { forgetSnapshots } from './machineSnapshots';
import { forgetProjectCatalogs } from './modelCatalog';
import { disposeSessionIndexes } from './sessionIndex';
import { disposeSessionStore } from './sessionStore';
import { clearMachineTranscripts, sweepTranscripts } from './transcriptCache';
import { forgetTurnHeights } from './turnHeights';


/**
 * Drops what a disconnected machine left in memory: its session index and list subscriptions,
 * open and cached sessions, blob reads, its settings with their revisions, its accounts and usage,
 * its projects' model catalogs, its Settings pages' snapshots and its chats' measured turn
 * heights. A named machine also loses what
 * it left on disk: its home snapshot, saved transcripts and cached images. A new pairing of a
 * connected machine (mobile-app D37) keeps them, so it never calls this. Without a machine it drops
 * every machine's memory, as tests do between cases.
 */
export function disposeMachineData(machine?: MachineKey) {
  disposeSessionIndexes(machine);
  disposeSessionStore(machine);
  disposeBlobCache(machine);
  forgetBackendSettings(machine);
  forgetNativeAccounts(machine);
  forgetProjectCatalogs(machine);
  forgetSnapshots(machine);
  forgetTurnHeights(machine);
  if (machine === undefined) return;
  machineCaches.forget(machine);
  clearMachineTranscripts(machine);
  deleteBlobFiles(machine);
  deleteProjectLogos(machine);
  purgeMachinePreviewMedia(machine);
  for (const listener of [...machineDataDisposed]) listener(machine);
}

export function sweepMachineData(paired: readonly MachineKey[]) {
  machineCaches.sweepMachineData(paired);
  sweepTranscripts(paired);
  sweepPreviewMedia();
  const kept = new Set(paired), queued = nativeClient.queuedSends;
  for (const environmentId of new Set(queued?.getSnapshot().map(send => send.environmentId))) if (!kept.has(environmentId)) queued!.forget(environmentId);
}
