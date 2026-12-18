import { expect, it, vi } from "vitest";
import { HostError, type HostDataSource } from "@minicode/host";
import type { BlobUploadParams } from "@minicode/protocol";
import { binaryStringBytes, uploadBlob, type BlobBytes } from "./uploads";

function backend(reply?: (params: BlobUploadParams) => { offset: number; complete: boolean }) {
  const call = vi.fn(async (_method: string, params: BlobUploadParams) => {
    if (reply) return { id: params.id, ...reply(params) };
    const offset = params.offset + atob(params.data).length;
    return { id: params.id, offset, complete: offset === params.size };
  });
  return { call, host: { call: call as unknown as HostDataSource["call"] } };
}

it("uploads every byte in 512 KiB pieces with the route and reports progress", async () => {
  const bytes = "a".repeat(512 * 1024) + "z";
  const { call, host } = backend();
  const progress = vi.fn();
  const signal = new AbortController().signal;
  const { blobId } = await uploadBlob(host, binaryStringBytes(bytes), { name: "a.txt", mimeType: "text/plain" }, { env: "atlas", signal, onProgress: progress });
  const sent = call.mock.calls.map(([, params]) => params);
  expect(sent.map((params) => atob(params.data)).join("")).toBe(bytes);
  expect(sent.map((params) => [params.id, params.offset, params.size, params.name])).toEqual([
    [blobId, 0, bytes.length, "a.txt"],
    [blobId, 512 * 1024, bytes.length, "a.txt"],
  ]);
  expect(call.mock.calls.every(([, , options]) => (options as { env?: string; signal?: AbortSignal }).env === "atlas")).toBe(true);
  expect(progress.mock.calls).toEqual([[512 * 1024, bytes.length], [bytes.length, bytes.length]]);
});

it("reads pieces from an asynchronous source and sends an empty blob once", async () => {
  const source: BlobBytes = { size: 3, base64Chunk: async (offset, length) => btoa("xyz".slice(offset, offset + length)) };
  const { call, host } = backend();
  await uploadBlob(host, source, { name: "x", mimeType: "text/plain" });
  expect(call.mock.calls.map(([, params]) => params.data)).toEqual(["eHl6"]);
  const empty = backend();
  await uploadBlob(empty.host, binaryStringBytes(""), { name: "e", mimeType: "text/plain" });
  expect(empty.call.mock.calls.map(([, params]) => [params.offset, params.data])).toEqual([[0, ""]]);
});

it("refuses an acknowledgement that does not match what was sent", async () => {
  await expect(uploadBlob(backend(() => ({ offset: 0, complete: true })).host, binaryStringBytes("abc"), { name: "x", mimeType: "text/plain" }))
    .rejects.toThrow(HostError);
  await expect(uploadBlob(backend((params) => ({ offset: params.offset + 3, complete: false })).host, binaryStringBytes("abc"), { name: "x", mimeType: "text/plain" }))
    .rejects.toThrow(/invalid offset 3/);
});
