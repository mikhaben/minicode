import { alertClass } from "../../src/alertToggles";
import { type NotificationIntent, type NotificationPermission, presentNotifications, shouldNotify, viewNotificationIntent } from "../../src/notificationRules";

const vectorFile = (cases: { input: unknown; output: unknown }[]) => `${JSON.stringify(cases, null, 2)}\n`;

const NOTIFY_KINDS = ["reminder", "approval", "question", "finished", "inbox", "account"] as const;
const NOTIFY_CATEGORIES = [null, "agentFinished", "agentInput", "automationFinished", "reminders"] as const;
const NOTIFY_PERMISSIONS: NotificationPermission[] = ["prompt", "granted", "denied", "unsupported"];
const SHOULD_NOTIFY_INPUTS = [
  ...[false, true].flatMap((windowFocused) => [false, true].map((sessionVisible) => ({
    enabled: true, permission: "granted" as NotificationPermission, windowFocused, sessionVisible,
    alerts: { attention: true, finished: true, automations: true }, intent: { kind: "finished" as const, category: "agentFinished" as const },
  }))),
  ...NOTIFY_PERMISSIONS.map((permission) => ({
    enabled: true, permission, windowFocused: false, sessionVisible: false,
    alerts: { attention: true, finished: true, automations: true }, intent: { kind: "approval" as const, category: null },
  })),
  { enabled: false, permission: "granted" as NotificationPermission, windowFocused: false, sessionVisible: false,
    alerts: { attention: true, finished: true, automations: true }, intent: { kind: "reminder" as const, category: "reminders" as const } },
  ...(["attention", "finished", "automations"] as const).flatMap((off) => (
    [["question", null], ["finished", "agentFinished"], ["finished", "automationFinished"], ["inbox", null], ["account", null]] as const
  ).map(([kind, category]) => ({
    enabled: true, permission: "prompt" as NotificationPermission, windowFocused: true, sessionVisible: false,
    alerts: { attention: off !== "attention", finished: off !== "finished", automations: off !== "automations" }, intent: { kind, category },
  }))),
];
const PRESENT_ROW = (id: string, extra: Partial<NotificationIntent>): NotificationIntent => viewNotificationIntent({ id, kind: "finished", title: id, createdAt: 10, ...extra } as never);
const PRESENT_CASES = [
  {
    batch: [
      PRESENT_ROW("a", { projectId: "p", category: "agentFinished" }),
      PRESENT_ROW("b", { projectId: "p", category: "automationFinished" }),
      PRESENT_ROW("c", { projectId: "muted", category: "agentInput", kind: "approval" }),
      PRESENT_ROW("d", { projectId: "p", kind: "inbox" }),
      PRESENT_ROW("e", { kind: "finished" }),
      PRESENT_ROW("f", { projectId: "p", kind: "reminder" }),
      PRESENT_ROW("g", { projectId: "p", kind: "inbox" }),
    ],
    deny: ["muted"], banner: ["b", "e", "f"], failing: ["b"], cueRefused: false,
  },
  { batch: [PRESENT_ROW("a", { projectId: "p" }), PRESENT_ROW("b", { projectId: "q" })], deny: [], banner: [], failing: [], cueRefused: true },
];
async function presentCase(input: typeof PRESENT_CASES[number]) {
  const calls: unknown[] = [];
  await presentNotifications(input.batch.map((intent) => ({ intent, identifier: `id:${intent.id}` })), {
    allows: (subject) => { calls.push({ allows: subject }); return !input.deny.includes(subject.projectId); },
    bannerAllowed: (intent) => input.banner.includes(intent.id),
    banner: async (intent, identifier) => {
      calls.push({ banner: identifier });
      if (input.failing.includes(intent.id)) throw new Error("refused");
    },
    playCue: (cue, subject) => { calls.push({ cue, projectId: subject.projectId }); return !input.cueRefused; },
  });
  return calls;
}

export const NOTIFICATION_VECTORS: Record<string, () => string | Promise<string>> = {
  "notifications/should-notify": () => vectorFile(SHOULD_NOTIFY_INPUTS.map((input) => ({ input, output: shouldNotify(input) }))),
  "notifications/alert-class": () => vectorFile(NOTIFY_KINDS.flatMap((kind) => NOTIFY_CATEGORIES.map((category) => ({ input: { kind, category }, output: alertClass({ kind, category }) ?? null })))),
  "notifications/present": async () => {
    const cases = [];
    for (const input of PRESENT_CASES) cases.push({ input, output: await presentCase(input) });
    return vectorFile(cases);
  },
};
