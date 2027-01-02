import { expect, it } from "vitest";
import { PAGE_BYTES, PAGES_IN_FLIGHT, readPagesAhead } from "./pagesAhead";

type Page = { offset: number; size: number };

function link(size: number, { step = PAGE_BYTES, roundTrip = 100, transfer = 25 } = {}) {
  let now = 0, linkFree = 0, inFlight = 0, mostInFlight = 0;
  const asked: number[] = [];
  const arrivals: { at: number; deliver(): void }[] = [];
  const read = (offset: number) => new Promise<Page>(resolve => {
    asked.push(offset);
    mostInFlight = Math.max(mostInFlight, ++inFlight);
    linkFree = Math.max(linkFree, now + roundTrip) + transfer;
    arrivals.push({ at: linkFree, deliver: () => { inFlight--; resolve({ offset: Math.min(size, offset + step), size }); } });
  });
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  async function run<T>(work: Promise<T>): Promise<T> {
    let done = false;
    const watched = work.finally(() => { done = true; });
    watched.catch(() => {});
    for (await settle(); !done && arrivals.length; await settle()) {
      const next = arrivals.shift()!;
      now = next.at;
      next.deliver();
    }
    return watched;
  }
  return { read, run, asked, elapsed: () => now, mostInFlight: () => mostInFlight };
}

it("steps by the daemon's page, blobs.rs READ_BYTES and files/read.rs CHUNK_BYTES cut to whole base64 groups", () => {
  expect(PAGE_BYTES).toBe(524_286);
  expect(PAGE_BYTES % 3).toBe(0);
});

it("fills the link instead of waiting a round trip per page, and never passes its window", async () => {
  const size = 20 * PAGE_BYTES;
  const machine = link(size);
  const taken: number[] = [];
  await machine.run(readPagesAhead(machine.read, (_, offset) => { taken.push(offset); }, { size }));
  expect(taken).toEqual(Array.from({ length: 20 }, (_, index) => index * PAGE_BYTES));
  expect(machine.asked).toEqual(taken);
  expect(machine.mostInFlight()).toBe(PAGES_IN_FLIGHT);
  const onePageAtATime = 20 * (100 + 25);
  expect(machine.elapsed()).toBeLessThanOrEqual(onePageAtATime / 3);
});

it("learns an unknown size from the first page, then reads ahead", async () => {
  const machine = link(3 * PAGE_BYTES + 7);
  const last = await machine.run(readPagesAhead(machine.read, () => {}));
  expect(machine.asked).toEqual([0, PAGE_BYTES, 2 * PAGE_BYTES, 3 * PAGE_BYTES]);
  expect(last.offset).toBe(3 * PAGE_BYTES + 7);
  expect(machine.elapsed()).toBe(125 + 100 + 3 * 25);
});

it("a page shorter than expected drops what was asked past it and leaves no gap", async () => {
  const size = 3 * PAGE_BYTES;
  const machine = link(size, { step: PAGE_BYTES / 2 });
  const spans: [number, number][] = [];
  await machine.run(readPagesAhead(machine.read, (page, offset) => { spans.push([offset, page.offset]); }, { size }));
  expect(spans[0]![0]).toBe(0);
  expect(spans.at(-1)![1]).toBe(size);
  for (let index = 1; index < spans.length; index++) expect(spans[index]![0]).toBe(spans[index - 1]![1]);
});

it("a refused page ends the read with its error, and the pages still out fail silently", async () => {
  const unhandled: unknown[] = [];
  const note = (error: unknown) => { unhandled.push(error); };
  process.on("unhandledRejection", note);
  const failures = [Promise.resolve({ offset: PAGE_BYTES, size: 3 * PAGE_BYTES }), Promise.reject(new Error("gone")), Promise.reject(new Error("gone too"))];
  try {
    await expect(readPagesAhead(() => failures.shift()!, () => { throw new Error("refused"); }, { size: 3 * PAGE_BYTES })).rejects.toThrow("refused");
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(unhandled).toEqual([]);
  } finally { process.off("unhandledRejection", note); }
});

it("an empty file is one read", async () => {
  const machine = link(0);
  await machine.run(readPagesAhead(machine.read, () => {}, { size: 0 }));
  expect(machine.asked).toEqual([0]);
});

it("a refused page or the caller's abort cancels every page still out", async () => {
  const size = 8 * PAGE_BYTES;
  for (const end of ["refused", "aborted"]) {
    const caller = new AbortController();
    const cancelled: number[] = [];
    const read = (offset: number, signal: AbortSignal) => new Promise<Page>((resolve, reject) => {
      if (offset === 0 && end === "refused") { resolve({ offset: PAGE_BYTES, size }); return; }
      signal.addEventListener("abort", () => { cancelled.push(offset / PAGE_BYTES); reject(new Error("aborted")); });
    });
    const result = readPagesAhead(read, () => { throw new Error("refused"); }, { size, signal: caller.signal });
    if (end === "aborted") caller.abort();
    await expect(result).rejects.toThrow(end);
    expect(cancelled).toEqual(end === "refused" ? [1, 2, 3] : [0, 1, 2, 3]);
  }
});
