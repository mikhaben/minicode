import type { SearchOptions, SearchState } from "@minicode/protocol";
import { serverError } from "../../errors";
import type { FileNode } from "../fileWorld";
import { listProjectFiles } from "./files";
import * as demo from "../fixtures/demo/search";
import * as empty from "../fixtures/empty/search";
import * as stress from "../fixtures/stress/search";
import type { MockContext, MockDomain } from "../state";

interface Job {
  state: SearchState;
  revision: number;
  watchers: number;
  cancel?: () => void;
}
declare module "../state" {
  interface MockSlices {
    search: { environments: Record<string, Map<string, Job>> };
  }
}
const fixtures = { demo, empty, stress, agents: demo };
// docs/protocol.md at d3541ca: max_search_matches, max_search_output_bytes,
// and max_search_file_bytes. Fallback listing limits come from files.listProjectFiles.
const MAX_MATCHES = 500;
const MAX_OUTPUT_BYTES = 4 * 1024 * 1024;
const MAX_FILE_BYTES = 512 * 1024;
const encoder = new TextEncoder();
function jobs(ctx: MockContext) {
  return ctx.slice("search").environments[ctx.env ?? "local"] ??= new Map();
}
function job(ctx: MockContext, id: string): Job {
  const existing = jobs(ctx).get(id);
  if (existing) return existing;
  const value = { state: structuredClone(fixtures[ctx.scenario].pending), revision: 0, watchers: 0 };
  jobs(ctx).set(id, value);
  return value;
}
function publish(ctx: MockContext, id: string, value: Job) {
  ctx.publish("search", (params) => params.searchId === id, {
    kind: "event", data: structuredClone(value.state), cursor: String(++value.revision),
  });
}
function globMatch(glob: string, path: string) {
  glob = glob.replace(/^(\.\/)+/, "");
  if (glob.includes("*") || glob.includes("?")) {
    if (glob.endsWith("*")) {
      const prefix = glob.slice(0, -1).replace(/\/+$/, "");
      return path === prefix || path.startsWith(`${prefix}/`);
    }
    if (glob.startsWith("*")) return path.includes(glob.slice(1).replace(/^\/+/, ""));
    return path.includes(glob.replace(/^\*+|\*+$/g, ""));
  }
  return path === glob || path.startsWith(`${glob}/`);
}
function gitGlobMatch(glob: string, path: string) {
  const pattern = glob.replace(/^(\.\/)+/, "");
  if (!/[?*]/.test(pattern)) return globMatch(pattern, path);
  let source = "";
  for (let i = 0; i < pattern.length; i++) {
    if (pattern.slice(i, i + 3) === "**/") { source += "(?:.*/)?"; i += 2; }
    else if (pattern[i] === "*") source += ".*";
    else if (pattern[i] === "?") source += ".";
    else source += pattern[i].replace(/[\\^$+?.()|{}\[\]]/g, "\\$&");
  }
  return new RegExp(`^${source}$`, "u").test(path);
}
function selected(path: string, options: SearchOptions, isGit: boolean) {
  const tokens = (value?: string | null) => (value ?? "").split(",").map(part => part.trim()).filter(Boolean);
  const includes = tokens(options.include), excludes = tokens(options.exclude);
  const matches = isGit ? gitGlobMatch : globMatch;
  return (!includes.length || includes.some(glob => matches(glob, path))) && !excludes.some(glob => matches(glob, path));
}
function column(line: string, query: string, options: SearchOptions, regex?: RegExp) {
  if (regex) return regex.test(line) ? 1 : 0;
  const text = options.caseSensitive ? line : line.toLowerCase();
  const needle = options.caseSensitive ? query : query.toLowerCase();
  let start = 0;
  for (;;) {
    const at = text.indexOf(needle, start);
    if (at < 0) return 0;
    const preceding = Array.from(text.slice(0, at));
    const before = preceding[preceding.length - 1] ?? "";
    const after = Array.from(text.slice(at + needle.length))[0] ?? "";
    if (!options.wholeWord || (!/[\p{L}\p{N}_]/u.test(before) && !/[\p{L}\p{N}_]/u.test(after)))
      return encoder.encode(text.slice(0, at)).length + 1;
    start = at + (text.codePointAt(at)! > 0xffff ? 2 : 1);
  }
}
export const searchDomain = {
  createSlice: () => ({ search: { environments: { local: new Map() } } }),
  methods: {
    "search.project": (ctx, params, call) => {
      const value = job(ctx, params.searchId);
      value.cancel?.();
      jobs(ctx).set(params.searchId, value);
      value.state = { status: "running", matches: [], truncated: false };
      const tree = ctx.slice("files").environments[ctx.env ?? "local"];
      let root = params.root, isGit = false, error: string | undefined;
      let listed: FileNode[] = [];
      try {
        const listing = listProjectFiles(ctx, root);
        root = listing.root;
        isGit = Object.keys(ctx.slice("git").repositories).some(path => root === path || root.startsWith(`${path}/`));
        listed = isGit
          ? Object.values(tree).filter(node => node.kind !== "directory" && !node.entry.ignored && node.entry.path.startsWith(`${root}/`)).sort((a, b) => a.entry.path.localeCompare(b.entry.path))
          : listing.files.map(relative => tree[`${root}/${relative}`]);
        value.state.truncated = !isGit && listing.truncated;
      } catch (failure) {
        error = failure instanceof Error ? failure.message : String(failure);
      }
      let index = 0, bytes = 0, regex: RegExp | undefined;
      if (params.options.regex && isGit) {
        const pattern = params.options.wholeWord
          ? `(?:^|[^\\p{L}\\p{N}_])(?:${params.query})(?=$|[^\\p{L}\\p{N}_])`
          : params.query;
        try { regex = new RegExp(pattern, params.options.caseSensitive ? "u" : "iu"); }
        catch { /* Git failure falls back to a scan that does not support regex. */ }
      }
      return new Promise((resolve, reject) => {
        let stop: (() => void) | undefined;
        const finish = (status: SearchState["status"]) => {
          stop?.();
          call.signal?.removeEventListener("abort", cancel);
          value.cancel = undefined;
          value.state.status = status;
          if (status === "cancelled") value.state.matches = [];
          publish(ctx, params.searchId, value);
          if (status === "cancelled") reject(serverError("cancelled", "Project search cancelled"));
          else resolve(structuredClone(value.state));
          if (!value.watchers && jobs(ctx).get(params.searchId) === value) jobs(ctx).delete(params.searchId);
        };
        const cancel = () => finish("cancelled");
        value.cancel = cancel;
        call.signal?.addEventListener("abort", cancel, { once: true });
        const scan = () => {
          if (!value.cancel) return;
          if (error) {
            value.state.error = error;
            finish("error");
            return;
          }
          if (!params.query.trim() || (params.options.regex && !regex) || index === listed.length) {
            finish("done");
            return;
          }
          const node = listed[index++];
          const relative = node.entry.path.slice(root === "/" ? 1 : root.length + 1);
          if (node.kind === "text" && selected(relative, params.options, isGit) && !node.content.includes("\0") && (isGit || encoder.encode(node.content).length <= MAX_FILE_BYTES)) {
            const lines = node.content.split("\n");
            if (lines[lines.length - 1] === "") lines.pop();
            for (const [i, raw] of lines.entries()) {
              const preview = i < lines.length - 1 || node.content.endsWith("\n") ? raw.replace(/\r$/, "") : raw;
              const found = column(preview, params.query, params.options, regex);
              if (!found) continue;
              bytes += encoder.encode(`${relative}\0${i + 1}\0${preview}\n`).length;
              if (isGit && bytes > MAX_OUTPUT_BYTES) {
                value.state.truncated = true;
                finish("done");
                return;
              }
              value.state.matches.push({ path: node.entry.path, relative, line: i + 1, column: found, preview });
              if (value.state.matches.length === MAX_MATCHES) {
                value.state.truncated = true;
                finish("done");
                return;
              }
            }
            publish(ctx, params.searchId, value);
          }
          stop = ctx.scheduler.setTimeout(scan, 0);
        };
        publish(ctx, params.searchId, value);
        if (call.signal?.aborted) cancel();
        else stop = ctx.scheduler.setTimeout(scan, 0);
      });
    },
  },
  topics: {
    search: (ctx, params, sink) => {
      const value = job(ctx, params.searchId);
      value.watchers++;
      sink.snapshot(structuredClone(value.state), String(value.revision));
      return { close() {
        value.watchers--;
        if (!value.watchers && !value.cancel) jobs(ctx).delete(params.searchId);
      } };
    },
  },
} satisfies MockDomain;
