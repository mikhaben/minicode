import * as minibot from "./demo";
import { manualScheduler } from "./testing";

test("send retains attachments on main and task user items, including attachment-only sends", () => {
  const source = minibot.createMockMinibot({ scenario: "needs-you", scheduler: manualScheduler() });
  const attachments = [{ uri: "file:///synthetic/a.png", name: "a.png", mimeType: "image/png", size: 24 }];
  source.dispatch({ type: "send", text: "Look", attachments });
  expect(source.getState().thread.at(-1)).toMatchObject({ kind: "user", text: "Look", attachments });
  source.dispatch({ type: "send", text: "", taskId: "porto", attachments });
  expect(source.getState().tasks.find(t => t.id === "porto")!.thread.at(-1)).toMatchObject({ kind: "user", text: "", attachments });
  source.dispose();
});

test("D29 attachment count and size warnings name their exact limits and requests", () => {
  expect(minibot.attachmentLimitWarning?.(20, 21, 20, 21)).toBe("Attached 20 of 21 new files (20 total); attachments=20, asked for 21.");
  expect(minibot.attachmentSizeError?.(2, 20971521, "large.pdf")).toBe("Attached 0 of 2 files; blob_upload_bytes=20971520, asked for 20971521 (large.pdf).");
});
