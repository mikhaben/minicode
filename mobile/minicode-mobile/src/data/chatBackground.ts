import { File, Paths } from 'expo-file-system';
import * as ImagePicker from 'expo-image-picker';
import { errorMessage } from '../app/types';
import { toast } from '../ui/Toast';
import { prefsSnapshot } from './prefs';
import { savePrefs } from './savePrefs';


/** The chat background's strength range in percent (mockup `ap-o`: min 5, max 60). */
export const BACKGROUND_STRENGTH = { min: 5, max: 60 } as const;

function remove(uri: string | undefined) {
  if (!uri) return;
  try { const file = new File(uri); if (file.exists) file.delete(); } catch { /* an orphaned copy costs only its size */ }
}

/**
 * Lets the user pick a photo, copies it into the documents folder under a new name (the picker's
 * file lives in a cache the system clears), and makes it the chat background. The copy that was
 * there before is deleted once the new one is saved; a failed save deletes the new copy instead.
 * Resolves false when the picker was cancelled or the photo could not be kept.
 */
export async function chooseBackgroundPhoto(): Promise<boolean> {
  let asset: ImagePicker.ImagePickerAsset | undefined;
  try {
    const picked = await ImagePicker.launchImageLibraryAsync({ mediaTypes: ['images'], allowsEditing: false });
    asset = picked.canceled ? undefined : picked.assets[0];
  } catch (error) { toast({ text: `Couldn't open your photos: ${errorMessage(error)}` }); return false; }
  if (!asset) return false;
  const copy = new File(Paths.document, `chat-background-${crypto.randomUUID()}${Paths.extname(asset.uri) || '.jpg'}`);
  try { new File(asset.uri).copy(copy); } catch (error) { toast({ text: `Couldn't keep the photo: ${errorMessage(error)}` }); return false; }
  const previous = prefsSnapshot().prefs.chatBackground.photo;
  if (!savePrefs(prefs => ({ chatBackground: { kind: 'photo', strength: prefs.chatBackground.strength, photo: copy.uri } }))) { remove(copy.uri); return false; }
  remove(previous);
  return true;
}
