import 'expo';
import '../../app/runtime';
import { StyleSheet, type StyleProp, type TextStyle } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import type { HostDataSource, SubscriptionHandlers } from '@minicode/host';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import type { SkillList } from '@minicode/protocol';
import App from '../../../App';
import { navigationRef } from '../../app/AppNavigator';
import { loadPrefsSync } from '../../data/prefs';
import { disposeMachineData } from '../../data/sourceData';
import { presentedSheets } from '@minicode/modals/testing';
import { presentSheets, settle } from '../../testing/home';
import { MOCK_MACHINE, serveMachines } from '../../testing/machines';
import { expectInlineCodePill } from '../../testing/markdown';
import { AGENT_SETUP, CLEAN_MAC } from '../../testing/skills';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(() => { disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

type Call = { method: string; params: unknown; env?: string };
function recorded(source: ReturnType<typeof createMockHost>, calls: Call[], listing?: SkillList, files: Record<string, string> = {}): HostDataSource {
  return Object.create(source, {
    call: { value: ((method, params, options) => {
      calls.push({ method, params, env: options?.env });
      const path = method === 'files.readText' ? (params as { path: string }).path : undefined;
      if (path !== undefined && files[path] !== undefined) return Promise.resolve({ content: files[path] });
      return source.call(method, params, options);
    }) as HostDataSource['call'] },
    ...(listing ? { subscribe: { value: ((topic, params, handlers, options) => {
      if (topic !== 'skills') return source.subscribe(topic, params, handlers, options);
      (handlers as unknown as SubscriptionHandlers<'skills'>).snapshot(listing, '1');
      return { close() {}, restart() {}, input() {} };
    }) as HostDataSource['subscribe'] } } : {}),
  }) as HostDataSource;
}

// Owner ruling (2026-10-13): the phone shows the picked machine's
// global ones (backend 541159f3 reports home skills as `user`). Defects: another machine's list, a
// project's skill listed as global, or a switch or any other control that changes the machine.
// Owner ruling (2026-10-13): a badge per CLI that loads a skill. Defects: badges missing, in
// another order than the apps' one, drawn unlike the Accounts CLI badges, or a source badge.
test("lists the picked machine's global skills, each with its CLIs' badges, with nothing to switch", async () => {
  const scheduler = createManualScheduler();
  const calls: Call[] = [];
  const home = '/Users/demo';
  const listing: SkillList = { truncated: false, skills: [
    { name: 'agent-setup', description: 'Set up coding-agent files.', path: `${home}/.agents/skills/agent-setup/SKILL.md`, scope: 'user', harnesses: ['codex', 'opencode', 'pi'] },
    { name: 'blueprint', description: 'Plan builds.', path: `${home}/.claude/skills/blueprint/SKILL.md`, scope: 'user', harnesses: ['claude', 'opencode'] },
    { name: 'design', description: 'Match the design.', path: `${home}/src/app/.agents/skills/design/SKILL.md`, scope: 'project', harnesses: ['codex', 'opencode', 'pi'] },
  ] };
  const demo = createMockHost({ scenario: 'demo', scheduler });
  const gateway = createMockHost({ scenario: 'demo', scheduler, environmentId: 'gateway' });
  serveMachines({ [MOCK_MACHINE]: recorded(demo, calls), gateway: recorded(gateway, calls, listing) }, { [MOCK_MACHINE]: 'Demo', gateway: 'Gateway' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'skills' }); });
  await settle(scheduler);
  expect(screen.getByText('review')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Skills, machine Demo' }));
  await presentSheets();
  await fireEvent.press(screen.getByRole('radio', { name: 'Gateway' }));
  await settle(scheduler);
  const row = (name: RegExp) => within(screen.getByRole('button', { name }));
  expect(row(/^agent-setup/).getAllByText(/^(claude|codex|opencode|pi)$/).map(node => node.props.children)).toEqual(['codex', 'opencode', 'pi']);
  expect(row(/^blueprint/).getAllByText(/^(claude|codex|opencode|pi)$/).map(node => node.props.children)).toEqual(['claude', 'opencode']);
  expect(screen.getByRole('button', { name: 'blueprint, claude, opencode' })).toBeOnTheScreen();
  expect(StyleSheet.flatten(screen.getAllByText('opencode')[0]!.props.style as StyleProp<TextStyle>)).toMatchObject({ fontSize: 11, height: 18, borderRadius: 4 });
  expect(screen.queryByText(/agents|Personal/)).not.toBeOnTheScreen();
  expect(screen.queryByText('design')).not.toBeOnTheScreen();
  expect(screen.queryByText('review')).not.toBeOnTheScreen();
  expect(screen.queryByRole('switch')).not.toBeOnTheScreen();
  expect(calls.filter(call => call.method === 'settings.set')).toEqual([]);
});

/** Opens Settings › Skills with one skill whose SKILL.md is `file`, then its sheet; returns the files read. */
async function openSkill(file: string) {
  const scheduler = createManualScheduler();
  const calls: Call[] = [];
  const path = '/Users/demo/.agents/skills/agent-setup/SKILL.md';
  const listing: SkillList = { truncated: false, skills: [{ name: 'agent-setup', description: 'From the list.', path, scope: 'user', harnesses: ['codex', 'opencode', 'pi'] }] };
  serveMachines({ [MOCK_MACHINE]: recorded(createMockHost({ scenario: 'demo', scheduler }), calls, listing, { [path]: file }) }, { [MOCK_MACHINE]: 'Demo' });
  await render(<App />);
  await settle(scheduler);
  await act(async () => { (navigationRef.navigate as (name: string, params: object) => void)('SettingsPage', { page: 'skills' }); });
  await settle(scheduler);
  await fireEvent.press(screen.getByRole('button', { name: /^agent-setup/ }));
  await presentSheets();
  await settle(scheduler);
  return calls.filter(call => call.method === 'files.readText').map(call => [(call.params as { path: string }).path, call.env]);
}
/** The sheet's texts in render order, from its title on, nested text joined. */
type Node = { children: readonly (Node | string)[] };
const textOf = (node: Node | string): string => typeof node === 'string' ? node : node.children.map(textOf).join('');
function sheetTexts(): string[] {
  const all = (screen.queryAllByText(/./) as unknown as Node[]).map(textOf);
  return all.slice(all.lastIndexOf('agent-setup'));
}
const flat = (node: { props: { style?: unknown } }) => StyleSheet.flatten(node.props.style as StyleProp<TextStyle>) ?? {};

// Owner (2026-10-13): "Skills have a standard layout. Render this header specially, with tags,
// only in the skills view." Defects: the frontmatter's lines as a setext heading (agent-setup) or a
// comment as an h1 (clean-mac); the name repeated under the title; the description styled apart
// from body text; keys as text instead of tags; another file read, or more than one.
test.each([['agent-setup', AGENT_SETUP, []], ['clean-mac', CLEAN_MAC, ['model: sonnet', 'effort: medium', 'Bash', 'Read', 'Write', 'Agent', 'Task']]] as const)(
  'the %s-shaped SKILL.md opens as its description, its tags, then its body', async (_, file, tags) => {
    expect(await openSkill(file)).toEqual([['/Users/demo/.agents/skills/agent-setup/SKILL.md', MOCK_MACHINE]]);
    const description = file === AGENT_SETUP
      ? "Set up or repair a project's coding-agent files: shared skills and harness symlinks, AGENTS.md versus Claude-only instructions."
      : 'Find and safely reclaim disk space on macOS. Use when the user asks to clean their Mac.';
    const heading = file === AGENT_SETUP ? 'Agent setup' : 'Clean Mac';
    // The title, the description, each tag, then the body's own heading.
    expect(sheetTexts().slice(0, 3 + tags.length)).toEqual(['agent-setup', description, ...tags, heading]);
    expect(flat(screen.getByText(description).parent!)).toMatchObject({ fontSize: 16, lineHeight: 25 });
    for (const tag of tags) expect(flat(screen.getByText(tag))).toMatchObject({ fontSize: 11, height: 18, borderRadius: 4 });
    expect(screen.getAllByRole('header').map(node => textOf(node as unknown as Node))).toEqual(['Skills', 'agent-setup', heading]);
    expect(screen.queryByText(/name:|description:|Claude Code|---/)).not.toBeOnTheScreen();
  });

// Defects: a file without frontmatter losing its first lines to a header, or a block this can't
// read shown as garbled markdown instead of as written.
test('a SKILL.md without frontmatter is all body; one this cannot read shows its block as code', async () => {
  await openSkill('# Plain skill\n\nRun `git status` first.');
  expect(sheetTexts().slice(0, 2)).toEqual(['agent-setup', 'Plain skill']);
  expectInlineCodePill('git status');
  await act(async () => { disposeMachineData(); });
  await openSkill('---\nname: broken\ndescription: "never closed\n---\n# Body');
  const block = screen.getByTestId('code-block');
  expect(within(block).getByText('yaml')).toBeOnTheScreen();
  expect(within(block).getByText(/description: "never closed/)).toBeOnTheScreen();
  expect(screen.getByRole('header', { name: 'Body' })).toBeOnTheScreen();
});

// Owner (2026-10-14): a skill opens full screen. Defect: its sheet stops at the 88% snap, with the
// list still showing above it.
test('a skill opens as a full-height sheet', async () => {
  await openSkill('# Plain skill');
  expect((presentedSheets().at(-1)!.props as { snapPoints?: unknown }).snapPoints).toEqual(['100%']);
});
