import { expect, it } from "vitest";
import { createManualScheduler, createMockHost } from "./index";
import { createWireValidator } from "./validate.testHelpers";
import { WORLD } from "./world";

const blobId = "22222222-2222-4222-8222-222222222222";
const missingId = "00000000-0000-4000-8000-0000000000ff";
const attachment = { blobId, name: "image.png", mimeType: "image/png", size: 4, kind: "image" as const };
const config = { projectId: WORLD.demo[0].id, harness: "claude" as const, model: "claude:opus-5-5", runtimeMode: "supervised" as const };
const methods = ["sessions.create", "sessions.send", "sessions.steer", "sessions.queue", "sessions.draft"] as const;

function fixture() {
  const scheduler = createManualScheduler();
  return { scheduler, host: createMockHost({ scenario: "demo", scheduler, validate: createWireValidator() }) };
}

it.each(methods)("%s refuses missing and incomplete blobs without admitting or binding any attachment", async method => {
  for (const incomplete of [false, true]) {
    const { host } = fixture();
    const created = await host.call("sessions.create", { ...config, ...(method === "sessions.steer" ? { initialMessage: { text: "Running" } } : {}) });
    await host.call("blobs.upload", { id: blobId, name: attachment.name, mimeType: attachment.mimeType, size: 4, offset: 0, data: "AQIDBA==" });
    await host.call("notes.saveImage", { noteId: "holder", blobId });
    if (incomplete) await host.call("blobs.upload", { id: missingId, name: attachment.name, mimeType: attachment.mimeType, size: 4, offset: 0, data: "AQI=" });
    const message = { text: "With expired media", attachments: [attachment, { ...attachment, blobId: missingId }] };
    const before = await host.call("sessions.list", { projectId: config.projectId });
    const request = method === "sessions.create"
      ? host.call(method, { ...config, initialMessage: message })
      : host.call(method, { sessionId: created.sessionId, ...message });
    await expect(request).rejects.toMatchObject({ wire: { code: "not_found" } });
    expect(await host.call("sessions.list", { projectId: config.projectId })).toEqual(before);
    await host.call("notes.delete", { id: "holder" });
    await expect(host.call("blobs.read", { id: blobId, offset: 0 })).rejects.toMatchObject({ wire: { code: "not_found" } });
  }
});

it.each(methods)("%s binds admitted blobs to the session independently of note owners", async method => {
  const { host } = fixture();
  const created = await host.call("sessions.create", { ...config, ...(method === "sessions.steer" || method === "sessions.queue" ? { initialMessage: { text: "Running" } } : {}) });
  await host.call("blobs.upload", { id: blobId, name: attachment.name, mimeType: attachment.mimeType, size: 4, offset: 0, data: "AQIDBA==" });
  await host.call("notes.saveImage", { noteId: "holder", blobId });
  const message = { text: "With media", attachments: [attachment] };
  if (method === "sessions.create") await host.call(method, { ...config, initialMessage: message });
  else await host.call(method, { sessionId: created.sessionId, ...message });
  await host.call("notes.delete", { id: "holder" });
  expect((await host.call("blobs.read", { id: blobId, offset: 0 })).data).toBe("AQIDBA==");
});
