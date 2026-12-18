import type { SkillList } from "@minicode/protocol";
import * as demo from "../fixtures/demo/skills";
import * as empty from "../fixtures/empty/skills";
import * as stress from "../fixtures/stress/skills";
import type { MockDomain } from "../state";
import { localWorld } from "../worldDescriptor";
import { skillFixtures } from "../contextFixtures";

declare module "../state" {
  interface MockSlices { skills: SkillList }
}
const fixtures = { demo, empty, stress, agents: demo };
export const skillsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ skills: skillFixtures(fixtures[scenario].catalog, world) }),
  methods: {},
  topics: {
    skills: (ctx, params, sink) => {
      const project = params.projectId ? ctx.world.projects.find(item => item.id === params.projectId) : undefined;
      if (params.projectId && !project) { sink.end("not_found"); return { close() {} }; }
      const state = ctx.slice("skills");
      const skills = state.skills.filter(skill => skill.scope !== "project" || project && skill.path.startsWith(project.cwd + "/"));
      sink.snapshot({ ...state, skills }, "1");
      return { close() {} };
    },
  },
} satisfies MockDomain;
