import type { ListFailure } from '@minicode/client';
import type { BannerInfo } from '@minicode/core';
import { HostError } from '@minicode/host';
import type { LimitInfo } from '@minicode/protocol';
import { errorMessage, withMachineNames } from './types';


/**
 * Plain words for the typed codes a read fails with: a topic's end reason (`EndReason`) or a call's
 * error code (`ErrorCode`). Each reads after "… unavailable: ".
 */
const REASONS: ReadonlyMap<string, string> = new Map([
  ['not_found', 'the machine can’t find it'],
  ['forbidden', 'the machine won’t share it with this iPhone'],
  ['environment_offline', 'the machine is offline'],
  ['limit_exceeded', 'more than the machine sends at once'],
  ['failed', 'the machine hit an error'],
  ['internal', 'the machine hit an error'],
  ['shutdown', 'Minicode on the machine is shutting down'],
  ['overflow', 'this iPhone fell too far behind'],
  ['gap', 'the machine lost its place'],
  ['bad_request', 'the machine didn’t understand the request'],
  ['conflict', 'it changed on the machine meanwhile'],
  ['busy', 'the machine is busy'],
  ['unsupported', 'Minicode on the machine can’t do this'],
  ['unavailable', 'the machine can’t do this right now'],
  ['timeout', 'the machine took too long to answer'],
  ['cancelled', 'it was cancelled'],
  ['interaction_required', 'it needs someone at the machine'],
  ['unknown', 'the machine gave a reason this app doesn’t know'],
]);

/** A reason code in plain words; a code this app doesn't know keeps the code itself in brackets. */
export function reasonText(code: string): string {
  return REASONS.get(code) ?? `the machine gave a reason this app doesn’t know (${code})`;
}

const limitText = (limit: LimitInfo) => `${limit.name}=${limit.max}, asked for ${limit.actual}`;

/**
 * A failed call in plain words, for a page or list that could not load: an offline machine without
 * the router's environment id, the machine's own message (a limit's ends with its limit text), plain
 * words for a code without one, and a dropped or garbled connection with its detail in brackets.
 */
export function failureText(error: unknown): string {
  if (error instanceof HostError) {
    const { wire } = error;
    if (wire?.reason === 'environment_offline') return reasonText('environment_offline');
    if (wire) return wire.message || (wire.limit ? `${reasonText(wire.code)}: ${limitText(wire.limit)}` : reasonText(wire.code));
    const detail = error.message ? ` (${withMachineNames(error.message)})` : '';
    if (error.kind === 'disconnected') return `the connection to the machine dropped${detail}`;
    if (error.kind === 'protocol') return `the machine sent something this app can’t read${detail}`;
  }
  return errorMessage(error);
}

const LISTS: Readonly<Record<ListFailure['list'], { page: string; banner: string }>> = {
  projects: { page: 'Projects', banner: 'projects' },
  sessions: { page: 'Session list', banner: 'sessions' },
  pins: { page: 'Pins', banner: 'pins' },
};
const failureCause = (failure: ListFailure) => failure.message || reasonText(failure.reason);

export function listFailureText(failure: ListFailure): string {
  return `${LISTS[failure.list].page} unavailable: ${failureCause(failure)}`;
}

export function listFailureBanner(failure: ListFailure, machineName: string): BannerInfo {
  const cause = failureCause(failure);
  return { tone: 'warn', title: `Can’t load ${LISTS[failure.list].banner} from ${machineName}`, detail: `${cause[0]!.toUpperCase()}${cause.slice(1)}${/[.!?]$/.test(cause) ? '' : '.'}`, action: { kind: 'reload', label: 'Retry' } };
}
