import { act, render, screen, within } from '@testing-library/react-native';
import { processColor } from 'react-native';
import { createManualScheduler, createMockHost } from '@minicode/host/mock';
import { MotionProvider } from '../motion/MotionProvider';
import { ChatHeader } from './ChatHeader';
import { projectAppearance } from '../data/appearance';
import { MOCK_MACHINE, serveDemo } from '../testing/machines';

test('the header keeps the project mascot opaque over a translucent tint and retains its status badge', async () => {
  const scheduler = createManualScheduler();
  const source = createMockHost({ scenario: 'demo', scheduler });
  scheduler.advance(0);
  serveDemo(source);
  const atlas = (await source.call('projects.list', {})).find(item => item.name === 'atlas-api')!;
  await source.call('projects.update', { projectId: atlas.id, identity: 'mascot' });
  const project = { cwd: atlas.cwd, machine: MOCK_MACHINE };
  const { color, mascot } = projectAppearance(atlas.cwd, { ...atlas, identity: 'mascot' });
  await render(<MotionProvider><ChatHeader title="Review atlas" projectName="atlas-api" project={project}
    machineKey="mock-local" machineName="Demo" needs working={false} menuDisabled={false} onDetails={() => {}} onMenu={() => {}} /></MotionProvider>);
  await act(async () => { for (let round = 0; round < 6; round++) { scheduler.advance(0); await new Promise(resolve => setTimeout(resolve, 0)); } });
  const identity = within(screen.getByRole('button', { name: 'Session details' }));
  const mark = identity.getByTestId('mascot-rest', { includeHiddenElements: true });
  expect(mark.props.d).toBe(mascot.restPath);
  expect(mark.props.fill).toMatchObject({ payload: processColor(color) });
  expect(identity.getByTestId('mascot-tint')).toHaveStyle({ backgroundColor: color, opacity: 0.16 });
  expect(identity.getByLabelText('Needs you')).toBeOnTheScreen();
  expect(identity.getByText('atlas-api')).toHaveStyle({ fontSize: 13 });
  expect(identity.getByText('Demo')).toHaveStyle({ fontSize: 13 });
});
