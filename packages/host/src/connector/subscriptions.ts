import { TOPIC_ATTRS } from "@minicode/protocol";
import type { EndReason, ServerFrame, TopicName, Welcome } from "@minicode/protocol";
import { VALUE_UNCHANGED, type SubscribeOptions, type SubscribePriority, type Subscription, type SubscriptionHandlers, type TopicParams, type TopicSnapshot, type TopicEvent } from "../types";
import { encodeInput } from "./binary";

export interface SubscriptionTransport {
  allocateId(): number;
  welcome(): Welcome | undefined;
  send(data: string | ArrayBuffer): boolean;
  discard(id: number): void;
  schedule(fn: () => void, priority?: SubscribePriority): unknown;
  cancel(handle: unknown): void;
}

export function createSubscriptions(transport: SubscriptionTransport) {
  type Entry = {
    id?: number; priority: SubscribePriority; rank: () => number; open(): void; drop(): void; close(reason: EndReason): void;
    frame(frame: Extract<ServerFrame, { t: "snap" | "evt" | "end" }>): void;
    binary(kind: "output" | "replay", bytes: Uint8Array, offset?: number): void;
    limit(): void;
  };
  const entries = new Set<Entry>();
  const byId = new Map<number, Entry>();
  function subscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, options: SubscribeOptions = {}): Subscription {
    const payload = structuredClone(params);
    const priority: SubscribePriority = options.priority ?? (options.first ? 1 : 2);
    const rank = () => {
      const value = options.rank?.() ?? 0;
      return Number.isFinite(value) ? value : 0;
    };
    let cursor = options.cursor;
    let have = handlers.unchanged ? options.have : undefined;
    let closed = false;
    let ending = false;
    let version = 0;
    let limitReopened = false;
    let replayRemaining = 0;
    let snapped = false;
    const queued = new Set<unknown>();
    function queue(fn: () => void) {
      const current = version;
      const handle = transport.schedule(() => {
        queued.delete(handle);
        if (!closed && current === version) fn();
      }, priority);
      queued.add(handle);
    }
    function retire() {
      version++;
      snapped = false;
      for (const handle of queued) transport.cancel(handle);
      queued.clear();
      if (entry.id !== undefined) { byId.delete(entry.id); transport.discard(entry.id); }
      entry.id = undefined;
    }
    function end(reason: EndReason, resumeCursor?: string, inDelivery = false) {
      if (closed) return;
      closed = true;
      entries.delete(entry);
      retire();
      if (inDelivery) handlers.end?.(reason, resumeCursor);
      else transport.schedule(() => handlers.end?.(reason, resumeCursor), priority);
    }
    function open() {
      if (closed || ending || entry.id !== undefined) return;
      const welcome = transport.welcome();
      if (!welcome) return;
      if (!Object.prototype.hasOwnProperty.call(TOPIC_ATTRS, topic) || !welcome.topics.includes(topic)) { queue(() => end("not_found", undefined, true)); return; }
      if (!TOPIC_ATTRS[topic].webview) { queue(() => end("forbidden", undefined, true)); return; }
      entry.id = transport.allocateId();
      byId.set(entry.id, entry);
      const asked = have !== undefined && welcome.capabilities.includes(VALUE_UNCHANGED);
      transport.send(JSON.stringify({ t: "sub", id: entry.id, topic, params: options.paramsOnOpen ? structuredClone(options.paramsOnOpen()) : payload, cursor, env: options.env, ...(asked ? { have } : {}) }));
    }
    function reopen(nextCursor?: string) {
      if (closed || ending) return;
      if (entry.id !== undefined) transport.send(JSON.stringify({ t: "unsub", id: entry.id }));
      retire(); cursor = nextCursor; replayRemaining = 0;
      open();
    }
    const entry: Entry = {
      priority,
      rank,
      open,
      drop() {
        if (ending) {
          // An explicit end is final, including when its callback is still queued.
          if (entry.id !== undefined) { byId.delete(entry.id); transport.discard(entry.id); }
          entry.id = undefined;
          return;
        }
        if (replayRemaining > 0) cursor = undefined;
        retire();
      },
      close: reason => end(reason),
      frame(frame) {
        if (closed || ending) return;
        if (frame.t === "end") {
          if (frame.reason === "overflow" || frame.reason === "gap") {
            // Queue behind accepted items so their cursors and delivery precede the reopen.
            queue(() => { if (frame.error) handlers.error?.(frame.error); reopen(frame.reason === "gap" ? undefined : frame.resumeCursor ?? cursor); });
          } else {
            ending = true;
            queue(() => { if (frame.error) handlers.error?.(frame.error); end(frame.reason, frame.resumeCursor ?? undefined, true); });
          }
          return;
        }
        queue(() => {
          cursor = frame.cursor;
          const digest = frame.digest ?? undefined;
          if (frame.t === "snap" && frame.unchanged) {
            snapped = true;
            if (digest === undefined) return;
            have = digest;
            handlers.unchanged?.(frame.cursor, digest);
          } else if (frame.t === "snap") {
            snapped = true;
            if (have !== undefined && digest !== undefined) have = digest;
            if (topic === "terminal" && frame.data && typeof frame.data === "object") replayRemaining = Number((frame.data as Record<string, unknown>).replayBytes ?? 0);
            handlers.snapshot(frame.data as TopicSnapshot<T>, frame.cursor, digest);
          } else {
            if (have !== undefined && digest !== undefined) have = digest;
            handlers.event(frame.data as TopicEvent<T>, frame.cursor, digest);
          }
        });
      },
      binary(kind, bytes, offset) {
        if (closed || ending) return;
        queue(() => {
          if (kind === "output") {
            if (cursor !== undefined) cursor = `${cursor.slice(0, cursor.lastIndexOf("."))}.${offset! + bytes.byteLength}`;
            handlers.output?.(offset!, bytes);
          } else {
            replayRemaining = Math.max(0, replayRemaining - bytes.byteLength);
            handlers.replay?.(bytes);
          }
        });
      },
      limit() {
        if (limitReopened) { end("limit_exceeded"); return; }
        limitReopened = true;
        reopen(cursor);
      },
    };
    entries.add(entry);
    open();
    return {
      close() {
        if (closed) return;
        if (entry.id !== undefined) transport.send(JSON.stringify({ t: "unsub", id: entry.id }));
        end("unsubscribed");
      },
      restart() { if (have !== undefined) have = ""; reopen(); },
      input(bytes, frame) {
        const data = encodeInput(entry.id ?? 0, bytes, frame);
        if (!closed && !ending && snapped && entry.id !== undefined) transport.send(data);
      },
    };
  }
  return {
    subscribe,
    has: (id: number) => byId.has(id),
    opened() {
      const ordered = [...entries].map((entry, order) => ({ entry, priority: entry.priority, rank: entry.rank(), order }));
      ordered.sort((a, b) => a.priority !== b.priority ? a.priority - b.priority : a.rank !== b.rank ? b.rank - a.rank : a.order - b.order);
      for (const item of ordered) item.entry.open();
    },
    dropped() { for (const entry of entries) entry.drop(); },
    close(reason: EndReason) { for (const entry of [...entries]) entry.close(reason); },
    frame(frame: Extract<ServerFrame, { t: "snap" | "evt" | "end" }>) { byId.get(frame.id)?.frame(frame); },
    binary(frame: { id: number; kind: "output" | "replay"; bytes: Uint8Array; offset?: number }) { byId.get(frame.id)?.binary(frame.kind, frame.bytes, frame.offset); },
    failure(id: number, limit: boolean) {
      const entry = byId.get(id);
      if (!entry) return;
      if (limit) { entry.limit(); return; }
      transport.send(JSON.stringify({ t: "unsub", id }));
      entry.close("failed");
    },
  };
}
