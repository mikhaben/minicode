import { Directory, File, Paths } from 'expo-file-system';
import { fakeFileSystem } from './fakeFileSystem';

test('expo-file-system resolves to the fake, and a move with overwrite deletes the destination before moving', () => {
  const target = new File(Paths.document, 'prefs.json');
  const temp = new File(Paths.document, 'prefs.json.tmp');
  target.write('old');
  temp.write('new');
  fakeFileSystem.fail('move', { uri: temp.uri });
  expect(() => temp.moveSync(target, { overwrite: true })).toThrow('Fake file system move failure');
  expect(target.exists).toBe(false);
  expect(temp.textSync()).toBe('new');
  const tempUri = temp.uri;
  temp.moveSync(target, { overwrite: true });
  expect(target.textSync()).toBe('new');
  expect(new File(tempUri).exists).toBe(false);
  expect(temp.uri).toBe(target.uri);
});

test('writes need an existing parent directory; base64 and append round-trip', async () => {
  const blob = new File(Paths.cache, 'blobs', 'a.part');
  expect(() => blob.write('x')).toThrow('Parent directory does not exist');
  new Directory(Paths.cache, 'blobs').create({ intermediates: true, idempotent: true });
  blob.write(btoa('hello '), { encoding: 'base64' });
  blob.write(btoa('world'), { encoding: 'base64', append: true });
  expect(await blob.text()).toBe('hello world');
  expect(new Directory(Paths.cache, 'blobs').list().map(entry => entry.name)).toEqual(['a.part']);
  expect(fakeFileSystem.operations().filter(entry => entry.op === 'write')).toHaveLength(3);
});
