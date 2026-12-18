import * as DocumentPicker from "expo-document-picker";
import * as ImagePicker from "expo-image-picker";
import { createNativePickers, requiredFileSize } from "@minicode/platform-native";
import type { Attachment } from "@minicode/minibot/demo";
import { attachmentMime, fallbackAttachmentName } from "./mime";

export type PickSource = "camera" | "photos" | "files";
export type Picked = Attachment & { size: number };
export { CAMERA_DENIED } from "@minicode/platform-native";
export const pickFrom = createNativePickers({
  documents: DocumentPicker, images: ImagePicker, mime: attachmentMime, fallbackName: fallbackAttachmentName, size: requiredFileSize,
});
