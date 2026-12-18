import { followUpMethod, runningTurnHarness } from '@minicode/core';
import type { SessionSendParams } from '@minicode/protocol';
import { retained } from '../app/types';
import { draftKey, emptyDraft, operationKey, type ClientCommands } from '../data/commands';
import type { MachineKey } from '../data/machines';
import { prefsSnapshot } from '../data/prefs';
import { sessionState } from '../data/sessionStore';

/** A new user attempt, not a transport retry; the editable draft stays untouched. */
export function stageSessionMessage(client: ClientCommands, machine: MachineKey, params: SessionSendParams, { appWritten = false }: { appWritten?: boolean } = {}): boolean {
  const key = draftKey(machine, { sessionId: params.sessionId });
  const { followUp: behavior } = prefsSnapshot().prefs;
  return client.stageSend(operationKey(machine, `send:${params.sessionId}`), {
    machine, draftKey: key, draft: client.getSnapshot().drafts.get(key) ?? emptyDraft, message: params,
    dispatch: async commandId => {
      const state = sessionState(machine, params.sessionId);
      const value = retained(state);
      if (state.kind !== 'ready' || !value || value.archived) return;
      const method = followUpMethod({ busy: value.status === 'running' || !!value.session.busy, behavior, harness: runningTurnHarness(value) ?? value.session.harness });
      await client.execute(operationKey(machine, `send:${params.sessionId}`), method, {
        ...params, ...(method === 'sessions.send' || method === 'sessions.queue' ? { followUp: behavior } : {}),
      }, { machine, preserveDraft: true, commandId, appWritten });
    },
  });
}
