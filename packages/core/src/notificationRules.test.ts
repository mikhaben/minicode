import { describe, expect, it, vi } from "vitest";
import type { NotificationIntent } from "./notificationRules";
import { ALL_ALERTS, alertClass, parseAlertToggles } from "./alertToggles";
import { presentNotifications, shouldNotify } from "./notificationRules";

const intent = (id: string, kind: NotificationIntent["kind"] = "question"): NotificationIntent => ({
  id, kind, sessionId: "session", projectId: "project", category: null, title: "Needs input", body: "Choose", createdAt: 1,
  acknowledgedAt: null, openedAt: null, openConsumedAt: null,
});

const presenter = (bannerAllowed = true) => ({
  allows: vi.fn(() => true), bannerAllowed: vi.fn(() => bannerAllowed),
  banner: vi.fn(async () => {}), playCue: vi.fn(() => true),
});
const batch = (...intents: NotificationIntent[]) => intents.map(value => ({ intent: value, identifier: value.id }));

it("plays the turn-finished cue instead of a banner when the window shows that session", async () => {
  const focused = presenter(false), away = presenter(true), finished = { ...intent("done", "finished"), category: "agentFinished" as const };
  await presentNotifications(batch(finished), focused);
  expect(focused.banner).not.toHaveBeenCalled();
  expect(focused.playCue).toHaveBeenCalledWith("turnFinished", { projectId: "project", category: "agentFinished", occurredAt: 1 });
  await presentNotifications(batch(finished), away);
  expect(away.banner).toHaveBeenCalledOnce(); expect(away.playCue).not.toHaveBeenCalled();
  const refused = presenter(true); refused.banner.mockRejectedValueOnce(new Error("OS refused"));
  await presentNotifications(batch(finished), refused);
  expect(refused.playCue).toHaveBeenCalledWith("turnFinished", expect.anything());
});

it("chimes once per Inbox batch, skips muted projects and filters by the intent's own category", async () => {
  const p = presenter(false), pr = (id: string, projectId: string) => ({ ...intent(id, "inbox"), sessionId: null, projectId, category: "pullRequests" as const });
  p.allows.mockImplementation((subject: { projectId: string }) => subject.projectId !== "muted");
  p.playCue.mockImplementation((_cue: string, subject: { projectId: string }) => subject.projectId !== "quiet");
  await presentNotifications(batch(pr("a", "muted"), pr("b", "quiet"), pr("c", "loud"), pr("d", "loud")), p);
  expect(p.allows).toHaveBeenCalledWith({ projectId: "muted", category: "pullRequests", occurredAt: 1 });
  expect(p.playCue.mock.calls.map(([, subject]) => subject.projectId)).toEqual(["quiet", "loud"]);
});

describe("shouldNotify", () => {
  it("stays quiet while the session is on screen in a focused window", () => {
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "granted",
        windowFocused: true,
        sessionVisible: true,
      }),
    ).toBe(false);
  });

  it("fires for a session that is not on screen even when focused", () => {
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "granted",
        windowFocused: true,
        sessionVisible: false,
      }),
    ).toBe(true);
  });

  it("respects the toggle and the OS decision", () => {
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: false,
        permission: "granted",
        windowFocused: false,
        sessionVisible: true,
      }),
    ).toBe(false);
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "denied",
        windowFocused: false,
        sessionVisible: true,
      }),
    ).toBe(false);
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "unsupported",
        windowFocused: false,
        sessionVisible: true,
      }),
    ).toBe(false);
  });

  it("fires when unfocused and allowed, or still undecided", () => {
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "granted",
        windowFocused: false,
        sessionVisible: true,
      }),
    ).toBe(true);
    expect(
      shouldNotify({
        alerts: ALL_ALERTS,
        intent: { kind: "finished", category: null },
        enabled: true,
        permission: "prompt",
        windowFocused: false,
        sessionVisible: true,
      }),
    ).toBe(true);
  });
});

const away = { enabled: true, permission: "granted" as const, windowFocused: false, sessionVisible: false };

// D362. Defects: a toggle reaches a banner it doesn't govern, or an automation's finish follows Session finished.
describe("the app's toggles", () => {
  it("stop only the banners they name", () => {
    const off = (key: keyof typeof ALL_ALERTS) => ({ ...ALL_ALERTS, [key]: false });
    const banner = (alerts: typeof ALL_ALERTS, kind: NotificationIntent["kind"], category: NotificationIntent["category"] = null) =>
      shouldNotify({ ...away, alerts, intent: { kind, category } });
    expect(banner(off("finished"), "finished")).toBe(false);
    expect(banner(off("finished"), "finished", "automationFinished")).toBe(true);
    expect(banner(off("automations"), "finished", "automationFinished")).toBe(false);
    expect(banner(off("automations"), "finished")).toBe(true);
    expect(banner(off("attention"), "approval")).toBe(false);
    expect(banner(off("attention"), "question")).toBe(false);
    expect(banner(off("finished"), "approval")).toBe(true);
    const allOff = { attention: false, finished: false, automations: false };
    expect(banner(allOff, "reminder")).toBe(true);
    expect(banner(allOff, "inbox")).toBe(true);
    expect(banner(allOff, "account")).toBe(true);
  });

  it("name a class for session banners only", () => {
    expect(alertClass({ kind: "finished", category: "agentFinished" })).toBe("finished");
    expect(alertClass({ kind: "reminder", category: "reminders" })).toBeUndefined();
  });

  // Defect: a corrupt or missing saved value silently turns alerts off.
  it("read what isn't explicitly off as on", () => {
    expect(parseAlertToggles(undefined)).toEqual(ALL_ALERTS);
    expect(parseAlertToggles("nonsense")).toEqual(ALL_ALERTS);
    expect(parseAlertToggles({ finished: false, attention: 1 })).toEqual({ attention: true, finished: false, automations: true });
  });
});

// D362. Defect: a project that muted finished banners still hears its automations.
it("a project's finished preference covers an automation's banner", async () => {
  const shown = presenter(true);
  await presentNotifications(batch({ ...intent("done", "finished"), category: "automationFinished" }), shown);
  expect(shown.allows).toHaveBeenCalledWith({ projectId: "project", category: "agentFinished", occurredAt: 1 });
});
