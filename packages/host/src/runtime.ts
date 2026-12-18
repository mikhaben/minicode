import { HostError } from "./errors";
import type { HostDataSource } from "./types";

let source: HostDataSource | undefined;
export function configureHost(value: HostDataSource): void { source = value; }
function configured(): HostDataSource {
  if (!source) throw new HostError("host is not configured", { kind: "protocol" });
  return source;
}
export const host: HostDataSource = {
  get status() { return configured().status; },
  onStatus: (listener) => configured().onStatus(listener),
  call: (method, params, options) => configured().call(method, params, options),
  read: (method, params, options) => configured().read(method, params, options),
  subscribe: (topic, params, handlers, options) => configured().subscribe(topic, params, handlers, options),
  onClientRequest: (kind, handler) => configured().onClientRequest(kind, handler),
  get outbox() { return configured().outbox; },
  onOutbox: (listener) => configured().onOutbox(listener),
  retry: (commandId, env) => configured().retry(commandId, env),
};
