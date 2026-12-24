export type FakeFsOp = 'read' | 'write' | 'create' | 'delete' | 'move' | 'list';
export type FakeFsEntry = { op: FakeFsOp; uri: string; to?: string };
type Fault = { op: FakeFsOp; uri?: string | RegExp; times: number; torn?: boolean };
type Target = { uri: string };

const DOCUMENT = 'file:///fake/Documents/';
const CACHE = 'file:///fake/Library/Caches/';

const files = new Map<string, Uint8Array>();
const dirs = new Set<string>();
const log: FakeFsEntry[] = [];
let faults: Fault[] = [];
let freeDiskSpace = 1024 * 1024 * 1024;
const encoder = new TextEncoder();

function decodeUtf8(bytes: Uint8Array): string {
  let out = '';
  for (let i = 0; i < bytes.length;) {
    const b0 = bytes[i++]!;
    if (b0 < 0x80) { out += String.fromCharCode(b0); continue; }
    if ((b0 & 0xe0) === 0xc0 && i < bytes.length) {
      out += String.fromCharCode(((b0 & 0x1f) << 6) | (bytes[i++]! & 0x3f));
      continue;
    }
    if ((b0 & 0xf0) === 0xe0 && i + 1 < bytes.length) {
      out += String.fromCharCode(((b0 & 0x0f) << 12) | ((bytes[i++]! & 0x3f) << 6) | (bytes[i++]! & 0x3f));
      continue;
    }
    if ((b0 & 0xf8) === 0xf0 && i + 2 < bytes.length) {
      const code = ((b0 & 0x07) << 18) | ((bytes[i++]! & 0x3f) << 12) | ((bytes[i++]! & 0x3f) << 6) | (bytes[i++]! & 0x3f);
      const value = code - 0x10000;
      out += String.fromCharCode(0xd800 + (value >> 10), 0xdc00 + (value & 0x3ff));
      continue;
    }
    out += '\ufffd';
  }
  return out;
}

const withSlash = (uri: string) => uri.endsWith('/') ? uri : `${uri}/`;
const withoutSlash = (uri: string) => uri.replace(/\/+$/, '');
const parentOf = (uri: string) => { const bare = withoutSlash(uri); return bare.slice(0, bare.lastIndexOf('/') + 1); };
const baseName = (uri: string) => { const bare = withoutSlash(uri); return bare.slice(bare.lastIndexOf('/') + 1); };
function join(...parts: (string | Target)[]) {
  const strings = parts.map(part => typeof part === 'string' ? part : part.uri).filter(part => part.length > 0);
  const trailing = strings[strings.length - 1]!.endsWith('/');
  const [first, ...rest] = strings;
  const joined = [withoutSlash(first!), ...rest.map(part => part.replace(/^\/+|\/+$/g, ''))].filter(Boolean).join('/');
  return trailing ? withSlash(joined) : joined;
}
function enter(op: FakeFsOp, uri: string, to?: string): Fault | undefined {
  log.push(to === undefined ? { op, uri } : { op, uri, to });
  const index = faults.findIndex(fault => fault.op === op && (fault.uri === undefined || (typeof fault.uri === 'string' ? fault.uri === uri : fault.uri.test(uri))));
  if (index < 0) return undefined;
  const fault = faults[index]!;
  if (--fault.times <= 0) faults.splice(index, 1);
  if (fault.torn && op === 'write') return fault;
  throw new Error(`Fake file system ${op} failure: ${uri}`);
}
function requireParent(uri: string) {
  if (!dirs.has(parentOf(uri))) throw new Error(`Parent directory does not exist: ${parentOf(uri)}`);
}
function readBytes(uri: string) {
  enter('read', uri);
  const bytes = files.get(uri);
  if (!bytes) throw new Error(`File does not exist: ${uri}`);
  return bytes;
}
function fromBase64(text: string): Uint8Array {
  return Uint8Array.from(atob(text), char => char.charCodeAt(0));
}
function makeDirectories(uri: string) {
  for (let current = withSlash(uri); !dirs.has(current); current = parentOf(current)) dirs.add(current);
}

export class File {
  #uri: string;
  constructor(...uris: (string | Target)[]) { this.#uri = join(...uris); }
  get uri() { return this.#uri; }
  get name() { return baseName(this.#uri); }
  get parentDirectory() { return new Directory(parentOf(this.#uri)); }
  get exists() { return files.has(this.#uri); }
  get size() { return readBytes(this.#uri).byteLength; }
  info() {
    const bytes = files.get(this.#uri);
    return bytes === undefined ? { exists: false, uri: this.#uri } : { exists: true, uri: this.#uri, size: bytes.byteLength };
  }
  textSync() { return decodeUtf8(readBytes(this.#uri)); }
  bytesSync() { return readBytes(this.#uri).slice(); }
  open() {
    const uri = this.#uri;
    readBytes(uri);
    let offset = 0;
    return {
      readBytes(length: number) { const chunk = readBytes(uri).slice(offset, offset + length); offset += chunk.length; return chunk; },
      close() {},
    };
  }
  create(options: { intermediates?: boolean; overwrite?: boolean } = {}) {
    enter('create', this.#uri);
    if (files.has(this.#uri) && !options.overwrite) throw new Error(`File already exists: ${this.#uri}`);
    if (options.intermediates) makeDirectories(parentOf(this.#uri));
    requireParent(this.#uri);
    files.set(this.#uri, new Uint8Array());
  }
  write(content: string | Uint8Array, options: { encoding?: 'utf8' | 'base64'; append?: boolean } = {}) {
    const torn = enter('write', this.#uri);
    requireParent(this.#uri);
    const next = typeof content === 'string'
      ? options.encoding === 'base64' ? fromBase64(content) : encoder.encode(content)
      : content.slice();
    if (torn) {
      files.set(this.#uri, next.slice(0, Math.floor(next.byteLength / 2)));
      throw new Error(`Fake file system write torn: ${this.#uri}`);
    }
    const previous = options.append ? files.get(this.#uri) : undefined;
    if (!previous) { files.set(this.#uri, next); return; }
    const joined = new Uint8Array(previous.byteLength + next.byteLength);
    joined.set(previous);
    joined.set(next, previous.byteLength);
    files.set(this.#uri, joined);
  }
  delete() {
    enter('delete', this.#uri);
    if (!files.delete(this.#uri)) throw new Error(`Unable to delete, path does not exist: ${this.#uri}`);
  }
  moveSync(destination: Target, options: { overwrite?: boolean } = {}) {
    const to = destination.uri;
    if (!files.has(this.#uri)) throw new Error(`File does not exist: ${this.#uri}`);
    requireParent(to);
    if (files.has(to) && !options.overwrite) throw new Error(`Destination already exists: ${to}`);
    files.delete(to);
    enter('move', this.#uri, to);
    files.set(to, files.get(this.#uri)!);
    files.delete(this.#uri);
    this.#uri = to;
  }
}

export class Directory {
  readonly uri: string;
  constructor(...uris: (string | Target)[]) { this.uri = withSlash(join(...uris)); }
  get name() { return baseName(this.uri); }
  get exists() { return dirs.has(this.uri); }
  create(options: { intermediates?: boolean; idempotent?: boolean } = {}) {
    enter('create', this.uri);
    if (dirs.has(this.uri)) { if (options.idempotent) return; throw new Error(`Directory already exists: ${this.uri}`); }
    if (options.intermediates) { makeDirectories(this.uri); return; }
    requireParent(this.uri);
    dirs.add(this.uri);
  }
  delete() {
    enter('delete', this.uri);
    if (!dirs.has(this.uri)) throw new Error(`Unable to delete, path does not exist: ${this.uri}`);
    for (const dir of [...dirs]) if (dir.startsWith(this.uri)) dirs.delete(dir);
    for (const file of [...files.keys()]) if (file.startsWith(this.uri)) files.delete(file);
  }
  list(): (File | Directory)[] {
    enter('list', this.uri);
    if (!dirs.has(this.uri)) throw new Error(`Directory does not exist: ${this.uri}`);
    return [
      ...[...dirs].sort().filter(dir => dir !== this.uri && parentOf(dir) === this.uri).map(dir => new Directory(dir)),
      ...[...files.keys()].sort().filter(file => parentOf(file) === this.uri).map(file => new File(file)),
    ];
  }
}

export const Paths = {
  get document() { return new Directory(DOCUMENT); },
  get cache() { return new Directory(CACHE); },
  get availableDiskSpace() { return freeDiskSpace; },
};

export const expoFileSystemModule = { File, Directory, Paths };

export const fakeFileSystem = {
  roots: { document: DOCUMENT, cache: CACHE },
  reset() {
    files.clear(); dirs.clear(); log.length = 0; faults = [];
    freeDiskSpace = 1024 * 1024 * 1024;
    dirs.add('file:///');
    makeDirectories(DOCUMENT); makeDirectories(CACHE);
  },
  setFreeDiskSpace(bytes: number) { freeDiskSpace = bytes; },
  fail(op: FakeFsOp, options: { uri?: string | RegExp; times?: number; torn?: boolean } = {}) {
    faults.push({ op, uri: options.uri, times: options.times ?? 1, torn: options.torn });
  },
  operations(): readonly FakeFsEntry[] { return [...log]; },
  writeText(uri: string, text: string) { makeDirectories(parentOf(uri)); files.set(uri, encoder.encode(text)); },
  readText(uri: string): string | undefined { const bytes = files.get(uri); return bytes && decodeUtf8(bytes); },
  files(): string[] { return [...files.keys()].sort(); },
};
fakeFileSystem.reset();
