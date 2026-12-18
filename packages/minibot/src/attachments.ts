// Minicode daemon limits and warning formats: packages/core/src/uploads.ts.
export const MAX_ATTACHMENTS = 20;
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;
export function attachmentLimitWarning(added: number, picked: number, total: number, requested: number) {
  return `Attached ${added} of ${picked} new files (${total} total); attachments=20, asked for ${requested}.`;
}
export function attachmentSizeError(picked: number, size: number, name: string) {
  return `Attached 0 of ${picked} files; blob_upload_bytes=20971520, asked for ${size} (${name}).`;
}
