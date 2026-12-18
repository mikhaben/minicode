import type { MockDomain } from "../state";

declare module "../state" { interface MockSlices { environments: { online: boolean } } }
export const environmentsDomain = {
  createSlice: () => ({ environments: { online: true } }),
  initialize(ctx) {
    if (ctx.env !== undefined) return;
    for (const machine of ctx.slice("machines").rows) ctx.environment(machine.environmentId, machine.connection === "connected");
  },
  methods: {}, topics: {},
} satisfies MockDomain;
