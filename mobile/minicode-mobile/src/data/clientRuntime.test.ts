import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { SubscribeOptions, SubscriptionHandlers } from '@minicode/host';
import type { TopicName } from '@minicode/protocol';
import { valueKey } from '@minicode/client';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';
import { machineAccess, machineCaches } from './clientRuntime';

test("a cached value's have, unchanged handler and digest pass through the phone's machine access to the host and back into the value cache", () => {
  const source = createMockHost({ scenario: 'empty', scheduler: createManualScheduler() });
  const seen: { options?: SubscribeOptions; handlers: SubscriptionHandlers<TopicName> }[] = [];
  const subscribe = source.subscribe.bind(source);
  jest.spyOn(source, 'subscribe').mockImplementation(((topic: TopicName, params: never, handlers: SubscriptionHandlers<TopicName>, options?: SubscribeOptions) => {
    if (topic === 'settings') seen.push({ ...(options ? { options } : {}), handlers });
    return subscribe(topic, params, handlers, options);
  }) as typeof source.subscribe);
  serveDemo(source);
  const delivered: unknown[] = [];
  const subscription = machineAccess.subscribeCached('settings', {}, { saved() {}, snapshot: (_value: unknown, _cursor: string, digest?: string) => delivered.push(digest), event() {} } as never, MOCK_MACHINE);
  const [opened] = seen;
  expect(opened!.options).toMatchObject({ have: '', env: MOCK_MACHINE });
  expect(typeof opened!.handlers.unchanged).toBe('function');
  opened!.handlers.snapshot({ synthetic: true } as never, 'c1', 'd1');
  expect(machineCaches.values.read(MOCK_MACHINE, valueKey('settings', {}))).toMatchObject({ digest: 'd1' });
  expect(delivered).toEqual(['d1']);
  subscription.close();
});
