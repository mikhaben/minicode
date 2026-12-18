import type {
  ResetOutcome,
  UsageResult,
  UsageSource,
} from "@minicode/protocol";
import { HostError } from "../../errors";
import type { MockContext, MockDomain } from "../state";
import * as demo from "../fixtures/demo/usage";
import * as empty from "../fixtures/empty/usage";
import * as stress from "../fixtures/stress/usage";
import * as remote from "../fixtures/demo/remote";

declare module "../state" {
  interface MockSlices {
    usage: {
      results: Record<string, UsageResult>;
      resets: Map<string, { signature: string; outcome: ResetOutcome }>;
      revision: number;
      /** The daemon's refresher of each watched source: its watchers and the next read. */
      refreshers: Map<string, { watchers: number; cancel: () => void; next: (delay: number) => void }>;
    };
  }
}
const key = (source: UsageSource) => JSON.stringify(source);
/**
 * The daemon's refresh of a watched source (`usage.rs` REFRESH_FLOOR and REFRESH_EVERY): a new
 * watch reads at once unless the last read is younger than five minutes, then five minutes after each read.
 */
const REFRESH_FLOOR_MS = 5 * 60_000;
const REFRESH_EVERY_MS = 5 * 60_000;
/** A read the daemon stores as the login's failure instead of refusing the call. */
const failure = (reason: "notSignedIn", message: string): UsageResult =>
  ({ kind: "fetch", usage: { windows: [], resets: [], failure: { reason, message } } });
const USABLE_CREDITS = { codex: "demo-credit", claude: "claude-grant", antigravity: "google-grant" } as const;
function usedCredits(ctx: MockContext, identity: string): string[] {
  return [...ctx.slice("usage").resets.values()].flatMap((receipt) => {
    const spent = JSON.parse(receipt.signature) as { expectedIdentityKey?: string; creditId?: string };
    return receipt.outcome === "reset" && spent.expectedIdentityKey === identity ? [spent.creditId ?? ""] : [];
  });
}
function read(ctx: MockContext, source: UsageSource): UsageResult {
  if (source.kind === "unknown")
    ctx.fail("bad_request", undefined, "Unknown usage source");
  if (source.kind === "pi")
    return structuredClone(
      ctx.scenario === "empty"
        ? empty.pi
        : ctx.scenario === "stress"
          ? stress.pi
          : demo.pi,
    );
  if (source.kind === "opencodeGo") return structuredClone(demo.opencode);
  const snapshot = ctx.slice("accounts").pools[source.provider];
  if (!snapshot)
    ctx.fail("bad_request", undefined, "Unknown account provider");
  if (source.kind === "pool") {
    const account =
      snapshot.accounts.find((item) => item.id === source.accountId) ??
      ctx.fail("not_found", "unknown_account", "Unknown account");
    if (
      account.placeIds.some((id) =>
        snapshot.places.some((p) => p.id === id && p.spawnable && p.login?.accountId === account.id),
      )
    )
      ctx.fail(
        "conflict",
        "account_active",
        "This account is active in a folder; read its usage through that folder",
      );
  } else {
    const place =
      snapshot.places.find((item) => item.id === source.placeId) ??
      ctx.fail("not_found", "unknown_place", "Unknown place");
    if (!place.login) {
      if (source.provider === "codex") return failure("notSignedIn", "Codex not signed in");
      if (source.provider === "antigravity") return failure("notSignedIn", "Google not signed in");
      return structuredClone(empty.unavailable);
    }
  }
  if (source.provider === "antigravity") {
    if (ctx.scenario === "empty") return structuredClone(empty.unavailable);
    const result = structuredClone(
      ctx.world.remote
        ? remote.antigravityUsage
        : source.kind === "pool"
          ? demo.poolAntigravity
          : demo.antigravity,
    );
    const accountId = source.kind === "pool" ? source.accountId : snapshot.places.find((item) => item.id === source.placeId)?.login?.accountId;
    const login = snapshot.accounts.find((item) => item.id === accountId);
    if (result.kind === "fetch") {
      if (login?.kind === "key") {
        result.usage = { windows: [], resets: [], identityKey: login.identityKey, failure: { reason: "notReported", message: "A Gemini API key reports no quota" } };
      } else {
        result.usage = { ...result.usage, identityKey: login?.identityKey };
        if (login?.identityKey && source.kind === "place") {
          const used = usedCredits(ctx, login.identityKey);
          result.usage.resets = result.usage.resets.filter((reset) => !used.includes(reset.id));
        }
      }
    }
    return result;
  }
  if (ctx.scenario === "empty") return structuredClone(empty.unavailable);
  if (source.provider === "claude" && (ctx.world.remote || ctx.scenario === "stress" || source.kind === "pool"))
    return structuredClone(ctx.world.remote ? remote.claudeUsage : ctx.scenario === "stress" ? stress.claude : demo.poolClaude);
  const result = structuredClone(
    source.provider === "claude"
      ? demo.claude
      : ctx.world.remote
        ? remote.codexUsage
        : source.kind === "pool"
          ? demo.poolCodex
          : ctx.scenario === "stress"
            ? stress.codex
            : demo.codex,
  );
  if (result.kind === "fetch" && source.kind === "place") {
    const place = snapshot.places.find((item) => item.id === source.placeId);
    const identity = snapshot.accounts.find((item) => item.id === place?.login?.accountId)?.identityKey;
    result.usage.identityKey = identity;
    if (identity) {
      const used = usedCredits(ctx, identity);
      result.usage.resets = result.usage.resets.filter((reset) => !used.includes(reset.id));
    }
  }
  return result;
}
/** Reads `source` as the daemon does: stores the answer with its read time and publishes it on the topic. */
function readNow(ctx: MockContext, source: UsageSource): UsageResult {
  const data = read(ctx, source), state = ctx.slice("usage");
  if (data.kind === "fetch" && data.usage.windows.length) {
    data.usage.fetchedAt = ctx.scheduler.now();
    for (const window of data.usage.windows) window.observedAt = data.usage.fetchedAt;
  }
  state.results[key(source)] = data;
  ctx.publish("usage", (params) => key(params.source) === key(source), {
    kind: "event",
    data,
    cursor: String(++state.revision),
  });
  return data;
}
export function invalidateAntigravityUsage(ctx: MockContext) {
  const state = ctx.slice("usage");
  const source: UsageSource = { kind: "place", provider: "antigravity", placeId: "default" };
  const id = key(source);
  delete state.results[id];
  ctx.publish("usage", (params) => key(params.source) === id, {
    kind: "event",
    data: null,
    cursor: String(++state.revision),
  });
  state.refreshers.get(id)?.next(0);
}
export const usageDomain = {
  createSlice: () => ({ usage: { results: {}, resets: new Map(), revision: 1, refreshers: new Map() } }),
  methods: {
    "usage.get": (ctx, { source }) => readNow(ctx, source),
    "usage.codex.consumeResetCredit": (ctx, params) => {
      const state = ctx.slice("usage"),
        signature = JSON.stringify(params),
        previous = state.resets.get(params.idempotencyKey);
      if (previous) {
        if (previous.signature !== signature)
          ctx.fail(
            "conflict",
            "command_signature_mismatch",
            "This reset key was used with different parameters",
          );
        return previous.outcome;
      }
      const provider = params.provider === "claude" || params.provider === "antigravity" ? params.provider : "codex",
        snapshot = ctx.slice("accounts").pools[provider],
        place = snapshot.places.find(
          (item) => item.id === (params.accountId ?? "default"),
        );
      const identity =
        snapshot.accounts.find((item) => item.id === place?.login?.accountId)
          ?.identityKey ?? null;
      if (identity !== (params.expectedIdentityKey ?? null))
        ctx.fail(
          "conflict",
          `${provider === "antigravity" ? "google" : provider}_login_changed`,
          "The login changed since this credit was offered; refresh usage",
        );
      if (ctx.scenario === "stress")
        throw new HostError(
          "Codex reset-credit consumption may have completed. Check usage before starting a new operation.",
          {
            wire: {
              code: "conflict",
              reason: "reset_credit_uncertain",
              message:
                "Codex reset-credit consumption may have completed. Check usage before starting a new operation.",
              uncertain: true,
              retryable: false,
            },
          },
        );
      const credit = params.creditId ?? USABLE_CREDITS[provider];
      const outcome =
        !identity ||
        usedCredits(ctx, identity).includes(credit) ||
        credit !== USABLE_CREDITS[provider]
          ? provider === "claude" ? "alreadyRedeemed" : "noCredit"
          : "reset";
      state.resets.set(params.idempotencyKey, { signature, outcome });
      // The daemon reads the folder's usage again once a reset is spent.
      if (outcome === "reset") readNow(ctx, { kind: "place", provider, placeId: place!.id });
      return outcome;
    },
  },
  topics: {
    usage: (ctx, { source }, sink) => {
      const state = ctx.slice("usage"), id = key(source);
      sink.snapshot(structuredClone(state.results[id] ?? null), String(state.revision));
      let refresher = state.refreshers.get(id);
      if (!refresher) {
        const created = { watchers: 0, cancel: () => {}, next: (_delay: number) => {} };
        const next = (delay: number) => {
          created.cancel();
          created.cancel = ctx.scheduler.setTimeout(() => {
            try { readNow(ctx, source); } catch { /* A refused read stores nothing; the next comes on time. */ }
            next(REFRESH_EVERY_MS);
          }, delay);
        };
        created.next = next;
        const stored = state.results[id];
        const readAt = stored?.kind === "fetch" ? stored.usage.fetchedAt : undefined;
        const age = readAt == null ? Infinity : ctx.scheduler.now() - readAt;
        next(age >= REFRESH_FLOOR_MS ? 0 : REFRESH_EVERY_MS - age);
        state.refreshers.set(id, created);
        refresher = created;
      }
      const owned = refresher;
      owned.watchers++;
      let closed = false;
      return {
        close() {
          if (closed) return;
          closed = true;
          if (--owned.watchers > 0) return;
          owned.cancel();
          if (state.refreshers.get(id) === owned) state.refreshers.delete(id);
        },
      };
    },
  },
} satisfies MockDomain;
