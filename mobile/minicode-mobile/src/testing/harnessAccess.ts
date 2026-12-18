import type { HostDataSource } from '@minicode/host';
import type { BackendDescription, HarnessInfo, RuntimeMode } from '@minicode/protocol';

const ALL: RuntimeMode[] = ['supervised', 'auto-accept-edits', 'auto', 'full-access'];
const capabilities = { builtinSubagents: false, compact: false, nativeCommands: false, rawSlashCommands: false, rewind: false, rewindByTurnId: false, steer: false, userHooks: false };
const inPlace = { instructions: false, model: false, modelSettings: false, runtimeMode: false };
function harness(id: string, displayName: string, accessFallbacks: { from: RuntimeMode; to: RuntimeMode }[] = []): HarnessInfo {
  const fallen = new Set(accessFallbacks.map(fallback => fallback.from));
  return { id, displayName, accessModes: ALL.filter(mode => !fallen.has(mode)), ...(accessFallbacks.length ? { accessFallbacks } : {}), capabilities, inPlace };
}

export const DESCRIBED_HARNESSES: HarnessInfo[] = [
  harness('antigravity', 'Antigravity', [{ from: 'auto', to: 'supervised' }]),
  harness('claude', 'Claude Code'),
  harness('codex', 'Codex'),
  harness('opencode', 'OpenCode', [{ from: 'auto', to: 'auto-accept-edits' }]),
  harness('pi', 'Pi', [{ from: 'auto', to: 'supervised' }]),
];

export function describingHarnesses(source: HostDataSource, harnesses: HarnessInfo[] = DESCRIBED_HARNESSES): HostDataSource['call'] {
  return ((method, params, options) => method === 'backend.describe'
    ? source.call(method, params, options).then(description => ({ ...(description as BackendDescription), harnesses }))
    : source.call(method, params, options)) as HostDataSource['call'];
}
