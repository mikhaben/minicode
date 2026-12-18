import type { SubscribeOptions, Subscription, SubscriptionHandlers, TopicParams } from "@minicode/host";
import type { TopicName } from "@minicode/protocol";

export type RecoveringOptions = Omit<SubscribeOptions, "env"> & { resumeCursor?: () => string | undefined };
export function subscribeRecovering<T extends TopicName>(
  params: TopicParams<T> | (() => Promise<TopicParams<T>>), handlers: SubscriptionHandlers<T>,
  ports: {
    open(params: TopicParams<T>, handlers: SubscriptionHandlers<T>, options: Omit<SubscribeOptions, "env">): Subscription;
    watch?(listener: (online: boolean) => void): () => void;
    ready?(): boolean;
  },
  options: RecoveringOptions & { defer?: boolean } = {},
  onError: (error: unknown) => void = console.error,
): Subscription {
  let closed = false, waiting = false, generation = 0;
  let current: Subscription | undefined;
  const { cursor: initial, resumeCursor, defer, ...passed } = options;
  let cursor = initial;
  let stop: (() => void) | undefined;
  const open = () => {
    if (closed) return;
    waiting = false;
    const owner = ++generation;
    const subscribe = (value: TopicParams<T>) => {
      if (closed || owner !== generation) return;
      const subscription = ports.open(value, {
        ...handlers,
        snapshot(data, next, digest) { if (!closed && owner === generation) { cursor = next; handlers.snapshot(data, next, digest); } },
        event(data, next, digest) { if (!closed && owner === generation) { cursor = next; handlers.event(data, next, digest); } },
        ...handlers.unchanged ? { unchanged(next: string, digest: string) { if (!closed && owner === generation) { cursor = next; handlers.unchanged?.(next, digest); } } } : {},
        end(reason, resume) {
          if (closed || owner !== generation) return;
          current = undefined;
          if (resume !== undefined) cursor = resume;
          waiting = reason === "environment_offline" && !!ports.watch;
          if (!waiting) { closed = true; stop?.(); }
          handlers.end?.(reason, cursor);
          if (waiting && ports.ready?.()) open();
        },
      }, { ...passed, cursor: resumeCursor ? resumeCursor() : cursor });
      if (closed || owner !== generation) subscription.close(); else current = subscription;
    };
    if (typeof params === "function") void params().then(subscribe).catch(error => {
      if (closed || owner !== generation) return;
      waiting = !!ports.watch; onError(error);
    });
    else subscribe(params);
  };
  if (defer) waiting = true; else open();
  stop = ports.watch?.(online => { if (waiting && online) open(); });
  if (closed) stop?.();
  return {
    close() { if (closed) return; closed = true; generation++; stop?.(); current?.close(); current = undefined; },
    restart() { cursor = undefined; current?.restart(); },
    input(bytes, input) { if (!current) throw new Error("Subscription is not connected"); current.input(bytes, input); },
  };
}
