import * as ImagePicker from 'expo-image-picker';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { chooseBackgroundPhoto } from './chatBackground';
import { loadPrefsSync, prefsSnapshot, updatePrefs } from './prefs';

// A failed save toasts, and the toast's own timer must not outlive the test.
jest.useFakeTimers();
const picker = jest.mocked(ImagePicker.launchImageLibraryAsync);
const cache = (name: string) => `${fakeFileSystem.roots.cache}ImagePicker/${name}`;
const documents = () => fakeFileSystem.files().filter(uri => uri.startsWith(fakeFileSystem.roots.document) && uri.includes('chat-background-'));
function pick(name: string, text = name) {
  fakeFileSystem.writeText(cache(name), text);
  picker.mockResolvedValueOnce({ canceled: false, assets: [{ uri: cache(name), width: 1, height: 1 }] } as ImagePicker.ImagePickerResult);
}
beforeEach(() => { loadPrefsSync(); picker.mockClear(); });

// D08. Defect: the background points at the picker's cache file, which the system may clear.
test('a picked photo is copied into the documents folder and becomes the background', async () => {
  updatePrefs({ chatBackground: { kind: 'mascots', strength: 40 } });
  pick('IMG_1.jpg', 'pixels');
  expect(await chooseBackgroundPhoto()).toBe(true);
  const [copy] = documents();
  expect(copy).toMatch(/\/chat-background-[0-9a-f-]+\.jpg$/);
  expect(fakeFileSystem.readText(copy)).toBe('pixels');
  expect(fakeFileSystem.readText(cache('IMG_1.jpg'))).toBe('pixels');
  expect(prefsSnapshot().prefs.chatBackground).toEqual({ kind: 'photo', strength: 40, photo: copy });
  expect(loadPrefsSync().chatBackground.photo).toBe(copy);
});

// Defect: replacing the photo leaves the old copy in the documents folder for good.
test('choosing another photo deletes the previous copy', async () => {
  pick('IMG_1.jpg', 'one');
  await chooseBackgroundPhoto();
  const [first] = documents();
  pick('IMG_2.png', 'two');
  await chooseBackgroundPhoto();
  expect(documents()).toHaveLength(1);
  expect(documents()[0]).not.toBe(first);
  expect(documents()[0]).toMatch(/\.png$/);
  expect(prefsSnapshot().prefs.chatBackground.photo).toBe(documents()[0]);
});

// Defect: a cancelled picker changes the background, or a failed save keeps an unreferenced copy.
test('a cancelled picker changes nothing and a failed save keeps no orphan copy', async () => {
  expect(await chooseBackgroundPhoto()).toBe(false);
  expect(prefsSnapshot().prefs.chatBackground.kind).toBe('none');
  expect(documents()).toEqual([]);
  pick('IMG_3.jpg');
  fakeFileSystem.fail('write', { uri: /prefs-/ });
  expect(await chooseBackgroundPhoto()).toBe(false);
  expect(documents()).toEqual([]);
  expect(prefsSnapshot().prefs.chatBackground.kind).toBe('none');
  expect(prefsSnapshot().error).toMatch(/Couldn't save settings/);
});
