import { expect, it, vi } from "vitest";
import { configureHost } from "@minicode/host";
import { createMockHost, createManualScheduler } from "@minicode/host/mock";
import { createWireValidator } from "@minicode/host/testing";
import { APPEARANCE_DOC, APPEARANCE_DOCUMENT } from "./storage/documents";

const ENTRIES_DOC = "test.entries.v1";
import {
  setClientDocument,
  updateClientDocumentEntry,
  watchClientDocument,
  readVersionedClientDocument,
  watchVersionedClientDocument,
} from "./clientDocument";

function setup() {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator() });
  configureHost(source);
  scheduler.advance(0);
  return { scheduler, source };
}

it("reports a missing document as undefined, then each write until stopped", async () => {
  const { scheduler } = setup();
  const values: unknown[] = [];
  const stop = watchClientDocument<Record<string, unknown>>(ENTRIES_DOC, (value) => values.push(value));
  scheduler.advance(0);
  await updateClientDocumentEntry(ENTRIES_DOC, "/repo", { mascot: "ghost" });
  scheduler.advance(0);
  await updateClientDocumentEntry(ENTRIES_DOC, "/repo", null);
  scheduler.advance(0);
  stop();
  await setClientDocument(ENTRIES_DOC, { "/other": { label: "Other" } });
  scheduler.advance(0);
  expect(values).toEqual([undefined, { "/repo": { mascot: "ghost" } }, {}]);
});

it("replaces a whole document", async () => {
  const { scheduler } = setup();
  const values: unknown[] = [];
  const stop = watchClientDocument(APPEARANCE_DOC, (value) => values.push(value));
  scheduler.advance(0);
  await setClientDocument(APPEARANCE_DOC, { hue: 222, saturation: 42, lightness: 11, accent: null });
  scheduler.advance(0);
  stop();
  expect(values).toEqual([undefined, { hue: 222, saturation: 42, lightness: 11, accent: null }]);
});

it("reports a rejected document once and leaves it untouched", async () => {
  const { source } = setup();
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  try {
    await source.call("client.document.set", { key: APPEARANCE_DOC, value: [] });
    const invalid = JSON.stringify(await source.call("client.document.get", { key: APPEARANCE_DOC }));
    expect(await readVersionedClientDocument(APPEARANCE_DOCUMENT)).toBeUndefined();
    expect(await readVersionedClientDocument(APPEARANCE_DOCUMENT)).toBeUndefined();
    expect(log).toHaveBeenCalledTimes(1);
    expect(log.mock.calls[0][0]).toContain("appearance.v1: value rejected");
    expect(JSON.stringify(await source.call("client.document.get", { key: APPEARANCE_DOC }))).toBe(invalid);
  } finally { log.mockRestore(); }
});

it("delivers current-version subscription changes synchronously and stops cleanly", async () => {
  const { source, scheduler } = setup();
  const hues: (number | undefined)[] = [];
  const stop = watchVersionedClientDocument(APPEARANCE_DOCUMENT, value => hues.push(value?.hue));
  scheduler.advance(0);
  await source.call("client.document.set", { key: APPEARANCE_DOC, value: { hue: 12 } });
  scheduler.advance(0);
  expect(hues).toEqual([undefined, 12]);
  stop();
  await source.call("client.document.set", { key: APPEARANCE_DOC, value: { hue: 80 } });
  scheduler.advance(0);
  expect(hues).toEqual([undefined, 12]);
});
