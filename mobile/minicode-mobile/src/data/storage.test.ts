import 'expo';
import '../app/runtime';
import { fakeFileSystem } from '../testing/fakeFileSystem';
import { prunePickedFiles } from './storage';

const CACHE = fakeFileSystem.roots.cache;
const UUID = '0F0E0D0C-1B2A-4C3D-8E9F-A0B1C2D3E4F5';

test('at launch every picker copy goes and nothing else', () => {
  fakeFileSystem.writeText(`${CACHE}DocumentPicker/${UUID}.pdf`, 'a');
  fakeFileSystem.writeText(`${CACHE}${UUID}.jpg`, 'b');
  fakeFileSystem.writeText(`${CACHE}home-0000aaaa.json`, '{}');
  prunePickedFiles();
  expect(fakeFileSystem.files()).toEqual([`${CACHE}home-0000aaaa.json`]);
});
