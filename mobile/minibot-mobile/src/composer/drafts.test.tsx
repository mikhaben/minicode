import type { ReactNode } from 'react';
import { act, renderHook } from '@testing-library/react-native';
import { createMockMinibot } from '@minicode/minibot/demo';
import { MinibotProvider } from '@minicode/minibot/demoReact';
import { DraftsProvider, useDraft } from './drafts';

test('J9.4 count cap warns and an oversized batch adds nothing', async () => {
  const source = createMockMinibot({ scenario: 'first-run' });
  const wrapper = ({ children }: { children: ReactNode }) => <MinibotProvider source={source}><DraftsProvider>{children}</DraftsProvider></MinibotProvider>;
  const draft = await renderHook(() => useDraft(), { wrapper });
  try {
    const files = Array.from({ length: 21 }, (_, i) => ({ uri: 'file:///synthetic/f' + i, name: 'f' + i + '.txt', mimeType: 'text/plain', size: 1 }));
    await act(async () => draft.result.current.add(files));
    expect(draft.result.current.error).toBe('Attached 20 of 21 new files (20 total); attachments=20, asked for 21.');
    expect(draft.result.current.attachments).toEqual(files.slice(0, 20));
    await act(async () => draft.result.current.add([files[0], files[20]]));
    expect(draft.result.current.error).toBe('Attached 0 of 1 new files (20 total); attachments=20, asked for 21.');
    expect(draft.result.current.attachments).toEqual(files.slice(0, 20));
    await act(async () => draft.result.current.add([{ uri: 'file:///synthetic/small', name: 'small.txt', mimeType: 'text/plain', size: 1 }, { uri: 'file:///synthetic/large', name: 'large.pdf', mimeType: 'application/pdf', size: 20971521 }]));
    expect(draft.result.current.error).toBe('Attached 0 of 2 files; blob_upload_bytes=20971520, asked for 20971521 (large.pdf).');
    expect(draft.result.current.attachments).toEqual(files.slice(0, 20));
  } finally { await draft.unmount(); source.dispose(); }
});
