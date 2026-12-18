import { act, fireEvent, render } from '@testing-library/react-native';
import { createSyntheticRuntime } from '../app/source.synthetic';
import { colors } from '../theme/tokens';
import { LiveApp } from './LiveApp';
import { approvalRequest } from '@minicode/core';
import { RuntimeContext } from './runtime';
import { Requests } from './Requests';

beforeEach(() => jest.useFakeTimers());
afterEach(() => jest.useRealTimers());

test('a root approval draws the literal command supplied by the daemon', async () => {
  const runtime = await createSyntheticRuntime('agent-status-question');
  const command = "find /work -name '*.md' -delete";
  const request = approvalRequest({ id: 'a', role: 'tool', title: 'Find *.md', preview: { kind: 'shell', command }, approval: { requestId: 'a' } }, 'run', '/work')!;
  const view = await render(<RuntimeContext.Provider value={runtime}><Requests target={{ environmentId: 'synthetic', sessionId: 's' }} request={request} enabled /></RuntimeContext.Provider>);
  expect(view.getByText(command)).toBeOnTheScreen();
  await view.unmount(); runtime.dispose();
});

test('live question choices use Night request colors for unselected and selected answers', async () => {
  const runtime = await createSyntheticRuntime('agent-status-question');
  const view = await render(<LiveApp runtime={runtime} />);
  try {
    await act(async () => jest.advanceTimersByTime(1000));
    expect(view.getByRole('button', { name: 'Unit tests' })).toHaveStyle({ backgroundColor: colors.ask2 });
    expect(view.getByRole('button', { name: 'Continue' })).toBeDisabled();
    await fireEvent.press(view.getByRole('button', { name: 'Unit tests' }));
    expect(view.getByRole('button', { name: 'Unit tests', selected: true })).toHaveStyle({ backgroundColor: colors.askInk });
    expect(view.getByText('Unit tests')).toHaveStyle({ color: colors.ask });
    expect(view.getByRole('button', { name: 'Continue' })).toBeEnabled();
  } finally {
    await view.unmount();
  }
});
