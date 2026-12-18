import { fireEvent, render, screen } from '@testing-library/react-native';
import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { QueuedMessageSheet } from './QueuedMessageSheet';

test('offers neutral Steer and preserves the queued message actions', async () => {
  const resolve = jest.fn();
  await render(<QueuedMessageSheet machineKey="demo" text="Check navigation" clearable movable={false} mode="steer" data={undefined} resolve={resolve} />);
  expect(screen.getByText('Steer')).toHaveStyle({ color: deriveTheme(DEFAULT_APPEARANCE).text });
  expect(screen.queryByText('Force steer')).not.toBeOnTheScreen();
  for (const [label, action] of [['Steer', 'steer'], ['Edit', 'edit'], ['Remove', 'remove'], ['Clear queue', 'clear']]) {
    await fireEvent.press(screen.getByRole('button', { name: label }));
    expect(resolve).toHaveBeenLastCalledWith(action);
  }
});

test.each([
  ['queued', ['Edit', 'Remove']],
  ['held', []],
  ['force', ['Force steer']],
  ['stop', ['Move to front', 'Stop and send', 'Edit', 'Remove']],
  ['discard', ['Discard: Check navigation']],
  ['steering', []],
  ['sending', []],
] as const)('only valid queue actions appear for %s', async (mode, labels) => {
  await render(<QueuedMessageSheet machineKey="demo" text="Check navigation" clearable={false} movable={mode === 'stop'} mode={mode} data={undefined} resolve={jest.fn()} />);
  expect(screen.queryAllByRole('button').map(button => button.props.accessibilityLabel)).toEqual(labels);
});

