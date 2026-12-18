import type { MinibotHome, MinibotProfile } from "@minicode/protocol";
import { limitError } from "../../errors";
import type { MockContext, MockDomain } from "../state";
import { appOf, turnMethods } from "../turns";
import { projectsDomain } from "./projects";

declare module "../state" { interface MockSlices { minibot: { profile: MinibotProfile; revision: number } } }

// BE minibot D-PROFILE: name, packages/minibot shapes.ts DEFAULT_SHAPE, the first FACE_COLORS entry, the middle tone.
const DEFAULT_PROFILE: MinibotProfile = { name: "Mini", shape: "squircle", color: "#3EF0B1", tone: "warm", keepInMind: "", onboarded: false, updatedAt: 0 };
// BE minibot_name_chars equals device_name_chars (docs/protocol.md).
const NAME_CHARS = 64;
// BE minibot_keep_in_mind_chars (D354, profile.rs KEEP_IN_MIND_CHARS).
const KEEP_IN_MIND_CHARS = 4000;
// BE D358: a side chat agent gets sessions.create's model limits (sessions command.rs MODEL_CHARS, MODEL_SETTINGS, MODEL_SETTING_CHARS).
const MODEL_CHARS = 200, MODEL_SETTINGS = 20, MODEL_SETTING_CHARS = 128;

function minibotOnly(ctx: MockContext, params: { app?: string | null }) {
  const app = appOf(ctx, params);
  if (app !== "minibot") ctx.fail("forbidden", "minibot_app_only", `MiniBot's methods serve the minibot app; this connection acts for ${app}. Pair MiniBot with this machine again.`);
}
function changed(ctx: MockContext) {
  const state = ctx.slice("minibot");
  state.revision++;
  ctx.publish("minibot.profile", () => true, { kind: "event", data: structuredClone(state.profile), cursor: String(state.revision) });
}
/** The stored home while its session exists, unarchived; otherwise none. */
function existing(ctx: MockContext): MinibotHome | undefined {
  const home = ctx.slice("minibot").profile.home;
  const session = home && ctx.slice("sessions").get(home.sessionId);
  if (!home || !session) return undefined;
  if (session.archived) turnMethods["sessions.update"]!(ctx, { projectId: session.projectId, sessionId: home.sessionId, archived: false });
  return home;
}
function retitle(ctx: MockContext) {
  const { home, name } = ctx.slice("minibot").profile;
  const session = home && ctx.slice("sessions").get(home.sessionId);
  if (home && session && session.session.title !== name) turnMethods["sessions.update"]!(ctx, { projectId: session.projectId, sessionId: home.sessionId, title: name });
}

export const minibotDomain = {
  createSlice: () => ({ minibot: { profile: structuredClone(DEFAULT_PROFILE), revision: 0 } }),
  methods: {
    "minibot.home.ensure": (ctx, params) => {
      minibotOnly(ctx, params);
      const found = existing(ctx);
      if (found) return structuredClone(found);
      const cwd = `${ctx.slice("backend").description.homeDir}/.minicode-host/minibot`;
      const project = projectsDomain.methods["projects.add"](ctx, { cwd });
      const state = ctx.slice("minibot");
      const { sessionId } = turnMethods["sessions.create"]!(ctx, { app: "minibot", projectId: project.id, harness: params.harness, model: params.model, modelSettings: params.modelSettings ?? undefined, runtimeMode: params.runtimeMode, presentation: { title: state.profile.name } }, { commandId: crypto.randomUUID() });
      const home: MinibotHome = { sessionId, projectId: project.id, cwd };
      state.profile = { ...state.profile, home, updatedAt: ctx.scheduler.now() };
      changed(ctx);
      return structuredClone(home);
    },
    "minibot.profile.update": (ctx, params) => {
      minibotOnly(ctx, params);
      const { name, shape, color, tone, onboarded } = params, keepInMind = params.keepInMind?.trimEnd();
      if (name != null) {
        if (!name || /[\u0000-\u001f\u007f]/.test(name)) ctx.fail("bad_request", "invalid_name", "name: a name needs 1 to 64 characters without control characters");
        const chars = [...name].length;
        if (chars > NAME_CHARS) throw limitError("minibot_name_chars", NAME_CHARS, chars);
      }
      if (shape != null && !/^[a-z0-9-]{1,32}$/.test(shape)) ctx.fail("bad_request", "invalid_shape", "shape: 1 to 32 of a-z, 0-9 and -");
      if (color != null && !/^#[0-9A-Fa-f]{6}$/.test(color)) ctx.fail("bad_request", "invalid_color", "color: #RRGGBB");
      if (tone === "unknown") ctx.fail("bad_request", "invalid_tone", "tone: brief, warm or thorough");
      if (keepInMind != null) {
        const chars = [...keepInMind].length;
        if (chars > KEEP_IN_MIND_CHARS) throw limitError("minibot_keep_in_mind_chars", KEEP_IN_MIND_CHARS, chars, "The MiniBot keep-in-mind text is too long.");
        if (keepInMind.includes("\0")) ctx.fail("bad_request", "invalid_params", "keepInMind must hold no NUL characters");
      }
      const agent = params.sideChatAgent;
      if (agent) {
        if (!agent.model.trim() || agent.model.includes("\0")) ctx.fail("bad_request", "invalid_params", "sideChatAgent.model is blank or holds NUL");
        const chars = [...agent.model].length;
        if (chars > MODEL_CHARS) throw limitError("model_chars", MODEL_CHARS, chars, "The side chat model is too long.");
        const settings = Object.entries(agent.modelSettings ?? {});
        if (settings.length > MODEL_SETTINGS) throw limitError("model_settings", MODEL_SETTINGS, settings.length, "There are too many side chat model settings.");
        for (const [key, value] of settings) {
          if (!/^[A-Za-z][A-Za-z0-9]{0,63}$/.test(key) || value.includes("\0")) ctx.fail("bad_request", "invalid_params", `sideChatAgent.modelSettings ${JSON.stringify(key)} needs a letter followed by at most 63 letters or digits, and a value without NUL`);
          const length = [...value].length;
          if (length > MODEL_SETTING_CHARS) throw limitError("model_setting_chars", MODEL_SETTING_CHARS, length, "A side chat model setting is too long.");
        }
      }
      const state = ctx.slice("minibot");
      state.profile = { ...state.profile, ...(name != null ? { name } : {}), ...(shape != null ? { shape } : {}), ...(color != null ? { color } : {}),
        ...(tone != null ? { tone } : {}), ...(keepInMind != null ? { keepInMind } : {}), ...(onboarded != null ? { onboarded } : {}), updatedAt: ctx.scheduler.now() };
      if (agent === null) delete state.profile.sideChatAgent;
      else if (agent) state.profile.sideChatAgent = structuredClone(agent);
      if (name != null || onboarded === true) retitle(ctx);
      changed(ctx);
      return structuredClone(state.profile);
    },
  },
  topics: {
    "minibot.profile": (ctx, params, sink) => {
      minibotOnly(ctx, params);
      const state = ctx.slice("minibot");
      sink.snapshot(structuredClone(state.profile), String(state.revision));
      return { close() {} };
    },
  },
} satisfies MockDomain;
