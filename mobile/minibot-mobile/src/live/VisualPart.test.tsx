import { StyleSheet } from 'react-native';
import { fireEvent, render } from '@testing-library/react-native';
import { palettes } from '@minicode/minibot';
import { Visual } from '@minicode/ui-native';
import type { VisualBlock } from '@minicode/protocol';
import { visualLook } from './VisualPart';

const block: VisualBlock = { id: 'week', title: 'Budgets', revision: 1, blocks: [{ kind: 'meters', meters: [{ label: 'Groceries', value: 182, max: 250, color: 'blue' }] }] };

test.each([['dark', '#60a5fa', 14], ['light', '#2563eb', 14]] as const)('MiniBot %s draws a named colour in the shade for its ground, in its own radius and faces', async (theme, blue, radius) => {
  const look = visualLook(palettes[theme]);
  expect(look).toMatchObject({ radius, ground: palettes[theme].surface, fonts: { mono: { fontFamily: 'IBMPlexMono-Regular' } } });
  const view = await render(<Visual block={block} look={look} />);
  await fireEvent(view.getByTestId('visual-week'), 'layout', { nativeEvent: { layout: { width: 361, height: 0, x: 0, y: 0 } } });
  expect(StyleSheet.flatten(view.getByTestId('visual-meter-fill').props.style).backgroundColor).toBe(blue);
  expect(StyleSheet.flatten(view.getByText('Groceries').props.style).fontFamily).toBe('Inter-Regular');
});
