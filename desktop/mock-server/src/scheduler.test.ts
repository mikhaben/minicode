import { afterEach, expect, it, vi } from "vitest";
import { createScheduler } from "./scheduler";

afterEach(() => vi.useRealTimers());

it("keeps an Undo window observable despite wall time until its clock advances", async () => {
  vi.useFakeTimers();
  const scheduler = createScheduler(1, "manual");
  const before = scheduler.now();
  const io = vi.fn(), expire = vi.fn();
  scheduler.setTimeout(io, 0);
  scheduler.setTimeout(expire, 2500);
  await vi.advanceTimersByTimeAsync(5000);
  expect(io).toHaveBeenCalledOnce();
  expect(expire).not.toHaveBeenCalled();
  expect(scheduler.now()).toBe(before);
  scheduler.advance!(2499);
  expect(expire).not.toHaveBeenCalled();
  scheduler.advance!(1);
  expect(expire).toHaveBeenCalledOnce();
  expect(scheduler.now()).toBe(before + 2500);
  const cancelled = vi.fn();
  scheduler.setTimeout(cancelled, 1);
  scheduler.stop();
  scheduler.advance!(1);
  expect(cancelled).not.toHaveBeenCalled();
});

it("keeps real playback timing and cancels pending work on stop", async () => {
  vi.useFakeTimers();
  const scheduler = createScheduler(2);
  const callback = vi.fn();
  scheduler.setTimeout(callback, 10);
  await vi.advanceTimersByTimeAsync(19);
  expect(callback).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(callback).toHaveBeenCalledOnce();
  scheduler.setTimeout(callback, 1);
  scheduler.stop();
  await vi.advanceTimersByTimeAsync(2);
  expect(callback).toHaveBeenCalledOnce();
});
