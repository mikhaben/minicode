import { Directory, File, Paths } from 'expo-file-system';
import type { PreviewMediaStorage, PreviewMediaWriter } from '@minicode/core';

const FILE_PREVIEW_DISK_BUDGET_BYTES = 256 * 1024 * 1024;
export const FILE_PREVIEW_MIN_FREE_DISK_BYTES = 64 * 1024 * 1024;
const FILE_PREVIEW_TEMP_MAX_AGE_MS = 6 * 60 * 60 * 1000;

const SAFE_EXTENSION = /^[a-z0-9]{1,8}$/;
const PREVIEW_FOLDER = 'file-previews';

const activeParts = new Set<string>();
let nextId = 0;

function hashMachine(environmentId: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < environmentId.length; index++) {
    hash ^= environmentId.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, '0');
}

function safeExtension(extension: string): string {
  const cleaned = extension.replace(/^\.+/, '').toLowerCase();
  return SAFE_EXTENSION.test(cleaned) ? cleaned : 'bin';
}

function removeSafely(target: File | Directory) {
  try {
    if (target.exists) target.delete();
  } catch {
  }
}

function previewRoot(): Directory {
  return new Directory(Paths.cache, PREVIEW_FOLDER);
}

function machineDirectory(environmentId: string): Directory {
  return new Directory(previewRoot(), hashMachine(environmentId));
}

function availableDiskBytes(): number | undefined {
  try {
    const value = (Paths as { availableDiskSpace?: unknown }).availableDiskSpace;
    return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
  } catch {
    return undefined;
  }
}

function checkPreviewFreeSpace(
  requiredBytes: number,
  options?: { availableBytes?: number; minFreeBytes?: number },
): void {
  const available = options?.availableBytes ?? availableDiskBytes();
  if (available === undefined) return;
  const minFree = options?.minFreeBytes ?? FILE_PREVIEW_MIN_FREE_DISK_BYTES;
  const needed = Math.max(0, requiredBytes) + minFree;
  if (available < needed) {
    throw new Error(
      `Not enough free storage to load this preview. preview_free_disk_bytes=${needed}, available ${available} (asked for ${requiredBytes}).`,
    );
  }
}

export function sweepPreviewMedia(options?: {
  now?: number;
  maxAgeMs?: number;
  budgetBytes?: number;
}): void {
  if (typeof Directory !== 'function') return;
  let root: Directory;
  try {
    root = previewRoot();
    if (!root.exists) return;
  } catch {
    return;
  }
  const now = options?.now ?? Date.now();
  const maxAgeMs = options?.maxAgeMs ?? FILE_PREVIEW_TEMP_MAX_AGE_MS;
  const budgetBytes = options?.budgetBytes ?? FILE_PREVIEW_DISK_BUDGET_BYTES;
  const entries: { file: File; size: number; modified: number }[] = [];
  let total = 0;
  try {
    for (const child of root.list()) {
      if (!(child instanceof Directory)) {
        if (child instanceof File && !activeParts.has(child.uri)) removeSafely(child);
        continue;
      }
      for (const item of child.list()) {
        if (!(item instanceof File)) continue;
        if (item.name.endsWith('.part')) {
          if (!activeParts.has(item.uri)) removeSafely(item);
          continue;
        }
        const info = item.info();
        const size = info.size ?? 0;
        const modified = info.modificationTime ?? 0;
        if (modified > 0 && now - modified > maxAgeMs) {
          removeSafely(item);
          continue;
        }
        total += size;
        entries.push({ file: item, size, modified });
      }
    }
    if (total <= budgetBytes) return;
    entries.sort((a, b) => a.modified - b.modified || a.file.uri.localeCompare(b.file.uri));
    for (const entry of entries) {
      if (total <= budgetBytes) break;
      removeSafely(entry.file);
      total -= entry.size;
    }
  } catch {
  }
}

export function purgeMachinePreviewMedia(environmentId: string): void {
  if (typeof Directory !== 'function') return;
  try {
    removeSafely(machineDirectory(environmentId));
  } catch {
  }
}

export function createNativePreviewMediaStorage(options?: {
  budgetBytes?: number;
  minFreeBytes?: number;
  maxAgeMs?: number;
  availableBytes?: () => number | undefined;
}): PreviewMediaStorage {
  return {
    checkFreeSpace(requiredBytes) {
      checkPreviewFreeSpace(requiredBytes, {
        ...(options?.availableBytes ? { availableBytes: options.availableBytes() } : {}),
        ...(options?.minFreeBytes !== undefined ? { minFreeBytes: options.minFreeBytes } : {}),
      });
    },
    sweepExpired() {
      sweepPreviewMedia({
        ...(options?.budgetBytes !== undefined ? { budgetBytes: options.budgetBytes } : {}),
        ...(options?.maxAgeMs !== undefined ? { maxAgeMs: options.maxAgeMs } : {}),
      });
    },
    createTempFile({ environmentId, extension, maxBytes }): PreviewMediaWriter {
      const dir = machineDirectory(environmentId);
      dir.create({ intermediates: true, idempotent: true });
      const base = `${Date.now().toString(36)}-${(++nextId).toString(36)}`;
      const ext = safeExtension(extension);
      const finalFile = new File(dir, `${base}.${ext}`);
      const partFile = new File(dir, `${base}.${ext}.part`);
      activeParts.add(partFile.uri);
      removeSafely(partFile);
      partFile.create();
      let written = 0;
      let closed = false;
      const cleanupPart = () => {
        activeParts.delete(partFile.uri);
        removeSafely(partFile);
      };
      return {
        uri: finalFile.uri,
        writeBase64(chunk) {
          if (closed) throw new Error('Preview writer is closed');
          const padding = chunk.endsWith('==') ? 2 : chunk.endsWith('=') ? 1 : 0;
          const chunkBytes = (chunk.length / 4) * 3 - padding;
          if (written + chunkBytes > maxBytes) {
            closed = true;
            cleanupPart();
            throw new Error(`Preview file exceeded limit. preview_temp_bytes=${maxBytes}, asked for ${written + chunkBytes}`);
          }
          try {
            partFile.write(chunk, { encoding: 'base64', append: true });
            written += chunkBytes;
          } catch (error) {
            closed = true;
            cleanupPart();
            throw error;
          }
        },
        bytesWritten() {
          try {
            return partFile.exists ? partFile.size : written;
          } catch {
            return written;
          }
        },
        commit() {
          if (closed) throw new Error('Preview writer is closed');
          closed = true;
          try {
            partFile.moveSync(finalFile, { overwrite: true });
            activeParts.delete(partFile.uri);
            sweepPreviewMedia({
              ...(options?.budgetBytes !== undefined ? { budgetBytes: options.budgetBytes } : {}),
              ...(options?.maxAgeMs !== undefined ? { maxAgeMs: options.maxAgeMs } : {}),
            });
            return finalFile.uri;
          } catch (error) {
            cleanupPart();
            removeSafely(finalFile);
            throw error;
          }
        },
        abort() {
          if (closed) return;
          closed = true;
          cleanupPart();
        },
      };
    },
    removeTempFile(uri) {
      if (!uri.startsWith(previewRoot().uri)) return;
      removeSafely(new File(uri));
    },
  };
}
