import { wire } from "../../wire";
import {
  claude as demoClaude,
  codex as demoCodex,
  pi as demoPi,
} from "../demo/usage";

const served = (result: typeof demoClaude) => (result.kind === "unknown" ? undefined : result.usage);
/** A refresh that failed after a good read keeps that read's windows beside the failure. */
const failedAfter = (result: typeof demoClaude, message: string) => ({
  ...served(result)!, failure: { reason: "providerError" as const, message }, retryAt: Date.now() + 300_000,
});
export const claude = wire("UsageResult", { kind: "fetch", usage: failedAfter(demoClaude, "Usage refresh failed; showing the last successful read") });
export const codex = wire("UsageResult", demoCodex);
export const pi = wire("UsageResult", { kind: "fetch", usage: failedAfter(demoPi, "Could not refresh Pi usage") });
