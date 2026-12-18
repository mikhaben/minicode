import {
  isKnownBlock,
  type Block,
  type ClientFrame,
  type CommandMethodName,
  type CommandReceipt,
  type KnownBlock,
  type ModelDefaults,
  type Methods,
  type ServerFrame,
  type WebviewMethodName,
} from "../src/index.ts";

const hello = { t: "hello", protocol: 1, client: { id: "desktop", kind: "desktop", name: "Minicode" }, features: ["binary"] } satisfies ClientFrame;
const req = { t: "req", id: 1, method: "sessions.send", params: {}, commandId: "command", env: "local" } satisfies ClientFrame;
const sub = { t: "sub", id: 2, topic: "session", params: {}, cursor: "cursor" } satisfies ClientFrame;
const cancel = { t: "cancel", id: 1 } satisfies ClientFrame;
const unsub = { t: "unsub", id: 2 } satisfies ClientFrame;

const welcome = { t: "welcome", protocol: 1, bootId: "boot", environmentId: "local", namespace: "dev", build: "test", methods: [], topics: [], capabilities: [] } satisfies ServerFrame;
const ok = { t: "res", id: 1, ok: {} } satisfies ServerFrame;
const err = { t: "res", id: 1, err: { code: "bad_request", message: "bad params", retryable: false, uncertain: false } } satisfies ServerFrame;
const snap = { t: "snap", id: 2, data: {}, cursor: "cursor" } satisfies ServerFrame;
const evt = { t: "evt", id: 2, data: {}, cursor: "cursor" } satisfies ServerFrame;
const end = { t: "end", id: 2, reason: "unsubscribed", resumeCursor: "cursor" } satisfies ServerFrame;

// @ts-expect-error A hello frame must keep the required fields of its Hello reference.
const missingClient = { t: "hello", protocol: 1 } satisfies ClientFrame;
// @ts-expect-error A response must contain an outcome as well as its frame fields.
const missingOutcome = { t: "res", id: 1 } satisfies ServerFrame;
// @ts-expect-error Known user blocks cannot fall through to the open unknown-role variant.
const missingText = { role: "user", id: "block" } satisfies KnownBlock;

const r: Methods["sessions.send"]["result"] = {} as CommandReceipt;
const r2: CommandReceipt = {} as Methods["sessions.send"]["result"];
const c: CommandMethodName = "sessions.send";
// @ts-expect-error A read is not a command method.
const d: CommandMethodName = "files.readText";
// @ts-expect-error Ticket minting is socket-only.
const w: WebviewMethodName = "auth.ticket";

const models: ModelDefaults["defaultModels"] = { "custom-harness": "model" };
// @ts-expect-error A patternProperties map must retain its schema's value type.
const invalidModel: ModelDefaults["defaultModels"] = { "custom-harness": 1 };

function checkUserText(b: Block): void {
  if (isKnownBlock(b) && b.role === "user") {
    const t: string = b.text;
  }
}
