import type { ClientKind, ClientRequestName, ClientRequests, EndReason, MethodName, TopicName, WireError } from "@minicode/protocol";
import type { InputFrame, MethodParams, MethodResult, TopicEvent, TopicParams, TopicSnapshot } from "../types";
import type { ScenarioName } from "./scenario";
import type { Scheduler } from "./scheduler";
import type { FixtureWorld } from "./worldDescriptor";

export interface MockSlices {}
export type TopicItem<T extends TopicName> =
  | { kind: "snapshot"; data: TopicSnapshot<T>; cursor: string }
  | { kind: "event"; data: TopicEvent<T>; cursor: string }
  | { kind: "output"; offset: number; bytes: Uint8Array }
  | { kind: "replay"; bytes: Uint8Array };
export interface TopicSink<T extends TopicName> {
  snapshot(data: TopicSnapshot<T>, cursor: string): void;
  event(data: TopicEvent<T>, cursor: string): void;
  output(offset: number, bytes: Uint8Array): void;
  replay(bytes: Uint8Array): void;
  end(reason: EndReason | "overflow" | "gap", resumeCursor?: string, error?: WireError): void;
}
export interface MockContext {
  readonly scenario: ScenarioName;
  readonly scheduler: Scheduler;
  readonly clientKind: ClientKind;
  /** The paired device this connection authenticated as; absent for the machine's own clients. */
  readonly deviceId: string | undefined;
  /** The app this connection acts for; a call's own `app` overrides it (backend D323). */
  readonly app: string;
  readonly env: string | undefined;
  readonly world: FixtureWorld;
  environment(id: string, online?: boolean): MockContext;
  disconnectEnvironment(id: string): void;
  slice<K extends keyof MockSlices>(key: K): MockSlices[K];
  publish<T extends TopicName>(topic: T, matches: (params: TopicParams<T>) => boolean, item: TopicItem<T>): void;
  requestClient<K extends ClientRequestName>(kind: K, params: ClientRequests[K]["params"], signal?: AbortSignal): Promise<ClientRequests[K]["result"]>;
  fail(code: WireError["code"], reason: string | undefined, message: string, limit?: WireError["limit"]): never;
}
export type MethodHandler<M extends MethodName> = (ctx: MockContext, params: MethodParams<M>, call: { commandId?: string; signal?: AbortSignal }) => MethodResult<M> | Promise<MethodResult<M>>;
export type TopicHandler<T extends TopicName> = (ctx: MockContext, params: TopicParams<T>, sink: TopicSink<T>, options: { cursor?: string }) => { close(): void; input?(bytes: Uint8Array, frame: InputFrame): void };
export interface MockDomain {
  initialize?(ctx: MockContext): void;
  methods: { [M in MethodName]?: MethodHandler<M> };
  topics: { [T in TopicName]?: TopicHandler<T> };
  createSlice(scenario: ScenarioName, workspace?: string, world?: FixtureWorld): Partial<MockSlices>;
}
