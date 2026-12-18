import type * as DocumentPicker from 'expo-document-picker';
import type * as ImagePicker from 'expo-image-picker';
import { attachmentMime, fallbackAttachmentName } from '@minicode/core';

export type Picked = { uri: string; name: string; mimeType: string; size?: number };
export type PickSource = 'camera' | 'photos' | 'files';
export const CAMERA_DENIED = 'Allow camera access in Settings';
type PickerOptions = {
  documents: Pick<typeof DocumentPicker, 'getDocumentAsync'>;
  images: Pick<typeof ImagePicker, 'requestCameraPermissionsAsync' | 'launchCameraAsync' | 'launchImageLibraryAsync'>;
  includeFile?: (name: string) => boolean;
  mime?: typeof attachmentMime;
  fallbackName?: typeof fallbackAttachmentName;
  size?: (uri: string, name: string, reported: number | null | undefined) => number;
};
export function createNativePickers(options: PickerOptions & { size: NonNullable<PickerOptions['size']> }): (source: PickSource) => Promise<Required<Picked>[]>;
export function createNativePickers(options: PickerOptions): (source: PickSource) => Promise<Picked[]>;
export function createNativePickers(options: PickerOptions) {
  function picked(uri: string, name: string | null | undefined, reported: string | null | undefined, size: number | null | undefined): Picked {
    const given = name?.trim() || decodeURIComponent(uri.split('/').pop() ?? '');
    const mimeType = (options.mime ?? attachmentMime)(given, reported), filename = given || (options.fallbackName ?? fallbackAttachmentName)(mimeType);
    const bytes = options.size ? options.size(uri, filename, size) : size ?? undefined;
    return { uri, name: filename, mimeType, ...(bytes === undefined ? {} : { size: bytes }) };
  }
  return async (source: PickSource) => {
    if (source === 'files') {
      const result = await options.documents.getDocumentAsync({ multiple: true, copyToCacheDirectory: true });
      return result.canceled ? [] : result.assets.filter(asset => options.includeFile?.(asset.name) !== false).map(asset => picked(asset.uri, asset.name, asset.mimeType, asset.size));
    }
    if (source === 'camera' && !(await options.images.requestCameraPermissionsAsync()).granted) throw new Error(CAMERA_DENIED);
    const result = source === 'camera'
      ? await options.images.launchCameraAsync({ mediaTypes: ['images'] })
      : await options.images.launchImageLibraryAsync({ mediaTypes: ['images'], allowsMultipleSelection: true });
    return result.canceled ? [] : result.assets.map(asset => picked(asset.uri, asset.fileName, asset.mimeType, asset.fileSize));
  };
}
