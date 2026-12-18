import { expect, test } from 'vitest';
import { parseFrontmatter, skillDocument, unreadHeaderMarkdown } from './skillDocument';

// Shaped like the owner's agent-setup: a folded description whose last line sits on the closing
// `---`, which plain markdown turned into one big setext heading.
const AGENT_SETUP = [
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
const CLEAN_MAC = [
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


// Defects: the folded description kept its line breaks or indent, the comment read as a key, the
// name repeated as a tag, `allowed-tools` left as one tag, or a body that lost its first heading.
test('agent-setup and clean-mac read as a description and tags over the body', () => {
  expect(skillDocument(AGENT_SETUP)).toEqual({
    header: { description: "Set up or repair a project's coding-agent files: shared skills and harness symlinks, AGENTS.md versus Claude-only instructions.", tags: [] },
    body: '\n# Agent setup\n\nMake the harnesses agree.',
  });
  expect(skillDocument(CLEAN_MAC)).toEqual({
    header: { description: 'Find and safely reclaim disk space on macOS. Use when the user asks to clean their Mac.', tags: ['model: sonnet', 'effort: medium', 'Bash', 'Read', 'Write', 'Agent', 'Task'] },
    body: '\n# Clean Mac\n\nFree disk space.',
  });
});

// Defects: a block scalar folded as the other style, its blank line lost, or its chomping indicator
// shown as text.
test('folded and literal descriptions follow YAML: `>` joins lines, `|` keeps them', () => {
  expect(parseFrontmatter('description: >\n  one\n  two\n\n  three\n')).toEqual([{ key: 'description', value: 'one two\nthree' }]);
  expect(parseFrontmatter('description: |-\n  first line\n    indented\n  # not a comment\n')).toEqual([{ key: 'description', value: 'first line\n  indented\n# not a comment' }]);
  expect(parseFrontmatter('description: Runs on\n  over two lines\n')).toEqual([{ key: 'description', value: 'Runs on over two lines' }]);
});

// Defects: a list form not read, a tool spec cut at its inner comma, quotes or comments kept in the
// value, nested keys lost.
test('lists, quoted scalars, comments and one level of nested keys', () => {
  expect(parseFrontmatter([
    'allowed-tools:',
    '  - Read',
    "  - 'Bash(git status:*)'",
    'tools: [Grep, "Glob"]',
    'disallowed-tools: Bash(git add:*, git commit:*), Write',
    'tags:',
    '- mac',
    '- disk # a comment',
    'model: "opus" # the best one',
    "license: 'Apache 2.0'",
    'version: 1.2',
    'metadata:',
    '  author: Robin',
    '  short-description: Cleans disks',
  ].join('\n'))).toEqual([
    { key: 'allowed-tools', value: ['Read', 'Bash(git status:*)'] },
    { key: 'tools', value: ['Grep', 'Glob'] },
    { key: 'disallowed-tools', value: ['Bash(git add:*, git commit:*)', 'Write'] },
    { key: 'tags', value: ['mac', 'disk'] },
    { key: 'model', value: 'opus' },
    { key: 'license', value: 'Apache 2.0' },
    { key: 'version', value: '1.2' },
    { key: 'author', value: 'Robin' },
    { key: 'short-description', value: 'Cleans disks' },
  ]);
  // The Agent Skills spec writes `allowed-tools` space-separated.
  expect(parseFrontmatter('allowed-tools: Read Grep Bash(npm run test)')).toEqual([{ key: 'allowed-tools', value: ['Read', 'Grep', 'Bash(npm run test)'] }]);
  expect(skillDocument('---\nname: x\nlicense: MIT\ndisallowed-tools: [Write]\nuser-invocable: false\n---\nBody').header).toEqual({ description: '', tags: ['license: MIT', 'disallowed-tools: Write', 'user-invocable: false'] });
});

// Defects: a file without frontmatter loses its first lines, or an unfinished block swallows the body.
test('a file without frontmatter, or with an unclosed block, is all body', () => {
  expect(skillDocument('# Title\n\nText')).toEqual({ header: undefined, body: '# Title\n\nText' });
  expect(skillDocument('---\nname: x\n# Title')).toEqual({ header: undefined, body: '---\nname: x\n# Title' });
});

// Defect: YAML this does not read comes out as a half-right header instead of the block as written.
test('a block this cannot read is kept as written', () => {
  for (const block of ['description: "never closed', 'just a line', '{ name: x }', 'meta:\n  deep:\n    key: x', 'meta:\n  - a\n  b: c']) {
    expect(skillDocument(`---\n${block}\n---\nBody`)).toEqual({ header: { source: block }, body: 'Body' });
  }
});

// Defect: a backtick run inside the block closes the fence early, so the rest of the header renders as markdown.
test('an unread header becomes a yaml block whose fence outruns its backticks', () => {
  expect(unreadHeaderMarkdown('a: 1', 'Body')).toBe('```yaml\na: 1\n```\n\nBody');
  expect(unreadHeaderMarkdown('a: ````x', 'Body')).toBe('`````yaml\na: ````x\n`````\n\nBody');
});
