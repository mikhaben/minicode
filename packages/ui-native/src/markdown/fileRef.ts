import { fileIconName, filePreviewKind, parseFileReferenceLocation, type FilePreviewLocation } from '@minicode/core';

export const FILE_ICON_NAMES: ReadonlySet<string> = new Set([
  'c', 'console', 'cpp', 'css', 'database', 'docker', 'document', 'git', 'go', 'html', 'image', 'java', 'javascript', 'json', 'kotlin', 'lock', 'markdown',
  'nodejs', 'pdf', 'pnpm', 'python', 'react', 'react_ts', 'readme', 'ruby', 'rust', 'svg', 'swift', 'table', 'toml', 'tsconfig', 'typescript', 'yaml',
]);

export function fileIcon(name: string): string { return fileIconName(name, FILE_ICON_NAMES); }

const EXTRA_FILE_EXTS = new Set([
  'txt', 'log', 'xml', 'env', 'ini', 'cfg', 'conf', 'cjs', 'mts', 'cts', 'scss', 'sass', 'less',
  'vue', 'svelte', 'astro', 'zig', 'lua', 'nix', 'graphql', 'proto', 'rst', 'tex', 'csv', 'tsv',
  'rtf', 'bin', 'dat', 'out', 'pem', 'crt', 'key',
]);

const PATH_REQUIRED_EXTS = new Set([
  'db', 'app', 'so', 'img', 'pkg', 'doc', 'env', 'log', 'key', 'out', 'cfg', 'conf', 'ini', 'bin', 'dat',
]);

const SIMPLE_FILE_REF = /^(?:[\w@.~/-]+\.[A-Za-z0-9]{1,8}|(?:[\w@.~/-]+\/)?(?:dockerfile|\.gitignore|readme|makefile|license|gemfile))$/i;
const SHELL_DISALLOWED = /[;|&><$=`"'\n\r]/;
const SPACE_PATH_PREFIX = /^(?:\/|~\/|\.\.?\/)/;
const EXTENSIONLESS_TAIL = /^(?:dockerfile|\.gitignore|readme|makefile|license|gemfile)$/i;

function extensionOf(name: string): string {
  const tail = name.split('/').pop() ?? name;
  const dot = tail.lastIndexOf('.');
  return dot > 0 && dot < tail.length - 1 ? tail.slice(dot + 1).toLowerCase() : '';
}

function isRecognizedFileName(name: string): boolean {
  const ext = extensionOf(name);
  if (!name.includes('/') && ext && PATH_REQUIRED_EXTS.has(ext)) return false;
  if (fileIcon(name) !== 'document') return true;
  if (filePreviewKind(name) !== 'text') return true;
  if (ext && EXTRA_FILE_EXTS.has(ext)) return true;
  const tail = name.split('/').pop() ?? name;
  if (EXTENSIONLESS_TAIL.test(tail)) return true;
  if ((name.startsWith('/') || name.startsWith('~/')) && name.split('/').filter(Boolean).length >= 2) {
    return ext.length >= 1 && ext.length <= 8;
  }
  return false;
}

export function fileRefLocation(text: string): { path: string; location?: FilePreviewLocation } | undefined {
  const trimmed = text.trim();
  if (!trimmed || SHELL_DISALLOWED.test(trimmed)) return undefined;
  const parsed = parseFileReferenceLocation(trimmed);
  const unescaped = parsed.path.replace(/\\ /g, ' ');
  if (!unescaped || unescaped.endsWith('/')) return undefined;
  if (SIMPLE_FILE_REF.test(unescaped)) {
    return isRecognizedFileName(unescaped) ? { path: unescaped, ...(parsed.location ? { location: parsed.location } : {}) } : undefined;
  }
  if (!unescaped.includes('/') || !/\s/.test(unescaped)) return undefined;
  const segments = unescaped.split('/').filter(Boolean);
  if (segments.length < 2) return undefined;
  if (segments.some(segment => segment.startsWith('--') || /^-[A-Za-z]\b/.test(segment))) return undefined;
  const hasPathPrefix = SPACE_PATH_PREFIX.test(unescaped);
  const tail = segments[segments.length - 1]!;
  const hasFileTail = /\.[A-Za-z0-9]{1,8}$/.test(tail) || EXTENSIONLESS_TAIL.test(tail);
  if (!hasFileTail) return undefined;
  if (!hasPathPrefix && !isRecognizedFileName(unescaped)) return undefined;
  if (hasPathPrefix && !isRecognizedFileName(unescaped)) return undefined;
  return { path: unescaped, ...(parsed.location ? { location: parsed.location } : {}) };
}

export function fileRef(text: string): string | undefined {
  return fileRefLocation(text)?.path;
}
