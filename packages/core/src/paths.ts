/** Paths are POSIX, or `remote://<environmentId>/<path>` for a project on another machine. */

export function trimSlash(path: string): string {
  return path.replace(/\/+$/, "") || "/";
}

/** Comparison key for a path: the path without trailing slashes. */
export function pathKey(path: string): string {
  return trimSlash(path);
}

export function pathsEqual(a: string, b: string): boolean {
  return pathKey(a) === pathKey(b);
}

function isWindowsPath(path: string): boolean {
  return /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\") || path.startsWith("//");
}

/** `cwd` with its home folder as `~`: `home` when given, else a `/Users/<name>`, `/home/<name>` or `C:/Users/<name>` prefix. A Windows path reads with forward slashes. */
export function prettyCwd(cwd: string, home?: string): string {
  const trimmed = trimSlash(isWindowsPath(cwd) ? cwd.replace(/\\/g, "/") : cwd);
  if (trimmed === "~") return "~";
  if (home) {
    const homeKey = pathKey(home);
    if (trimmed === homeKey) return "~";
    if (trimmed.startsWith(`${homeKey}/`)) return `~${trimmed.slice(homeKey.length)}`;
  }

  const parts = trimmed.split("/").filter(Boolean);
  const homeDepth = parts.length >= 2 && (parts[0] === "Users" || parts[0] === "home") ? 2
    : parts.length >= 3 && /^[A-Za-z]:$/.test(parts[0]!) && parts[1] === "Users" ? 3
    : 0;
  if (homeDepth) {
    const rest = parts.slice(homeDepth).join("/");
    return rest ? `~/${rest}` : "~";
  }
  return trimmed;
}

export function parentPath(path: string): string {
  const trimmed = trimSlash(path);
  const i = trimmed.lastIndexOf("/");
  if (i <= 0) return "/";
  return trimmed.slice(0, i);
}

export function rebasePath(path: string, from: string, to: string): string {
  const normalized = trimSlash(path);
  const source = trimSlash(from);
  const dest = trimSlash(to);
  if (normalized === source) return dest;
  if (normalized.startsWith(`${source}/`)) {
    return `${dest}${normalized.slice(source.length)}`;
  }
  return path;
}

export function isEqualOrInside(path: string, root: string): boolean {
  const normalized = trimSlash(path);
  const base = trimSlash(root);
  return normalized === base || normalized.startsWith(`${base}/`);
}

export function joinPath(parent: string, relative: string): string {
  const parts = relative.split("/").filter((part) => part && part !== ".");
  let out = trimSlash(parent);
  for (const part of parts) {
    if (part === "..") {
      out = parentPath(out);
      continue;
    }
    out = out === "/" ? `/${part}` : `${out}/${part}`;
  }
  return out;
}

/**
 * The real OS home directory, primed once at startup from `fs.homeDir()`
 * (see `setHomeDir`). This module has no direct OS access of its own, so
 * until it is primed - or in a context that never primes it, like a test -
 * a `~/` reference falls back to `homeDirFromCwd`, which only works when the
 * project's own cwd happens to sit under a recognisable home.
 */
let cachedHomeDir: string | undefined;

/**
 * Record the OS's actual home directory so `~/` references resolve exactly,
 * instead of only being inferred from `cwd`. That inference fails whenever a
 * project lives outside the usual `/Users/<name>` or `/home/<name>` shape -
 * a custom install location or a container - even though the real home
 * directory is known. Pass `undefined` to clear it, e.g. between tests.
 */
export function setHomeDir(path: string | undefined): void {
  cachedHomeDir = path ? trimSlash(path) : undefined;
}

/**
 * Home directory, recognised the same way `prettyCwd` finds one inside a
 * project path. This module has no direct OS access, so a `~/` reference can
 * only be expanded when the project's own cwd sits under a recognisable home.
 */
function homeDirFromCwd(cwd: string): string | undefined {
  const remoteRoot = /^remote:\/\/[^/]+\//.exec(cwd)?.[0];
  const trimmed = trimSlash(remoteRoot ? `/${cwd.slice(remoteRoot.length)}` : cwd);
  if (trimmed === "~") return undefined;
  const parts = trimmed.split("/").filter(Boolean);
  if (parts.length >= 2 && (parts[0] === "Users" || parts[0] === "home")) {
    const home = `/${parts[0]}/${parts[1]}`;
    return remoteRoot ? `${remoteRoot}${home.slice(1)}` : home;
  }
  return undefined;
}

/** Absolute path for a workspace file href, local or on a connected machine. */
export function resolveWorkspacePath(href: string, cwd?: string): string | undefined {
  return parseWorkspaceFileReference(href, cwd, false)?.path;
}

/** Keep source positions while resolving a local Markdown file reference. */
export function resolveWorkspaceFileReference(
  href: string,
  cwd?: string,
): { path: string; navigation?: { line: number; column?: number } } | undefined {
  return parseWorkspaceFileReference(href, cwd, true);
}

function parseWorkspaceFileReference(href: string, cwd: string | undefined, decodeUrl: boolean) {
  let value = href.trim();
  if (!value) return undefined;

  // Strip heading anchors before decoding, keeping encoded '#' in filenames.
  if (decodeUrl) {
    const hash = value.indexOf("#");
    if (hash > 0 && !/^L\d+(?:-L\d+)?$/.test(value.slice(hash + 1)))
      value = value.slice(0, hash);
  }
  const location = value.match(/(?::(\d+)(?::(\d+))?|#L(\d+)(?:-L\d+)?)$/);
  const line = Number(location?.[1] ?? location?.[3]);
  const column = location?.[2] ? Number(location[2]) : undefined;
  const navigation =
    Number.isSafeInteger(line) && line > 0
      ? { line, ...(column && Number.isSafeInteger(column) ? { column } : {}) }
      : undefined;
  if (location) value = value.slice(0, location.index);

  const fileUrl = value.startsWith("file://");
  if (fileUrl) {
    value = value.slice("file://".length);
    if (value.startsWith("localhost/")) value = value.slice("localhost".length);
  }
  if (decodeUrl || fileUrl) {
    try {
      value = decodeURIComponent(value);
    } catch {
      // A literal percent sign is valid in a local filename.
    }
  }

  const remoteRoot = cwd ? /^remote:\/\/[^/]+\//.exec(cwd)?.[0] : undefined;
  if (remoteRoot && value.startsWith(remoteRoot))
    return { path: value, navigation };
  // A link or file URL that starts with two separators names a host
  // (`//example.com/…`, `file:////host/share`), not a local file.
  if ((decodeUrl || fileUrl) && /^[\\/]{2}/.test(value)) return undefined;
  // A provider-relative `~/` reference means the user's home directory, not a
  // path relative to the project's cwd. Expand it to an absolute path up
  // front when a home directory can be recognised, so it flows through the
  // same absolute-path handling below instead of being joined onto cwd.
  if (value === "~" || value.startsWith("~/")) {
    const home = remoteRoot
      ? homeDirFromCwd(cwd!)
      : cachedHomeDir ?? (cwd ? homeDirFromCwd(cwd) : undefined);
    // Without a recognisable home, joining "~/..." onto cwd like an ordinary
    // relative path would silently produce a nonsense location instead of
    // the file the reference actually means.
    if (!home) return undefined;
    value = value === "~" ? home : joinPath(home, value.slice(2));
  }
  if (remoteRoot && value.startsWith(remoteRoot))
    return { path: value, navigation };
  // A bare filename's :line[:column] suffix must be removed before this check.
  if (/^[a-z][a-z0-9+.-]*:/i.test(value)) return undefined;
  if (!value || value === "." || value.startsWith("#") || value.startsWith("?") || value.includes("://")) {
    return undefined;
  }
  if (!looksLikeFilePath(value)) return undefined;

  if (value.startsWith("/")) {
    return {
      path: remoteRoot ? `${remoteRoot}${value.replace(/^\/+/, "")}` : value,
      navigation,
    };
  }
  if (!cwd || cwd === "~") return undefined;
  return { path: joinPath(cwd, value), navigation };
}

// A path starts a word or follows an opening bracket or quote, so `and/or` and the paths inside
// URLs (`file:///…`, `host.com/…`) never match.
const PLAIN_PATH_CANDIDATE = /(^|[\s([{"'<])((?:\/|~\/)(?:\\ |\S)+)/g;
const PLAIN_PATH_TRAILER = /[.,;:!?)\]}"'>]+$/;
const PLAIN_PATH_SHAPE = /^(?:\/[^/]+(?:\/[^/]+)+|~(?:\/[^/]+)+)$/;

/**
 * Where `text` writes an absolute path, `/` and at least two segments, or a `~/` path: each runs to
 * the next whitespace, less the punctuation that ends its sentence, keeping a `:line[:column]`.
 */
export function plainTextPaths(text: string): { start: number; end: number }[] {
  const spans: { start: number; end: number }[] = [];
  for (const match of text.matchAll(PLAIN_PATH_CANDIDATE)) {
    const path = match[2].replace(PLAIN_PATH_TRAILER, "");
    if (!PLAIN_PATH_SHAPE.test(path)) continue;
    const start = match.index + match[1].length;
    spans.push({ start, end: start + path.length });
  }
  return spans;
}

export function isExtensionlessFileName(value: string): boolean {
  return /^(dockerfile|makefile|gemfile|license)$/i.test(value);
}

export function looksLikeFilePath(value: string): boolean {
  if (value.includes("/")) return true;
  return isExtensionlessFileName(value) ||
    /\.[A-Za-z][A-Za-z0-9+]{0,11}$/.test(value);
}

export function prettyParent(path: string): string {
  return prettyCwd(parentPath(path));
}

/** Path relative to cwd when it lives under the project, otherwise unchanged. */
export function displayPath(path: string, cwd?: string): string {
  const normalized = trimSlash(path);
  const base = cwd ? trimSlash(cwd) : undefined;
  if (base && base !== "~") {
    if (normalized === base) {
      return normalized.split("/").filter(Boolean).pop() || normalized;
    }
    if (normalized.startsWith(`${base}/`)) {
      return normalized.slice(base.length + 1);
    }
  }
  return normalized;
}

/** Folder name for tab labels — `~` when the cwd is home. */
export function projectName(cwd: string): string {
  if (!cwd || prettyCwd(cwd) === "~") return "~";
  const trimmed = trimSlash(cwd);
  const parts = trimmed.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? trimmed;
}

/**
 * Identity for a project's saved appearance and data. Folder names repeat across
 * checkouts (`cortex/agentbase` and `cortex-finance/agentbase`), so the whole
 * path is the key — `projectName` is for display only. A project on another machine
 * is keyed under `remote://<environmentId>/`, the path the desktop gives it; pass
 * `environmentId` only for such a project, not for the daemon the client talks to.
 */
export function projectKey(cwd: string, environmentId?: string | null): string {
  if (!environmentId) return pathKey(cwd);
  return pathKey(`remote://${environmentId}/${cwd.replace(/^\/+/, "")}`);
}

/** The project whose folder is `cwd`. */
export function projectForCwd<P extends { cwd: string }>(projects: readonly P[], cwd: string): P | undefined {
  const key = pathKey(cwd);
  return projects.find((project) => pathKey(project.cwd) === key);
}
