import { describe, expect, it } from "vitest";
import {
  attachmentCategory, attachmentLimitWarning, attachmentMeta, attachmentMime, attachmentSizeError, formatFileSize, kindFromMime, mergeAttachments, mimeFromName, originMark, queuedFiles,
} from "./attachments";

const file = (id: string, path?: string) => ({ id, name: `${id}.png`, ...(path ? { path } : {}) });

it.each([
  ['desktop', [undefined, undefined, 'computer', undefined]],
  ['web', [undefined, undefined, 'computer', undefined]],
  ['mobile', ['phone', 'phone', undefined, undefined]],
  ['unknown', [undefined, undefined, undefined, undefined]],
] as const)('originMark avoids same-class and unknown marks for %s across every viewer', (kind, marks) => {
  const viewers = ['desktop', 'web', 'mobile', 'unknown'] as const;
  viewers.forEach((viewer, index) => expect(originMark({ kind }, viewer)).toBe(marks[index]));
});

it('originMark does not invent provenance for absent origins', () => {
  for (const viewer of ['desktop', 'web', 'mobile', 'unknown'] as const) {
    expect(originMark(null, viewer)).toBeUndefined();
    expect(originMark(undefined, viewer)).toBeUndefined();
  }
});

describe("mergeAttachments", () => {
  it("keeps previously attached images when adding more", () => {
    expect(mergeAttachments([file("a")], [file("b")]).map((item) => item.id)).toEqual(["a", "b"]);
  });

  it("skips the same path twice", () => {
    const first = file("a", "/tmp/shot.png");
    expect(mergeAttachments([first], [file("b", "/tmp/shot.png")])).toEqual([first]);
  });

  // Defect: a silent cap. The warning names the limit and the count asked for.
  it("stops at 20 and names the limit for the rest", () => {
    const existing = Array.from({ length: 19 }, (_, index) => file(`old-${index}`));
    const incoming = [file("new-1"), file("new-2")];
    const accepted = mergeAttachments(existing, incoming);
    expect(accepted).toHaveLength(20);
    expect(attachmentLimitWarning(existing, incoming, accepted)).toBe("Attached 1 of 2 new files (20 total); attachments=20, asked for 21.");
    expect(attachmentLimitWarning([], incoming, incoming)).toBeNull();
  });
});

describe("attachmentSizeError", () => {
  it("refuses a batch holding a file over the upload size", () => {
    expect(attachmentSizeError([{ name: "a.png", size: 10 }, { name: "film.mov", size: 20 * 1024 * 1024 + 1 }]))
      .toBe("Attached 0 of 2 files; blob_upload_bytes=20971520, asked for 20971521 (film.mov).");
    expect(attachmentSizeError([{ name: "a.png", size: 20 * 1024 * 1024 }])).toBeNull();
  });
});

describe("kinds", () => {
  it("classifies by name before the reported type", () => {
    expect(attachmentMime("shot.PNG", "application/octet-stream")).toBe("image/png");
    expect(attachmentMime("memo.m4a", null)).toBe("audio/mp4");
    expect(attachmentMime("data.bin", "application/x-thing")).toBe("application/x-thing");
    expect(mimeFromName("notes.rst")).toBe("text/plain");
    expect(mimeFromName("Makefile")).toBe("application/octet-stream");
    expect(kindFromMime("image/heic")).toBe("image");
    expect(kindFromMime("audio/mpeg")).toBe("audio");
    expect(kindFromMime("video/quicktime")).toBe("file");
  });
  // Defect: every app that draws attachments sorts them its own way, so a video or an archive shows as a plain file in one of them.
  it("sorts what an attachment draws as by type, then archives by name", () => {
    expect(attachmentCategory("shot.png", "application/octet-stream")).toBe("image");
    expect(attachmentCategory("memo.m4a", "")).toBe("audio");
    expect(attachmentCategory("clip.mov", "video/quicktime")).toBe("video");
    expect(attachmentCategory("Photos.ZIP", "application/zip")).toBe("archive");
    expect(attachmentCategory("logs.tar.gz", "application/gzip")).toBe("archive");
    expect(attachmentCategory("Lisbon-booking.pdf", "application/pdf")).toBe("file");
  });
});

describe("formatFileSize", () => {
  it("scales to the largest unit that keeps a leading digit", () => {
    expect(formatFileSize(0)).toBe("0 B");
    expect(formatFileSize(900)).toBe("900 B");
    expect(formatFileSize(2048)).toBe("2.0 KB");
    expect(formatFileSize(48 * 1024)).toBe("48 KB");
    expect(formatFileSize(3 * 1024 * 1024)).toBe("3.0 MB");
    expect(formatFileSize(2 * 1024 * 1024 * 1024)).toBe("2.0 GB");
  });
  // Defect: one app labels a file differently from another, drops its size, or lets a long extension overflow the chip.
  it("labels a file chip with its extension and size", () => {
    expect(attachmentMeta("Lisbon-booking.pdf", 18)).toBe("PDF · 18 B");
    expect(attachmentMeta("model.safetensors", 2048)).toBe("SAFET · 2.0 KB");
    expect(attachmentMeta("README", 4)).toBe("FILE · 4 B");
  });
});

describe("queuedFiles", () => {
  // Defect: a file another device queued is dropped because it has no blob (a desktop's path) or no path (a phone's upload), or two copies of one file collide on one key.
  it("names every file a queued message carries, whichever device queued it", () => {
    const files = queuedFiles([
      { name: "shot.png", blobId: "b1" },
      { name: "plan.md", path: "/Users/me/plan.md", blobId: null },
      { name: "plan.md", path: "/Users/me/plan.md" },
      { name: "notes.txt" },
    ]);
    expect(files.map((item) => item.file.name)).toEqual(["shot.png", "plan.md", "plan.md", "notes.txt"]);
    expect(new Set(files.map((item) => item.key)).size).toBe(4);
    expect(queuedFiles(undefined)).toEqual([]);
    expect(queuedFiles(null)).toEqual([]);
  });
});
