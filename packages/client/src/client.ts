import { createAgentStore } from "./agents";
import { createCommandRunner } from "./commands";
import { createIndexes } from "./indexes";
import { createProjectStreams } from "./projects";
import { createQueuedSends, type QueuedSendOutcome } from "./queuedSends";
import { createSessionStore } from "./sessions";
import type { ClientWrite, CommandResult } from "./commands";
import type { Client, ClientOptions } from "./types";

const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

export function createClient(options: ClientOptions): Client {
  const projects = createProjectStreams(options);
  const indexes = createIndexes(options, projects);
  const sessions = createSessionStore(options);
  const agents = createAgentStore(options);
  const commands = createCommandRunner(options);
  const queuedSends = options.queuedSends && createQueuedSends({
    store: options.queuedSends, machines: options.machines, index: environmentId => indexes.acquire(environmentId),
    async deliver(send): Promise<QueuedSendOutcome> {
      const key = JSON.stringify(["queued", send.environmentId, send.commandId]);
      const outcome: CommandResult<ClientWrite> = commands.getSnapshot().get(key)?.kind === "uncertain" ? await commands.retry(key)
        : await commands.execute(key, send.environmentId, send.method as ClientWrite, send.params as never, { commandId: send.commandId });
      if (outcome.kind === "accepted") {
        const receipt = outcome.value;
        return receipt && typeof receipt === "object" && "revision" in receipt && typeof receipt.revision === "number"
          ? { kind: "accepted", revision: receipt.revision } : { kind: "accepted" };
      }
      if (outcome.kind === "pending") return { kind: "uncertain", error: "Delivery not confirmed." };
      return { kind: outcome.kind, error: errorText(outcome.error) };
    },
  });
  const stores = [indexes, agents, sessions, commands, projects];
  return {
    projects, indexes, sessions, agents, commands, ...(queuedSends ? { queuedSends } : {}),
    forgetMachine(environmentId) { queuedSends?.forget(environmentId); for (const store of stores) store.forgetMachine(environmentId); },
    dispose() { queuedSends?.dispose(); for (const store of stores) store.dispose(); },
  };
}
