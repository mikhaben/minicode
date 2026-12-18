import { processColor, StyleSheet, Text } from 'react-native';
import { act, fireEvent, render, screen } from '@testing-library/react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { projectMascot } from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';
import { MotionProvider } from '../motion/MotionProvider';
import { font, size } from '../theme/type';
import { GroupLabel } from './GroupLabel';
import { ProjectMark } from './ProjectMark';
import { StatusDot } from './StatusDot';
import { toast, ToastHost } from './Toast';
import { PageHeader } from './PageHeader';
import { Row } from './Row';
import { ScopeLabel } from './ScopeLabel';

// Home rows announce their state by these labels (task 3.2). Defects: a status mapped to the wrong
// label, or an idle row keeping an empty dot's room, which holds its time off the right edge.
test('status dots carry the session state as their label, and idle has no dot', async () => {
  await render(<MotionProvider>{(['needs', 'failed', 'unseen', 'working', 'idle'] as const).map(status => <StatusDot key={status} status={status} />)}</MotionProvider>);
  for (const label of ['Needs you', 'Failed', 'Finished, not opened', 'Working']) expect(screen.getByLabelText(label)).toBeOnTheScreen();
  expect(screen.queryByLabelText('Idle')).not.toBeOnTheScreen();
});

test('every status mark is a dot in its status ink', async () => {
  await render(<MotionProvider>{(['needs', 'failed', 'unseen', 'working', 'sending', 'background'] as const).map(status => <StatusDot key={status} status={status} />)}</MotionProvider>);
  const theme = deriveTheme(DEFAULT_APPEARANCE);
  const inks = { needs: theme.needs, failed: theme.failed, unseen: theme.done, working: theme.working, sending: theme.working, background: theme.working } as const;
  for (const [status, ink] of Object.entries(inks)) expect(screen.getByTestId(`${status}-dot`)).toHaveStyle({ backgroundColor: ink });
});

test('plain and picker page subtitles share the session metadata size', async () => {
  await render(<MotionProvider>
    <PageHeader title="Monitor" subtitle="Demo monitor" />
    <PageHeader title="Notes" subtitle={<ScopeLabel name="All projects" machineKey="mock-local" machineName="Demo" chevron />} />
  </MotionProvider>);
  for (const label of ['Demo monitor', 'All projects']) expect(screen.getByText(label)).toHaveStyle({ fontSize: 13 });
});

// Root D16, D18 and the desktop's project identities (`resolve_project_appearance`). Defects: a
// project without an identity still draws its saved or hashed mascot, the mark ignores the mascot
// and color saved on its machine, or an icon identity draws another glyph or ink than the desktop's.
test("a project's mark follows the identity, mascot, icon and color saved on its machine", async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  serveDemo(source);
  const dump = await source.call('projects.open', { cwd: '/Users/demo/code/Dump' });
  // The project list reaches the mark on the next frame, which runs as a timeout here.
  const frame = () => act(async () => { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 20)); });
  await render(<MotionProvider><ProjectMark project={{ cwd: dump.cwd, machine: MOCK_MACHINE }} size={16} /></MotionProvider>);
  await frame();
  const rest = () => screen.queryByTestId('mascot-rest', { includeHiddenElements: true })?.props;
  await source.call('projects.update', { projectId: dump.id, mascot: 'ghost', customColor: '#fbbf24' });
  await frame();
  expect(rest()).toBeUndefined();
  await source.call('projects.update', { projectId: dump.id, identity: 'mascot' });
  await frame();
  expect(rest()).toMatchObject({ d: projectMascot('Dump', 'ghost').restPath, fill: { payload: processColor('#fbbf24') } });
  await source.call('projects.update', { projectId: dump.id, identity: 'icon', icon: 'flask' });
  await frame();
  expect(rest()).toBeUndefined();
  const icon = screen.getByTestId('project-icon:flask', { includeHiddenElements: true });
  expect(icon.children[0]).toHaveProp('color', '#fbbf24');
  await source.call('projects.update', { projectId: dump.id, identity: 'logo' });
  await frame();
  expect(screen.queryByTestId('project-icon:flask', { includeHiddenElements: true })).not.toBeOnTheScreen();
  expect(rest()).toBeUndefined();
});

// Mockup policy (app.js:709-711). Defects: a toast that never leaves, or Undo that leaves no time to tap.
test('a toast leaves after 1.7 s, or 3.5 s with Undo, and Undo runs once', async () => {
  jest.useFakeTimers();
  try {
    await render(<ToastHost />);
    await act(async () => { toast({ text: 'Reminder cleared' }); });
    expect(screen.getByText('Reminder cleared')).toBeOnTheScreen();
    await act(async () => { jest.advanceTimersByTime(1700); });
    expect(screen.queryByText('Reminder cleared')).not.toBeOnTheScreen();
    const undo = jest.fn();
    await act(async () => { toast({ text: 'Archived', undo }); });
    await act(async () => { jest.advanceTimersByTime(3400); });
    await fireEvent.press(screen.getByRole('button', { name: 'Undo' }));
    expect(undo).toHaveBeenCalledTimes(1);
    expect(screen.queryByText('Archived')).not.toBeOnTheScreen();
  } finally { jest.useRealTimers(); }
});

// Owner (2026-10-13): one group label across Settings. Defects: a label out of the label color, an
// icon out of proportion with the text, or the trailing action dropped. Its size is the Add login
// action's (AccountsPage.test).
test('a group label shows its value in the label color, its icon scaled to the text, and its action', async () => {
  await render(<MotionProvider>
    <GroupLabel value="Claude Code" icon={{ harness: 'claude' }} trailing={<Text>Add login</Text>} />
    <GroupLabel value="Skills" icon={{ glyph: 'sparkles' }} />
    <GroupLabel value="Demo" icon={{ machine: 'mock-local' }} />
  </MotionProvider>);
  const text = (name: string) => StyleSheet.flatten(screen.getByRole('header', { name }).props.style);
  const icon = (name: string) => screen.getByRole('header', { name }).parent!.queryAll(node => node.type === 'RNSVGSvgView')[0]!.props;
  for (const name of ['Claude Code', 'Skills', 'Demo']) expect(text(name).color).toBe(deriveTheme(DEFAULT_APPEARANCE).textTertiary);
  // A logo's SVG pads its glyph, so it scales as it does beside 13 pt metadata; a glyph's or machine icon's box is the text's size.
  expect(icon('Claude Code').width / text('Claude Code').fontSize).toBeCloseTo(size.metaLogo / font.meta);
  for (const name of ['Skills', 'Demo']) expect(icon(name).width).toBe(text(name).fontSize);
  expect(screen.getByRole('header', { name: 'Claude Code' }).parent!.children.at(-1)).toBe(screen.getByText('Add login'));
});

// D113. Defect: a long value, such as an address or a device name, keeps its whole width, so the
// title beside it shrinks to nothing and the value runs past the row instead of ending in an ellipsis.
test('a long row value ends in an ellipsis before it crowds out the title', async () => {
  await render(<Row title="Connection" value="studio-mac.tailnet-0123456789abcdef.ts.net" chevron onPress={() => {}} />);
  const value = screen.getByText(/tailnet/);
  expect(value.props.numberOfLines).toBe(1);
  expect(value).toHaveStyle({ flexShrink: 1, maxWidth: '60%' });
  expect(screen.getByText('Connection').props.numberOfLines).toBe(1);
});
