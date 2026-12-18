import { imageBytes } from "../../sessionFixtures";
import { encodeBase64 } from "../../base64";
import { wire } from "../../wire";

export const image = wire("BlobReadResult", { data: encodeBase64(imageBytes), name: "sidebar.png", mimeType: "image/png", offset: imageBytes.length, size: imageBytes.length });
export const blobs = { "00000000-0000-4000-8000-000000000001": { bytes: imageBytes, name: image.name, mimeType: image.mimeType } };
