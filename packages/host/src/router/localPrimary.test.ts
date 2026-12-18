import { expect, it, vi } from 'vitest';
import { HostError } from '../errors';
import { createRouter } from './index';
import { createMockHost, createManualScheduler } from '../mock';
import { setup, welcome } from '../connector/socket.testHelpers';

it('keeps an uncertain command on its peer after primary becomes preferred', async () => {
  const primary = setup(), scheduler = createManualScheduler(), peer = createMockHost({ scenario: 'demo', scheduler, environmentId: 'same' }); scheduler.advance(0);
  const router = createRouter({ primary: primary.connector, primaryFallback: 'peers', peerOffline: 'queue' }); router.addPeer('same', peer);
  const actual = peer.call.bind(peer); let attempt = 0;
  const called = vi.spyOn(peer, 'call').mockImplementation((async (method, params, options) => {
    if (++attempt === 2) throw new HostError('Peer is offline', { kind: 'disconnected' });
    const value = await actual(method, params, options);
    if (attempt === 1) throw new HostError('Lost receipt', { uncertain: true });
    return value;
  }) as typeof peer.call);
  const params = { projectId: 'project-minicode', sessionId: 'session-rich', title: 'Captured title' }, options = { env: 'same', commandId: 'captured-update' };
  try {
    await expect(router.call('sessions.update', params, options)).rejects.toMatchObject({ uncertain: true });
    await primary.open({ ...welcome, environmentId: 'same' });
    const redirected = vi.spyOn(primary.connector, 'call').mockRejectedValue(new Error('Unexpected primary command route'));
    await expect(router.call('sessions.update', params, options)).rejects.toThrow('Peer is offline');
    await router.call('sessions.update', params, options);
    expect(called).toHaveBeenCalledTimes(3); expect(called.mock.calls[2]).toEqual(['sessions.update', params, options]);
    expect(redirected).not.toHaveBeenCalled();
    expect(primary.sockets[0].frames().filter(frame => frame.t === 'req' && frame.method === 'sessions.update')).toEqual([]);
  } finally { router.removePeer('same'); primary.connector.close(); }
});
it('never sends an unqualified call to a healthy peer when the local primary is refused', async () => {
  const primary = setup({ connectInfo: async () => ({ reason: 'stopped', message: 'Stopped' }) });
  const scheduler = createManualScheduler(), peer = createMockHost({ scenario: 'empty', scheduler, environmentId: 'peer' }); scheduler.advance(0);
  const router = createRouter({ primary: primary.connector, primaryFallback: 'peers' }); router.addPeer('peer', peer);
  const called = vi.spyOn(peer, 'call');
  try { await expect(router.call('backend.describe', {})).rejects.toBeTruthy(); expect(called).not.toHaveBeenCalled(); }
  finally { router.removePeer('peer'); primary.connector.close(); }
});
it('retries an uncertain peer command on the replacement peer after the same environment re-pairs', async () => {
  const primary = setup(), scheduler = createManualScheduler();
  const old = createMockHost({ scenario: 'demo', scheduler, environmentId: 'same' }), replacement = createMockHost({ scenario: 'demo', scheduler, environmentId: 'same' }); scheduler.advance(0);
  const router = createRouter({ primary: primary.connector, primaryFallback: 'peers', peerOffline: 'queue' }); router.addPeer('same', old);
  const lost = vi.spyOn(old, 'call').mockRejectedValue(new HostError('Lost receipt', { uncertain: true }));
  const params = { projectId: 'project-minicode', sessionId: 'session-rich', title: 'Captured title' }, options = { env: 'same', commandId: 'captured-update' };
  try {
    await expect(router.call('sessions.update', params, options)).rejects.toMatchObject({ uncertain: true });
    router.removePeer('same');
    await primary.open({ ...welcome, environmentId: 'same' });
    const redirected = vi.spyOn(primary.connector, 'call').mockRejectedValue(new Error('Unexpected primary command route'));
    await expect(router.call('sessions.update', params, options)).rejects.toThrow('Environment same is offline');
    router.addPeer('same', replacement);
    const resent = vi.spyOn(replacement, 'call');
    await router.call('sessions.update', params, options);
    expect(resent.mock.calls).toEqual([['sessions.update', params, options]]);
    expect(lost).toHaveBeenCalledTimes(1);
    expect(redirected).not.toHaveBeenCalled();
  } finally { router.removePeer('same'); primary.connector.close(); }
});
