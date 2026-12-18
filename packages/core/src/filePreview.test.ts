import { describe, expect, it, vi } from "vitest";
import { HostError } from "@minicode/host";
import { FILE_PREVIEW_TEXT_BYTES, fileFromReference, filePreviewKind, readFilePreview, textOfBase64 } from "./filePreview";

function unreadable(message: string, reason: string) {
  return new HostError(message, { wire: { code: "bad_request", message, reason, retryable: false, uncertain: false } });
}

describe("filePreviewKind", () => {
  it("chooses supported images and Markdown, then checks other files as text", () => {
    expect(filePreviewKind("a.png", "image/png")).toBe("image");
    expect(filePreviewKind("report.md")).toBe("markdown");
    expect(filePreviewKind("src/main.rs")).toBe("text");
    expect(filePreviewKind("notes.txt", "text/plain")).toBe("text");
    for (const name of ["a.pdf", "a.zip", "a.mp4", "a.svg", "notes.custom", "LICENSE", ".customrc"]) expect(filePreviewKind(name)).toBe("text");
    expect(filePreviewKind("icon.svg", "image/svg+xml")).toBe("text");
  });
});

describe("fileFromReference", () => {
  // Defect: a relative reference reads from the daemon's own folder rather than the session's.
  it("resolves a relative reference against the session and keeps an absolute one", () => {
    expect(fileFromReference("docs/models.md", "/repo")).toEqual({ name: "models.md", path: "/repo/docs/models.md" });
    expect(fileFromReference("/tmp/report.md", "/repo")).toEqual({ name: "report.md", path: "/tmp/report.md" });
  });
});

describe("textOfBase64", () => {
  // Defect: non-ASCII text reads as mojibake, or a multi-byte character split across two pages breaks.
  it("decodes UTF-8 across pages", () => {
    expect(textOfBase64(["aGk="])).toBe("hi");
    expect(textOfBase64(["w6kg8J+YgA=="])).toBe("é 😀");
    expect(textOfBase64(["w6kg", "8J+Y", "gA=="])).toBe("é 😀");
  });
  it("marks bytes that aren't text", () => {
    expect(textOfBase64(["/w=="])).toBe("�");
  });
});

describe("readFilePreview", () => {
  const call = vi.fn();
  // Defect: a file over the machine's limit fails blank, or is sent for at all.
  it("names the limit before reading a file over it", async () => {
    call.mockClear();
    await expect(readFilePreview({ call }, { name: "a.txt", blobId: "b", size: FILE_PREVIEW_TEXT_BYTES + 1 }, "m")).rejects.toThrow(`file_preview_text_bytes=${FILE_PREVIEW_TEXT_BYTES}, asked for ${FILE_PREVIEW_TEXT_BYTES + 1}`);
    expect(call).not.toHaveBeenCalled();
  });
  it("reads a path's text from its machine", async () => {
    call.mockReset(); call.mockResolvedValue({ content: "# hi" });
    await expect(readFilePreview({ call }, { name: "a.md", path: "/a.md" }, "m")).resolves.toEqual({ kind: "markdown", text: "# hi" });
    expect(call).toHaveBeenCalledWith("files.readText", { path: "/a.md" }, expect.objectContaining({ env: "m" }));
  });
  it.each(["icon.svg", "notes.custom", "LICENSE", ".customrc"])("opens %s as unchanged text", async name => {
    const read = vi.fn().mockResolvedValue({ content: "<svg/>\né 😀" });
    await expect(readFilePreview({ call: read }, { name, path: `/p/${name}` }, "remote")).resolves.toEqual({ kind: "text", text: "<svg/>\né 😀" });
  });
  it.each(["binary_file", "not_utf8"])("shows the actual byte count after %s", async reason => {
    const read = vi.fn().mockRejectedValueOnce(unreadable("Unreadable file", reason))
      .mockResolvedValueOnce({ files: [{ path: "/p/data.custom", size: 4, name: "data.custom", isDir: false }] });
    await expect(readFilePreview({ call: read }, { name: "data.custom", path: "/p/data.custom", size: 99 }, "remote")).resolves.toEqual({ kind: reason === "binary_file" ? "binary" : "non-utf8", size: 4 });
    expect(read).toHaveBeenLastCalledWith("files.inspect", { paths: ["/p/data.custom"] }, expect.objectContaining({ env: "remote" }));
  });
  it.each([
    ["AAEC/w==", "binary"], ["/w==", "non-utf8"], ["wK8=", "non-utf8"],
    ["7aCA", "non-utf8"], ["9JCAgA==", "non-utf8"], ["8J8=", "non-utf8"],
  ])("does not turn uploaded non-text bytes %s into garbled text", async (data, kind) => {
    const size = Buffer.from(data, "base64").length;
    const read = vi.fn().mockResolvedValue({ data, size, offset: size, mimeType: "application/octet-stream", name: "data.custom" });
    await expect(readFilePreview({ call: read }, { name: "data.custom", blobId: "synthetic" }, "remote")).resolves.toEqual({ kind, size });
  });
  it("keeps a valid uploaded replacement character as text", async () => {
    const read = vi.fn().mockResolvedValue({ data: "77+9", size: 3, offset: 3, mimeType: "text/plain", name: "notes.custom" });
    await expect(readFilePreview({ call: read }, { name: "notes.custom", blobId: "synthetic" }, "remote")).resolves.toEqual({ kind: "text", text: "�" });
  });
  it("does not hide file size inspection failures", async () => {
    const read = vi.fn().mockRejectedValueOnce(unreadable("Binary data", "binary_file")).mockRejectedValueOnce(new Error("Inspection denied"));
    await expect(readFilePreview({ call: read }, { name: "archive.bin", path: "/p/archive.bin" }, "remote")).rejects.toThrow("Binary data. Couldn’t read file size: Inspection denied");
  });
  it("accepts the daemon's expanded path when inspecting a home-relative binary file", async () => {
    const read = vi.fn().mockRejectedValueOnce(unreadable("Binary data", "binary_file"))
      .mockResolvedValueOnce({ files: [{ path: "/synthetic/home/archive.bin", name: "archive.bin", size: 4, isDir: false }] });
    await expect(readFilePreview({ call: read }, { name: "archive.bin", path: "~/archive.bin" }, "remote")).resolves.toEqual({ kind: "binary", size: 4 });
  });
});
