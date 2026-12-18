import type { ComponentProps } from 'react';
import { render } from '@testing-library/react-native';
import { createPreviewData } from '@minicode/minibot/demo';
import { Cards } from './Cards';
import { useRuntime } from './runtime';

jest.mock('./Chrome', () => ({ useMini: () => ({ ref: null }) }));
jest.mock('./runtime', () => ({ useRuntime: jest.fn() }));

test.each([undefined, createPreviewData('populated')])('usage keeps its other stats without a runs-out prediction (%s)', async preview => {
  jest.mocked(useRuntime).mockReturnValue({ preview } as ReturnType<typeof useRuntime>);
  const props = { route: { params: { card: 'usage' } }, navigation: { goBack: jest.fn(), navigate: jest.fn() } } as unknown as ComponentProps<typeof Cards>;
  const view = await render(<Cards {...props} />);
  expect(view.queryByText('Runs out')).toBeNull();
  expect(view.getByText('Heaviest day')).toBeOnTheScreen();
  expect(view.getByText('Codex')).toBeOnTheScreen();
});
