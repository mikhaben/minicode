import { fireEvent, render, screen } from '@testing-library/react-native';
import { UnsentCommands } from './MachineControls';

// D80, mobile-app D32. Defects: a retry while the last one is in flight, or its failure not shown.
test('unsent commands retry by id, wait for the running retry and show its error', async () => {
  const retried = jest.fn();
  const entry = { commandId: 'cmd-1', method: 'sessions.send' as const, state: 'uncertain' as const };
  const view = await render(<UnsentCommands online entries={[{ ...entry, pending: false }]} onRetry={retried} />);
  expect(screen.getByRole('header', { name: 'Unsent commands' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Retry sessions.send' }));
  expect(retried).toHaveBeenCalledWith('cmd-1');
  await view.rerender(<UnsentCommands online entries={[{ ...entry, pending: true }]} onRetry={retried} />);
  expect(screen.getByRole('button', { name: 'Retry sessions.send' })).toBeDisabled();
  await view.rerender(<UnsentCommands online entries={[{ ...entry, pending: false, retryError: 'Retry refused' }]} onRetry={retried} />);
  expect(screen.getByRole('alert')).toHaveTextContent('Retry refused');
  await view.rerender(<UnsentCommands online entries={[]} onRetry={retried} />);
  expect(screen.queryByRole('header', { name: 'Unsent commands' })).not.toBeOnTheScreen();
});

// Lane B rule: a control that would send to an unreachable machine is disabled. Defect: Retry
// fires at a machine that cannot answer and only fails afterwards.
test('unsent commands wait for their machine before they can be retried', async () => {
  const retried = jest.fn();
  await render(<UnsentCommands online={false} entries={[{ commandId: 'cmd-1', method: 'sessions.send', state: 'uncertain', pending: false }]} onRetry={retried} />);
  expect(screen.getByRole('button', { name: 'Retry sessions.send' })).toBeDisabled();
});
