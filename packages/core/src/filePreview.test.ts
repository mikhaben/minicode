import { beforeEach, describe, expect, it, vi } from "vitest";
import { HostError } from "@minicode/host";
import {
  FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES,
  FILE_PREVIEW_IMAGE_BYTES,
  FILE_PREVIEW_MEDIA_BYTES,
  FILE_PREVIEW_TEXT_BYTES,
  FILE_PREVIEW_VIDEO_BYTES,
  fileFromReference,
  filePreviewKind,
  initialFilePreviewMode,
  readFilePreview,
  rememberFilePreviewMode,
  resetFilePreviewSessionModes,
  resolveFilePreviewLink,
  textOfBase64,
} from "./filePreview";
import { imageDisplaySize, sniffImageDimensions, sniffImageMime, sniffVideoMime, type PreviewMediaStorage } from "./filePreviewMedia";

function unreadable(message: string, reason: string) {
  return new HostError(message, { wire: { code: "bad_request", message, reason, retryable: false, uncertain: false } });
}

function makePngBytes(width: number, height: number, totalBytes = 64): Uint8Array {
  const bytes = new Uint8Array(Math.max(32, totalBytes));
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0);
  bytes.set([0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52], 8);
  bytes[16] = (width >>> 24) & 0xff;
  bytes[17] = (width >>> 16) & 0xff;
  bytes[18] = (width >>> 8) & 0xff;
  bytes[19] = width & 0xff;
  bytes[20] = (height >>> 24) & 0xff;
  bytes[21] = (height >>> 16) & 0xff;
  bytes[22] = (height >>> 8) & 0xff;
  bytes[23] = height & 0xff;
  return bytes;
}

function makeMp4Bytes(totalBytes = 64): Uint8Array {
  const bytes = new Uint8Array(Math.max(16, totalBytes));
  bytes.set([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70, 0x69, 0x73, 0x6f, 0x6d], 0);
  return bytes;
}

function makeMemoryStorage(options?: { failFreeSpace?: string }) {
  const active = new Map<string, Uint8Array>();
  const aborted: string[] = [];
  const removed: string[] = [];
  let seq = 0;
  const storage: PreviewMediaStorage = {
    checkFreeSpace(requiredBytes) {
      if (options?.failFreeSpace) {
        throw new Error(`${options.failFreeSpace} (asked for ${requiredBytes})`);
      }
    },
    createTempFile({ environmentId, extension }) {
      const uri = `file:///tmp/preview/${environmentId}/${++seq}.${extension}`;
      const chunks: Uint8Array[] = [];
      let total = 0;
      return {
        uri,
        writeBase64(chunk) {
          const decoded = Uint8Array.from(Buffer.from(chunk, "base64"));
          chunks.push(decoded);
          total += decoded.byteLength;
        },
        bytesWritten() {
          return total;
        },
        commit() {
          const joined = new Uint8Array(total);
          let pos = 0;
          for (const chunk of chunks) {
            joined.set(chunk, pos);
            pos += chunk.byteLength;
          }
          active.set(uri, joined);
          return uri;
        },
        abort() {
          aborted.push(uri);
        },
      };
    },
    removeTempFile(uri) {
      active.delete(uri);
      removed.push(uri);
    },
  };
  return { storage, active, aborted, removed };
}

beforeEach(() => {
  resetFilePreviewSessionModes();
});

describe("filePreviewKind", () => {
  it("classifies images, videos, switchable docs, known unsupported binaries and unknown text", () => {
    for (const [name, mime] of [
      ["a.png", "image/png"],
      ["a.webp", undefined],
      ["a.avif", undefined],
      ["a.bmp", undefined],
      ["a.heic", undefined],
    ] as const) {
      expect(filePreviewKind(name, mime)).toBe("image");
    }
    for (const name of ["a.mp4", "clip.mov", "demo.webm", "movie.mkv", "short.m4v"]) {
      expect(filePreviewKind(name)).toBe("video");
    }
    expect(filePreviewKind("stream", "video/mp4")).toBe("video");
    for (const name of ["report.md", "notes.markdown", "guide.mdx"]) {
      expect(filePreviewKind(name)).toBe("markdown");
    }
    expect(filePreviewKind("icon.svg")).toBe("svg");
    expect(filePreviewKind("icon.svg", "image/svg+xml")).toBe("svg");
    for (const name of ["index.html", "page.htm"]) {
      expect(filePreviewKind(name)).toBe("html");
    }
    for (const name of ["installer.dmg", "a.zip", "a.pdf", "track.mp3", "setup.pkg"]) {
      expect(filePreviewKind(name)).toBe("unsupported");
    }
    for (const name of ["src/main.rs", "notes.txt", "notes.custom", "LICENSE", ".customrc", "archive.bin"]) {
      expect(filePreviewKind(name)).toBe("text");
    }
  });
});

describe("fileFromReference and resolveFilePreviewLink", () => {
  it("resolves relative, absolute, home, file URLs, spaces and line references", () => {
    expect(fileFromReference("docs/models.md", "/repo")).toEqual({ name: "models.md", path: "/repo/docs/models.md" });
    expect(fileFromReference("/tmp/report.md", "/repo")).toEqual({ name: "report.md", path: "/tmp/report.md" });
    expect(fileFromReference("docs/My%20Guide.md#L12-L15", "/repo")).toEqual({
      name: "My Guide.md",
      path: "/repo/docs/My Guide.md",
      line: 12,
    });
    expect(fileFromReference("src/app.ts:18:4", "/repo")).toEqual({
      name: "app.ts",
      path: "/repo/src/app.ts",
      line: 18,
      column: 4,
    });
    expect(fileFromReference("file:///Users/me/My%20Videos/demo.mp4", "/repo")).toEqual({
      name: "demo.mp4",
      path: "/Users/me/My Videos/demo.mp4",
    });
    expect(fileFromReference("/Users/me/My\\ Videos/demo.mp4", "/repo")).toEqual({
      name: "demo.mp4",
      path: "/Users/me/My Videos/demo.mp4",
    });
    expect(fileFromReference("~/Movies/clip.mov", "/srv/project")).toEqual({
      name: "clip.mov",
      path: "~/Movies/clip.mov",
    });
    expect(resolveFilePreviewLink("~/Movies/My%20Clip.mov", "/srv/project")).toEqual({
      path: "~/Movies/My Clip.mov",
    });
    expect(resolveFilePreviewLink("file://other.example/share/demo.mp4", "/repo")).toBeUndefined();
  });
});

describe("session view mode memory", () => {
  it("defaults MD and HTML to preview, SVG to source, remembers per format and keeps line links in source without mutating preference", () => {
    expect(initialFilePreviewMode("markdown")).toBe("preview");
    expect(initialFilePreviewMode("html")).toBe("preview");
    expect(initialFilePreviewMode("svg")).toBe("source");

    rememberFilePreviewMode("markdown", "source");
    expect(initialFilePreviewMode("markdown")).toBe("source");
    expect(initialFilePreviewMode("html")).toBe("preview");
    expect(initialFilePreviewMode("svg")).toBe("source");

    rememberFilePreviewMode("svg", "preview");
    expect(initialFilePreviewMode("svg")).toBe("preview");
    expect(initialFilePreviewMode("svg", { line: 4 })).toBe("source");
    expect(initialFilePreviewMode("svg")).toBe("preview");

    expect(initialFilePreviewMode("html", { line: 9 })).toBe("source");
    expect(initialFilePreviewMode("html")).toBe("preview");
  });
});

describe("image sniffing and display downsampling", () => {
  it("sniffs raster headers, parses dimensions and bounds display size", () => {
    const png = makePngBytes(4032, 3024);
    expect(sniffImageMime(png)).toBe("image/png");
    expect(sniffImageDimensions(png)).toEqual({ width: 4032, height: 3024 });
    expect(sniffImageMime(new TextEncoder().encode("<html>nope</html>"))).toBeNull();
    const fit = imageDisplaySize({ width: 4032, height: 3024 }, { width: 390, height: 700 });
    expect(fit).toEqual({ width: 390, height: 293 });
    const small = imageDisplaySize({ width: 200, height: 100 }, { width: 390, height: 700 });
    expect(small).toEqual({ width: 200, height: 100 });
  });
});

describe("textOfBase64", () => {
  it("reads past characters that are not base64 and a byte sequence cut by an ASCII one", () => {
    expect(textOfBase64(["aG\nk=", "aA"])).toBe("hih");
    expect(textOfBase64(["4oBh"])).toBe("\ufffda");
    expect(textOfBase64(["4oA=", "YQ=="])).toBe("\ufffda");
  });

  it("decodes UTF-8 across pages", () => {
    expect(textOfBase64(["aGk="])).toBe("hi");
    expect(textOfBase64(["w6kg8J+YgA=="])).toBe("é 😀");
    expect(textOfBase64(["w6kg", "8J+Y", "gA=="])).toBe("é 😀");
  });
  it("marks bytes that aren't text", () => {
    expect(textOfBase64(["/w=="])).toBe("\ufffd");
  });
});

describe("readFilePreview", () => {
  const call = vi.fn();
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
  it("opens SVG as svg and HTML as html without modifying text", async () => {
    const read = vi.fn().mockResolvedValue({ content: "<svg/>\né 😀" });
    await expect(readFilePreview({ call: read }, { name: "icon.svg", path: "/p/icon.svg" }, "remote")).resolves.toEqual({ kind: "svg", text: "<svg/>\né 😀" });
    const readHtml = vi.fn().mockResolvedValue({ content: "<h1>Report</h1>" });
    await expect(readFilePreview({ call: readHtml }, { name: "page.html", path: "/p/page.html" }, "remote")).resolves.toEqual({ kind: "html", text: "<h1>Report</h1>" });
  });
  it.each(["notes.custom", "LICENSE", ".customrc"])("opens %s as unchanged text", async name => {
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
    await expect(readFilePreview({ call: read }, { name: "notes.custom", blobId: "synthetic" }, "remote")).resolves.toEqual({ kind: "text", text: "\ufffd" });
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

  it("inspects known unsupported files like dmg without reading text", async () => {
    const read = vi.fn().mockResolvedValue({ files: [{ path: "/p/installer.dmg", name: "installer.dmg", size: 50_000_000, isDir: false }] });
    await expect(readFilePreview({ call: read }, { name: "installer.dmg", path: "/p/installer.dmg" }, "remote")).resolves.toEqual({
      kind: "unsupported",
      label: "Disk image",
      size: 50_000_000,
    });
    expect(read).toHaveBeenCalledWith("files.inspect", { paths: ["/p/installer.dmg"] }, expect.objectContaining({ env: "remote" }));
  });

  it("does not auto-fetch videos or large images and streams multi-page media to temp disk with cleanup", async () => {
    const { storage, active, removed } = makeMemoryStorage();
    const mp4 = makeMp4Bytes(90);
    const chunkA = Buffer.from(mp4.subarray(0, 45)).toString("base64");
    const chunkB = Buffer.from(mp4.subarray(45)).toString("base64");
    const read = vi.fn(async (method: string, params: { offset?: number }) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/demo.mp4", name: "demo.mp4", size: 90, isDir: false }] };
      if (method === "files.stat") return { files: [{ path: "/tmp/demo.mp4", mtimeMs: 100 }] };
      if (method === "files.readBytes") {
        if (params.offset === 0) return { data: chunkA, offset: 45, size: 90, eof: false };
        return { data: chunkB, offset: 90, size: 90, eof: true };
      }
      throw new Error(`unexpected ${method}`);
    });
    const confirm = await readFilePreview({ call: read }, { name: "demo.mp4", path: "/tmp/demo.mp4" }, "remote", undefined, { mediaStorage: storage });
    expect(confirm).toEqual({ kind: "video-confirm", mimeType: "video/mp4", size: 90 });
    expect(read).not.toHaveBeenCalledWith("files.readBytes", expect.anything(), expect.anything());

    const progress: { loaded: number; total?: number }[] = [];
    const loaded = await readFilePreview({ call: read }, { name: "demo.mp4", path: "/tmp/demo.mp4" }, "remote", undefined, {
      mediaStorage: storage,
      allowLargeMedia: true,
      onProgress: entry => progress.push(entry),
    });
    expect(loaded.kind).toBe("video");
    if (loaded.kind !== "video") throw new Error("expected video");
    expect(loaded.uri).toMatch(/^file:\/\/\/tmp\/preview\/remote\/\d+\.mp4$/);
    expect(loaded.size).toBe(90);
    expect(progress).toEqual([{ loaded: 45, total: 90 }, { loaded: 90, total: 90 }]);
    expect(active.get(loaded.uri)).toEqual(mp4);
    loaded.dispose?.();
    expect(active.size).toBe(0);
    expect(removed).toEqual([loaded.uri]);
  });

  it("streams uploaded video blobs via blobs.read to temp disk", async () => {
    const { storage, active } = makeMemoryStorage();
    const mp4 = makeMp4Bytes(60);
    const part1 = Buffer.from(mp4.subarray(0, 30)).toString("base64");
    const part2 = Buffer.from(mp4.subarray(30)).toString("base64");
    const read = vi.fn(async (_method: string, params: { offset: number }) =>
      params.offset === 0
        ? { data: part1, offset: 30, size: 60, mimeType: "video/quicktime", name: "clip.mov" }
        : { data: part2, offset: 60, size: 60, mimeType: "video/quicktime", name: "clip.mov" },
    );
    const confirm = await readFilePreview({ call: read }, { name: "clip.mov", mimeType: "video/quicktime", blobId: "blob-1", size: 60 }, "remote", undefined, { mediaStorage: storage });
    expect(confirm).toEqual({ kind: "video-confirm", mimeType: "video/quicktime", size: 60 });
    expect(read).not.toHaveBeenCalled();

    const loaded = await readFilePreview({ call: read }, { name: "clip.mov", mimeType: "video/quicktime", blobId: "blob-1", size: 60 }, "remote", undefined, {
      mediaStorage: storage,
      allowLargeMedia: true,
    });
    expect(loaded.kind).toBe("video");
    if (loaded.kind === "video") {
      expect(loaded.mimeType).toBe("video/quicktime");
      expect(active.get(loaded.uri)).toEqual(mp4);
      loaded.dispose?.();
    }
  });

  it("prompts before loading images over 8 MiB and streams them to disk with sniffed dimensions", async () => {
    const { storage, active } = makeMemoryStorage();
    const largeSize = FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES + 1024;
    const read = vi.fn(async (method: string) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/big.png", name: "big.png", size: largeSize, isDir: false }] };
      throw new Error(`unexpected ${method}`);
    });
    const confirm = await readFilePreview({ call: read }, { name: "big.png", path: "/tmp/big.png" }, "remote", undefined, { mediaStorage: storage });
    expect(confirm).toEqual({ kind: "image-confirm", mimeType: "image/png", size: largeSize });

    const png = makePngBytes(3840, 2160, 72);
    const readSmall = vi.fn(async (method: string, params: { offset?: number }) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/photo.png", name: "photo.png", size: 72, isDir: false }] };
      if (method === "files.stat") return { files: [{ path: "/tmp/photo.png", mtimeMs: 5 }] };
      if (method === "files.readBytes") {
        if (params.offset === 0) return { data: Buffer.from(png.subarray(0, 36)).toString("base64"), offset: 36, size: 72, eof: false };
        return { data: Buffer.from(png.subarray(36)).toString("base64"), offset: 72, size: 72, eof: true };
      }
      throw new Error(`unexpected ${method}`);
    });
    const loaded = await readFilePreview({ call: readSmall }, { name: "photo.png", path: "/tmp/photo.png" }, "remote", undefined, { mediaStorage: storage });
    expect(loaded.kind).toBe("image");
    if (loaded.kind === "image") {
      expect(loaded.uri).toMatch(/^file:\/\/\/tmp\/preview\/remote\/\d+\.png$/);
      expect(loaded.dimensions).toEqual({ width: 3840, height: 2160 });
      expect(active.get(loaded.uri)).toEqual(png);
      loaded.dispose?.();
    }
  });

  it("aborts and cleans temp files on disguised markup, size drift, mtime drift, free-space refusal, purpose_unknown and video cap", async () => {
    const { storage, aborted } = makeMemoryStorage();
    const htmlBase64 = Buffer.from("<!doctype html><script>alert(1)</script>").toString("base64");
    const size = Buffer.from(htmlBase64, "base64").length;
    const disguised = vi.fn(async (method: string) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/evil.png", name: "evil.png", size, isDir: false }] };
      if (method === "files.stat") return { files: [{ path: "/tmp/evil.png", mtimeMs: 1 }] };
      return { data: htmlBase64, offset: size, size, eof: true };
    });
    await expect(readFilePreview({ call: disguised }, { name: "evil.png", path: "/tmp/evil.png" }, "m", undefined, { mediaStorage: storage })).rejects.toThrow("not a supported raster image");
    expect(aborted).toHaveLength(1);

    let statCalls = 0;
    const mp4 = makeMp4Bytes(60);
    const drifted = vi.fn(async (method: string) => {
      if (method === "files.stat") return { files: [{ path: "/tmp/rec.mp4", mtimeMs: ++statCalls === 1 ? 10 : 20 }] };
      return { data: Buffer.from(mp4).toString("base64"), offset: 60, size: 60, eof: true };
    });
    await expect(readFilePreview({ call: drifted }, { name: "rec.mp4", path: "/tmp/rec.mp4", size: 60 }, "m", undefined, { mediaStorage: storage, allowLargeMedia: true })).rejects.toThrow("changed while loading");
    expect(aborted).toHaveLength(2);

    const lowDisk = makeMemoryStorage({ failFreeSpace: "Not enough free storage" });
    await expect(readFilePreview({ call: drifted }, { name: "rec.mp4", path: "/tmp/rec.mp4", size: 60 }, "m", undefined, { mediaStorage: lowDisk.storage, allowLargeMedia: true })).rejects.toThrow("Not enough free storage");

    const oldDaemon = vi.fn(async (method: string) => {
      if (method === "files.stat") return { files: [{ path: "/tmp/rec.mp4", mtimeMs: 1 }] };
      throw unreadable("unknown purpose", "purpose_unknown");
    });
    await expect(readFilePreview({ call: oldDaemon }, { name: "rec.mp4", path: "/tmp/rec.mp4", size: 60 }, "m", undefined, { mediaStorage: storage, allowLargeMedia: true })).rejects.toThrow("Update the daemon on this machine");

    const huge = vi.fn().mockResolvedValue({ files: [{ path: "/tmp/huge.mp4", name: "huge.mp4", size: FILE_PREVIEW_MEDIA_BYTES + 1, isDir: false }] });
    await expect(readFilePreview({ call: huge }, { name: "huge.mp4", path: "/tmp/huge.mp4" }, "m")).rejects.toThrow(`file_preview_media_bytes=${FILE_PREVIEW_MEDIA_BYTES}, asked for ${FILE_PREVIEW_MEDIA_BYTES + 1}`);
    await expect(readFilePreview({ call: huge }, { name: "huge.png", path: "/tmp/huge.png", size: FILE_PREVIEW_IMAGE_BYTES + 1 }, "m")).rejects.toThrow(`file_preview_image_bytes=${FILE_PREVIEW_IMAGE_BYTES}, asked for ${FILE_PREVIEW_IMAGE_BYTES + 1}`);
    await expect(readFilePreview({ call: huge }, { name: "huge.png", path: "/tmp/huge.png", size: FILE_PREVIEW_MEDIA_BYTES + 1 }, "m", undefined, { mediaStorage: storage })).rejects.toThrow(`file_preview_media_bytes=${FILE_PREVIEW_MEDIA_BYTES}, asked for ${FILE_PREVIEW_MEDIA_BYTES + 1}`);
    await expect(readFilePreview({ call: huge }, { name: "huge.mp4", blobId: "b-over", size: FILE_PREVIEW_IMAGE_BYTES + 1 }, "m", undefined, { mediaStorage: storage })).rejects.toThrow(`file_preview_blob_bytes=${FILE_PREVIEW_IMAGE_BYTES}, asked for ${FILE_PREVIEW_IMAGE_BYTES + 1}`);
    expect(huge).not.toHaveBeenCalledWith("files.readBytes", expect.anything(), expect.anything());
  });

  it("uses purpose 'media' only for confirmed path previews >25 MiB, keeps 'preview' <=25 MiB, handles cancellation and old daemons", async () => {
    const mp4Head = Buffer.from(makeMp4Bytes(60)).toString("base64");
    const pngHead = Buffer.from(makePngBytes(320, 240, 60)).toString("base64");
    const over25 = FILE_PREVIEW_VIDEO_BYTES + 3;
    const makeSparseStorage = () => {
      const removed: string[] = [];
      const aborted: string[] = [];
      let committed: string | undefined;
      let written = 0;
      const storage: PreviewMediaStorage = {
        createTempFile({ environmentId, extension }) {
          const uri = `file:///tmp/preview/${environmentId}/big.${extension}`;
          written = 0;
          return {
            uri,
            writeBase64(chunk) {
              const pad = chunk.endsWith("==") ? 2 : chunk.endsWith("=") ? 1 : 0;
              written += (chunk.length / 4) * 3 - pad;
            },
            bytesWritten: () => over25,
            commit() { committed = uri; return uri; },
            abort() { aborted.push(uri); },
          };
        },
        removeTempFile(uri) { removed.push(uri); },
      };
      return { storage, removed, aborted, getCommitted: () => committed, getWritten: () => written };
    };

    const videoStore = makeSparseStorage();
    const purposes: string[] = [];
    const readOver25Video = vi.fn(async (method: string, params: { offset?: number; purpose?: string }) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/movie.mp4", name: "movie.mp4", size: over25, isDir: false }] };
      if (method === "files.stat") return { files: [{ path: "/tmp/movie.mp4", mtimeMs: 77 }] };
      if (method === "files.readBytes") {
        purposes.push(params.purpose ?? "");
        if (params.offset === 0) return { data: mp4Head, offset: 60, size: over25, eof: false };
        return { data: Buffer.alloc(0).toString("base64"), offset: over25, size: over25, eof: true };
      }
      throw new Error(`unexpected ${method}`);
    });
    const confirm = await readFilePreview({ call: readOver25Video }, { name: "movie.mp4", path: "/tmp/movie.mp4" }, "m", undefined, { mediaStorage: videoStore.storage });
    expect(confirm).toEqual({ kind: "video-confirm", mimeType: "video/mp4", size: over25 });
    expect(purposes).toEqual([]);

    const realChunk = Buffer.from(makeMp4Bytes(60)).toString("base64");
    const multiPageStore = makeMemoryStorage();
    const boundaryPurposes: string[] = [];
    const readExact25 = vi.fn(async (method: string, params: { offset?: number; purpose?: string }) => {
      if (method === "files.stat") return { files: [{ path: "/tmp/exact.mp4", mtimeMs: 1 }] };
      if (method === "files.readBytes") {
        boundaryPurposes.push(params.purpose ?? "");
        return { data: realChunk, offset: 60, size: 60, eof: true };
      }
      throw new Error(`unexpected ${method}`);
    });
    const smallVideo = await readFilePreview({ call: readExact25 }, { name: "exact.mp4", path: "/tmp/exact.mp4", size: 60 }, "m", undefined, {
      mediaStorage: multiPageStore.storage,
      allowLargeMedia: true,
    });
    expect(smallVideo.kind).toBe("video");
    expect(boundaryPurposes).toEqual(["preview"]);
    if (smallVideo.kind === "video") smallVideo.dispose?.();

    const imagePurposes: string[] = [];
    const controller = new AbortController();
    const readOver25Image = vi.fn(async (method: string, params: { offset?: number; purpose?: string }) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/poster.png", name: "poster.png", size: over25, isDir: false }] };
      if (method === "files.stat") return { files: [{ path: "/tmp/poster.png", mtimeMs: 5 }] };
      if (method === "files.readBytes") {
        imagePurposes.push(params.purpose ?? "");
        controller.abort();
        return { data: pngHead, offset: 60, size: over25, eof: false };
      }
      throw new Error(`unexpected ${method}`);
    });
    const imgConfirm = await readFilePreview({ call: readOver25Image }, { name: "poster.png", path: "/tmp/poster.png" }, "m", undefined, { mediaStorage: videoStore.storage });
    expect(imgConfirm).toEqual({ kind: "image-confirm", mimeType: "image/png", size: over25 });
    expect(imagePurposes).toEqual([]);

    await expect(readFilePreview({ call: readOver25Image }, { name: "poster.png", path: "/tmp/poster.png" }, "m", controller.signal, {
      mediaStorage: videoStore.storage,
      allowLargeMedia: true,
    })).rejects.toThrow("Preview cancelled");
    expect(new Set(imagePurposes)).toEqual(new Set(["media"]));
    expect(videoStore.aborted).toHaveLength(1);

    const oldDaemonPurposes: string[] = [];
    const oldDaemon = vi.fn(async (method: string, params: { purpose?: string }) => {
      if (method === "files.stat") return { files: [{ path: "/tmp/movie.mp4", mtimeMs: 1 }] };
      oldDaemonPurposes.push(params.purpose ?? "");
      throw unreadable("unknown purpose", "purpose_unknown");
    });
    await expect(readFilePreview({ call: oldDaemon }, { name: "movie.mp4", path: "/tmp/movie.mp4", size: over25 }, "m", undefined, {
      mediaStorage: multiPageStore.storage,
      allowLargeMedia: true,
    })).rejects.toThrow("Update the daemon on this machine");
    expect(new Set(oldDaemonPurposes)).toEqual(new Set(["media"]));
  });

  it("blocks disguised playlists, reference movies and non-video bytes for both path and uploaded videos", async () => {
    const hls = new TextEncoder().encode("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\nhttps://evil.invalid/a.ts\n");
    const dash = new TextEncoder().encode('<MPD xmlns="urn:mpeg:dash:schema:mpd:2011"></MPD>');
    const pls = new TextEncoder().encode("[playlist]\nFile1=https://evil.invalid/a.mp4\n");
    const qtRef = new Uint8Array(makeMp4Bytes(48));
    qtRef.set([0x72, 0x6d, 0x72, 0x61], 24);
    expect(sniffVideoMime(hls)).toBeNull();
    expect(sniffVideoMime(dash)).toBeNull();
    expect(sniffVideoMime(pls)).toBeNull();
    expect(sniffVideoMime(makePngBytes(32, 32))).toBeNull();
    expect(sniffVideoMime(qtRef)).toBeNull();
    expect(sniffVideoMime(makeMp4Bytes(32))).toBe("video/mp4");

    const { storage, aborted } = makeMemoryStorage();
    const hlsB64 = Buffer.from(hls).toString("base64");
    const readBlobPlaylist = vi.fn().mockResolvedValue({ data: hlsB64, offset: hls.byteLength, size: hls.byteLength, mimeType: "video/mp4", name: "evil.mp4" });
    await expect(readFilePreview({ call: readBlobPlaylist }, { name: "evil.mp4", mimeType: "video/mp4", blobId: "b-evil", size: hls.byteLength }, "m", undefined, {
      mediaStorage: storage,
      allowLargeMedia: true,
    })).rejects.toThrow("does not contain playable video data");
    expect(aborted).toHaveLength(1);
  });

  it("reports unsupported video metadata without failing size cap or downloading when video playback is unavailable", async () => {
    const { storage } = makeMemoryStorage();
    const largeVideoBytes = FILE_PREVIEW_VIDEO_BYTES + 5 * 1024 * 1024;
    const call = vi.fn(async (method: string) => {
      if (method === "files.inspect") return { files: [{ path: "/tmp/long.mp4", name: "long.mp4", size: largeVideoBytes, isDir: false }] };
      throw new Error(`unexpected ${method}`);
    });
    await expect(readFilePreview({ call }, { name: "long.mp4", path: "/tmp/long.mp4" }, "remote", undefined, {
      mediaStorage: storage,
      allowLargeMedia: true,
      videoPlaybackSupported: false,
    })).resolves.toEqual({ kind: "video-confirm", mimeType: "video/mp4", size: largeVideoBytes });
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("files.inspect", { paths: ["/tmp/long.mp4"] }, expect.objectContaining({ env: "remote" }));

    const blobCall = vi.fn();
    await expect(readFilePreview({ call: blobCall }, { name: "clip.mov", mimeType: "video/quicktime", blobId: "b1", size: largeVideoBytes }, "remote", undefined, {
      mediaStorage: storage,
      allowLargeMedia: true,
      videoPlaybackSupported: false,
    })).resolves.toEqual({ kind: "video-confirm", mimeType: "video/quicktime", size: largeVideoBytes });
    expect(blobCall).not.toHaveBeenCalled();
  });
});
