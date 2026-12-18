import type { Block, HostSession } from "@minicode/protocol";

export function hostSession(revision: number, blocks: Block[], patch: Partial<HostSession["session"]> = {}): HostSession {
  return {
    projectId: "p1", app: "minicode", revision, status: "running", createdAt: 1, updatedAt: 2 + revision,
    session: { id: "s1", harness: "claude", model: "claude:opus", modelSettings: {}, runtimeMode: "supervised", title: "Port", cwd: "/p", blocks, ...patch },
  };
}
