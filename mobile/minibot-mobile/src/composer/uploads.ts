import { createUploadQueue } from '@minicode/platform-native';
import type { HostDataSource } from '@minicode/host';

export function createMinibotUploads(host: Pick<HostDataSource, 'call'>) {
  return createUploadQueue(host);
}
