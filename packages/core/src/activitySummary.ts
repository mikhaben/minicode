import { isKnownBlock, type Block } from '@minicode/protocol';
import { composeToolTitle, isAgentTool, isEditTool, isExecuteTool, isFailedStatus, isReadTool, isSearchTool, isWeakToolTitle } from './toolCalls';
import { formatShellIntent, inferShellIntent } from './shellCommandPresentation';
import { callState } from './workStatus';

export type ActivityKind = 'read' | 'search' | 'edit' | 'run' | 'web' | 'agent' | 'thinking' | 'other';
export type ActivityStep = { id: string; kind: ActivityKind; title: string; status: string; failed: boolean; active: boolean; detail?: string };
export type ActivityGroup = { id: string; steps: ActivityStep[]; summary: string; failed: boolean };

const basename = (path: string) => path.replace(/\\/g, '/').split('/').filter(Boolean).pop() ?? path;

function plainText(value?: string | null): string | undefined {
  if (!value?.trim()) return undefined;
  try { JSON.parse(value); return undefined; } catch { return value; }
}

function activityStep(block: Block, running: boolean): ActivityStep | undefined {
  const base = { id: block.id, failed: false, active: false };
  if (!isKnownBlock(block)) return { ...base, kind: 'other', title: "Something the app can't show yet", status: 'Unavailable', detail: `Kind: ${block.role}` };
  if (block.role === 'reasoning') {
    const active = running && !!block.streaming;
    return { ...base, kind: 'thinking', title: active ? 'Thinking…' : 'Thought for a moment', status: active ? 'In progress' : 'Done', active, detail: plainText(block.text) };
  }
  if (block.role !== 'tool') return undefined;
  const kind = block.kind ?? undefined, preview = block.preview ?? undefined;
  const category: ActivityKind = isAgentTool(kind, block.title) || block.agentRun ? 'agent'
    : /^(web|web_search|websearch|webfetch|fetch|browse)$/i.test(kind ?? '') ? 'web'
    : isExecuteTool(kind, block.title) || preview?.kind === 'shell' ? 'run'
    : isEditTool(kind, block.title, preview) ? 'edit'
    : isReadTool(kind, block.title, preview) ? 'read'
    : isSearchTool(kind, block.title, preview) ? 'search' : 'other';
  const path = preview?.path ?? preview?.fileName ?? undefined;
  let title = composeToolTitle({ kind, title: block.title, path: path ? basename(path) : undefined, query: preview?.query ?? undefined, previewKind: preview?.kind });
  if (category === 'run') {
    const intent = inferShellIntent(block.title);
    if (intent) title = formatShellIntent(intent, intent.path ? basename(intent.path) : undefined) ?? title;
    else if (isWeakToolTitle(title)) title = 'Run a command';
  }
  if ((category === 'read' || category === 'edit') && !path) {
    const rest = block.title.replace(/^(?:read(?:ing)?|edit(?:ed)?|write|update)\s+/i, '');
    title = `${category === 'read' ? 'Read' : 'Edit'} ${basename(rest)}`;
  }
  if (category === 'edit' && path) title = `Edit ${basename(path)}`;
  if (category === 'agent') title = `Started a helper: ${plainText(block.agentRun?.name) ?? (isWeakToolTitle(title) || title === 'Subagent' ? 'Help with this task' : title)}`;
  if (category === 'web') title = preview?.query ? `Search the web for ${preview.query}` : 'Search the web';
  title = plainText(title) ?? 'Working';
  if (isWeakToolTitle(title) && category === 'other') title = 'Used a tool';
  const failed = isFailedStatus(block.status ?? undefined);
  const active = running && !failed && (!!block.streaming || ['pending', 'in_progress', 'running'].includes(block.status ?? ''));
  const status = failed ? 'Failed' : active ? (block.status === 'pending' ? 'Waiting' : 'In progress') : ['completed', 'done', 'success'].includes(block.status ?? '') ? 'Done' : running ? 'Waiting' : 'Finished';
  const marked = block.background ? callState(block) : undefined;
  const detail = [path, category === 'run' && title !== block.title && !isWeakToolTitle(block.title) ? plainText(block.title) : undefined, plainText(preview?.output), plainText(block.detail)].filter((value, index, all) => value && all.indexOf(value) === index).join('\n\n') || undefined;
  return { id: block.id, kind: category, title, status, failed, active, detail, ...(marked ? {
    failed: marked === 'rejected', active: marked === 'pending',
    status: marked === 'rejected' ? 'Failed' : marked === 'accepted' ? 'Done' : ['in_progress', 'running'].includes(block.status?.toLowerCase() ?? '') ? 'In progress' : 'Waiting',
  } : {}) };
}

function summarize(steps: ActivityStep[]): string {
  const failed = steps.find(step => step.failed);
  if (failed) return failed.kind === 'run' ? 'A command failed' : failed.kind === 'agent' ? 'A helper failed' : 'A step failed';
  const active = [...steps].reverse().find(step => step.active);
  if (active) return ({ read: 'Reading files…', search: 'Searching…', edit: 'Editing files…', run: 'Running a command…', web: 'Searching the web…', agent: 'A helper is working…', thinking: 'Thinking…', other: 'Working…' })[active.kind];
  const counts = (kind: ActivityKind) => steps.filter(step => step.kind === kind).length;
  const parts: string[] = [];
  const reads = counts('read'), runs = counts('run'), edits = steps.filter(step => step.kind === 'edit');
  if (reads) parts.push(`Read ${reads} ${reads === 1 ? 'file' : 'files'}`);
  if (counts('search')) parts.push('searched files');
  if (runs) parts.push(`ran ${runs} ${runs === 1 ? 'command' : 'commands'}`);
  if (edits.length) parts.push(edits.length === 1 ? `edited ${edits[0].title.replace(/^Edit /, '')}` : `edited ${edits.length} files`);
  if (counts('web')) parts.push('searched the web');
  if (counts('agent')) parts.push(counts('agent') === 1 ? steps.find(step => step.kind === 'agent')!.title : `started ${counts('agent')} helpers`);
  if (counts('other')) parts.push(steps.find(step => step.kind === 'other')!.title);
  const summary = parts.join(' · ') || 'Thought for a moment';
  return summary[0].toUpperCase() + summary.slice(1);
}

export function activityGroups(blocks: readonly Block[], running: boolean): ActivityGroup[] {
  const groups: ActivityGroup[] = [];
  let steps: ActivityStep[] = [];
  const flush = () => {
    if (steps.length) groups.push({ id: steps[0].id, steps, summary: summarize(steps), failed: steps.some(step => step.failed) });
    steps = [];
  };
  for (const block of blocks) {
    const step = activityStep(block, running);
    if (step) steps.push(step);
    else flush();
  }
  flush();
  return groups;
}
