/** SKILL.md files shaped like the owner's agent-setup and clean-mac, for the skill sheet's tests. */

// Shaped like the owner's agent-setup: a folded description whose last line sits on the closing
// `---`, which plain markdown turned into one big setext heading.
export const AGENT_SETUP = [
  '---',
  'name: agent-setup',
  'description: >-',
  "  Set up or repair a project's coding-agent files: shared skills and harness symlinks,",
  '  AGENTS.md versus Claude-only instructions.',
  '---',
  '',
  '# Agent setup',
  '',
  'Make the harnesses agree.',
].join('\n');

// Shaped like the owner's clean-mac: a YAML comment plain markdown made an h1, then the keys it
// made a setext heading.
export const CLEAN_MAC = [
  '---',
  'name: clean-mac',
  'description: >-',
  '  Find and safely reclaim disk space on macOS.',
  '  Use when the user asks to clean their Mac.',
  '# Claude Code',
  'model: sonnet',
  'effort: medium',
  'allowed-tools: Bash, Read, Write, Agent, Task',
  '---',
  '',
  '# Clean Mac',
  '',
  'Free disk space.',
].join('\n');
