import assert from "node:assert/strict";
import { test } from "node:test";
import { clientFrames, namedWindow, requireDrawn } from "./launch-check.mjs";

function masked(text) {
  const payload = Buffer.from(text);
  const mask = Buffer.from([1, 2, 3, 4]);
  const header = payload.length < 126 ? Buffer.from([0x81, 0x80 | payload.length]) : Buffer.from([0x81, 0x80 | 126, payload.length >> 8, payload.length & 0xff]);
  return Buffer.concat([header, mask, payload.map((byte, index) => byte ^ mask[index % 4])]);
}

test("masked client frames after the upgrade are read, even when a chunk splits one", () => {
  const upgrade = Buffer.from("GET /ws HTTP/1.1\r\nUpgrade: websocket\r\n\r\n");
  const request = JSON.stringify({ t: "req", id: 1, method: "sessions.list", params: { padding: "x".repeat(200) } });
  const stream = Buffer.concat([upgrade, masked('{"t":"hello"}'), masked(request)]);
  const first = clientFrames(stream.subarray(0, stream.length - 10));
  assert.deepEqual(first.frames.map(frame => frame.payload.toString()), ['{"t":"hello"}']);
  const second = clientFrames(Buffer.concat([first.rest, stream.subarray(stream.length - 10)]));
  assert.deepEqual(second.frames.map(frame => JSON.parse(frame.payload).method), ["sessions.list"]);
  assert.deepEqual(clientFrames(upgrade.subarray(0, 10)).frames, []);
});

test("the app's window is the named one larger than a pixel among the root's children", () => {
  const tree = [
    "xwininfo: Window id: 0x50d (the root window) (has no name)",
    "     3 children:",
    "     0x200000 (has no name): ()  1x1+0+0  +0+0",
    '     0x300000 "tiny": ()  1x1+0+0  +0+0',
    '     0x200001 "Minicode": ()  1440x900+82+50  +82+50',
  ].join("\n");
  assert.deepEqual(namedWindow(tree), { title: "Minicode", width: 1440, height: 900 });
  assert.equal(namedWindow(tree.split("\n").slice(0, 4).join("\n")), undefined);
});

test("clear-appimage-magic zeroes only the type 2 magic, which Docker's amd64 binfmt rule refuses, and refuses other files", async () => {
  const { spawnSync } = await import("node:child_process");
  const { mkdtempSync, readFileSync, writeFileSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const script = new URL("./clear-appimage-magic.sh", import.meta.url).pathname;
  const dir = mkdtempSync(join(tmpdir(), "magic-"));
  const image = join(dir, "tool.AppImage");
  writeFileSync(image, Buffer.from([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0, 0x41, 0x49, 0x02, 0, 9, 9]));
  assert.equal(spawnSync("sh", [script, image]).status, 0);
  assert.deepEqual([...readFileSync(image)], [0x7f, 0x45, 0x4c, 0x46, 2, 1, 1, 0, 0, 0, 0, 0, 9, 9]);
  const refused = spawnSync("sh", [script, image], { encoding: "utf8" });
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /not the AppImage type 2 magic 414902/);
});

test("a capture as flat as a black window fails, naming the limit and the deviation, and the drawn demo passes", () => {
  assert.throws(() => requireDrawn("ubuntu-22.04-deb", "/out/launch/ubuntu-22.04-deb.png", 0), {
    message: "ubuntu-22.04-deb: the window mapped but drew nothing within 60 s: /out/launch/ubuntu-22.04-deb.png has deviation 0, at or below 0.01",
  });
  assert.doesNotThrow(() => requireDrawn("fedora-44-rpm", "/out/launch/fedora-44-rpm.png", 0.0884873));
});
