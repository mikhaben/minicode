import { PROTOCOL_GENERATION, type Machine, type MachineEvent, type SshSetupState, type SshSetupResult } from "@minicode/protocol";
import { serverError } from "../../errors";
import type { MockContext, MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";
import * as demo from "../fixtures/demo/machines";
import * as empty from "../fixtures/empty/machines";
import * as stress from "../fixtures/stress/machines";

interface Job { id: string; machineId?: string; state: SshSetupState; cancel(): void; settled: Promise<void> }
/** `changing`: machines with a connect or disconnect running, which refuse another (`machine_busy`). */
declare module "../state" { interface MockSlices { machines: { rows: Machine[]; revision: number; job?: Job; changing: Set<string> } } }
const fixtures = { demo, empty, stress, agents: demo };
function machine(ctx: MockContext, id: string) {
  const value = ctx.slice("machines").rows.find(row => row.id === id);
  if (!value) ctx.fail("not_found", "machine_not_found", `Unknown machine ${id}`);
  return value;
}
function publish(ctx: MockContext) {
  const state = ctx.slice("machines");
  ctx.publish("machines", () => true, { kind: "event", data: structuredClone(state.rows), cursor: String(++state.revision) });
}
/** Applies `change` to machine `row`, records `event` first in its history and publishes the list. */
function record(ctx: MockContext, row: Machine, event: MachineEvent["event"], change: Partial<Machine>): Machine {
  const state = ctx.slice("machines");
  const next: Machine = { ...row, ...change, history: [{ event, at: ctx.scheduler.now() }, ...(row.history ?? [])] };
  state.rows = state.rows.map(item => item.id === row.id ? next : item);
  publish(ctx);
  return structuredClone(next);
}
async function setup(ctx: MockContext, params: { jobId: string; target: string; name?: string | null; port?: number | null }, signal?: AbortSignal, saved?: Machine): Promise<SshSetupResult> {
  const state = ctx.slice("machines");
  // The backend's `disconnected()` refusal (crates/features/remote/src/setup.rs).
  if (saved?.connection === "disconnected") ctx.fail("conflict", "machine_disconnected", "The machine is disconnected. Connect it first.");
  if (state.job && !["done", "failed"].includes(state.job.state.phase)) ctx.fail("busy", "setup_running", "An SSH setup is already running");
  if (!params.jobId || !params.target.trim() || /[\r\n\0]/.test(params.target)) ctx.fail("bad_request", "invalid_target", "SSH target and jobId must be nonempty and single-line");
  const controller = new AbortController();
  const cancel = () => controller.abort();
  signal?.addEventListener("abort", cancel, { once: true });
  if (signal?.aborted) cancel();
  let settle!: () => void;
  const job: Job = { id: params.jobId, machineId: saved?.id, state: { phase: "connecting", message: "Connecting through SSH…" }, cancel, settled: new Promise<void>(resolve => { settle = resolve; }) };
  state.job = job;
  const step = (next: SshSetupState) => {
    job.state = next;
    ctx.publish("ssh.setup", p => p.jobId === job.id, { kind: "event", data: structuredClone(next), cursor: String(++state.revision) });
  };
  try {
    if (ctx.clientKind === "desktop" || ctx.clientKind === "web") {
      const response = await ctx.requestClient("ssh.prompt", { jobId: job.id, kind: "password", text: `Password for ${params.target}`, ...(saved ? { machineId: saved.id } : {}) }, controller.signal);
      if (!response.answer) ctx.fail("bad_request", "authentication_failed", "SSH authentication requires a password");
    } else if (saved?.problem?.kind === "auth_refused") {
      ctx.fail("unavailable", "ssh_auth_refused", saved.problem.message);
    }
    if (controller.signal.aborted) throw serverError("cancelled", "SSH setup cancelled");
    const id = saved?.id ?? crypto.randomUUID(), environmentId = saved?.environmentId ?? `mock-remote-${id}`;
    const remote = ctx.environment(environmentId, true);
    const backend = remote.slice("backend").description;
    if (saved?.protocol != null && saved.protocol !== PROTOCOL_GENERATION) {
      const error = serverError("unsupported", "The remote host protocol does not match this host", "protocol_mismatch");
      step({ phase: "failed", message: error.message, outcome: "protocol_mismatch", error: error.wire });
      throw error;
    }
    const work = remote.slice("backend").status.running.total > 0
      || [...remote.slice("sessions").values()].some(value => value.status === "running")
      || [...remote.slice("terminals").values()].some(value => value.summary.running);
    const pending = saved?.build != null && saved.build !== backend.build && work
      ? serverError("busy", "Connected; the update waits until the machine’s work ends", "running_work").wire : undefined;
    const row: Machine = { ...(saved?.history ? { history: saved.history } : { history: [{ event: "added", at: ctx.scheduler.now() }] }), id, name: params.name?.trim() || saved?.name || backend.hostName, ssh: { target: params.target.trim(), ...(params.port != null ? { port: params.port } : {}) }, environmentId, target: "linux-x64", createdAt: saved?.createdAt ?? ctx.scheduler.now(), connection: "connected", build: pending ? saved!.build : backend.build, protocol: PROTOCOL_GENERATION };
    step({ phase: "opening", message: "Opening the bridge…" });
    state.rows = [...state.rows.filter(item => item.id !== id), row]; publish(ctx);
    step({ phase: "done", message: pending?.message ?? "Connected", machineId: id, ...(pending ? { outcome: "update_pending", error: pending } : {}) });
    return { machineId: id, ...(pending ? { outcome: "update_pending" as const } : {}) };
  } catch (error) {
    const wire = error && typeof error === "object" && "wire" in error ? (error as { wire?: SshSetupState["error"] }).wire : undefined;
    if (job.state.phase !== "failed") step({ phase: "failed", message: "SSH setup failed", error: wire ?? { code: "cancelled", message: "SSH setup cancelled", retryable: false, uncertain: false } });
    throw error;
  } finally { signal?.removeEventListener("abort", cancel); settle(); }
}

/** The backend's one connect or disconnect of a machine at a time (crates/features/remote/src/setup.rs). */
function exclusive<T>(ctx: MockContext, id: string, run: () => Promise<T> | T): Promise<T> {
  const changing = ctx.slice("machines").changing;
  if (changing.has(id)) ctx.fail("busy", "machine_busy", "Another connect or disconnect of this machine is running");
  changing.add(id);
  return Promise.resolve().then(run).finally(() => changing.delete(id));
}
export const machinesDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ machines: { rows: world.environmentId === "mock-local" ? structuredClone(fixtures[scenario].machines) : [], revision: 1, changing: new Set() } }),
  methods: {
    "ssh.setup.run": (ctx, params, call) => setup(ctx, params, call.signal),
    "machines.reconnect": (ctx, params, call) => { const row = machine(ctx, params.id); return setup(ctx, { jobId: params.jobId, ...row.ssh, name: row.name }, call.signal, row); },
    "machines.update": (ctx, params, call) => { const row = machine(ctx, params.id); return setup(ctx, { jobId: params.jobId, ...row.ssh, name: row.name }, call.signal, row); },
    "machines.describe": (ctx, { id }) => {
      const row = machine(ctx, id);
      if (row.connection !== "connected") ctx.fail("unavailable", "machine_offline", `Machine ${id} is offline`);
      return { machine: structuredClone(row), protocol: row.protocol ?? PROTOCOL_GENERATION, backend: structuredClone(ctx.environment(row.environmentId).slice("backend").description) };
    },
    "machines.disconnect": (ctx, { id }) => {
      machine(ctx, id);
      return exclusive(ctx, id, async () => {
        // Its setup is cancelled and waited for before the machine counts as disconnected.
        const job = ctx.slice("machines").job;
        if (job?.machineId === id) { job.cancel(); await job.settled; }
        const row = machine(ctx, id);
        ctx.disconnectEnvironment(row.environmentId);
        return record(ctx, row, "disconnected", { connection: "disconnected", build: null, protocol: null });
      });
    },
    "machines.connect": (ctx, { id }) => {
      machine(ctx, id);
      return exclusive(ctx, id, () => {
        const row = machine(ctx, id);
        const backend = ctx.environment(row.environmentId, true).slice("backend").description;
        return record(ctx, row, "connected", { connection: "connected", problem: null, build: backend.build, protocol: PROTOCOL_GENERATION });
      });
    },
    "machines.retry": () => ({}),
    "machines.remove": (ctx, { id }) => {
      const row = machine(ctx, id), state = ctx.slice("machines");
      if (state.job?.machineId === id) state.job.cancel(); ctx.disconnectEnvironment(row.environmentId);
      state.rows = state.rows.filter(item => item.id !== id); publish(ctx);
      return { removed: true };
    },
  },
  topics: {
    machines: (ctx, _params, sink) => { const state = ctx.slice("machines"); sink.snapshot(structuredClone(state.rows), String(state.revision)); return { close() {} }; },
    "ssh.setup": (ctx, { jobId }, sink) => {
      const job = ctx.slice("machines").job;
      if (!job || job.id !== jobId) { sink.end("not_found"); return { close() {} }; }
      sink.snapshot(structuredClone(job.state), String(ctx.slice("machines").revision)); return { close() {} };
    },
  },
} satisfies MockDomain;
