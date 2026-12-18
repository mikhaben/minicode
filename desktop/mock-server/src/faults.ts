import { HostError } from "@minicode/host";
import type { EndReason, WireError } from "@minicode/protocol";

export const FAULT_METHOD = "mock.fault";

export type FaultParams = {
  action: "hold" | "release" | "fail" | "end" | "clear" | "drop" | "dials" | "advance";
  milliseconds?: number;
  method?: string;
  topic?: string;
  env?: string;
  match?: Record<string, unknown>;
  error?: WireError;
  times?: number;
  end?: EndReason;
};

type Target = { method?: string; topic?: string; env?: string; match?: Record<string, unknown> };
type Rule = Target & { kind: "hold" } | Target & { kind: "fail"; error: WireError; left: number; end: EndReason };
type Held = Target & { go(): void; drop(): void };
type Live = { topic: string; params: unknown; env: string | undefined; alive(): boolean; finish(error: WireError, end: EndReason): void };
export type Refusal = { error: WireError; end: EndReason };

function refuse(message: string): HostError {
  return new HostError(message, { wire: { code: "bad_request", reason: "invalid_fault", message, retryable: false, uncertain: false } });
}

function contains(params: unknown, match: Record<string, unknown> | undefined): boolean {
  if (!match) return true;
  const value = (params ?? {}) as Record<string, unknown>;
  return Object.entries(match).every(([key, wanted]) => JSON.stringify(value[key]) === JSON.stringify(wanted));
}

function aims(rule: Target, kind: "method" | "topic", name: string, params: unknown, env: string | undefined): boolean {
  return rule[kind] === name && (rule.env === undefined || rule.env === env) && contains(params, rule.match);
}

function same(rule: Target, target: Target): boolean {
  return rule.method === target.method && rule.topic === target.topic;
}

export function faults(advance?: (milliseconds: number) => void) {
  const rules: Rule[] = [];
  const held: Held[] = [];
  const live = new Set<Live>();
  let dropped = false, refused = 0;
  const release = (target: Target) => {
    for (const entry of held.filter(entry => same(entry, target))) {
      held.splice(held.indexOf(entry), 1);
      entry.go();
    }
  };
  const take = (kind: "method" | "topic", name: string, params: unknown, env: string | undefined) => {
    const rule = rules.find(rule => aims(rule, kind, name, params, env));
    if (rule?.kind === "fail" && --rule.left === 0) rules.splice(rules.indexOf(rule), 1);
    return rule;
  };
  return {
    control(raw: unknown, dropOthers: () => void): Record<string, never> | { refused: number } {
      const params = (raw ?? {}) as FaultParams;
      const { action, method, topic, env, match } = params;
      const untargeted = method === undefined && topic === undefined;
      if (action === "advance") {
        if (!untargeted) throw refuse("mock.fault advance names no method or topic: it acts on the clock");
        const milliseconds = params.milliseconds;
        if (typeof milliseconds !== "number" || !Number.isSafeInteger(milliseconds) || milliseconds < 0)
          throw refuse(`mock.fault advance milliseconds must be a nonnegative safe integer, not ${String(milliseconds)}`);
        if (!advance) throw refuse("mock.fault advance requires a server started with --clock manual");
        try { advance(milliseconds); } catch (error) {
          if (error instanceof RangeError) throw refuse(error.message);
          throw error;
        }
        return {};
      }
      if (action === "drop" && untargeted) { dropped = true; refused = 0; dropOthers(); return {}; }
      if (action === "dials" && untargeted) return { refused };
      if (action === "release" && untargeted) { const counted = refused; dropped = false; refused = 0; return { refused: counted }; }
      if (action === "drop" || action === "dials") throw refuse(`mock.fault ${action} names no method or topic: it acts on the connections`);
      if ((method === undefined) === (topic === undefined)) throw refuse("mock.fault names exactly one of method or topic");
      const target: Target = { method, topic, env, match };
      switch (action) {
        case "hold": rules.push({ ...target, kind: "hold" }); return {};
        case "fail": {
          const times = params.times ?? 1;
          if (!params.error) throw refuse("mock.fault fail needs the wire error to answer with");
          if (!Number.isInteger(times) || times < 1) throw refuse(`mock.fault fail times is a whole number of at least 1, not ${times}`);
          rules.push({ ...target, kind: "fail", error: params.error, left: times, end: params.end ?? "failed" });
          return {};
        }
        case "end": {
          if (topic === undefined) throw refuse("mock.fault end names the topic whose live subscriptions it ends");
          if (!params.error) throw refuse("mock.fault end needs the wire error the subscriptions end with");
          for (const entry of [...live]) {
            if (!entry.alive()) live.delete(entry);
            else if (aims(target, "topic", entry.topic, entry.params, entry.env)) {
              live.delete(entry);
              entry.finish(params.error, params.end ?? "failed");
            }
          }
          return {};
        }
        case "release":
          for (const rule of rules.filter(rule => rule.kind === "hold" && same(rule, target))) rules.splice(rules.indexOf(rule), 1);
          release(target);
          return {};
        case "clear":
          for (const rule of rules.filter(rule => same(rule, target))) rules.splice(rules.indexOf(rule), 1);
          release(target);
          return {};
        default: throw refuse(`mock.fault action is hold, release, fail, end, clear, drop, dials or advance, not ${String(action)}`);
      }
    },
    call(method: string, params: unknown, env: string | undefined, forward: () => Promise<unknown>): Promise<unknown> {
      const rule = take("method", method, params, env);
      if (rule?.kind === "fail") return Promise.reject(new HostError(rule.error.message, { wire: rule.error }));
      if (rule?.kind !== "hold") return forward();
      return new Promise((resolve, reject) => {
        held.push({ method, env, match: rule.match, go: () => forward().then(resolve, reject), drop: () => reject(refuse(`${method} was held when the mock server stopped`)) });
      });
    },
    subscribe(topic: string, params: unknown, env: string | undefined, open: () => void): Refusal | "held" | undefined {
      const rule = take("topic", topic, params, env);
      if (rule?.kind === "fail") return { error: rule.error, end: rule.end };
      if (rule?.kind !== "hold") return undefined;
      held.push({ topic, env, match: rule.match, go: open, drop() {} });
      return "held";
    },
    admits(): boolean {
      if (dropped) refused++;
      return !dropped;
    },
    watch(entry: Live) {
      live.add(entry);
    },
    close() {
      dropped = false;
      rules.length = 0;
      live.clear();
      for (const entry of held.splice(0)) entry.drop();
    },
  };
}
