import { fullDiskAccessHolder, grantedPath, harnessTitle, isProjectMcp, mcpServerKey, mcpServerStatus, mergeCatalog, skillGroups, skillHarnesses, type McpServerStatus } from '@minicode/core';
import type { ReadState } from '@minicode/client';
import type { McpServers, PermissionsReport, SkillList } from '@minicode/protocol';

export const heldValue = <T,>(read: ReadState<T>): T | undefined => read.kind === 'live' || read.kind === 'stale' ? read.value : read.kind === 'error' ? read.previous : undefined;

export type ConnectorRow = { key: string; name: string; provider: string; detail: string; status: McpServerStatus };

export function connectorRows(value: McpServers, harness?: string): ConnectorRow[] {
  return value.servers.filter(server => !isProjectMcp(server) && (harness === undefined || server.provider === harness)).map(server => ({
    key: mcpServerKey(server), name: server.name, provider: server.provider,
    detail: harness === undefined ? `${harnessTitle(server.provider)} · ${server.transport}` : server.transport, status: mcpServerStatus(server, value),
  }));
}

export function connectorsHealthNote(value: McpServers): string | undefined {
  return value.healthError ? `Couldn’t check Claude Code’s servers: ${value.healthError}` : undefined;
}

export type SkillRow = { path: string; name: string; description: string; harnesses: string };

export function skillRows(list: SkillList, harness?: string): SkillRow[] {
  const selected = harness === undefined ? list.skills : list.skills.filter(skill => skill.harnesses.includes(harness));
  const user = skillGroups(mergeCatalog(selected)).find(group => group.scope === 'user')?.skills ?? [];
  return user.map(skill => ({ path: skill.path, name: skill.name, description: skill.description, harnesses: harness === undefined ? skillHarnesses(skill).map(harnessTitle).join(' · ') : '' }));
}

export function skillsCutShort(list: SkillList): string | undefined {
  return list.truncated ? `Showing the first ${list.maxSkills ?? list.skills.length} skills` : undefined;
}

export type FullDiskAccessGuide = { holder: string; path: string; text: string };

const PANE = 'System Settings › Privacy & Security › Full Disk Access';

export function fullDiskAccessGuide(report: PermissionsReport, machine: string): FullDiskAccessGuide | undefined {
  if (report.platform !== 'darwin' || report.fullDiskAccess === 'on') return undefined;
  const holder = fullDiskAccessHolder(report), path = grantedPath(report.executable);
  const text = report.fullDiskAccess === 'off'
    ? `${holder} doesn’t have Full Disk Access on ${machine}. Turn it on in ${PANE}.`
    : `${machine} couldn’t tell whether ${holder} has Full Disk Access. Check ${PANE}.`;
  return { holder, path, text };
}

export function fullDiskAccessUnread(machine: string, message: string): string {
  return `Couldn’t check Full Disk Access on ${machine}: ${message}`;
}
