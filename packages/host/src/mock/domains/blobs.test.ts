import { expect, it } from "vitest";
import { createMockHost, createManualScheduler } from "../index";
import { createWireValidator } from "../validate.testHelpers";
import { WORLD } from "../world";
import { decodeBase64, encodeBase64 } from "../base64";

const id = "22222222-2222-4222-8222-222222222222";
const declaration = { id, name: "image.png", mimeType: "image/png", size: 4 };
function mock(scenario: "demo" | "empty" = "empty") {
  return createMockHost({ scenario, scheduler: createManualScheduler(), validate: createWireValidator() });
}

it("writes chunks at their offsets, accepts identical retries and reads the complete bytes", async () => {
  const host = mock();
  expect(await host.call("blobs.upload", { ...declaration, offset: 0, data: "AQI=" })).toEqual({ id, offset: 2, complete: false });
  await expect(host.call("blobs.read", { id, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
  await expect(host.call("blobs.upload", { ...declaration, offset: 3, data: "BA==" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  expect(await host.call("blobs.upload", { ...declaration, offset: 2, data: "AwQ=" })).toEqual({ id, offset: 4, complete: true });
  expect(await host.call("blobs.upload", { ...declaration, offset: 0, data: "AQI=" })).toEqual({ id, offset: 4, complete: true });
  await expect(host.call("blobs.upload", { ...declaration, offset: 0, data: "BQI=" })).rejects.toMatchObject({ wire: { code: "conflict", reason: "blob_chunk_mismatch" } });
  expect(await host.call("blobs.read", { id, offset: 0 })).toEqual({ name: "image.png", mimeType: "image/png", data: "AQIDBA==", offset: 4, size: 4 });
});

it("refuses a declared upload over the backend's 20 MiB limit without creating a blob", async () => {
  // This request intentionally exceeds the schema maximum; exercise the domain's limit refusal.
  const host = createMockHost({ scenario: "empty", scheduler: createManualScheduler() });
  await expect(host.call("blobs.upload", { ...declaration, size: 20971521, offset: 0, data: "" })).rejects.toMatchObject({
    wire: { code: "limit_exceeded", message: expect.stringMatching(/blob_upload_bytes=20971520, asked for 20971521$/), limit: { name: "blob_upload_bytes", max: 20971520, actual: 20971521 } },
  });
  await expect(host.call("blobs.read", { id, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("accepts a schema-sized chunk and reads across the base64 boundary without losing bytes", async () => {
  const host = mock();
  const bytes = new Array<number>(512 * 1024).fill(255);
  const params = { ...declaration, size: bytes.length + 1 };
  expect((await host.call("blobs.upload", { ...params, offset: 0, data: encodeBase64(bytes) })).complete).toBe(false);
  await host.call("blobs.upload", { ...params, offset: bytes.length, data: "AQ==" });
  const first = await host.call("blobs.read", { id, offset: 0 });
  expect(first.offset).toBe(524286);
  expect(first.data).toBe("/".repeat(699048));
  expect((await host.call("blobs.read", { id, offset: first.offset })).data).toBe("//8B");
});

it("binds uploaded images before a note's first save and releases them only after their last note is deleted", async () => {
  const host = mock();
  await host.call("blobs.upload", { ...declaration, offset: 0, data: "AQIDBA==" });
  const image = await host.call("notes.saveImage", { noteId: "draft", blobId: id });
  expect(image).toEqual({ name: "image.png", ref: "blob:" + id });
  await host.call("notes.saveImage", { noteId: "second", blobId: id });
  await host.call("notes.delete", { id: "draft" });
  expect((await host.call("blobs.read", { id, offset: 0 })).data).toBe("AQIDBA==");
  await host.call("notes.delete", { id: "second" });
  await expect(host.call("blobs.read", { id, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
});

it("ingests only fixture-path images and keeps the demo note's actual image readable", async () => {
  const host = mock("demo"), cwd = WORLD.demo[0]!.cwd;
  const image = await host.call("notes.saveImage", { noteId: "draft", path: cwd + "/assets/logo.png" });
  const blobId = image.ref.slice(5);
  expect((await host.call("blobs.read", { id: blobId, offset: 0 })).data).toMatch(/^iVBOR/);
  await expect(host.call("notes.saveImage", { noteId: "draft", path: cwd + "/assets/archive.bin" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(host.call("notes.saveImage", { noteId: "draft", path: "/not-a-fixture/image.png" })).rejects.toMatchObject({ wire: { code: "not_found" } });
  await host.call("notes.delete", { id: "draft" });
  await expect(host.call("blobs.read", { id: blobId, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
  const note = (await host.call("notes.list", {})).find(item => item.id === "note-architecture");
  const ref = note!.body.match(/blob:([0-9a-f-]+)/)![1];
  for (const id of [ref, "00000000-0000-4000-8000-000000000001"]) {
    const blob = await host.call("blobs.read", { id, offset: 0 });
    expect(blob.mimeType).toBe("image/png");
    const bytes = Uint8Array.from(decodeBase64(blob.data));
    const header = new DataView(bytes.buffer);
    expect(Array.from(bytes.slice(0, 8))).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
    expect(header.getUint32(16)).toBeGreaterThan(1);
    expect(header.getUint32(20)).toBeGreaterThan(1);
    expect(blob.size).toBe(bytes.length);
  }
  await host.call("notes.delete", { id: "note-architecture" });
  await expect(host.call("blobs.read", { id: ref, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
  expect((await host.call("blobs.read", { id: "00000000-0000-4000-8000-000000000001", offset: 0 })).mimeType).toBe("image/png");
});
