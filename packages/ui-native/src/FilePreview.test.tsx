import { AppState, FlatList, Linking, StyleSheet, Text, type AppStateStatus } from 'react-native';
import { act, fireEvent, render, screen, within } from '@testing-library/react-native';
import {
  FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES,
  FILE_PREVIEW_VIDEO_BYTES,
  resetFilePreviewSessionModes,
  type FilePreviewFile,
  type PreviewMediaStorage,
} from '@minicode/core';
import { HostError } from '@minicode/host';
import { FilePreviewPage, type FilePreviewPageProps } from './FilePreview';
import { NativeVideoPlayer } from './VideoFilePreview';

function makePngBytes(width: number, height: number, totalBytes = 64): Uint8Array {
  const bytes = new Uint8Array(Math.max(32, totalBytes));
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 0);
  bytes.set([0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52], 8);
  bytes[16] = (width >>> 24) & 0xff;
  bytes[17] = (width >>> 16) & 0xff;
  bytes[18] = (width >>> 8) & 0xff;
  bytes[19] = width & 0xff;
  bytes[20] = (height >>> 24) & 0xff;
  bytes[21] = (height >>> 16) & 0xff;
  bytes[22] = (height >>> 8) & 0xff;
  bytes[23] = height & 0xff;
  return bytes;
}

function makeMp4Bytes(totalBytes = 60): Uint8Array {
  const bytes = new Uint8Array(totalBytes);
  bytes.set([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70, 0x69, 0x73, 0x6f, 0x6d], 0);
  return bytes;
}

function createFakeStorage() {
  const active = new Set<string>();
  const aborted: string[] = [];
  const removed: string[] = [];
  let seq = 0;
  const storage: PreviewMediaStorage = {
    createTempFile({ environmentId, extension }) {
      const uri = `file:///fake/cache/file-previews/${environmentId}/${++seq}.${extension}`;
      let total = 0;
      return {
        uri,
        writeBase64(chunk) {
          total += Buffer.from(chunk, 'base64').byteLength;
        },
        bytesWritten: () => total,
        commit() {
          active.add(uri);
          return uri;
        },
        abort() {
          aborted.push(uri);
        },
      };
    },
    removeTempFile(uri) {
      active.delete(uri);
      removed.push(uri);
    },
  };
  return { storage, active, aborted, removed };
}

const page = (
  call: jest.Mock,
  file: FilePreviewFile,
  extra: Partial<FilePreviewPageProps> = {},
) => (
  <FilePreviewPage
    host={{ call }}
    environmentId="m"
    file={file}
    top={0}
    bottom={0}
    background="#000"
    spinner="#fff"
    title={{}}
    body={{}}
    mono={{}}
    close={<Text>Close</Text>}
    markdown={text => <Text>{`rendered ${text}`}</Text>}
    {...extra}
  />
);

beforeEach(() => {
  resetFilePreviewSessionModes();
});

test('a failed read says why and keeps the close button', async () => {
  await render(page(jest.fn().mockRejectedValue(new Error('No such file')), { name: 'a.txt', path: '/a.txt' }));
  await act(async () => {});
  expect(screen.getByText('No such file')).toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

test('Markdown renders and other text shows as it is, line by line', async () => {
  const call = jest.fn().mockResolvedValue({ content: '# one\ntwo' });
  const view = await render(page(call, { name: 'a.md', path: '/a.md' }));
  await act(async () => {});
  expect(screen.getByText('rendered # one\ntwo')).toBeOnTheScreen();
  await view.rerender(page(call, { name: 'a.txt', path: '/a.txt' }));
  await act(async () => {});
  expect(screen.getByText('# one')).toBeOnTheScreen();
  expect(screen.getByText('two')).toBeOnTheScreen();
});

test.each(['icon.svg', 'notes.custom', 'LICENSE'])('%s shows its source rather than a blank preview', async name => {
  await render(page(jest.fn().mockResolvedValue({ content: '<svg/>\nplain source' }), { name, path: `/p/${name}` }));
  expect(await screen.findByText('<svg/>')).toBeOnTheScreen();
  expect(screen.getByText('plain source')).toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

test('binary files show their byte count and remain closable', async () => {
  const call = jest.fn().mockRejectedValueOnce(new HostError('Binary data', { wire: { code: 'bad_request', message: 'Binary data', reason: 'binary_file', retryable: false, uncertain: false } }))
    .mockResolvedValueOnce({ files: [{ path: '/p/archive.bin', size: 4 }] });
  await render(page(call, { name: 'archive.bin', path: '/p/archive.bin' }));
  expect(await screen.findByText('Binary file, 4 bytes')).toBeOnTheScreen();
  expect(screen.queryByTestId('file-preview-text')).not.toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
});

test("the file name is right-aligned by default and an app's title style can place it on the left", async () => {
  const call = jest.fn().mockResolvedValue({ content: 'x' });
  const view = await render(page(call, { name: 'a.txt', path: '/a.txt' }));
  expect(StyleSheet.flatten(screen.getByRole('header', { name: 'a.txt' }).props.style).textAlign).toBe('right');
  await view.rerender(page(call, { name: 'a.txt', path: '/a.txt' }, { title: { textAlign: 'left' } }));
  expect(StyleSheet.flatten(screen.getByRole('header', { name: 'a.txt' }).props.style).textAlign).toBe('left');
});

test('Markdown, SVG and HTML show a header switcher with per-format session memory and line-link source override', async () => {
  const call = jest.fn().mockResolvedValue({ content: '# Heading\nline two' });
  const first = await render(page(call, { name: 'first.md', path: '/first.md' }));
  expect(await screen.findByText('rendered # Heading\nline two')).toBeOnTheScreen();
  const switcher = screen.getByTestId('file-preview-mode-switch');
  expect(within(switcher).getByRole('tab', { name: 'Preview' }).props.accessibilityState.selected).toBe(true);

  await fireEvent.press(within(switcher).getByRole('tab', { name: 'Source' }));
  expect(await screen.findByText('# Heading')).toBeOnTheScreen();
  await first.unmount();

  const second = await render(page(call, { name: 'second.md', path: '/second.md' }));
  expect(await screen.findByText('# Heading')).toBeOnTheScreen();
  expect(screen.queryByText('rendered # Heading\nline two')).not.toBeOnTheScreen();
  await second.unmount();

  const htmlCall = jest.fn().mockResolvedValue({ content: '<h1>Summary</h1><p>Safe report</p>' });
  const htmlView = await render(page(htmlCall, { name: 'report.html', path: '/report.html' }));
  expect(await screen.findByTestId('html-preview-static')).toBeOnTheScreen();
  expect(screen.getByText('Summary')).toBeOnTheScreen();
  expect(screen.getByText('Safe report')).toBeOnTheScreen();
  await htmlView.unmount();

  const htmlLine = await render(page(htmlCall, { name: 'report.html', path: '/report.html', line: 1 }));
  expect(await screen.findByTestId('file-preview-line-active')).toBeOnTheScreen();
  expect(screen.queryByTestId('html-preview-static')).not.toBeOnTheScreen();
  await htmlLine.unmount();

  const htmlNext = await render(page(htmlCall, { name: 'other.html', path: '/other.html' }));
  expect(await screen.findByTestId('html-preview-static')).toBeOnTheScreen();
  await htmlNext.unmount();
});

test('SVG defaults to source, renders safe vectors on preview, and blocks dangerous SVGs', async () => {
  const safeCall = jest.fn().mockResolvedValue({ content: '<svg viewBox="0 0 40 40"><rect width="40" height="40" fill="#123456"/></svg>' });
  const safeView = await render(page(safeCall, { name: 'icon.svg', path: '/icon.svg' }));
  expect(await screen.findByTestId('file-preview-text')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('tab', { name: 'Preview' }));
  expect(await screen.findByTestId('svg-preview-canvas')).toBeOnTheScreen();
  await safeView.unmount();

  const unsafeCall = jest.fn().mockResolvedValue({ content: '<svg viewBox="0 0 10 10"><script>alert(1)</script></svg>' });
  await render(page(unsafeCall, { name: 'evil.svg', path: '/evil.svg' }));
  expect(await screen.findByTestId('svg-preview-blocked')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'View source' }));
  expect(await screen.findByTestId('file-preview-text')).toBeOnTheScreen();
});

test('dangerous HTML is blocked in preview and malformed markdown render stays isolated inside boundary', async () => {
  const unsafeHtml = jest.fn().mockResolvedValue({ content: '<iframe src="https://evil.invalid"></iframe>' });
  const htmlView = await render(page(unsafeHtml, { name: 'evil.html', path: '/evil.html' }));
  expect(await screen.findByTestId('html-preview-blocked')).toBeOnTheScreen();
  expect(screen.getByText('Close')).toBeOnTheScreen();
  await htmlView.unmount();

  const silence = jest.spyOn(console, 'error').mockImplementation(() => {});
  try {
    const mdCall = jest.fn().mockResolvedValue({ content: '# Boom' });
    await render(page(mdCall, { name: 'broken.md', path: '/broken.md' }, {
      markdown: () => { throw new Error('broken renderer'); },
    }));
    expect(await screen.findByText("Couldn't render preview: broken renderer")).toBeOnTheScreen();
    expect(screen.getByText('Close')).toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('button', { name: 'View source' }));
    expect(await screen.findByText('# Boom')).toBeOnTheScreen();
  } finally {
    silence.mockRestore();
  }
});

test('large images prompt before loading, stream to temp disk with progress/cancel, and clean up on unmount', async () => {
  const { storage, active, aborted, removed } = createFakeStorage();
  const largeSize = FILE_PREVIEW_AUTO_LOAD_IMAGE_BYTES + 2048;
  const png = makePngBytes(4032, 3024, 90);
  const part1 = Buffer.from(png.subarray(0, 45)).toString('base64');
  const part2 = Buffer.from(png.subarray(45)).toString('base64');
  const held: (() => void)[] = [];

  const call = jest.fn(async (method: string, params: { offset?: number }) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/big.png', name: 'big.png', size: largeSize, isDir: false }] };
    if (method === 'files.stat') return { files: [{ path: '/tmp/big.png', mtimeMs: 1 }] };
    if (method === 'files.readBytes') {
      if (params.offset === 0) return { data: part1, offset: 45, size: largeSize, eof: false };
      await new Promise<void>(resolve => { held.push(resolve); });
      return { data: part2, offset: 90, size: largeSize, eof: false };
    }
    throw new Error(`unexpected ${method}`);
  });

  const view = await render(page(call, { name: 'big.png', path: '/tmp/big.png' }, { mediaStorage: storage }));
  expect(await screen.findByTestId('file-preview-image-confirm')).toBeOnTheScreen();
  expect(call).not.toHaveBeenCalledWith('files.readBytes', expect.anything(), expect.anything());

  await fireEvent.press(screen.getByRole('button', { name: /Load image/ }));
  expect(await screen.findByRole('button', { name: 'Cancel loading' })).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Cancel loading' }));
  await act(async () => { for (const release of held) release(); });
  expect(await screen.findByText('Loading cancelled.')).toBeOnTheScreen();
  expect(aborted.length).toBeGreaterThanOrEqual(1);
  expect(active.size).toBe(0);

  const fastCall = jest.fn(async (method: string, params: { offset?: number }) => {
    if (method === 'files.stat') return { files: [{ path: '/tmp/big.png', mtimeMs: 1 }] };
    if (method === 'files.readBytes') {
      return params.offset === 0
        ? { data: part1, offset: 45, size: 90, eof: false }
        : { data: part2, offset: 90, size: 90, eof: true };
    }
    throw new Error(`unexpected ${method}`);
  });
  await view.rerender(page(fastCall, { name: 'big.png', path: '/tmp/big.png', size: 90 }, { mediaStorage: storage }));
  const image = await screen.findByLabelText('big.png');
  expect(image.props.source.uri).toMatch(/^file:\/\/\/fake\/cache\/file-previews\/m\/\d+\.png$/);
  expect(image.props.resizeMethod).toBe('resize');
  expect(active.size).toBe(1);
  await view.unmount();
  expect(active.size).toBe(0);
  expect(removed).toHaveLength(1);
});

test('videos require explicit load, pass autoplay=false to injected player, and unsupported files offer safe Copy path', async () => {
  const { storage, active } = createFakeStorage();
  const mp4 = makeMp4Bytes(60);
  const call = jest.fn(async (method: string) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/demo.mp4', name: 'demo.mp4', size: 60, isDir: false }] };
    if (method === 'files.stat') return { files: [{ path: '/tmp/demo.mp4', mtimeMs: 1 }] };
    if (method === 'files.readBytes') return { data: Buffer.from(mp4).toString('base64'), offset: 60, size: 60, eof: true };
    throw new Error(`unexpected ${method}`);
  });
  const player = jest.fn(({ uri, autoplay }: { uri: string; autoplay: boolean }) => <Text>{`video:${uri}:auto=${String(autoplay)}`}</Text>);
  const videoView = await render(page(call, { name: 'demo.mp4', path: '/tmp/demo.mp4' }, { mediaStorage: storage, videoPlayer: player }));
  expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
  expect(player).not.toHaveBeenCalled();

  await fireEvent.press(screen.getByRole('button', { name: 'Load video' }));
  expect(await screen.findByTestId('file-preview-video')).toBeOnTheScreen();
  expect(player).toHaveBeenCalledWith(expect.objectContaining({ autoplay: false, mimeType: 'video/mp4', size: 60 }));
  expect(active.size).toBe(1);
  await videoView.unmount();
  expect(active.size).toBe(0);

  const onCopyPath = jest.fn();
  const dmgCall = jest.fn().mockResolvedValue({ files: [{ path: '/tmp/App.dmg', name: 'App.dmg', size: 2_048, isDir: false }] });
  await render(page(dmgCall, { name: 'App.dmg', path: '/tmp/App.dmg' }, { onCopyPath }));
  expect(await screen.findByTestId('file-preview-unsupported')).toBeOnTheScreen();
  expect(screen.getByText('Disk image')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('button', { name: 'Copy path' }));
  expect(onCopyPath).toHaveBeenCalledWith('/tmp/App.dmg');
});

test('renders HTML with inline styles, colon titles and external links as inert text, and renders Inkscape SVGs', async () => {
  const openUrl = jest.spyOn(Linking, 'openURL').mockResolvedValue(true);
  try {
    const htmlCall = jest.fn().mockResolvedValue({
      content: '<!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml"><body><h1 title="Step 1: Info">Notes</h1><p style="color: red">See <a href="https://example.com/docs">Read docs</a></p></body></html>',
    });
    const htmlView = await render(page(htmlCall, { name: 'notes.html', path: '/tmp/notes.html' }));
    expect(await screen.findByTestId('html-preview-static')).toBeOnTheScreen();
    const linkText = screen.getByText(/Read docs/);
    expect(screen.queryByRole('link')).not.toBeOnTheScreen();
    await fireEvent.press(linkText);
    expect(openUrl).not.toHaveBeenCalled();
    await htmlView.unmount();
  } finally {
    openUrl.mockRestore();
  }

  const svgCall = jest.fn().mockResolvedValue({
    content: '<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" viewBox="0 0 40 40"><sodipodi:namedview/><rect width="40" height="40" style="fill:#123456;stroke:none"/></svg>',
  });
  const svgView = await render(page(svgCall, { name: 'inkscape.svg', path: '/tmp/inkscape.svg' }));
  expect(await screen.findByTestId('file-preview-text')).toBeOnTheScreen();
  await fireEvent.press(screen.getByRole('tab', { name: 'Preview' }));
  expect(await screen.findByTestId('svg-preview-canvas')).toBeOnTheScreen();
  await svgView.unmount();
});

test('long line links scroll far beyond initial window with bounded retries and no scroll reset on rerender', async () => {
  jest.useFakeTimers();
  const scrollToIndex = jest.spyOn(FlatList.prototype, 'scrollToIndex');
  const scrollToOffset = jest.spyOn(FlatList.prototype, 'scrollToOffset');
  try {
    const lines = Array.from({ length: 300 }, (_, i) => `line ${i + 1}: ${'wrapped segment '.repeat(8)}`).join('\n');
    const call = jest.fn().mockResolvedValue({ content: lines });
    const file: FilePreviewFile = { name: 'long.ts', path: '/tmp/long.ts', line: 250 };
    const view = await render(page(call, file));
    const list = await screen.findByTestId('file-preview-text');
    expect(scrollToIndex).toHaveBeenCalledWith({ index: 249, animated: false, viewPosition: 0.25 });
    expect(scrollToOffset).toHaveBeenCalled();

    scrollToIndex.mockImplementation(() => {});
    scrollToOffset.mockImplementation(() => {});
    scrollToIndex.mockClear();
    scrollToOffset.mockClear();

    await act(async () => {
      list.props.onScrollToIndexFailed({ index: 249, highestMeasuredFrameIndex: 12, averageItemLength: 42 });
    });
    expect(scrollToOffset).toHaveBeenLastCalledWith({ offset: 42 * 249, animated: false });
    await act(async () => { jest.advanceTimersByTime(100); });
    expect(scrollToIndex).toHaveBeenCalledTimes(1);
    expect(scrollToIndex).toHaveBeenLastCalledWith({ index: 249, animated: false, viewPosition: 0.25 });

    for (let attempt = 0; attempt < 20; attempt++) {
      await act(async () => {
        list.props.onScrollToIndexFailed({ index: 249, highestMeasuredFrameIndex: 20, averageItemLength: 58 });
      });
      await act(async () => { jest.advanceTimersByTime(100); });
    }
    const callsAfterCap = scrollToIndex.mock.calls.length;
    expect(callsAfterCap).toBeLessThanOrEqual(6);

    await view.rerender(page(call, { ...file }, { title: { textAlign: 'left' } }));
    await act(async () => { jest.advanceTimersByTime(200); });
    expect(scrollToIndex).toHaveBeenCalledTimes(callsAfterCap);
    await view.unmount();
  } finally {
    scrollToIndex.mockRestore();
    scrollToOffset.mockRestore();
    jest.useRealTimers();
  }
});

test('videos without a player show honest unsupported wording and Copy path for all sizes including >25 MiB without downloading', async () => {
  const onCopyPath = jest.fn();
  const largeSize = FILE_PREVIEW_VIDEO_BYTES + 10 * 1024 * 1024;
  const call = jest.fn(async (method: string) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/recording.mp4', name: 'recording.mp4', size: largeSize, isDir: false }] };
    throw new Error(`unexpected ${method}`);
  });
  await render(page(call, { name: 'recording.mp4', path: '/tmp/recording.mp4' }, { onCopyPath }));
  expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
  expect(screen.getByText(/isn't supported/i)).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Load video' })).not.toBeOnTheScreen();
  expect(screen.queryByText(/file_preview_video_bytes/)).not.toBeOnTheScreen();
  expect(call).not.toHaveBeenCalledWith('files.readBytes', expect.anything(), expect.anything());
  await fireEvent.press(screen.getByRole('button', { name: 'Copy path' }));
  expect(onCopyPath).toHaveBeenCalledWith('/tmp/recording.mp4');
});

test('NativeVideoPlayer plays verified local videos with native controls, no autoplay, background pause, codec error and close cleanup', async () => {
  const { storage, active, removed } = createFakeStorage();
  const mp4 = makeMp4Bytes(60);
  const call = jest.fn(async (method: string) => {
    if (method === 'files.inspect') return { files: [{ path: '/tmp/clip.mp4', name: 'clip.mp4', size: 60, isDir: false }] };
    if (method === 'files.stat') return { files: [{ path: '/tmp/clip.mp4', mtimeMs: 1 }] };
    if (method === 'files.readBytes') return { data: Buffer.from(mp4).toString('base64'), offset: 60, size: 60, eof: true };
    throw new Error(`unexpected ${method}`);
  });

  let appStateListener: ((state: AppStateStatus) => void) | undefined;
  const appStateSpy = jest.spyOn(AppState, 'addEventListener').mockImplementation((_type, listener) => {
    appStateListener = listener;
    return { remove: jest.fn() };
  });
  try {
    const view = await render(page(call, { name: 'clip.mp4', path: '/tmp/clip.mp4' }, {
      mediaStorage: storage,
      videoPlayer: NativeVideoPlayer,
      onCopyPath: jest.fn(),
    }));
    expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
    await fireEvent.press(screen.getByRole('button', { name: 'Load video' }));
    const videoView = await screen.findByTestId('file-preview-video-view');
    expect(videoView.props.nativeControls).toBe(true);
    expect(videoView.props.contentFit).toBe('contain');
    expect(videoView.props.allowsPictureInPicture).toBe(false);
    expect(videoView.props.startsPictureInPictureAutomatically).toBe(false);
    const player = videoView.props.player as {
      source: { uri: string; contentType: string };
      loop: boolean;
      staysActiveInBackground: boolean;
      showNowPlayingNotification: boolean;
      play: jest.Mock;
      pause: jest.Mock;
      release: jest.Mock;
      emit: (event: string, payload: unknown) => void;
    };
    expect(player.source.uri).toMatch(/^file:\/\/\/fake\/cache\/file-previews\/m\/\d+\.mp4$/);
    expect(player.source.contentType).toBe('progressive');
    expect(player.loop).toBe(false);
    expect(player.staysActiveInBackground).toBe(false);
    expect(player.showNowPlayingNotification).toBe(false);
    expect(player.play).not.toHaveBeenCalled();
    expect(active.size).toBe(1);

    await act(async () => { appStateListener?.('background'); });
    expect(player.pause).toHaveBeenCalledTimes(1);

    await act(async () => {
      player.emit('statusChange', { status: 'error', error: { message: 'Unsupported codec' } });
    });
    expect(await screen.findByText("Couldn't play clip.mp4: Unsupported codec")).toBeOnTheScreen();
    expect(active.size).toBe(0);
    expect(removed).toHaveLength(1);
    expect(player.release).toHaveBeenCalledTimes(1);
    await fireEvent.press(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByTestId('file-preview-video-confirm')).toBeOnTheScreen();
    expect(call.mock.calls.filter(([method]) => method === 'files.readBytes')).toHaveLength(1);
    await view.unmount();
  } finally {
    appStateSpy.mockRestore();
  }
});

test('NativeVideoPlayer refuses non-file and playlist URIs before touching native playback', async () => {
  const onError = jest.fn();
  const remote = await render(
    <NativeVideoPlayer uri="https://evil.invalid/stream.mp4" mimeType="video/mp4" name="stream.mp4" size={60} autoplay={false} onError={onError} />,
  );
  expect(screen.queryByTestId('file-preview-video-view')).not.toBeOnTheScreen();
  expect(onError).toHaveBeenCalledWith('Only local video files can be played.');
  await remote.unmount();

  onError.mockClear();
  const playlist = await render(
    <NativeVideoPlayer uri="file:///tmp/evil.m3u8" mimeType="video/mp4" name="evil.m3u8" size={60} autoplay={false} onError={onError} />,
  );
  expect(screen.queryByTestId('file-preview-video-view')).not.toBeOnTheScreen();
  expect(onError).toHaveBeenCalledWith('Only local video files can be played.');
  await playlist.unmount();
});
