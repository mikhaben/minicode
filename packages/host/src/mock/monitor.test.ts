import { expect, it, vi } from "vitest";
import { TOPIC_ATTRS } from "@minicode/protocol";
import { createMockHost, createManualScheduler } from "./index";
import { monitorDomain } from "./domains/monitor";
import type { MockContext, TopicSink } from "./state";
import type { Scheduler } from "./scheduler";
import { localWorld } from "./worldDescriptor";
import { createWireValidator } from "./validate.testHelpers";

it("warms up at 200 ms, samples at 2200 ms, and cancels the actual domain timer", () => {
  const clock = createManualScheduler();
  let liveTimers = 0;
  const scheduler: Scheduler = {
    now: clock.now,
    setTimeout(fn, ms) {
      liveTimers++;
      let live = true;
      const cancel = clock.setTimeout(() => { live = false; liveTimers--; fn(); }, ms);
      return () => { if (live) { live = false; liveTimers--; } cancel(); };
    },
  };
  const slice = monitorDomain.createSlice("demo").monitor;
  const ctx = { scenario: "demo", scheduler, world: localWorld("demo"), slice: () => slice } as unknown as MockContext;
  const sink: TopicSink<"monitor.stats"> = { snapshot: vi.fn(), event: vi.fn(), end: vi.fn(), output: vi.fn(), replay: vi.fn() };
  const subscription = monitorDomain.topics["monitor.stats"](ctx, {}, sink);
  expect(sink.snapshot).toHaveBeenCalledWith(null, "0");
  clock.advance(199); expect(sink.event).not.toHaveBeenCalled();
  clock.advance(1); expect(sink.event).toHaveBeenCalledWith(expect.objectContaining({ cpu: expect.objectContaining({ usagePercent: 24 }) }), "1");
  clock.advance(1999); expect(sink.event).toHaveBeenCalledTimes(1);
  clock.advance(1); expect(sink.event).toHaveBeenCalledWith(expect.objectContaining({ cpu: expect.objectContaining({ usagePercent: 31 }) }), "2");
  expect(liveTimers).toBe(1);
  subscription.close(); expect(liveTimers).toBe(0);
  clock.advance(10000); expect(sink.event).toHaveBeenCalledTimes(2);
});

it("serves schema-valid Apple and NVIDIA samples locally and remotely", () => {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() });
  const local = vi.fn(), remote = vi.fn(), snapshot = vi.fn();
  expect(TOPIC_ATTRS["monitor.stats"]).toMatchObject({ remote: true, webview: true });
  const subscriptions = [
    host.subscribe("monitor.stats", {}, { snapshot, event: local }),
    host.subscribe("monitor.stats", {}, { snapshot, event: remote }, { env: "mock-remote" }),
  ];
  scheduler.advance(0); expect(snapshot.mock.calls.map(call => call[0])).toEqual([null, null]);
  scheduler.advance(200);
  expect(local.mock.calls[0][0].gpus[0]).toMatchObject({ name: "Apple M1", memoryTotalBytes: null });
  expect(remote.mock.calls[0][0].gpus[0]).toMatchObject({ name: "NVIDIA RTX 4090", memoryTotalBytes: 25769803776 });
  for (const subscription of subscriptions) subscription.close();
});

it("serves an empty GPU list and stress unknown usage without invalid wire data", () => {
  for (const scenario of ["empty", "stress"] as const) {
    const scheduler = createManualScheduler();
    const host = createMockHost({ scenario, scheduler, validate: createWireValidator() });
    const event = vi.fn();
    const subscription = host.subscribe("monitor.stats", {}, { snapshot() {}, event });
    scheduler.advance(200);
    expect(event.mock.calls[0][0].gpus).toEqual(scenario === "empty" ? [] : [{ name: "Apple M1", usagePercent: null, memoryUsedBytes: null, memoryTotalBytes: null }]);
    subscription.close();
  }
});
