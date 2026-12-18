import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { createNativePickers } from './pickers';

test('a refused camera never opens, Photos asks for no camera permission, and file policy remains app-owned', async () => {
  const documents = { getDocumentAsync: jest.fn(async () => ({ canceled: false, assets: [{ uri: 'synthetic:keep', name: 'keep.txt', size: 3 }, { uri: 'synthetic:skip', name: 'skip', size: 1 }] })) } as unknown as typeof DocumentPicker;
  const images = { requestCameraPermissionsAsync: jest.fn(async () => ({ granted: false })), launchCameraAsync: jest.fn(), launchImageLibraryAsync: jest.fn(async () => ({ canceled: true })) } as unknown as typeof ImagePicker;
  const pick = createNativePickers({ documents, images, includeFile: name => name !== 'skip' });
  await expect(pick('camera')).rejects.toThrow('Allow camera access in Settings'); expect(images.launchCameraAsync).not.toHaveBeenCalled();
  jest.mocked(images.requestCameraPermissionsAsync).mockClear(); await pick('photos'); expect(images.requestCameraPermissionsAsync).not.toHaveBeenCalled();
  expect(await pick('files')).toEqual([{ uri: 'synthetic:keep', name: 'keep.txt', mimeType: 'text/plain', size: 3 }]);
});
