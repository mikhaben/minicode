import type { HostModelCatalog } from "@minicode/protocol";
import * as demo from "../fixtures/demo/models";
import * as empty from "../fixtures/empty/models";
import * as stress from "../fixtures/stress/models";
import type { MockDomain } from "../state";
declare module "../state" { interface MockSlices { models: HostModelCatalog } }
const fixtures = { demo, empty, stress, agents: demo };
export const modelsDomain = {
  createSlice: (scenario) => ({ models: structuredClone(fixtures[scenario].catalog) }),
  methods: { "models.list": (ctx, { projectId, harnesses }) => {
    if (projectId && !ctx.slice("projects").some((project) => project.id === projectId)) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
    const catalog = ctx.slice("models");
    return structuredClone(harnesses ? { models: Object.fromEntries(Object.entries(catalog.models).filter(([id]) => harnesses.includes(id))), errors: Object.fromEntries(Object.entries(catalog.errors).filter(([id]) => harnesses.includes(id))) } : catalog);
  } }, topics: {
    "models.changed": (ctx, _params, sink) => {
      sink.snapshot({ harnesses: Object.keys(ctx.slice("models").models) }, "0");
      return { close() {} };
    },
  },
} satisfies MockDomain;
