import { createManualScheduler, createMockHost } from "@minicode/host/mock";
import type { EndReason, SessionSync } from "@minicode/protocol";
import { FIRST_RUN_STATES, MOCK_WORLD_STATES, UPLOAD_PARTIAL_FAILURE, mockWorld, type MockWorldHandlers, type MockWorldOptions } from "./mockWorld";

function hostsFor(state: string, options?: MockWorldOptions) {
  const setup = mockWorld(state, options);
  const scheduler = createManualScheduler();
  const hosts = Object.fromEntries(setup.machines.map(entry => [entry.environmentId, createMockHost({ scenario: entry.scenario, scheduler, environmentId: entry.environmentId, app: entry.app, accounts: entry.accounts })]));
  return { setup, hosts, scheduler };
}

async function started(state: string, options?: MockWorldOptions) {
  const { setup, hosts, scheduler } = hostsFor(state, options);
  return { world: await setup.start(hosts), hosts, setup, scheduler };
}

async function firstSessionFrame({ world, hosts, scheduler }: Awaited<ReturnType<typeof started>>) {
  const host = hosts.atlas;
  const frame = new Promise<{ snapshot?: SessionSync; end?: EndReason }>(resolve => {
    const params = { sessionId: "session-rich", view: "chat" } as const;
    const handlers: MockWorldHandlers<"session"> = {
      snapshot(data) { subscription.close(); resolve({ snapshot: data }); },
      event() {},
      end(reason) { resolve({ end: reason }); },
    };
    const subscription = world.subscribe("atlas", "session", params, handlers, forwarded => host.subscribe("session", params, forwarded));
  });
  for (let step = 0; step < 3; step++) { scheduler.advance(0); await Promise.resolve(); }
  return frame;
}

it("loses only the first matching command's receipt in the uncertain states", async () => {
  const send = (await started("uncertain")).world;
  expect(["sessions.update", "sessions.send", "sessions.send"].map(method => send.lostReceipt(method as "sessions.send"))).toEqual([false, true, false]);
  const archive = (await started("uncertain-archive")).world;
  expect(["sessions.send", "sessions.update", "sessions.update"].map(method => archive.lostReceipt(method as "sessions.send"))).toEqual([false, true, false]);
  const plain = (await started("home")).world;
  expect(plain.lostReceipt("sessions.send")).toBe(false);
});

it("takes an upload's first chunk and fails the next one in the upload-partial state", async () => {
  const { world } = await started("upload-partial");
  const chunk = (offset: number) => ({ id: "blob-1", name: "big.bin", mimeType: "application/octet-stream", size: 6, offset, data: "AQID" });
  const forwarded: number[] = [];
  const upload = (offset: number) => world.call("atlas", "blobs.upload", chunk(offset), undefined, async () => { forwarded.push(offset); return { id: "blob-1", offset: offset + 3, complete: offset > 0 }; });
  await expect(upload(0)).resolves.toEqual({ id: "blob-1", offset: 3, complete: false });
  await expect(upload(3)).rejects.toThrow(UPLOAD_PARTIAL_FAILURE);
  expect(forwarded).toEqual([0]);
  const plain = (await started("home")).world;
  await expect(plain.call("atlas", "blobs.upload", chunk(3), undefined, async () => "forwarded")).resolves.toBe("forwarded");
});

it("names every known state for an unknown one", () => {
  expect(() => mockWorld("no-such-state")).toThrow(/^unknown minibot state no-such-state; known: .*\bhome, .*\buncertain, .*background\[-<sample>\]$/);
  expect(MOCK_WORLD_STATES).toContain("approval");
});

it("refuses to start an overlay state without the app's overlay", async () => {
  const { setup, hosts } = hostsFor("subagents-many");
  expect(setup.appOverlay).toBe(true);
  await expect(setup.start(hosts)).rejects.toThrow("minibot state subagents-many needs the MiniBot desktop's subagents overlay");
});

it("ends a forbidden session on the daemon side and leaves platform-only states to the platform", async () => {
  const forbidden = await started("forbidden");
  expect(await firstSessionFrame(forbidden)).toEqual({ end: "forbidden" });
  const connecting = await started("machines-connecting");
  const frame = await firstSessionFrame(connecting);
  expect(frame.snapshot?.kind).toBe("snapshot");
  expect(connecting.setup.machines.map(machine => machine.environmentId)).toEqual(["atlas", "boreal", "this-mac"]);
});

async function pumped<T>(work: Promise<T>, scheduler: ReturnType<typeof createManualScheduler>): Promise<T> {
  let done = false;
  const settled = work.finally(() => { done = true; });
  for (let step = 0; step < 200 && !done; step++) { scheduler.advance(0); await new Promise(resolve => setImmediate(resolve)); }
  return settled;
}

async function startedPumped(state: string, options?: MockWorldOptions) {
  const { setup, hosts, scheduler } = hostsFor(state, options);
  return { world: await pumped(setup.start(hosts), scheduler), hosts, scheduler };
}

function profileOf({ hosts, scheduler }: Awaited<ReturnType<typeof startedPumped>>) {
  return pumped(new Promise<{ onboarded: boolean; home?: { sessionId: string } }>(resolve => {
    const subscription = hosts.atlas.subscribe("minibot.profile", {}, { snapshot(data) { subscription.close(); resolve(data); }, event() {} });
  }), scheduler);
}

it.each(FIRST_RUN_STATES)("starts %s onboarded only for a client that cannot onboard in the app", async state => {
  const wire = await startedPumped(state, { onboardFirstRun: true });
  expect(wire.world.home?.sessionId).toBeTruthy();
  expect(await profileOf(wire)).toMatchObject({ onboarded: true, home: { sessionId: wire.world.home?.sessionId } });
  const browser = await startedPumped(state);
  expect(browser.world.home).toBeUndefined();
  const untouched = await profileOf(browser);
  expect(untouched.onboarded).toBe(false);
  expect(untouched.home).toBeUndefined();
});

it("leaves every other state as the browser mock starts it", async () => {
  const wire = await startedPumped("offline", { onboardFirstRun: true });
  expect(wire.world.home).toBeUndefined();
});

it.each(["loading", "conversation-loading", "forbidden", "not-found", "attachments"])("can explicitly capture %s after onboarding without changing its browser default", async state => {
  const wire = await startedPumped(state, { onboardedHome: true });
  expect(wire.world.home?.sessionId).toBeTruthy();
  expect(await profileOf(wire)).toMatchObject({ onboarded: true });
  const browser = await startedPumped(state);
  expect((await profileOf(browser)).onboarded).toBe(false);
});
