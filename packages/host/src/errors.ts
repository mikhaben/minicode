import type { WireError } from "@minicode/protocol";

export class HostError extends Error {
  readonly kind: "server" | "disconnected" | "protocol";
  readonly wire?: WireError;
  readonly uncertain: boolean;

  constructor(message: string, options: { kind?: HostError["kind"]; wire?: WireError; uncertain?: boolean } = {}) {
    super(message);
    this.name = "HostError";
    this.kind = options.kind ?? "server";
    this.wire = options.wire;
    this.uncertain = options.uncertain ?? options.wire?.uncertain ?? false;
  }
}

export class RequestFailure extends Error {
  readonly reason: "unreachable" | "timeout" | "gateway";

  constructor(reason: RequestFailure["reason"], message: string) {
    super(message);
    this.name = "RequestFailure";
    this.reason = reason;
  }
}

export function serverError(code: WireError["code"], message: string, reason?: string, limit?: WireError["limit"]): HostError {
  return new HostError(message, { wire: { code, message, retryable: false, uncertain: false, ...(reason === undefined ? {} : { reason }), ...(limit === undefined ? {} : { limit }) } });
}

export function limitError(name: string, max: number, actual: number, sentence = ""): HostError {
  return serverError("limit_exceeded", `${sentence ? sentence + " " : ""}${name}=${max}, asked for ${actual}`, undefined, { name, max, actual });
}

export function checkLimit(name: string, max: number, actual: number): void {
  if (actual > max) throw limitError(name, max, actual);
}
