import type { ClientRequestName, ClientRequests, CommandMethodName, EndReason, MethodName, Methods, TopicName, Topics, Welcome, WireError } from "@minicode/protocol";

export type MethodParams<M extends MethodName> = Methods[M]["params"];
export type MethodResult<M extends MethodName> = Methods[M]["result"];
export type TopicParams<T extends TopicName> = Topics[T]["params"];
export type TopicSnapshot<T extends TopicName> = Topics[T]["snapshot"];
export type TopicEvent<T extends TopicName> = Topics[T]["event"];

export type HostStatus =
  | { kind: "connecting" }
  | { kind: "open"; welcome: Welcome }
  | { kind: "reconnecting"; attempt: number; lastError: { reason: string; message: string }; nextRetryAt: number | null }
  | { kind: "failed"; reason: string; message: string };

export const PROTOCOL_MISMATCH_TEXT = {
  app: "This app is older than this machine's backend. Install the latest app.",
  backend: "This machine's backend is older than this app. Update the backend on that machine.",
  both: "This app and this machine's backend are incompatible versions. Update both.",
} as const;

export interface CallOptions { signal?: AbortSignal; env?: string; commandId?: string }
export const VALUE_UNCHANGED = "value-unchanged-v1";
export type SubscribePriority = 0 | 1 | 2 | 3;
export interface SubscribeOptions { cursor?: string; env?: string; first?: boolean; priority?: SubscribePriority; rank?: () => number; have?: string; paramsOnOpen?: () => TopicParams<TopicName> }
export type ReadOptions = CallOptions & { have?: string };
export type ReadResult<M extends MethodName> = { unchanged: true; digest: string } | { unchanged: false; value: MethodResult<M>; digest?: string };
export interface SubscriptionHandlers<T extends TopicName> {
  snapshot(data: TopicSnapshot<T>, cursor: string, digest?: string): void;
  event(data: TopicEvent<T>, cursor: string, digest?: string): void;
  unchanged?(cursor: string, digest: string): void;
  end?(reason: EndReason, resumeCursor?: string): void;
  error?(error: WireError): void;
  output?(offset: number, bytes: Uint8Array): void;
  replay?(bytes: Uint8Array): void;
}
/** A terminal input unit of the subscription's `inputStream`, or an emulator reply, which has no sequence. */
export type InputFrame = { seq: number } | { reply: true };
export interface Subscription {
  close(): void;
  restart(): void;
  /** Sends one terminal frame while the subscription has its snapshot; otherwise drops it, so senders keep what they must resend. */
  input(bytes: Uint8Array, frame: InputFrame): void;
}
export interface OutboxEntry { commandId: string; method: CommandMethodName; env?: string; state: "uncertain"; error?: WireError }
export interface ClientRequestContext {
  requestId: string; expiresAt: number; refused?: WireError;
  origin: { environmentId: string; name: string; baseUrl?: string };
}
export interface HostDataSource {
  readonly status: HostStatus;
  onStatus(listener: (status: HostStatus) => void): () => void;
  call<M extends MethodName>(method: M, params: MethodParams<M>, options?: CallOptions): Promise<MethodResult<M>>;
  read<M extends MethodName>(method: M, params: MethodParams<M>, options?: ReadOptions): Promise<ReadResult<M>>;
  subscribe<T extends TopicName>(topic: T, params: TopicParams<T>, handlers: SubscriptionHandlers<T>, options?: SubscribeOptions): Subscription;
  onClientRequest<K extends ClientRequestName>(kind: K, handler: (params: ClientRequests[K]["params"], context: ClientRequestContext) => Promise<ClientRequests[K]["result"]>): () => void;
  readonly outbox: readonly OutboxEntry[];
  onOutbox(listener: (entries: readonly OutboxEntry[]) => void): () => void;
  /** Resends an uncertain command; `env` is its outbox entry's env, so equal ids on two machines stay apart. */
  retry(commandId: string, env?: string): Promise<void>;
}
