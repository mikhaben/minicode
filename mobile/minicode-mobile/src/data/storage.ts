import { Directory, File, Paths } from 'expo-file-system';

/**
 * The pickers' copies (expo-document-picker `DocumentPickerModule.swift`, expo-image-picker
 * `MediaHandler.swift`): `Caches/DocumentPicker/<UUID>.<ext>` and `Caches/ImagePicker/<UUID>.<ext>`.
 * The image picker writes straight into `Caches` when the caches path ends with a slash, so a
 * UUID-named file there counts too.
 */
const PICKER_FOLDERS = ['DocumentPicker', 'ImagePicker'];
const PICKER_ROOT_FILE = /^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}\.[A-Za-z0-9]{1,8}$/i;

function pickedFiles(): File[] {
  const files: File[] = [];
  try {
    for (const name of PICKER_FOLDERS) {
      const folder = new Directory(Paths.cache, name);
      if (folder.exists) for (const entry of folder.list()) if (entry instanceof File) files.push(entry);
    }
    for (const entry of Paths.cache.list()) if (entry instanceof File && PICKER_ROOT_FILE.test(entry.name)) files.push(entry);
  } catch { /* an unreadable folder counts as empty */ }
  return files;
}

/**
 * Deletes every picker copy at launch: drafts live in memory only, so none holds one. The
 * originals in Photos and Files are never touched.
 */
export function prunePickedFiles(): void {
  for (const file of pickedFiles()) {
    try { file.delete(); } catch { /* the next launch tries again */ }
  }
}
