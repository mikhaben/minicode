import * as DocumentPicker from 'expo-document-picker';
import * as ImagePicker from 'expo-image-picker';
import { isSkippedAttachmentName } from '@minicode/core';
import { createNativePickers } from '@minicode/platform-native';

export type { Picked, PickSource } from '@minicode/platform-native';
export const pickFrom = createNativePickers({ documents: DocumentPicker, images: ImagePicker, includeFile: name => !isSkippedAttachmentName(name) });
