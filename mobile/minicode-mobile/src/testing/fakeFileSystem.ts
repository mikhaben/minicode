// In-memory stand-in for expo-file-system's `File`, `Directory` and `Paths`,
// installed for every test by jest.setup.ts. Semantics follow the installed
// iOS implementation (ios/FileSystemFile.swift, FileSystemDirectory.swift,
// FileSystemPath.swift): writes need an existing parent directory, and
// `move`/`copy` with `{overwrite: true}` delete the destination before moving,
// so a failure in between leaves neither file at the destination. String writes
// are not atomic (FileSystemFile.swift:92 `atomically: false`), so a write can
// be torn: interrupted after part of the new content replaced the old.

export type FakeFsOp = 'read' | 'write' | 'create' | 'delete' | 'move' | 'copy' | 'list';
export type FakeFsEntry = { op: FakeFsOp; uri: string; to?: string };
type Fault = { op: FakeFsOp; uri?: string | RegExp; times: number; error?: Error; torn?: boolean };
type Target = { uri: string };

const DOCUMENT = 'file:///fake/Documents/';
const CACHE = 'file:///fake/Library/Caches/';
const BUNDLE = 'file:///fake/Bundle/';

const files = new Map<string, Uint8Array>();
const dirs = new Set<string>();
const log: FakeFsEntry[] = [];
let faults: Fault[] = [];

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function withSlash(uri: string) { return uri.endsWith('/') ? uri : `${uri}/`; }
function withoutSlash(uri: string) { return uri.replace(/\/+$/, ''); }
function parentOf(uri: string) { const bare = withoutSlash(uri); return bare.slice(0, bare.lastIndexOf('/') + 1); }
function baseName(uri: string) { const bare = withoutSlash(uri); return bare.slice(bare.lastIndexOf('/') + 1); }
function join(...parts: (string | Target)[]) {
  const strings = parts.map(part => typeof part === 'string' ? part : part.uri).filter(part => part.length > 0);
  if (!strings.length) return '';
  const trailing = strings[strings.length - 1].endsWith('/');
  const [first, ...rest] = strings;
  const joined = [withoutSlash(first), ...rest.map(part => part.replace(/^\/+|\/+$/g, ''))].filter(Boolean).join('/');
  return trailing ? withSlash(joined) : joined;
}

function enter(op: FakeFsOp, uri: string, to?: string) {
  log.push(to === undefined ? { op, uri } : { op, uri, to });
  const index = faults.findIndex(fault => fault.op === op && (fault.uri === undefined
    || (typeof fault.uri === 'string' ? fault.uri === uri : fault.uri.test(uri))));
  if (index < 0) return;
  const fault = faults[index];
  fault.times -= 1;
  if (fault.times <= 0) faults.splice(index, 1);
  if (fault.torn && op === 'write') return fault;
  throw fault.error ?? new Error(`Fake file system ${op} failure: ${uri}`);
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
function toBase64(bytes: Uint8Array) {
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}
function fromBase64(text: string) { return Uint8Array.from(atob(text), char => char.charCodeAt(0)); }
function destinationOf(source: string, destination: Target) {
  return destination instanceof Directory ? destination.uri + baseName(source) : destination.uri;
}
function relocate(op: 'move' | 'copy', from: string, destination: Target, overwrite: boolean) {
  const to = destinationOf(from, destination);
  if (!files.has(from)) { enter(op, from, to); throw new Error(`File does not exist: ${from}`); }
  requireParent(to);
  if (files.has(to) && !overwrite) { enter(op, from, to); throw new Error(`Destination already exists: ${to}`); }
  if (overwrite && files.has(to)) files.delete(to);
  enter(op, from, to);
  files.set(to, files.get(from)!);
  if (op === 'move') files.delete(from);
  return to;
}

export class File {
  #uri: string;
  constructor(...uris: (string | Target)[]) {
    const uri = join(...uris);
    if (uri.endsWith('/')) throw new Error(`Tried to create a file with a directory path: ${uri}`);
    this.#uri = uri;
  }
  get uri() { return this.#uri; }
  get name() { return baseName(this.#uri); }
  get extension() { const name = this.name; const dot = name.lastIndexOf('.'); return dot > 0 ? name.slice(dot) : ''; }
  get parentDirectory() { return new Directory(parentOf(this.#uri)); }
  get exists() { return files.has(this.#uri); }
  get size() { return readBytes(this.#uri).length; }
  info() { const bytes = files.get(this.#uri); return bytes ? { exists: true, uri: this.#uri, size: bytes.length } : { exists: false, uri: this.#uri }; }
  textSync() { return decoder.decode(readBytes(this.#uri)); }
  async text() { return this.textSync(); }
  base64Sync() { return toBase64(readBytes(this.#uri)); }
  async base64() { return this.base64Sync(); }
  bytesSync() { return readBytes(this.#uri).slice(); }
  async bytes() { return this.bytesSync(); }
  /** A read handle like FileHandle: `readBytes` reads from `offset` and advances it. */
  open() {
    const uri = this.#uri;
    readBytes(uri);
    let closed = false;
    return {
      offset: 0 as number | null,
      get size() { return files.get(uri)?.length ?? null; },
      readBytes(length: number) {
        if (closed) throw new Error(`File handle is closed: ${uri}`);
        const bytes = readBytes(uri);
        const start = this.offset ?? 0;
        const chunk = bytes.slice(start, start + length);
        this.offset = start + chunk.length;
        return chunk;
      },
      close() { closed = true; },
    };
  }
  write(content: string | Uint8Array, options: { encoding?: 'utf8' | 'base64'; append?: boolean } = {}) {
    const torn = enter('write', this.#uri);
    requireParent(this.#uri);
    const next = typeof content === 'string'
      ? options.encoding === 'base64' ? fromBase64(content) : encoder.encode(content)
      : content.slice();
    if (torn) {
      files.set(this.#uri, next.slice(0, Math.floor(next.length / 2)));
      throw torn.error ?? new Error(`Fake file system write torn: ${this.#uri}`);
    }
    const previous = options.append ? files.get(this.#uri) : undefined;
    if (!previous) { files.set(this.#uri, next); return; }
    const joined = new Uint8Array(previous.length + next.length);
    joined.set(previous); joined.set(next, previous.length);
    files.set(this.#uri, joined);
  }
  create(options: { intermediates?: boolean; overwrite?: boolean } = {}) {
    enter('create', this.#uri);
    if (files.has(this.#uri) && !options.overwrite) throw new Error(`File already exists: ${this.#uri}`);
    if (options.intermediates) makeDirectories(parentOf(this.#uri));
    requireParent(this.#uri);
    files.set(this.#uri, new Uint8Array());
  }
  delete() {
    enter('delete', this.#uri);
    if (!files.delete(this.#uri)) throw new Error(`Unable to delete, path does not exist: ${this.#uri}`);
  }
  moveSync(destination: File | Directory, options: { overwrite?: boolean } = {}) {
    this.#uri = relocate('move', this.#uri, destination, options.overwrite ?? false);
  }
  async move(destination: File | Directory, options: { overwrite?: boolean } = {}) { this.moveSync(destination, options); }
  copySync(destination: File | Directory, options: { overwrite?: boolean } = {}) {
    relocate('copy', this.#uri, destination, options.overwrite ?? false);
  }
  async copy(destination: File | Directory, options: { overwrite?: boolean } = {}) { this.copySync(destination, options); }
  rename(newName: string) { this.moveSync(new File(parentOf(this.#uri), newName)); }
}

function makeDirectories(uri: string) {
  const chain: string[] = [];
  for (let current = withSlash(uri); !dirs.has(current); current = parentOf(current)) {
    if (!current.startsWith('file:///')) throw new Error(`Not a file URI: ${uri}`);
    chain.unshift(current);
  }
  for (const dir of chain) dirs.add(dir);
}

export class Directory {
  readonly uri: string;
  constructor(...uris: (string | Target)[]) { this.uri = withSlash(join(...uris)); }
  get name() { return baseName(this.uri); }
  get parentDirectory() { return new Directory(parentOf(this.uri)); }
  get exists() { return dirs.has(this.uri); }
  create(options: { intermediates?: boolean; overwrite?: boolean; idempotent?: boolean } = {}) {
    enter('create', this.uri);
    if (dirs.has(this.uri)) {
      if (options.idempotent || options.overwrite) return;
      throw new Error(`Directory already exists: ${this.uri}`);
    }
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
    const children: (File | Directory)[] = [];
    for (const dir of [...dirs].sort()) if (dir !== this.uri && parentOf(dir) === this.uri) children.push(new Directory(dir));
    for (const file of [...files.keys()].sort()) if (parentOf(file) === this.uri) children.push(new File(file));
    return children;
  }
  createFile(name: string, _mimeType: string | null) { const file = new File(this.uri, name); file.create(); return file; }
  createDirectory(name: string) { const dir = new Directory(this.uri, name); dir.create(); return dir; }
}

export class Paths {
  static get document() { return new Directory(DOCUMENT); }
  static get cache() { return new Directory(CACHE); }
  static get bundle() { return new Directory(BUNDLE); }
  static join(...parts: (string | Target)[]) { return join(...parts); }
  static basename(path: string | Target) { return baseName(typeof path === 'string' ? path : path.uri); }
  static dirname(path: string | Target) { return withoutSlash(parentOf(typeof path === 'string' ? path : path.uri)); }
  static extname(path: string | Target) { const name = Paths.basename(path); const dot = name.lastIndexOf('.'); return dot > 0 ? name.slice(dot) : ''; }
  static info(...uris: string[]) {
    const uri = uris.join('/');
    if (files.has(uri)) return { exists: true, isDirectory: false };
    return dirs.has(withSlash(uri)) ? { exists: true, isDirectory: true } : { exists: false, isDirectory: null };
  }
}

export const EncodingType = { UTF8: 'utf8', Base64: 'base64' } as const;

/** The module object jest.setup.ts returns for `expo-file-system`. */
export const expoFileSystemModule = { File, Directory, Paths, EncodingType };

/** Test control: seed, inspect and fail the fake. Reset before every test. */
export const fakeFileSystem = {
  roots: { document: DOCUMENT, cache: CACHE },
  reset() {
    files.clear(); dirs.clear(); log.length = 0; faults = [];
    dirs.add('file:///');
    for (const root of [DOCUMENT, CACHE, BUNDLE]) makeDirectories(root);
  },
  /**
   * Makes the next `times` matching operations throw. A `move` or `copy` fault fires after an
   * overwrite deleted the destination; a `torn` write leaves the first half of the new content.
   */
  fail(op: FakeFsOp, options: { uri?: string | RegExp; times?: number; error?: Error; torn?: boolean } = {}) {
    faults.push({ op, uri: options.uri, times: options.times ?? 1, error: options.error, torn: options.torn });
  },
  /** Every operation attempted since the last reset, failed ones included. */
  operations(): readonly FakeFsEntry[] { return [...log]; },
  writeText(uri: string, text: string) { makeDirectories(parentOf(uri)); files.set(uri, encoder.encode(text)); },
  readText(uri: string): string | undefined { const bytes = files.get(uri); return bytes && decoder.decode(bytes); },
  files(): string[] { return [...files.keys()].sort(); },
};
fakeFileSystem.reset();
