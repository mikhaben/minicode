import type { HostDataSource } from "@minicode/host";
import type {
  JobGetResult,
  JobLogReadResult,
  JobStopResult,
  JobsActiveState,
  RemoteAgentDiscardCheckoutResult,
  RemoteAgentLink,
} from "@minicode/protocol";
import type { MachineAccess } from "./types";

export type JobsFeedState = {
  active?: JobsActiveState;
  remoteAgents: readonly RemoteAgentLink[];
  loaded: boolean;
  error?: string;
};

export type JobsFeed = {
  getSnapshot(): JobsFeedState;
  subscribe(listener: () => void): () => void;
  getJob(jobId: string): Promise<JobGetResult>;
  readLog(jobId: string, tailLines?: number): Promise<JobLogReadResult>;
  stopJob(jobId: string): Promise<JobStopResult>;
  discardRemoteCheckout(childId: string): Promise<RemoteAgentDiscardCheckoutResult>;
  dispose(): void;
};

export function createJobsFeed(
  host: Pick<HostDataSource, "call">,
  machines: Pick<MachineAccess, "subscribe">,
  pairedMachineEnv: string,
): JobsFeed {
  let disposed = false;
  let state: JobsFeedState = { remoteAgents: [], loaded: false };
  const listeners = new Set<() => void>();
  const emit = (patch: Partial<JobsFeedState>) => {
    if (disposed) return;
    state = { ...state, ...patch };
    listeners.forEach((listener) => listener());
  };

  const activeSub = machines.subscribe(
    "jobs.active",
    {},
    {
      snapshot: (data) => emit({ active: data, loaded: true, error: undefined }),
      event: (data) => emit({ active: data, loaded: true, error: undefined }),
      error: (failure) => emit({ loaded: true, error: failure.message }),
      end: () => {},
    },
    pairedMachineEnv,
  );

  const agentsSub = machines.subscribe(
    "remoteAgents.active",
    {},
    {
      snapshot: (data) => emit({ remoteAgents: data.children }),
      event: (data) => emit({ remoteAgents: data.children }),
      error: () => {},
      end: () => {},
    },
    pairedMachineEnv,
  );

  return {
    getSnapshot: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getJob(jobId) {
      return host.call("jobs.get", { jobId }, { env: pairedMachineEnv });
    },
    readLog(jobId, tailLines = 200) {
      return host.call("jobs.log.read", { jobId, tailLines }, { env: pairedMachineEnv });
    },
    stopJob(jobId) {
      return host.call("jobs.stop", { jobId }, { env: pairedMachineEnv });
    },
    discardRemoteCheckout(childId) {
      return host.call("remoteAgents.discardCheckout", { childId }, { env: pairedMachineEnv });
    },
    dispose() {
      disposed = true;
      activeSub.close();
      agentsSub.close();
      listeners.clear();
    },
  };
}
