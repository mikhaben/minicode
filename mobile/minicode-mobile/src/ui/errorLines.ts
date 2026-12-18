import type { IconName } from './Icon';


/** What could not load: it picks an error state's glyph and line. */
export type ErrorContext =
  | 'sessions' | 'session' | 'notes' | 'automations' | 'mcp' | 'skills' | 'accounts' | 'projects'
  | 'machine' | 'folders' | 'models' | 'git';

/**
 * Error-state copy (owner, 2026-10-13: "a funny icon from the icon pack, a funny local message,
 * the actual error message"): a playful glyph and a few short lines per context. A line jokes about
 * the hiccup, never about the reader, and never stands in for the error, which shows under it.
 */
export const ERROR_LOOKS: Readonly<Record<ErrorContext, { icon: IconName; lines: readonly string[] }>> = {
  sessions: { icon: 'binoculars', lines: ['The sessions are hiding', 'Couldn’t round up your sessions', 'The feed took a detour'] },
  session: { icon: 'ghost', lines: ['This chat ghosted us', 'The conversation slipped away', 'This chat is playing hide and seek'] },
  notes: { icon: 'mailbox', lines: ['The notes got lost in the mail', 'The notebook is stuck shut'] },
  automations: { icon: 'robot', lines: ['The robots are on a coffee break', 'Autopilot is taking five'] },
  mcp: { icon: 'alien', lines: ['The MCP servers phoned home', 'The MCP servers drifted off'] },
  skills: { icon: 'magic', lines: ['The magic wand fizzled', 'The skills missed their cue'] },
  accounts: { icon: 'incognito', lines: ['The logins went incognito', 'The logins are hiding'] },
  projects: { icon: 'cactus', lines: ['Tumbleweeds where projects go', 'The projects wandered off'] },
  machine: { icon: 'antenna', lines: ['Static on the line', 'The machine went quiet'] },
  folders: { icon: 'compass', lines: ['Lost in the folder woods', 'The map came up blank'] },
  models: { icon: 'dice', lines: ['The models are shy today', 'No models showed up'] },
  git: { icon: 'footprints', lines: ['Lost the trail of branches', 'The branches got tangled'] },
};

/** The context's glyph and one of its lines, picked by the error's text, so the same error always reads the same. */
export function errorLook(context: ErrorContext, error: string): { icon: IconName; line: string } {
  const { icon, lines } = ERROR_LOOKS[context];
  let hash = 0;
  for (let index = 0; index < error.length; index++) hash = (hash * 31 + error.charCodeAt(index)) >>> 0;
  return { icon, line: lines[hash % lines.length]! };
}
