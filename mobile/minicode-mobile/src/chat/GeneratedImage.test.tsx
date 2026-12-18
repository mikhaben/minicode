import { StyleSheet } from 'react-native';
import { fireEvent, render, screen } from '@testing-library/react-native';
import { GeneratedImage } from './GeneratedImage';

// The blob file cache answers at once with a file, as it does for an image read before.
jest.mock('../data/blobCache', () => ({ useBlobImage: () => ({ state: 'ready', uri: 'file:///cache/blobs/rows.png', load: () => {} }) }));

const image = { blobId: '00000000-0000-4000-8000-0000000000aa', mimeType: 'image/png', name: 'rows.png', size: 70, alt: 'Row layout' };
const ratio = () => StyleSheet.flatten(screen.getByLabelText('Row layout').props.style).aspectRatio;

// Owner, 2026-10-13 (chat open glitch). Defect: an image shown again starts square and takes its
// shape only when it loads, so an open chat moves under it.
test('an image shown again starts at the shape it had when it loaded', async () => {
  const first = await render(<GeneratedImage machineKey="mock-local" image={image} />);
  expect(ratio()).toBe(1);
  await fireEvent(screen.getByLabelText('Row layout'), 'load', { nativeEvent: { source: { width: 600, height: 300 } } });
  expect(ratio()).toBe(2);
  await first.unmount();
  const again = await render(<GeneratedImage machineKey="mock-local" image={image} />);
  expect(ratio()).toBe(2);
  await again.unmount();
  // Blob ids are a machine's own.
  await render(<GeneratedImage machineKey="other-machine" image={image} />);
  expect(ratio()).toBe(1);
});
