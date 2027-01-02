import { expect, it, vi } from "vitest";
import type { HostDataSource } from "@minicode/host";
import type { BlobReadResult } from "@minicode/protocol";
import { readBlob } from "./index";

const first: BlobReadResult = { name: "image.png", mimeType: "image/png", size: 5, offset: 3, data: "YWJj" };
const last: BlobReadResult = { ...first, offset: 5, data: "ZGU=" };
function source(...pages: BlobReadResult[]) {
  const call = vi.fn(async () => {
    const page = pages.shift();
    if (!page) throw new Error("Unexpected blob read");
    return page;
  });
  return { call, host: { call: call as HostDataSource["call"] } };
}

it("joins aligned pages into the blob's base64 and forwards its routing", async () => {
  const { host, call } = source(first, last);
  const blob = await readBlob(host, { id: "image", env: "peer", size: 5 });
  expect(blob).toEqual({ name: "image.png", mimeType: "image/png", size: 5, chunks: ["YWJj", "ZGU="] });
  expect(blob.chunks.join("")).toBe("YWJjZGU=");
  expect(call.mock.calls).toEqual([
    ["blobs.read", { id: "image", offset: 0 }, { env: "peer", signal: expect.any(AbortSignal) }],
    ["blobs.read", { id: "image", offset: 3 }, { env: "peer", signal: expect.any(AbortSignal) }],
  ]);
});

it("the caller's abort reaches the page being read", async () => {
  const caller = new AbortController();
  const call = vi.fn((_method: string, _params: unknown, options: { signal: AbortSignal }) => new Promise<never>((_, reject) => {
    options.signal.addEventListener("abort", () => reject(new Error("aborted")));
  }));
  const reading = readBlob({ call } as unknown as Parameters<typeof readBlob>[0], { id: "image", signal: caller.signal });
  caller.abort();
  await expect(reading).rejects.toThrow("aborted");
});

it("refuses a page that does not advance", async () => {
  await expect(readBlob(source(first, { ...last, offset: 3, data: "" }).host, { id: "image" }))
    .rejects.toThrow(/image.*offset 3/);
});

it("refuses a changed or unexpected size", async () => {
  await expect(readBlob(source(first, { ...last, size: 6 }).host, { id: "image" }))
    .rejects.toThrow(/image.*offset 3/);
  await expect(readBlob(source(first).host, { id: "image", size: 6 }))
    .rejects.toThrow(/image.*offset 0/);
});

it("refuses a MIME change", async () => {
  await expect(readBlob(source(first, { ...last, mimeType: "image/jpeg" }).host, { id: "image" }))
    .rejects.toThrow(/image.*offset 3/);
});

it("refuses invalid base64 lengths and short pieces that disagree with the offset step", async () => {
  for (const data of ["YQ==", "YWJ"]) {
    await expect(readBlob(source({ ...first, data }).host, { id: "image" }))
      .rejects.toThrow(/image.*offset 0/);
  }
});

it("refuses a non-final page whose byte length is not a multiple of three", async () => {
  await expect(readBlob(source({ ...first, offset: 2, data: "YWI=" }).host, { id: "image" }))
    .rejects.toThrow(/image.*offset 0/);
});

it("returns empty chunks for a zero-size blob after one read", async () => {
  const { host, call } = source({ ...first, size: 0, offset: 0, data: "" });
  expect(await readBlob(host, { id: "image" })).toEqual({ name: "image.png", mimeType: "image/png", size: 0, chunks: [] });
  expect(call).toHaveBeenCalledTimes(1);
});

it("streams pages in order to onPage without keeping them", async () => {
  const pages: [string, number][] = [];
  const blob = await readBlob(source(first, last).host, { id: "image", onPage: (chunk, offset) => pages.push([chunk, offset]) });
  expect(pages).toEqual([["YWJj", 0], ["ZGU=", 3]]);
  expect(blob).toEqual({ name: "image.png", mimeType: "image/png", size: 5, chunks: [] });
});
