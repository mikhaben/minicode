import { act, fireEvent, screen } from '@testing-library/react-native';
import type { Subscription } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { SocketLike } from '@minicode/host/connector';
import type { Machine } from '@minicode/protocol';
import * as Clipboard from 'expo-clipboard';
import * as SecureStore from 'expo-secure-store';
import { navigationRef } from '../app/AppNavigator';
import { pump } from './home';
import { swipeBack } from './navigation';

/**
 * A machine to pair, behind fake pairing HTTP and a fake WebSocket, served by a mock host
 * (`remote-env`), with SecureStore in memory. `ssh` replaces the
 * machine's `machines` topic rows; `reset` makes it answer as a new environment, as after a data reset.
 */
let remoteScheduler: ReturnType<typeof createManualScheduler> | undefined;
export function wire(scenario: 'empty' | 'demo' = 'empty', options: { ssh?: Machine[] } = {}) {
  const scheduler = createManualScheduler();
  remoteScheduler = scheduler;
  const remote = createMockHost({ scenario, environmentId: 'remote-env', scheduler });
  scheduler.advance(0);
  if (remote.status.kind !== 'open') throw new Error('Fixture not ready');
  const welcome = remote.status.welcome;
  let environmentId = 'remote-env';
  const sockets: Socket[] = [];
  const hellos: unknown[] = [];
  const commands: { method: string; commandId: string; params: unknown }[] = [];
  const requests: { method: string; env?: string; params: unknown }[] = [];
  const subscriptions: { socket: number; topic: string; params: unknown }[] = [];
  const revokes: { deviceId: string; env: string }[] = [];
  let finishRevoke: ((error?: string, close?: boolean) => void) | undefined;
  let suppressSend = false;
  let dialsHeld = false;
  // The machine's record of this iPhone's name and icon, which its welcome answers (D252).
  let device: unknown;
  class Socket implements SocketLike {
    binaryType = 'arraybuffer' as const;
    readyState = 1;
    onopen: SocketLike['onopen'] = null;
    onmessage: SocketLike['onmessage'] = null;
    onclose: SocketLike['onclose'] = null;
    onerror: SocketLike['onerror'] = null;
    served = new Map<number, Subscription>();
    constructor() { sockets.push(this); if (!dialsHeld) queueMicrotask(() => this.onopen?.()); }
    frame(value: unknown) { this.onmessage?.({ data: JSON.stringify(value) }); }
    send(data: string | ArrayBuffer) {
      const frame = JSON.parse(data as string);
      if (frame.t === 'hello') { hellos.push(frame.client); this.frame({ t: 'welcome', ...welcome, environmentId, ...(device ? { device } : {}) }); }
      if (frame.t === 'sub') {
        subscriptions.push({ socket: sockets.indexOf(this), topic: frame.topic, params: frame.params });
        if (frame.topic === 'machines' && options.ssh) { this.frame({ t: 'snap', id: frame.id, data: options.ssh, cursor: '1' }); return; }
        this.served.set(frame.id, remote.subscribe(frame.topic, frame.params, {
          snapshot: (data, cursor) => this.frame({ t: 'snap', id: frame.id, data, cursor }),
          event: (data, cursor) => this.frame({ t: 'evt', id: frame.id, data, cursor }),
        }));
      }
      if (frame.t === 'unsub') { this.served.get(frame.id)?.close(); this.served.delete(frame.id); }
      if (frame.t === 'req') {
        requests.push({ method: frame.method, env: frame.env, params: frame.params });
        if (frame.method === 'auth.devices.revoke') {
          revokes.push({ deviceId: frame.params.deviceId, env: frame.env });
          finishRevoke = (error, close) => {
            this.frame(error ? { t: 'res', id: frame.id, err: { code: 'forbidden', message: error, retryable: false, uncertain: false } } : { t: 'res', id: frame.id, ok: {} });
            if (close) { this.readyState = 3; this.onclose?.({ code: 4401, reason: 'revoked' }); }
          };
          return;
        }
        if (frame.commandId) commands.push({ method: frame.method, commandId: frame.commandId, params: frame.params });
        const suppress = suppressSend && frame.method === 'sessions.send';
        if (suppress) suppressSend = false;
        void remote.call(frame.method, frame.params, { commandId: frame.commandId }).then(
          ok => { if (!suppress) this.frame({ t: 'res', id: frame.id, ok }); },
          error => this.frame({ t: 'res', id: frame.id, err: error.wire ?? { code: 'internal', message: String(error.message), retryable: false, uncertain: false } }),
        );
      }
    }
    close = jest.fn(() => { this.readyState = 3; for (const served of this.served.values()) served.close(); this.served.clear(); });
  }
  const values = new Map<string, string>();
  jest.mocked(SecureStore.getItemAsync).mockImplementation(async key => values.get(key) ?? null);
  jest.mocked(SecureStore.setItemAsync).mockImplementation(async (key, value) => { values.set(key, value); });
  jest.mocked(SecureStore.deleteItemAsync).mockImplementation(async key => { values.delete(key); });
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  let unpaired = false;
  let pairs = 0;
  globalThis.fetch = jest.fn(async url => { if (dialsHeld && String(url).endsWith('/auth/ticket')) return new Promise<never>(() => {}); const id = String(url).endsWith('/auth/pair') ? `phone-${++pairs}` : undefined; return { status: unpaired ? 401 : 200, json: async () => unpaired ? { reason: 'invalid_device_token' } : id ? { deviceId: id, deviceToken: `token-${id}`, environmentId, hostName: 'demo' } : { ticket: 'ticket' } }; }) as unknown as typeof fetch;
  return { sockets, hellos, values, remote, scheduler, commands, requests, subscriptions, revokes, finishRevoke: (error?: string, close?: boolean) => {
    if (!finishRevoke) throw new Error('No pending revoke');
    finishRevoke(error, close);
  }, suppressSend: () => { suppressSend = true; }, holdDials: () => { dialsHeld = true; }, unpair: () => { unpaired = true; }, reset: (next: string) => { environmentId = next; },
  /** What the machine keeps for this iPhone from now on, as after a rename made there. */
  recordDevice: (value: { name: string; icon?: string; updatedAt: number }) => { device = value; } };
}
export type Wire = ReturnType<typeof wire>;

/** Copies `link` to the mocked clipboard, pastes it on the Pair page and continues to its confirmation. */
export async function pasteLink(link: string) {
  jest.mocked(Clipboard.getStringAsync).mockResolvedValueOnce(link);
  await fireEvent.press(screen.getByRole('button', { name: 'Paste' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Continue' }));
}
/** Settings → Machines from Home. */
export async function openMachines() {
  await fireEvent.press(screen.getByRole('button', { name: 'Settings' }));
  await fireEvent.press(screen.getByRole('button', { name: 'Machines' }));
}
/** Settings → Machines → one machine's page from Home. */
export async function openMachine(name = 'demo') {
  await openMachines();
  await fireEvent.press(await screen.findByRole('button', { name }));
}
/** Pairs the wired machine from Home's Add a machine and lands on its Home. */
export async function pair(empty = true) {
  await fireEvent.press(await screen.findByRole('button', { name: 'Add a machine' }));
  await pasteLink('https://host.example/pair#code=abc');
  await fireEvent.press(screen.getByRole('button', { name: 'Pair' }));
  await fireEvent.press(await screen.findByRole('button', { name: 'Done' }));
  // The machine's topics answer on its own clock, its projects topic among them (I2.3).
  if (remoteScheduler) await pump(remoteScheduler);
  if (empty) expect(await screen.findByTestId('empty-sessions')).toBeOnTheScreen();
  else expect(await screen.findByRole('button', { name: /^Polish the session sidebar, / })).toBeOnTheScreen();
  expect(navigationRef.canGoBack()).toBe(false);
}
/** Waits out the two calm frames before a sheet presents (SheetProvider). */
export async function sheetFrames() {
  await act(async () => { for (let frame = 0; frame < 3; frame++) await new Promise(resolve => setTimeout(resolve, 0)); });
}
/** Swipes back until `route` is on top; fails when it is not in the stack. */
export async function backTo(route: string) {
  if (!navigationRef.getState()?.routes.some(entry => entry.name === route)) throw new Error(`${route} is not in the stack: ${navigationRef.getState()?.routes.map(entry => entry.name).join(' > ')}`);
  while (navigationRef.getCurrentRoute()?.name !== route) await swipeBack();
}
