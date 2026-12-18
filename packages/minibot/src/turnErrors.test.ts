import { turnsOfSession, type AgentTurnView } from '@minicode/core';
import type { HostSession } from '@minicode/protocol';
import type { PermissionsReport } from '@minicode/protocol';
import { canRetryTurn, fullDiskAccessGuide, retryableTurnId } from './index';
import { turnErrorSample } from './demo';

const session: HostSession = turnErrorSample({ app: 'minibot', projectId: 'p', revision: 1, status: 'idle', createdAt: 1, updatedAt: 1,
  session: { id: 'home', cwd: '/synthetic', title: 'Mini', harness: 'claude', model: 'claude:sonnet-5', modelSettings: {}, runtimeMode: 'supervised' } });
const turn = turnsOfSession(session.session).find((turn): turn is AgentTurnView => turn.kind === 'agent' && turn.state === 'failed')!;

test('only the latest initiating user message is retryable, never a wake or an older turn', () => {
  expect(canRetryTurn(turn, retryableTurnId(session, true))).toBe(true);
  expect(canRetryTurn({ ...turn, user: undefined }, 'error-user')).toBe(false);
  expect(canRetryTurn({ ...turn, user: { ...turn.user!, wake: { reason: 'harness' } } }, 'error-user')).toBe(false);
  const later: HostSession = { ...session, session: { ...session.session, blocks: [...session.session.blocks!, { id: 'later', role: 'user', text: 'A newer request', turn: { runId: 'later-run', state: 'settled' } }] } };
  expect(canRetryTurn(turn, retryableTurnId(later, true))).toBe(false);
});

test('a busy, running, or retained non-live conversation cannot retry a failed turn', () => {
  expect(retryableTurnId(session, false)).toBeUndefined();
  expect(retryableTurnId(undefined, true)).toBeUndefined();
  expect(retryableTurnId({ ...session, status: 'running' }, true)).toBeUndefined();
  expect(retryableTurnId({ ...session, session: { ...session.session, busy: true } }, true)).toBeUndefined();
});

const helper = (fullDiskAccess: PermissionsReport['fullDiskAccess']): PermissionsReport => ({ platform: 'darwin', executable: '/Synthetic/Helper Apps/Minicode Host.app/Contents/MacOS/minicode-host', listedAs: 'Minicode Host', fullDiskAccess });
// R1. Defect: start-timeout guidance names a fixed app instead of the helper and path the machine's daemon reports, or
// calls Full Disk Access that is on, or a Linux machine, the cause.
test('Full Disk Access guidance names the reporting helper, its path and the machine, only while access is missing or unknown', () => {
  expect(fullDiskAccessGuide(helper('off'), 'Synthetic Mac')).toEqual({ holder: 'Minicode Host', path: '/Synthetic/Helper Apps/Minicode Host.app', text: 'Minicode Host doesn’t have Full Disk Access on Synthetic Mac. Turn it on in System Settings › Privacy & Security › Full Disk Access.' });
  for (const unknown of ['unknown', null, undefined] as const) expect(fullDiskAccessGuide(helper(unknown), 'Synthetic Mac')).toEqual({ holder: 'Minicode Host', path: '/Synthetic/Helper Apps/Minicode Host.app', text: 'Synthetic Mac couldn’t tell whether Minicode Host has Full Disk Access. Check System Settings › Privacy & Security › Full Disk Access.' });
  expect(fullDiskAccessGuide({ ...helper('off'), listedAs: null, executable: '/Synthetic/bin/minicode-host' }, 'Synthetic Mac')?.holder).toBe('minicode-host');
  expect(fullDiskAccessGuide(helper('on'), 'Synthetic Mac')).toBeUndefined();
  expect(fullDiskAccessGuide({ platform: 'linux', executable: '/opt/minicode-host' }, 'Synthetic Linux')).toBeUndefined();
});
