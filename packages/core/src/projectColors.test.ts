import { describe, expect, it } from "vitest";
import { projectKey } from "./paths";
import { projectMascot } from "./mascots";
import {
  PROJECT_COLORS,
  appearanceColor,
  projectColor,
  resolveProjectAppearance,
  resolveTabGroupColor,
  sameHostProject,
} from "./projectColors";

const FINANCE = "/Users/me/cortex-finance/agentbase";

describe("resolveTabGroupColor", () => {
  it("falls back to the folder-name hash so existing rails keep their color", () => {
    expect(resolveTabGroupColor(projectKey(FINANCE), {}, {}, "agentbase")).toBe(
      resolveTabGroupColor("agentbase", {}, {}, "agentbase"),
    );
  });
});

describe("appearanceColor", () => {
  it("prefers a custom hex, then a palette index, then the hash, which is never neutral", () => {
    expect(appearanceColor("#112233", 3, "seed")).toBe("#112233");
    expect(appearanceColor("red", 3, "seed")).toBe(PROJECT_COLORS[3]);
    expect(appearanceColor(undefined, 0, "seed")).toBe(PROJECT_COLORS[0]);
    expect(appearanceColor(undefined, 9, "seed")).toBe(projectColor("seed"));
    expect(projectColor("seed")).not.toBe(PROJECT_COLORS[0]);
  });
});

describe("resolveProjectAppearance", () => {
  it("reads the fields the project's machine holds and falls back to the folder name", () => {
    expect(resolveProjectAppearance(FINANCE, { mascot: "ghost", colorIndex: 2, label: " Finance " })).toEqual({
      mascot: projectMascot("agentbase", "ghost"),
      color: PROJECT_COLORS[2],
      label: "Finance",
    });
    expect(resolveProjectAppearance(FINANCE, { label: null, mascot: null, colorIndex: null, customColor: "#abcdef" }).color).toBe("#abcdef");
    expect(resolveProjectAppearance(FINANCE)).toEqual({
      mascot: projectMascot("agentbase"),
      color: projectColor("agentbase"),
      label: "agentbase",
    });
  });
});

describe("sameHostProject", () => {
  it("tells apart answers that differ in any one field", () => {
    const project = { id: "p1", cwd: FINANCE, name: "agentbase" };
    expect(sameHostProject(project, { ...project, label: null, archived: false, unlisted: false })).toBe(true);
    for (const change of [{ label: "Finance" }, { mascot: "ghost" }, { colorIndex: 2 }, { customColor: "#abcdef" }, { archived: true }, { unlisted: true }, { name: "other" }, { cwd: "/elsewhere" }]) {
      expect(sameHostProject(project, { ...project, ...change }), JSON.stringify(change)).toBe(false);
    }
  });
});
