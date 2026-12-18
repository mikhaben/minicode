import 'expo';
import '../app/runtime';
import { act, fireEvent, screen, within } from '@testing-library/react-native';
import type { HostDataSource } from '@minicode/host';
import { disposeMachineData } from '../data/sourceData';
import { loadPrefsSync } from '../data/prefs';
import { launchChat, type ChatWorld } from '../testing/chatWorld';
import { presentSheets, settle } from '../testing/home';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { operatorTint } from '../chat/operatorTint';
import { closeSheet } from './sheetContext';

beforeEach(() => { jest.useFakeTimers(); loadPrefsSync(); });
afterEach(async () => { await act(async () => closeSheet()); disposeMachineData(); jest.runOnlyPendingTimers(); jest.useRealTimers(); });

/** Taps a button, then lets the sheet it opens present. */
async function tap(world: ChatWorld, name: string) {
  await fireEvent.press(screen.getByRole('button', { name }));
  await settle(world.scheduler);
  await presentSheets();
  await settle(world.scheduler);
}
const modes = (world: ChatWorld) => world.called('sessions.setAgentMode').map(call => call.params);

const labels = () => screen.getAllByRole('button').map(row => row.props.accessibilityLabel as string);

// D107. Defects: Attach misses Objective or Operator or puts them out of the owner's order, the
// commands sheet still offers Operator, Cancel turns it on, or the composer doesn't show it on.
test('Attach offers Operator, then Objective, after the pickers; Operator asks before it turns on and marks the field', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  await tap(world, 'Attach');
  expect(labels().filter(label => ['Camera', 'Photos', 'Files', 'Operator', 'Objective', 'Notes', 'Skills'].includes(label)))
    .toEqual(['Camera', 'Photos', 'Files', 'Operator', 'Objective', 'Notes', 'Skills']);
  await tap(world, 'Skills');
  expect(screen.getByText('Commands')).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Operator' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Objective' })).toBeNull();
  await act(async () => closeSheet());
  await settle(world.scheduler);

  await tap(world, 'Attach');
  await tap(world, 'Operator');
  expect(screen.getByText('Turn on Operator?')).toBeTruthy();
  expect(screen.getByText(/^Harden token refresh can then see every project and session on Demo/)).toBeTruthy();
  await tap(world, 'Cancel');
  expect(modes(world)).toEqual([]);
  expect(screen.queryByTestId('composer-operator')).toBeNull();

  await tap(world, 'Attach');
  await tap(world, 'Operator');
  await tap(world, 'Turn on');
  expect(modes(world)).toEqual([{ sessionId: 'agent-parent', mode: 'operator' }]);
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  expect(screen.getByTestId('composer-field')).toHaveStyle({ borderColor: operatorTint(deriveTheme(DEFAULT_APPEARANCE)).border });
});

// D107: turning Operator off asks too, from the same Attach row, which Operator's glyph in the field
// also opens. Defects: the glyph doesn't open Attach, the row doesn't show it on, off skips the
// question, or Cancel turns it off.
test('Operator turns off from Attach after a confirmation', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-operator', 'project-notes');
  await tap(world, 'Operator is on');
  await tap(world, 'Operator, on');
  expect(screen.getByText('Turn off Operator?')).toBeTruthy();
  await tap(world, 'Cancel');
  expect(modes(world)).toEqual([]);
  await tap(world, 'Attach');
  await tap(world, 'Operator, on');
  await tap(world, 'Turn off');
  expect(modes(world)).toEqual([{ sessionId: 'agent-operator', mode: 'orchestrate' }]);
  expect(screen.queryByLabelText('Operator is on')).toBeNull();
  expect(screen.getByTestId('composer-field')).not.toHaveStyle({ borderColor: operatorTint(deriveTheme(DEFAULT_APPEARANCE)).border });
});

// D237: a child refuses Operator. Defect: an agent's thread offers the Commands row.
test("an agent's thread offers no way to Operator", async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-token-fixer', 'project-atlas');
  await tap(world, 'Attach');
  expect(screen.queryByRole('button', { name: 'Operator' })).toBeNull();
  expect(screen.queryByLabelText('Operator is on')).toBeNull();
});

/** Holds each `sessions.setAgentMode` call, as the round trip to the machine does, until the returned `release`. */
function holdModeChanges(world: ChatWorld) {
  const call = world.host.call.bind(world.host);
  const held: (() => void)[] = [];
  jest.spyOn(world.host, 'call').mockImplementation(((method, params, options) => method === 'sessions.setAgentMode'
    ? new Promise((resolve, reject) => { held.push(() => { call(method, params, options).then(resolve, reject); }); })
    : call(method, params, options)) as HostDataSource['call']);
  return async () => {
    for (const send of held.splice(0)) send();
    await settle(world.scheduler);
  };
}
/** The composer band as drawn: whether the field shows Operator, and every line of text in the band. */
function band() {
  const texts = within(screen.getByTestId('composer-band')).queryAllByText(/./).map(node => [node.props.children].flat().join(''));
  return { operator: !!screen.queryByLabelText('Operator is on'), texts };
}

// Owner, 2026-10-14: turning Operator on or off flashed text over the composer. Defects: the mode
// change's round trip draws a status line in the composer band that the machine's answer removes,
// or the field's mode flips more than once on the way.
test('turning Operator on or off adds nothing to the composer band while the machine answers', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-parent', 'project-atlas');
  const release = holdModeChanges(world);
  const states = [band()];
  await tap(world, 'Attach');
  await tap(world, 'Operator');
  await tap(world, 'Turn on');
  states.push(band());
  await release();
  states.push(band());
  await tap(world, 'Operator is on');
  await tap(world, 'Operator, on');
  await tap(world, 'Turn off');
  states.push(band());
  await release();
  states.push(band());
  expect(modes(world)).toEqual([{ sessionId: 'agent-parent', mode: 'operator' }, { sessionId: 'agent-parent', mode: 'orchestrate' }]);
  const [calm] = states;
  expect(states).toEqual([calm, calm, { ...calm!, operator: true }, { ...calm!, operator: true }, calm]);
});

// D107 (owner, 2026-10-14: "the input glowing for a second in that special color when enabling").
// Defects: a chat that opens in Operator glows, a change made elsewhere glows, or the user's own
// toggle doesn't glow on or ease off.
test('the field glows as the user turns Operator on and eases as they turn it off; other changes just show', async () => {
  const world = await launchChat({}, { scenario: 'agents' });
  await world.openChat('agent-operator', 'project-notes');
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  expect(screen.queryByTestId('operator-glow')).toBeNull();
  await tap(world, 'Operator is on');
  await tap(world, 'Operator, on');
  await tap(world, 'Turn off');
  expect(screen.queryByLabelText('Operator is on')).toBeNull();
  expect(screen.getByTestId('operator-ease')).toBeTruthy();
  await tap(world, 'Attach');
  await tap(world, 'Operator');
  await tap(world, 'Turn on');
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  expect(screen.getByTestId('operator-glow')).toBeTruthy();

  await act(async () => { await world.source.call('sessions.setAgentMode', { sessionId: 'agent-operator', mode: 'orchestrate' }); });
  await settle(world.scheduler);
  await act(async () => { await world.source.call('sessions.setAgentMode', { sessionId: 'agent-operator', mode: 'operator' }); });
  await settle(world.scheduler);
  expect(screen.getByLabelText('Operator is on')).toBeTruthy();
  expect(screen.queryByTestId('operator-glow')).toBeNull();
  expect(screen.queryByTestId('operator-ease')).toBeNull();
});
