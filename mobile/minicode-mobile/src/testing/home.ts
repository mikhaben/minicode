import { act, fireEvent, screen } from '@testing-library/react-native';
import type { HostDataSource, SubscribeOptions } from '@minicode/host';
import type { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { TopicName } from '@minicode/protocol';
import { settleSheets } from '@minicode/modals/testing';


type Scheduler = ReturnType<typeof createManualScheduler>;

/**
 * Lets the mock answer and home commit: scheduler steps, promise turns and one 16 ms frame per
 * round (the index notifies once per frame). Needs Jest fake timers.
 */
export async function settle(scheduler: Scheduler, ms = 0) {
  await act(async () => {
    for (let round = 0; round < 8; round++) {
      scheduler.advance(round === 0 ? ms : 0);
      await Promise.resolve(); await Promise.resolve();
      jest.advanceTimersByTime(16);
    }
  });
}

/** `settle` for tests on real timers: each round lets the mock answer and a frame pass. */
export async function pump(scheduler: Scheduler, ms = 0) {
  await act(async () => {
    for (let round = 0; round < 8; round++) {
      scheduler.advance(round === 0 ? ms : 0);
      await new Promise(resolve => setTimeout(resolve, 0));
    }
  });
}

/** Presents the sheets a tap asked for (two calm frames) and finishes their open animation. */
export async function presentSheets() {
  await act(async () => { jest.advanceTimersByTime(50); });
  await act(async () => { settleSheets(); });
}

/** The real mock host, counting open subscriptions per topic and recording calls. */
export function counted(source: ReturnType<typeof createMockHost>, call?: HostDataSource['call']) {
  const open = new Map<TopicName, number>();
  const subscribes: { topic: TopicName; params: unknown; options?: SubscribeOptions; handlers: unknown }[] = [];
  const calls: { method: string; params: unknown }[] = [];
  const host: HostDataSource = Object.assign(Object.create(source) as HostDataSource, {
    call: ((method, params, options) => { calls.push({ method, params }); return (call ?? source.call)(method, params, options); }) as HostDataSource['call'],
    subscribe: ((topic, params, handlers, options) => {
      subscribes.push({ topic, params, options, handlers });
      open.set(topic, (open.get(topic) ?? 0) + 1);
      const subscription = source.subscribe(topic, params, handlers, options);
      let closed = false;
      return { ...subscription, close() { if (!closed) { closed = true; open.set(topic, open.get(topic)! - 1); } subscription.close(); } };
    }) as HostDataSource['subscribe'],
  });
  return { host, open: (topic: TopicName) => open.get(topic) ?? 0, subscribes, calls, called: (method: string) => calls.filter(entry => entry.method === method) };
}

/**
 * Gives the open transcript a phone's height and short content, frame after frame, so its window
 * grows to every turn the way it fills two screens on a device; Jest fires no layout or size events.
 * Defaults to fake timers; real-timer tests supply their scheduler's frame pump.
 */
export async function showWholeTranscript(advanceFrame = async () => { await act(async () => { jest.advanceTimersByTime(16); }); }) {
  for (let round = 0; round < 32; round++) {
    const list = screen.queryByTestId('transcript');
    if (!list) return;
    await fireEvent(list, 'layout', { nativeEvent: { layout: { x: 0, y: 0, width: 375, height: 812 } } });
    await fireEvent(list, 'contentSizeChange', 375, 0);
    await advanceFrame();
  }
}
