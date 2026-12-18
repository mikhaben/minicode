import { expect, it } from "vitest";
import { createMockHost, createManualScheduler } from "./index";

it("enforces session prompt, attachment and Unicode title limits before changing state", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  const params = { projectId: "project-minicode", harness: "claude", model: "claude:opus-5-5", runtimeMode: "supervised" as const };
  const { sessionId } = await host.call("sessions.create", params);
  const text = "😀".repeat(256001);
  await expect(host.call("sessions.send", { sessionId, text })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "prompt_chars", max: 256000, actual: 256001 } } });
  const attachments = Array.from({ length: 21 }, () => ({ name: "x", kind: "file" as const, mimeType: "text/plain", size: 0, path: "/Users/demo/code/minicode/README.md" }));
  await expect(host.call("sessions.queue", { sessionId, text: "valid", attachments })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "attachments", max: 20, actual: 21 } } });
  await expect(host.call("sessions.update", { sessionId, projectId: params.projectId, title: "😀".repeat(201) })).rejects.toMatchObject({ wire: { code: "limit_exceeded", limit: { name: "session_title_chars", max: 200, actual: 201 } } });
  const title = "😀".repeat(200);
  expect(await host.call("sessions.update", { sessionId, projectId: params.projectId, title })).toMatchObject({ title });
  await expect(host.call("sessions.create", { ...params, presentation: { title: "a".repeat(201) } })).rejects.toMatchObject({ wire: { limit: { name: "session_title_chars" } } });
});

it("reports daemon missing-session, project, queue and text-run reasons", async () => {
  const host = createMockHost({ scenario: "demo", scheduler: createManualScheduler() });
  await expect(host.call("sessions.send", { sessionId: "missing", text: "Hi" })).rejects.toMatchObject({ wire: { reason: "session_not_found" } });
  await expect(host.call("sessions.list", { projectId: "missing" })).rejects.toMatchObject({ wire: { reason: "project_not_found" } });
  await expect(host.call("sessions.queue.remove", { sessionId: "session-rich", queueId: "missing" })).rejects.toMatchObject({ wire: { reason: "queued_message_not_found" } });
  await expect(host.call("text.cancel", { runId: "missing" })).rejects.toMatchObject({ wire: { reason: "text_run_not_found" } });
});
