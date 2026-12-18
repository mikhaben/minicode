import type { Command } from "@minicode/protocol";
import { commandFixtures } from "../commandFixtures";
import type { MockDomain } from "../state";
declare module "../state" { interface MockSlices { commands: Command[] } }
export const commandsDomain = {
  createSlice: (scenario, _workspace, world) => ({ commands: commandFixtures(scenario, world) }),
  methods: { "commands.list": (ctx, { sessionId }) => {
    const session = ctx.slice("sessions").get(sessionId);
    if (!session) return ctx.fail("not_found", "session_not_found", `Unknown session ${sessionId}`);
    const project = ctx.slice("projects").find(item => item.id === session.projectId)!;
    return structuredClone(ctx.slice("commands").filter(command => (command.kind !== "native" || command.source === session.session.harness) && (command.scope !== "project" || command.path?.startsWith(`${project.cwd}/`))));
  } }, topics: {},
} satisfies MockDomain;
