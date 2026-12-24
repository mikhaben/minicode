/** Every suffix after a dot, longest first: `a.d.ts` → `d.ts`, `ts`. A leading dot is part of the name. */
export function compoundExtensions(fileName: string): string[] {
  const parts = fileName.split(".");
  const start = parts[0] === "" ? 1 : 0;
  const exts: string[] = [];
  for (let i = start + 1; i < parts.length; i++) {
    exts.push(parts.slice(i).join("."));
  }
  return exts;
}

// Names from react-material-icon-theme 1.2.0, the desktop's FileTypeIcon set.
const NAME_ICONS: Record<string, string> = { "package.json": "nodejs", dockerfile: "docker", ".gitignore": "git" };
const PREFIX_ICONS: [prefix: string, icon: string][] = [["readme", "readme"], ["pnpm-", "pnpm"], ["tsconfig", "tsconfig"]];
const EXTENSION_ICONS: Record<string, string> = {
  ts: "typescript", tsx: "react_ts", js: "javascript", mjs: "javascript", jsx: "react", rs: "rust", rust: "rust",
  py: "python", python: "python", go: "go", json: "json", md: "markdown", markdown: "markdown", mdx: "markdown",
  css: "css", html: "html", htm: "html", toml: "toml",
  yaml: "yaml", yml: "yaml", sh: "console", bash: "console", zsh: "console", swift: "swift", sql: "database",
  png: "image", jpg: "image", jpeg: "image", heic: "image", heif: "image", gif: "image", webp: "image", avif: "image",
  bmp: "image", ico: "image", svg: "svg", lock: "lock", pdf: "pdf",
  csv: "table", c: "c", h: "c", cpp: "cpp", java: "java", kt: "kotlin", rb: "ruby",
};

/**
 * The icon for a file path among the icons a client ships (`known`): by file name, then name
 * prefix, then extension from the longest; `document` when none of those is known.
 */
export function fileIconName(name: string, known: ReadonlySet<string>): string {
  const file = (name.split("/").pop() ?? name).toLowerCase();
  const candidates = [
    NAME_ICONS[file],
    PREFIX_ICONS.find(([prefix]) => file.startsWith(prefix))?.[1],
    ...compoundExtensions(file).map((ext) => EXTENSION_ICONS[ext]),
  ];
  return candidates.find((icon): icon is string => !!icon && known.has(icon)) ?? "document";
}
