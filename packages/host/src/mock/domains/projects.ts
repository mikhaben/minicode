import type { HostProject, ProjectLogo, ProjectUpdateParams } from "@minicode/protocol";
import { limitError } from "../../errors";
import { localWorld } from "../worldDescriptor";
import { wire } from "../wire";
import type { MockContext, MockDomain } from "../state";

declare module "../state" { interface MockSlices { projects: HostProject[]; projectLogos: Record<string, ProjectLogo> } }

/** Backend `ProjectUpdateParams` bounds: a label of 1 to 100 characters, a color index of 0 to 63. */
const LABEL_CHARS = 100;
const COLOR_INDEX = 63;
const MASCOT = /^[a-z0-9-]{1,32}$/;
const CUSTOM_COLOR = /^#[0-9a-f]{6}$/;

const LOGO_BYTES = 2 * 1024 * 1024;

function logoRevision(data: string): string {
  let hash = 0xcbf29ce484222325n;
  for (let index = 0; index < data.length; index++) hash = BigInt.asUintN(64, (hash ^ BigInt(data.charCodeAt(index))) * 0x100000001b3n);
  return hash.toString(16).padStart(16, "0");
}

function projectAt(ctx: MockContext, projectId: string): number {
  const index = ctx.slice("projects").findIndex((project) => project.id === projectId);
  if (index < 0) ctx.fail("not_found", "project_not_found", `Unknown project ${projectId}`);
  return index;
}

const sorted = (ctx: MockContext) => [...ctx.slice("projects")].sort((a, b) => a.name.localeCompare(b.name));

function publish(ctx: MockContext) {
  ctx.publish("projects", () => true, { kind: "event", data: structuredClone(sorted(ctx)), cursor: String(ctx.scheduler.now()) });
}

/** The project as `projects.update` saves it, or the refusal the backend sends. */
function updated(ctx: MockContext, project: HostProject, params: ProjectUpdateParams): HostProject {
  const next = { ...project };
  if (params.identity != null) {
    if (!["none", "icon", "mascot", "logo"].includes(params.identity)) ctx.fail("bad_request", "invalid_params", `Invalid identity ${params.identity}`);
    next.identity = params.identity;
  }
  if (params.icon != null) {
    if (params.clearIcon || !MASCOT.test(params.icon)) ctx.fail("bad_request", "invalid_params", `Invalid icon ${params.icon}`);
    next.icon = params.icon;
  } else if (params.clearIcon) delete next.icon;
  if (params.label != null) {
    if (params.clearLabel) ctx.fail("bad_request", "invalid_label", "Send a label or clearLabel, not both");
    const label = params.label.trim();
    if (!label || /[\u0000-\u001f\u007f]/.test(label)) ctx.fail("bad_request", "invalid_label", "A label needs text without control characters");
    const chars = [...label].length;
    if (chars > LABEL_CHARS) throw limitError("label_chars", LABEL_CHARS, chars, "Project label is too long;");
    next.label = label;
  } else if (params.clearLabel) delete next.label;
  if (params.mascot != null) {
    if (params.clearMascot) ctx.fail("bad_request", "invalid_mascot", "Send a mascot or clearMascot, not both");
    if (!MASCOT.test(params.mascot)) ctx.fail("bad_request", "invalid_mascot", "A mascot is 1 to 32 of a-z, 0-9 and -");
    next.mascot = params.mascot;
  } else if (params.clearMascot) delete next.mascot;
  const colors = [params.colorIndex != null, params.customColor != null, params.clearColor === true].filter(Boolean).length;
  if (colors > 1) ctx.fail("bad_request", "invalid_color", "Send one of colorIndex, customColor or clearColor");
  if (params.colorIndex != null) {
    if (params.colorIndex > COLOR_INDEX) throw limitError("color_index", COLOR_INDEX, params.colorIndex, "Project color is out of range;");
    next.colorIndex = params.colorIndex;
    delete next.customColor;
  }
  if (params.customColor != null) {
    if (!CUSTOM_COLOR.test(params.customColor)) ctx.fail("bad_request", "invalid_color", "A custom color is # and six lowercase hex digits");
    next.customColor = params.customColor;
    delete next.colorIndex;
  }
  if (params.clearColor) { delete next.colorIndex; delete next.customColor; }
  if (params.archived === true) next.archived = true;
  else if (params.archived === false) delete next.archived;
  return next;
}

/**
 * Finds or registers the folder at `cwd`, as backend `projects::open` does: a folder registered
 * for work (`projects.open`) is unlisted, and `projects.add` lists it under the same id; looking up
 * a known folder never changes its listing.
 */
function registered(ctx: MockContext, cwd: string, add: boolean): HostProject {
  if (!cwd.startsWith("/")) ctx.fail("bad_request", "path_not_absolute", "Project path must be absolute");
  const projects = ctx.slice("projects");
  const index = projects.findIndex((project) => project.cwd === cwd);
  const known = projects[index];
  let project: HostProject;
  if (!known) {
    project = { id: crypto.randomUUID(), name: cwd.split("/").filter(Boolean).pop() ?? cwd, cwd, ...(add ? {} : { unlisted: true }) };
    projects.push(project);
  } else if (add && known.unlisted) {
    project = { ...known };
    delete project.unlisted;
    projects[index] = project;
  } else return structuredClone(known);
  publish(ctx);
  return structuredClone(project);
}

export const projectsDomain = {
  createSlice: (scenario, _workspace, world = localWorld(scenario)) => ({ projects: world.projects.map(({ id, name, cwd }) => wire("HostProject", { id, name, cwd })), projectLogos: {} }),
  methods: {
    "projects.list": (ctx) => sorted(ctx),
    "projects.open": (ctx, { cwd }) => registered(ctx, cwd, false),
    "projects.add": (ctx, { cwd }) => registered(ctx, cwd, true),
    "projects.update": (ctx, params) => {
      const projects = ctx.slice("projects");
      const index = projectAt(ctx, params.projectId);
      const project = updated(ctx, projects[index]!, params);
      projects[index] = project;
      publish(ctx);
      return structuredClone(project);
    },
    "projects.logo.set": (ctx, { projectId, contentType, data }) => {
      const projects = ctx.slice("projects");
      const index = projectAt(ctx, projectId);
      if (contentType === "unknown") ctx.fail("bad_request", "invalid_logo", "A project logo must be image/png, image/jpeg, image/gif, image/webp or image/svg+xml.");
      const padding = data.length - data.replace(/=+$/, "").length;
      const bytes = Math.floor(data.length / 4) * 3 - padding;
      if (bytes > LOGO_BYTES) throw limitError("logo_bytes", LOGO_BYTES, bytes, "A project logo is too large:");
      const revision = logoRevision(data);
      ctx.slice("projectLogos")[projectId] = { revision, contentType, data };
      const project = { ...projects[index]!, identity: "logo" as const, logoRevision: revision };
      projects[index] = project;
      publish(ctx);
      return structuredClone(project);
    },
    "projects.logo.get": (ctx, { projectId }) => {
      projectAt(ctx, projectId);
      const logo = ctx.slice("projectLogos")[projectId];
      if (!logo) ctx.fail("not_found", "logo_not_found", `Project ${projectId} has no logo`);
      return structuredClone(logo);
    },
    "projects.logo.clear": (ctx, { projectId }) => {
      const projects = ctx.slice("projects");
      const index = projectAt(ctx, projectId);
      delete ctx.slice("projectLogos")[projectId];
      const project = { ...projects[index]! };
      delete project.logoRevision;
      projects[index] = project;
      publish(ctx);
      return structuredClone(project);
    },
  },
  topics: {
    projects: (ctx, _params, sink) => {
      sink.snapshot(structuredClone(sorted(ctx)), String(ctx.scheduler.now()));
      return { close() {} };
    },
  },
} satisfies MockDomain;
