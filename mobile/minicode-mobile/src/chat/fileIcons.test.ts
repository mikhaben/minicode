import { FILE_ICON_NAMES, fileIcon } from '@minicode/ui-native';
import { FILE_ICONS, fileIconSvg } from './fileIcons';

// D16: the 33 curated icons and core's lookup. Defect: an icon name the set does not ship.
test('file icons resolve through the curated set', () => {
  expect(Object.keys(FILE_ICONS)).toHaveLength(33);
  expect(new Set(Object.keys(FILE_ICONS))).toEqual(FILE_ICON_NAMES);
  expect(fileIcon('src/App.tsx')).toBe('react_ts');
  expect(fileIcon('package.json')).toBe('nodejs');
  expect(fileIcon('notes.unknown')).toBe('document');
  expect(fileIconSvg('main.rs')).toMatch(/^<svg /);
});
