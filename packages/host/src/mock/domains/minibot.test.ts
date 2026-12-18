import { expect, it } from "vitest";
import type { HostSession, MinibotProfile } from "@minicode/protocol";
import { createManualScheduler, createMockHost } from "../index";
import { createWireValidator } from "../validate.testHelpers";

function setup(app = "minibot") {
  const scheduler = createManualScheduler();
  const host = createMockHost({ scenario: "empty", scheduler, validate: createWireValidator(), app });
  scheduler.advance(0);
  return { scheduler, host };
}
const agent = { harness: "claude", model: "claude:sonnet-5", runtimeMode: "supervised" } as const;
function read(host: ReturnType<typeof setup>["host"], scheduler: ReturnType<typeof setup>["scheduler"], sessionId: string) {
  return new Promise<HostSession>(resolve => {
    const sub = host.subscribe("session", { sessionId, view: "chat" }, { snapshot(value) { if (value.kind === "snapshot") { sub.close(); resolve(value.value); } }, event() {} });
    for (let i = 0; i < 4; i++) scheduler.advance(0);
  });
}

// Defect: the mock makes a home per call, or stamps it as Minicode's, so MiniBot screens show a second chat or none.
it("ensures one minibot home session in the data folder and repairs an archived one", async () => {
  const { scheduler, host } = setup();
  const profiles: MinibotProfile[] = [];
  const subscription = host.subscribe("minibot.profile", {}, { snapshot: value => { profiles.push(value); }, event: value => { profiles.push(value); } });
  scheduler.advance(0); scheduler.advance(0);
  expect(profiles).toEqual([{ name: "Mini", shape: "squircle", color: "#3EF0B1", tone: "warm", keepInMind: "", onboarded: false, updatedAt: 0 }]);
  const home = await host.call("minibot.home.ensure", agent);
  expect(await host.call("minibot.home.ensure", { ...agent, model: "claude:opus-5" })).toEqual(home);
  expect(home.cwd).toBe("/Users/demo/.minicode-host/minibot");
  expect(await read(host, scheduler, home.sessionId)).toMatchObject({ app: "minibot", projectId: home.projectId, session: { title: "Mini", cwd: home.cwd } });
  await host.call("sessions.update", { projectId: home.projectId, sessionId: home.sessionId, archived: true });
  expect(await host.call("minibot.home.ensure", agent)).toEqual(home);
  expect((await read(host, scheduler, home.sessionId)).archived).toBeFalsy();
  scheduler.advance(0);
  expect(profiles.at(-1)).toMatchObject({ home, onboarded: false });
  subscription.close();
});

it("updates the profile, retitles the home and refuses invalid fields", async () => {
  const { scheduler, host } = setup();
  const home = await host.call("minibot.home.ensure", agent);
  expect(await host.call("minibot.profile.update", { name: "Pip", onboarded: true })).toMatchObject({ name: "Pip", onboarded: true, home });
  expect((await read(host, scheduler, home.sessionId)).session.title).toBe("Pip");
  await expect(host.call("minibot.profile.update", { name: "x".repeat(65) })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "minibot_name_chars=64, asked for 65" } });
  await expect(host.call("minibot.profile.update", { color: "green" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  await expect(host.call("minibot.profile.update", { shape: "Big Circle" })).rejects.toMatchObject({ wire: { code: "bad_request" } });
  scheduler.advance(0);
});

// D354 as the backend states it. Defects: the limit counts UTF-16 units or trailing whitespace, "" leaves old text, NUL is stored.
it("stores the keep-in-mind text trimmed, clears it with an empty string and refuses text over the limit or with NUL", async () => {
  const { host } = setup();
  expect(await host.call("minibot.profile.update", { keepInMind: "Call me Robin\n \t" })).toMatchObject({ keepInMind: "Call me Robin" });
  expect(await host.call("minibot.profile.update", { tone: "brief" })).toMatchObject({ keepInMind: "Call me Robin" });
  await expect(host.call("minibot.profile.update", { keepInMind: "é".repeat(4000) + "x" })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "The MiniBot keep-in-mind text is too long. minibot_keep_in_mind_chars=4000, asked for 4001" } });
  expect(await host.call("minibot.profile.update", { keepInMind: "😀".repeat(4000) + "\n" })).toMatchObject({ keepInMind: "😀".repeat(4000) });
  await expect(host.call("minibot.profile.update", { keepInMind: "Call\0me" })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params" } });
  expect(await host.call("minibot.profile.update", { keepInMind: "" })).toMatchObject({ keepInMind: "" });
});
// Defect: the mock drops or never clears the side chat agent, or stores one a create would refuse, so MiniBot's Engine page and new side chats disagree with the daemon (BE D358).
it("stores the side chat agent until null clears it and refuses one over a create's limits", async () => {
  const { host } = setup();
  const side = { harness: "codex", model: "codex:gpt-5.4", modelSettings: { effort: "high" } };
  expect(await host.call("minibot.profile.update", { sideChatAgent: side })).toMatchObject({ sideChatAgent: side });
  expect(await host.call("minibot.profile.update", { tone: "brief" })).toMatchObject({ sideChatAgent: side });
  await expect(host.call("minibot.profile.update", { sideChatAgent: { ...side, model: "x".repeat(201) } })).rejects.toMatchObject({ wire: { code: "limit_exceeded", message: "The side chat model is too long. model_chars=200, asked for 201" } });
  await expect(host.call("minibot.profile.update", { sideChatAgent: { ...side, modelSettings: { "reasoning-effort": "high" } } })).rejects.toMatchObject({ wire: { code: "bad_request", reason: "invalid_params" } });
  expect(await host.call("minibot.profile.update", { sideChatAgent: null })).not.toHaveProperty("sideChatAgent");
});
it("refuses a connection acting for another app", async () => {
  const { scheduler, host } = setup("minicode");
  await expect(host.call("minibot.home.ensure", agent)).rejects.toMatchObject({ wire: { code: "forbidden", reason: "minibot_app_only" } });
  const ended: string[] = [];
  host.subscribe("minibot.profile", {}, { snapshot() {}, event() {}, error: wire => { ended.push(wire.message); }, end: reason => { ended.push(reason); } });
  scheduler.advance(0); scheduler.advance(0);
  expect(ended).toEqual(["MiniBot's methods serve the minibot app; this connection acts for minicode. Pair MiniBot with this machine again.", "forbidden"]);
});
