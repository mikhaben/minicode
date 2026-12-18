import { act, render, screen } from '@testing-library/react-native';
import { updatePrefs } from '../data/prefs';
import { ChatBackground } from './ChatBackground';
import { serveMachines } from '../testing/machines';

// Appearance follows each project's machine; these render without one.
beforeEach(() => serveMachines({}));

const project = { cwd: '/Users/demo/code/minicode', machine: 'mock-local' };
const tree = () => JSON.stringify(screen.toJSON());

// D55. Defect: a layer drawn for "none", or a photo background without a photo.
test('none, and a photo kind without a photo, draw nothing', async () => {
  await render(<ChatBackground project={project} />);
  expect(screen.toJSON()).toBeNull();
  await act(async () => { updatePrefs({ chatBackground: { kind: 'photo', strength: 30 } }); });
  expect(screen.toJSON()).toBeNull();
});

// D55. Defect: the strength not applied as the layer's opacity (22% default, saved range 5-60).
test('the mascot pattern is one pattern at the saved strength', async () => {
  await render(<ChatBackground project={project} />);
  await act(async () => { updatePrefs({ chatBackground: { kind: 'mascots', strength: 22 } }); });
  expect(tree()).toContain('"opacity":0.22');
  expect(tree().match(/RNSVGPattern/g)).toHaveLength(1);
  expect(screen.queryByTestId('chat-background-photo', { includeHiddenElements: true })).not.toBeOnTheScreen();
  await act(async () => { updatePrefs({ chatBackground: { kind: 'mascots', strength: 60 } }); });
  expect(tree()).toContain('"opacity":0.6');
});

// D55. Defect: the photo drawn from some other uri, or at full strength.
test('a photo is one image from its saved uri at the saved strength', async () => {
  await render(<ChatBackground project={project} />);
  await act(async () => { updatePrefs({ chatBackground: { kind: 'photo', strength: 35, photo: 'file:///fake/Documents/chat-background-1.jpg' } }); });
  const photo = screen.getByTestId('chat-background-photo', { includeHiddenElements: true });
  expect(photo.props.source).toEqual({ uri: 'file:///fake/Documents/chat-background-1.jpg' });
  expect(photo).toHaveStyle({ opacity: 0.35 });
});
