import { Directory, File, Paths } from 'expo-file-system';
import type { PreviewMediaStorage, PreviewMediaWriter } from '@minicode/core';

const FILE_PREVIEW_DISK_BUDGET_BYTES = 256 * 1024 * 1024;
export const FILE_PREVIEW_MIN_FREE_DISK_BYTES = 64 * 1024 * 1024;
const FILE_PREVIEW_TEMP_MAX_AGE_MS = 6 * 60 * 60 * 1000;

const SAFE_EXTENSION = /^[a-z0-9]{1,8}$/;
const PREVIEW_FOLDER = 'file-previews';

const activeParts = new Map<string, number>();
const activeCommitted = new Map<string, number>();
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

function fileExistsSafely(uri: string): boolean {
  try {
    return new File(uri).exists;
  } catch {
    return false;
  }
}

function activeBytes(excludePartUri?: string): number {
  let total = 0;
  for (const [uri, bytes] of [...activeCommitted]) {
    if (!fileExistsSafely(uri)) {
      activeCommitted.delete(uri);
      continue;
    }
    total += bytes;
  }
  for (const [uri, bytes] of [...activeParts]) {
    if (!fileExistsSafely(uri)) {
      activeParts.delete(uri);
      continue;
    }
    if (uri !== excludePartUri) total += bytes;
  }
  return total;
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
  reserveBytes?: number;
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
  const reserveBytes = Math.max(0, options?.reserveBytes ?? 0);
  const evictable: { file: File; size: number; modified: number }[] = [];
  let protectedBytes = reserveBytes;
  let inactiveBytes = 0;
  try {
    for (const [uri, bytes] of [...activeParts]) {
      if (!fileExistsSafely(uri)) {
        activeParts.delete(uri);
        continue;
      }
      protectedBytes += bytes;
    }
    for (const child of root.list()) {
      if (!(child instanceof Directory)) {
        if (child instanceof File && !activeParts.has(child.uri) && !activeCommitted.has(child.uri)) removeSafely(child);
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
        if (activeCommitted.has(item.uri)) {
          protectedBytes += Math.max(size, activeCommitted.get(item.uri) ?? 0);
          continue;
        }
        const modified = info.modificationTime ?? 0;
        if (!options || (modified > 0 && now - modified > maxAgeMs)) {
          removeSafely(item);
          continue;
        }
        inactiveBytes += size;
        evictable.push({ file: item, size, modified });
      }
    }
    let total = protectedBytes + inactiveBytes;
    if (total <= budgetBytes) return;
    evictable.sort((a, b) => a.modified - b.modified || a.file.uri.localeCompare(b.file.uri));
    for (const entry of evictable) {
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
    const dir = machineDirectory(environmentId);
    for (const uri of [...activeCommitted.keys()]) if (uri.startsWith(dir.uri)) activeCommitted.delete(uri);
    for (const uri of [...activeParts.keys()]) if (uri.startsWith(dir.uri)) activeParts.delete(uri);
    removeSafely(dir);
  } catch {
  }
}

export function createNativePreviewMediaStorage(options?: {
  budgetBytes?: number;
  minFreeBytes?: number;
  maxAgeMs?: number;
  availableBytes?: () => number | undefined;
}): PreviewMediaStorage {
  const budgetBytes = options?.budgetBytes ?? FILE_PREVIEW_DISK_BUDGET_BYTES;

  const ensureBudget = (neededForWriter: number, excludePartUri?: string) => {
    sweepPreviewMedia({
      budgetBytes,
      ...(options?.maxAgeMs !== undefined ? { maxAgeMs: options.maxAgeMs } : {}),
      reserveBytes: neededForWriter,
    });
    const projected = activeBytes(excludePartUri) + neededForWriter;
    if (projected > budgetBytes) {
      throw new Error(
        `Temporary preview storage budget exceeded. preview_disk_budget_bytes=${budgetBytes}, asked for ${projected}.`,
      );
    }
  };

  return {
    checkFreeSpace(requiredBytes) {
      checkPreviewFreeSpace(requiredBytes, {
        ...(options?.availableBytes ? { availableBytes: options.availableBytes() } : {}),
        ...(options?.minFreeBytes !== undefined ? { minFreeBytes: options.minFreeBytes } : {}),
      });
    },
    sweepExpired() {
      sweepPreviewMedia({
        budgetBytes,
        ...(options?.maxAgeMs !== undefined ? { maxAgeMs: options.maxAgeMs } : {}),
      });
    },
    createTempFile({ environmentId, extension, maxBytes, expectedBytes }): PreviewMediaWriter {
      const initialReserve = Math.max(0, expectedBytes ?? 0);
      ensureBudget(initialReserve);
      const dir = machineDirectory(environmentId);
      dir.create({ intermediates: true, idempotent: true });
      const base = `${Date.now().toString(36)}-${(++nextId).toString(36)}`;
      const ext = safeExtension(extension);
      const finalFile = new File(dir, `${base}.${ext}`);
      const partFile = new File(dir, `${base}.${ext}.part`);
      activeParts.set(partFile.uri, initialReserve);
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
          const nextWritten = written + chunkBytes;
          if (nextWritten > maxBytes) {
            closed = true;
            cleanupPart();
            throw new Error(`Preview file exceeded limit. preview_temp_bytes=${maxBytes}, asked for ${nextWritten}`);
          }
          const nextReserve = Math.max(initialReserve, nextWritten);
          try {
            ensureBudget(nextReserve, partFile.uri);
            partFile.write(chunk, { encoding: 'base64', append: true });
            written = nextWritten;
            activeParts.set(partFile.uri, nextReserve);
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
            const finalBytes = partFile.exists ? partFile.size : written;
            ensureBudget(finalBytes, partFile.uri);
            partFile.moveSync(finalFile, { overwrite: true });
            activeParts.delete(partFile.uri);
            activeCommitted.set(finalFile.uri, finalBytes);
            sweepPreviewMedia({
              budgetBytes,
              ...(options?.maxAgeMs !== undefined ? { maxAgeMs: options.maxAgeMs } : {}),
            });
            return finalFile.uri;
          } catch (error) {
            cleanupPart();
            removeSafely(finalFile);
            activeCommitted.delete(finalFile.uri);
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
      activeCommitted.delete(uri);
      if (typeof Directory !== 'function') return;
      try {
        if (!uri.startsWith(previewRoot().uri)) return;
        removeSafely(new File(uri));
      } catch {
      }
    },
  };
}
