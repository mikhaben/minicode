import type { AccountsSnapshot, FoldersState, McpServer, Note, SkillList } from "@minicode/protocol";
import type { FixtureWorld } from "./worldDescriptor";

export function accountFixtures(snapshot: AccountsSnapshot, world: FixtureWorld): AccountsSnapshot {
  const value = structuredClone(snapshot);
  for (const place of value.places) place.path = `${world.home}/${place.path.split("/").slice(3).join("/")}`;
  return value;
}
export function noteFixtures(notes: readonly Note[], world: FixtureWorld): Note[] {
  return structuredClone(notes).map(note => ({ ...note, ...(note.sourceCwd ? { sourceCwd: (world.projects.find(project => project.cwd === note.sourceCwd) ?? world.projects[0])?.cwd } : {}) }));
}
export function skillFixtures(catalog: SkillList, world: FixtureWorld): SkillList {
  return { ...catalog, skills: catalog.skills.map(skill => {
    const root = skill.scope === "project" ? (world.projects.find(project => skill.path.startsWith(project.cwd + "/")) ?? world.projects[0])?.cwd : world.home;
    return { ...skill, path: `${root}/${skill.path.split("/").slice(-4).join("/")}` };
  }) };
}
export function mcpFixtures(servers: readonly McpServer[], world: FixtureWorld): McpServer[] {
  return servers.map(server => {
    const project = world.projects.find(project => server.configPath.startsWith(project.cwd + "/")) ?? world.projects[0];
    const configPath = server.scope === "project" ? `${project?.cwd}/${server.provider === "claude" ? ".mcp.json" : "opencode.json"}`
      : server.provider === "claude" ? `${world.home}/.claude.json` : server.provider === "codex" ? `${world.home}/.codex/config.toml` : `${world.home}/.config/opencode/opencode.json`;
    return { ...server, configPath };
  });
}
export function folderFixtures(value: FoldersState, world: FixtureWorld): FoldersState {
  return { ...value, folders: value.folders?.map(folder => ({ ...structuredClone(folder), projectId: world.projects.find(project => project.id === folder.projectId)?.id ?? world.projects[0]!.id })) };
}
