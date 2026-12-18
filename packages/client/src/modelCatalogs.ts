import { createModelCatalogStore, type HarnessId } from '@minicode/core';
import type { HostDataSource } from '@minicode/host';
import type { HostModelCatalog } from '@minicode/protocol';
import { valueKey, type CachedMachineAccess, type ValueCache } from './caches';

const catalogParams = (projectId: string | undefined, harness: HarnessId) => ({ projectId, harnesses: [harness] });

export function createCachedModelCatalogs(machines: Partial<Pick<CachedMachineAccess, 'callCached'>>, values: ValueCache | undefined, call: HostDataSource['call']) {
  return createModelCatalogStore(
    (env, projectId, harness) => machines.callCached
      ? machines.callCached('models.list', catalogParams(projectId, harness), env ?? '', () => {})
      : call('models.list', catalogParams(projectId, harness), env === undefined ? undefined : { env }),
    (env, projectId, harness) => values?.read<HostModelCatalog>(env ?? '', valueKey('models.list', catalogParams(projectId, harness))),
  );
}
