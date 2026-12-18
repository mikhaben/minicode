import { render } from '@testing-library/react-native';
import type { Attachment } from '@minicode/protocol';
import { queuedFiles } from '@minicode/core';
import { MessageAttachments } from './MessageAttachments';
import { AttachmentRow } from './AttachmentRow';
import { QueuedFiles } from '../QueuedFiles';

test.each(['desktop', 'web', 'mobile', 'unknown', undefined] as const)('does not drop cross-class origin or mark local files (%s)', async kind => {
  const file: Attachment = { name: 'file.txt', kind: 'file', mimeType: 'text/plain', size: 1, ...(kind ? { origin: { kind } } : {}) };
  const view = await render(<>
    <MessageAttachments machineKey="local" attachments={[file]} />
    <AttachmentRow kept={[file]} items={[]} onRemove={jest.fn()} onRetry={jest.fn()} onRemoveNote={jest.fn()} />
    <QueuedFiles files={queuedFiles([file])} />
  </>);
  expect(view.queryAllByLabelText('From a computer')).toHaveLength(kind === 'desktop' || kind === 'web' ? 3 : 0);
});
