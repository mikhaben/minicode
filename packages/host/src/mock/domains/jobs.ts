import type {
  DeviceLeaseInfo,
  Job,
  JobsActiveState,
  RemoteAgentLink,
  RemoteAgentStatusResult,
} from "@minicode/protocol";
import type { MockContext, MockDomain } from "../state";

interface JobsSlice {
  revision: number;
  jobs: Job[];
  logs: Record<string, string>;
  projectMachines: Record<string, string[]>;
  remoteChildren: RemoteAgentLink[];
  activeDevices: DeviceLeaseInfo[];
}

declare module "../state" {
  interface MockSlices {
    jobs: JobsSlice;
  }
}

function activeState(ctx: MockContext): JobsActiveState {
  const slice = ctx.slice("jobs");
  const settings = ctx.slice("settings").settings;
  const slotsConfigured = settings["jobs.slots"] ?? null;
  const slots = slotsConfigured ?? 2;
  const acceptRemote = settings["jobs.acceptRemote"] ?? false;
  return {
    slots,
    slotsConfigured,
    paused: slots === 0,
    running: structuredClone(
      slice.jobs.filter((job) => job.status === "running" || job.status === "starting"),
    ),
    queued: structuredClone(
      slice.jobs.filter((job) => job.status === "queued" || job.status === "preparing"),
    ),
    recent: structuredClone(slice.jobs.filter((job) => job.status === "ended").slice(0, 20)),
    otherAppsRunning: 0,
    otherAppsQueued: 0,
    batteryBlocked: null,
    battery: { kind: "none" },
    slotBlockedReason: null,
    updateReserved: false,
    acceptRemote,
    acceptSimulators: settings["simulators.acceptRemote"] ?? false,
    remoteMachines: [],
  };
}

export function publishJobsActive(ctx: MockContext) {
  const slice = ctx.slice("jobs");
  const data = activeState(ctx);
  ctx.publish("jobs.active", () => true, {
    kind: "event",
    data,
    cursor: String(++slice.revision),
  });
}

function remoteAgentsStatus(ctx: MockContext): RemoteAgentStatusResult {
  const settings = ctx.slice("settings").settings;
  return {
    acceptRemote: settings["agents.acceptRemote"] ?? false,
    limit: settings["agents.remoteLimit"] ?? 1,
    activeCount: 0,
    activeChildren: [],
    readyHarnesses: ["claude", "codex"],
  };
}

export const jobsDomain = {
  createSlice: () => ({
    jobs: {
      revision: 0,
      jobs: [],
      logs: {},
      projectMachines: {},
      remoteChildren: [],
      activeDevices: [],
    },
  }),
  methods: {
    "jobs.list": (ctx, params) => {
      const state = activeState(ctx);
      const includeEnded = params.includeEnded ?? false;
      const jobs = ctx
        .slice("jobs")
        .jobs.filter((job) => includeEnded || job.status !== "ended")
        .slice(0, params.limit ?? 200);
      return {
        jobs: structuredClone(jobs),
        slots: state.slots,
        paused: state.paused,
        batteryBlocked: state.batteryBlocked,
        updateReserved: state.updateReserved,
        otherRunning: 0,
        otherQueued: 0,
        otherAppsRunning: 0,
        otherAppsQueued: 0,
      };
    },
    "jobs.get": (ctx, params) => {
      const job = ctx.slice("jobs").jobs.find((entry) => entry.id === params.jobId);
      if (!job) {
        ctx.fail("not_found", "job_not_found", `Unknown job ${params.jobId}`);
      }
      return { job: structuredClone(job), filesDir: null, fileWarnings: [] };
    },
    "jobs.stop": (ctx, params) => {
      const slice = ctx.slice("jobs");
      const job = slice.jobs.find((entry) => entry.id === params.jobId);
      if (!job) {
        ctx.fail("not_found", "job_not_found", `Unknown job ${params.jobId}`);
      }
      if (job.status !== "ended") {
        job.status = "ended";
        job.outcome = { kind: "stopped", by: params.by ?? "user" };
        job.endedAt = ctx.scheduler.now();
        job.updatedAt = job.endedAt;
        publishJobsActive(ctx);
      }
      return { job: structuredClone(job) };
    },
    "jobs.log.read": (ctx, params) => {
      const text = ctx.slice("jobs").logs[params.jobId] ?? "";
      return { text, droppedBefore: 0, truncated: false, totalBytes: text.length };
    },
    "jobs.files.list": (ctx, params) => {
      const job = ctx.slice("jobs").jobs.find((entry) => entry.id === params.jobId);
      if (!job) {
        ctx.fail("not_found", "job_not_found", `Unknown job ${params.jobId}`);
      }
      return { files: structuredClone(job.files ?? []), filesDir: null };
    },
    "jobs.files.get": (_ctx, params) => ({
      offset: params.offset ?? 0,
      bytesBase64: "",
      eof: true,
      size: 0,
    }),
    "jobs.project.get": (ctx, params) => ({
      projectId: params.projectId,
      machines: structuredClone(ctx.slice("jobs").projectMachines[params.projectId] ?? []),
      localFilesDir: null,
    }),
    "jobs.project.set": (ctx, params) => {
      ctx.slice("jobs").projectMachines[params.projectId] = [...params.machines];
      return {
        projectId: params.projectId,
        machines: structuredClone(params.machines),
        localFilesDir: null,
      };
    },
    "devices.active": (ctx) => ({ devices: structuredClone(ctx.slice("jobs").activeDevices) }),
    "devices.list": (ctx) => ({
      devices: [],
      active: structuredClone(ctx.slice("jobs").activeDevices[0] ?? null),
    }),
    "devices.open": (ctx, params) => {
      const info: DeviceLeaseInfo = {
        handle: `dev-mock-${params.udid}`,
        udid: params.udid,
        name: "Mock Simulator",
        runtime: "com.apple.CoreSimulator.SimRuntime.iOS-18-0",
        machineId: null,
        machineName: null,
        sessionId: "mock-session",
        bootedByUs: true,
        openedAt: 0,
        lastActivityAt: 0,
      };
      const devices = ctx.slice("jobs").activeDevices;
      if (!devices.some((d) => d.handle === info.handle)) {
        devices.push(info);
      }
      return {
        device: info.handle,
        info: structuredClone(info),
      };
    },
    "devices.action": () => ({ ok: true }),
    "devices.close": (ctx, params) => {
      ctx.slice("jobs").activeDevices = ctx
        .slice("jobs")
        .activeDevices.filter((d) => d.handle !== params.device);
      return { closed: true, shutDown: false };
    },
    "remoteAgents.discardCheckout": (ctx, params) => {
      const slice = ctx.slice("jobs");
      const child = slice.remoteChildren.find((entry) => entry.childId === params.childId);
      if (!child) {
        ctx.fail("not_found", "not_found", `Unknown remote child ${params.childId}`);
      }
      child.keptOnRemote = false;
      child.state = "archived";
      child.lastError = null;
      ctx.publish("remoteAgents.active", () => true, {
        kind: "event",
        data: {
          children: structuredClone(
            slice.remoteChildren.filter((c) => c.state !== "archived" || Boolean(c.keptOnRemote)),
          ),
        },
        cursor: String(++slice.revision),
      });
      return { childId: params.childId, discardRequested: true };
    },
    "remoteAgents.status": (ctx) => remoteAgentsStatus(ctx),
    "remoteAgents.list": (ctx, params) => ({
      children: structuredClone(
        ctx
          .slice("jobs")
          .remoteChildren.filter(
            (child) =>
              (params.includeArchived || child.state !== "archived") &&
              (!params.parentSessionId || child.parentSessionId === params.parentSessionId),
          ),
      ),
    }),
  },
  topics: {
    "jobs.active": (ctx, _params, sink) => {
      const slice = ctx.slice("jobs");
      sink.snapshot(activeState(ctx), String(slice.revision));
      return { close() {} };
    },
    "jobs.follow": (_ctx, _params, _sink) => ({ close() {} }),
    "jobs.log": (ctx, params, sink) => {
      const text = ctx.slice("jobs").logs[params.jobId] ?? "";
      sink.snapshot(
        {
          offset: 0,
          droppedBefore: 0,
          dataBase64: btoa(text),
          eof: true,
        },
        "0",
      );
      return { close() {} };
    },
    "remoteAgents.active": (ctx, _params, sink) => {
      const slice = ctx.slice("jobs");
      sink.snapshot(
        {
          children: structuredClone(
            slice.remoteChildren.filter((c) => c.state !== "archived" || Boolean(c.keptOnRemote)),
          ),
        },
        String(slice.revision),
      );
      return { close() {} };
    },
  },
} satisfies MockDomain;
