import { encodeBase64 } from "../../base64";
import { wire } from "../../wire";

export const image = wire("BlobReadResult", { data: encodeBase64([]), name: "sidebar.png", mimeType: "image/png", offset: 0, size: 0 });
export const blobs = {};
