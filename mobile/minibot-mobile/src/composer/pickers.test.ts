import * as ImagePicker from 'expo-image-picker';
import { File } from 'expo-file-system';
import { pickFrom } from './pickers';

afterEach(() => { jest.clearAllMocks(); jest.mocked(File).mockReset(); });

test('J9.4 missing photo size is read from its cached file before sending', async () => {
  const photo = { uri: 'file:///synthetic/photo0.png', fileName: 'photo0.png', mimeType: 'image/png' };
  jest.mocked(ImagePicker.launchImageLibraryAsync).mockResolvedValueOnce({ canceled: false, assets: [photo] } as never);
  jest.mocked(File).mockImplementationOnce(() => ({ exists: true, size: 1234 }) as File);
  await expect(pickFrom('photos')).resolves.toEqual([{ uri: photo.uri, name: 'photo0.png', mimeType: 'image/png', size: 1234 }]);
  expect(File).toHaveBeenCalledWith(photo.uri);
});

test('J9.4 an unreadable size names the file and returns none of its batch', async () => {
  jest.mocked(ImagePicker.launchImageLibraryAsync).mockResolvedValueOnce({ canceled: false, assets: [
    { uri: 'file:///synthetic/photo0.png', fileName: 'photo0.png', mimeType: 'image/png', fileSize: 24 },
    { uri: 'file:///synthetic/photo1.png', fileName: 'photo1.png', mimeType: 'image/png' },
  ] } as never);
  jest.mocked(File).mockImplementationOnce(() => { throw new Error('Unreadable metadata'); });
  await expect(pickFrom('photos')).rejects.toThrow("Couldn't read the size of photo1.png. Pick the file again.");
});
