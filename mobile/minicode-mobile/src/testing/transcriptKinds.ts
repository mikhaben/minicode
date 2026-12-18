import type { Block, HostSession } from '@minicode/protocol';


export const KINDS_CWD = '/Users/demo/code/minicode';
/**
 * One settled turn holding every block kind the desktop transcript handles (D85): prose, task
 * list, generated image, thinking, read, search, edit, shell, subagent, a plain tool, the
 * provider's own todo call (hidden on the desktop), an approval, status, interjection, error,
 * interrupt and sign-in lines, and a block kind newer than this app.
 */
export function kindsSession(): HostSession {
  const blocks = [
    { id: 'kinds-ask', role: 'user', text: 'Tighten the rows', turn: { runId: 'run-kinds', state: 'settled' }, startedAt: 1000, durationMs: 8000 },
    { id: 'k-think', role: 'reasoning', text: 'Plan the change first.' },
    { id: 'k-read', role: 'tool', title: 'Read', kind: 'read', status: 'completed', preview: { kind: 'read', path: `${KINDS_CWD}/src/app.ts` } },
    { id: 'k-search', role: 'tool', title: 'Grep', kind: 'search', status: 'completed', preview: { kind: 'search', query: 'renderRow' } },
    { id: 'k-edit', role: 'tool', title: 'Edit src/app.ts', kind: 'edit', status: 'completed', preview: { kind: 'write', path: `${KINDS_CWD}/src/app.ts`, additions: 3, deletions: 1 } },
    { id: 'k-exec', role: 'tool', title: 'pnpm test', kind: 'execute', status: 'completed', preview: { kind: 'shell', output: '12 passed' } },
    { id: 'k-agent', role: 'tool', title: 'Agent', kind: 'agent', status: 'completed', detail: 'Looks good.', agentRun: { name: 'Review the change. Then report back.', steps: [] } },
    { id: 'k-fetch', role: 'tool', title: 'Fetch https://example.com', kind: 'fetch', status: 'completed' },
    { id: 'k-todo', role: 'tool', title: 'TodoWrite', kind: 'tasks', status: 'completed' },
    { id: 'k-approval', role: 'approval', text: 'Run pnpm lint', requestId: 'k-request', decided: 'allow' },
    { id: 'k-status', role: 'system', text: 'Advisor reviewed this turn' },
    { id: 'k-interjection', role: 'system', text: 'Consider a test for empty rows.\n\nThe empty state has no coverage.', interjection: { customType: 'advisor', severity: 'concern' } },
    { id: 'k-error', role: 'system', text: 'Rate limited by the provider.', notice: 'error' },
    { id: 'k-interrupt', role: 'system', text: 'Stopped by you.', notice: 'interrupt' },
    { id: 'k-auth', role: 'system', text: 'Sign in again to continue.', authRequired: true },
    { id: 'k-future', role: 'future_role', text: 'A block from a newer daemon' },
    { id: 'k-tasks', role: 'tasks', text: 'Tasks', items: [{ text: 'Inspect rows', status: 'completed' }, { text: 'Polish spacing', status: 'in_progress' }, { text: 'Undecodable', status: 'unknown' }] },
    { id: 'k-answer', role: 'assistant', text: 'The rows are tighter now.' },
    { id: 'k-image', role: 'image', image: { blobId: '00000000-0000-4000-8000-000000000001', mimeType: 'image/png', name: 'rows.png', size: 70, alt: 'Row layout' } },
  ] as Block[];
  return {
    app: 'minicode', projectId: 'project-minicode', revision: 1, createdAt: 0, updatedAt: 0, status: 'idle',
    session: { id: 'kinds', cwd: KINDS_CWD, harness: 'claude', model: 'claude:opus-5-5', modelSettings: {}, runtimeMode: 'supervised', title: 'Every kind', blocks },
  };
}

/** What the chat shows of the kinds turn, and what it never shows. */
export const KINDS_CHAT = { shown: ['Tasks', '1 of 2', 'The rows are tighter now.', 'Sign in to Claude Code on Demo'], hidden: ['Plan the change first.', 'pnpm test', 'Fetch https://example.com', 'TodoWrite', 'Advisor reviewed this turn'] };
