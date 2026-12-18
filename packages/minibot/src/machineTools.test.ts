import type { McpServers, SkillList } from '@minicode/protocol';
import { connectorRows, skillRows } from './machineTools';

const connectors: McpServers = { servers: [
  { provider: 'claude', name: 'claude-only', scope: 'user', configPath: '/synthetic/claude', transport: 'http', enabled: true },
  { provider: 'pi', name: 'pi-only', scope: 'user', configPath: '/synthetic/pi', transport: 'stdio', enabled: true },
  { provider: 'pi', name: 'project', scope: 'project', configPath: '/synthetic/project', transport: 'stdio', enabled: true },
] };
const skills: SkillList = { truncated: false, skills: [
  { name: 'shared', description: 'Claude version', path: '/synthetic/claude/shared', scope: 'user', harnesses: ['claude'] },
  { name: 'shared', description: 'Pi version', path: '/synthetic/pi/shared', scope: 'user', harnesses: ['pi'] },
  { name: 'claude-only', description: '', path: '/synthetic/claude/only', scope: 'user', harnesses: ['claude'] },
  { name: 'project', description: '', path: '/synthetic/project', scope: 'project', harnesses: ['pi'] },
] };

test('engine tools exclude other harnesses and project tools, selecting the engine skill before merging names', () => {
  expect(connectorRows(connectors, 'pi').map(row => [row.name, row.detail])).toEqual([['pi-only', 'stdio']]);
  expect(skillRows(skills, 'pi')).toEqual([{ name: 'shared', description: 'Pi version', path: '/synthetic/pi/shared', harnesses: '' }]);
  expect(connectorRows(connectors, 'codex')).toEqual([]);
  expect(skillRows(skills, 'codex')).toEqual([]);
});

test('an unknown engine keeps all user tools and their harness labels', () => {
  expect(connectorRows(connectors).map(row => [row.name, row.detail])).toEqual([['claude-only', 'Claude Code · http'], ['pi-only', 'Pi · stdio']]);
  expect(skillRows(skills).map(row => [row.name, row.harnesses])).toEqual([['claude-only', 'Claude Code'], ['shared', 'Claude Code · Pi']]);
});
