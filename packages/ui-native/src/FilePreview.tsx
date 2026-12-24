import { Component, createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  ActivityIndicator,
  FlatList,
  Image,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
  useWindowDimensions,
  type ColorValue,
  type TextStyle,
} from 'react-native';
import {
  formatFileSize,
  imageDisplaySize,
  initialFilePreviewMode,
  readFilePreview,
  rememberFilePreviewMode,
  switchablePreviewFormat,
  type FilePreview as Preview,
  type FilePreviewFile,
  type FilePreviewLocation,
  type FilePreviewProgress,
  type FilePreviewViewMode,
  type PreviewMediaStorage,
  type SwitchablePreviewFormat,
} from '@minicode/core';
import { DEFAULT_APPEARANCE, deriveTheme, RADIUS } from '@minicode/theme';
import { PreviewNotice, type NoticeAction, type PreviewTone } from './PreviewNotice';
import { StaticHtmlPreview } from './StaticHtmlPreview';
import { SvgFilePreview } from './SvgFilePreview';

const FALLBACK_THEME = deriveTheme(DEFAULT_APPEARANCE);

export type FileOpen = {
  openFile(file: FilePreviewFile): void;
  openReference(reference: string, location?: FilePreviewLocation): void;
};
const FileOpenContext = createContext<FileOpen | undefined>(undefined);
export const FileOpenProvider = FileOpenContext.Provider;
export const useFileOpen = () => useContext(FileOpenContext);

type Read = { key: string; preview?: Preview; error?: string; cancelled?: boolean };

export type FilePreviewVideoProps = {
  uri: string;
  mimeType: string;
  name: string;
  size: number;
  autoplay: false;
  onError: (message: string) => void;
};

export type FilePreviewPageProps = {
  host: Parameters<typeof readFilePreview>[0];
  environmentId?: string;
  file: FilePreviewFile;
  top: number;
  bottom: number;
  background: ColorValue;
  spinner: ColorValue;
  title: TextStyle;
  body: TextStyle;
  mono: TextStyle;
  close: ReactNode;
  markdown(text: string): ReactNode;
  mediaStorage?: PreviewMediaStorage;
  onCopyPath?: (path: string) => void | Promise<void>;
  surface?: ColorValue;
  border?: ColorValue;
  accent?: ColorValue;
  accentText?: ColorValue;
  videoPlayer?: (props: FilePreviewVideoProps) => ReactNode;
};

type NoticeSpec = {
  testID?: string;
  heading?: string;
  message: string;
  alert?: boolean;
  path?: string | null;
  actions: NoticeAction[];
};

function noticeForState(params: {
  current: Read;
  renderError?: string;
  file: FilePreviewFile;
  hasVideoPlayer: boolean;
  copyAction?: NoticeAction;
  onRetry: () => void;
  onAllowLarge: () => void;
}): NoticeSpec | undefined {
  const { current, renderError, file, hasVideoPlayer, copyAction, onRetry, onAllowLarge } = params;
  const join = (...items: (NoticeAction | undefined)[]) => items.filter((item): item is NoticeAction => !!item);
  const retryAction: NoticeAction = { label: 'Retry', primary: true, onPress: onRetry };
  if (current.cancelled) return { message: 'Loading cancelled.', actions: join(retryAction, copyAction) };
  if (current.error || renderError) return { alert: true, message: renderError ?? current.error!, actions: join(retryAction, copyAction) };
  const preview = current.preview;
  if (!preview) return undefined;
  if (preview.kind === 'binary' || preview.kind === 'non-utf8') {
    return { alert: true, message: `${preview.kind === 'binary' ? 'Binary file' : 'Non-UTF-8 file'}, ${preview.size} bytes`, actions: join(copyAction) };
  }
  if (preview.kind === 'unsupported') {
    const message = preview.size !== undefined
      ? `${formatFileSize(preview.size)} (${preview.size} bytes) \u00b7 Preview isn't supported for this file type.`
      : "Preview isn't supported for this file type.";
    return {
      testID: 'file-preview-unsupported',
      heading: preview.label,
      message,
      path: file.path,
      actions: join(copyAction ? { ...copyAction, primary: true } : undefined, { label: 'Retry', onPress: onRetry }),
    };
  }
  if (preview.kind === 'image-confirm') {
    return {
      testID: 'file-preview-image-confirm',
      heading: formatFileSize(preview.size),
      message: 'Large image. Load it on demand to save bandwidth and memory.',
      actions: join({ label: 'Load image', accessibilityLabel: `Load image (${formatFileSize(preview.size)})`, primary: true, onPress: onAllowLarge }, copyAction),
    };
  }
  if (preview.kind === 'video-confirm') {
    return {
      testID: 'file-preview-video-confirm',
      heading: preview.size !== undefined ? `Video \u00b7 ${formatFileSize(preview.size)}` : 'Video',
      message: hasVideoPlayer
        ? 'The full video downloads before playback. Your device may not support this format.'
        : "Video playback isn't supported in this build.",
      path: file.path,
      actions: join(
        hasVideoPlayer ? { label: 'Load video', primary: true, onPress: onAllowLarge } : undefined,
        copyAction ? (hasVideoPlayer ? copyAction : { ...copyAction, primary: true }) : undefined,
      ),
    };
  }
  if (preview.kind === 'video' && !hasVideoPlayer) {
    return {
      message: "Video playback isn't supported in this build.",
      path: file.path,
      actions: join(copyAction ? { ...copyAction, primary: true } : undefined),
    };
  }
  return undefined;
}

function RenderSlot<T>({ render, value }: { render: (value: T) => ReactNode; value: T }) {
  return <>{render(value)}</>;
}

class PreviewBoundary extends Component<
  { resetKey: string; fallback: (message: string) => ReactNode; children: ReactNode },
  { error?: string; key?: string }
> {
  state: { error?: string; key?: string } = {};
  static getDerivedStateFromError(error: unknown) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
  static getDerivedStateFromProps(props: { resetKey: string }, state: { error?: string; key?: string }) {
    return state.key !== props.resetKey ? { error: undefined, key: props.resetKey } : null;
  }
  componentDidCatch() {}
  render() {
    return this.state.error ? this.props.fallback(this.state.error) : this.props.children;
  }
}

function LoadingState({
  name,
  spinner,
  progress,
  topRoom,
  bottomRoom,
  tone,
  onCancel,
}: {
  name: string;
  spinner: ColorValue;
  progress?: FilePreviewProgress;
  topRoom: number;
  bottomRoom: number;
  tone: PreviewTone;
  onCancel: () => void;
}) {
  const ratio = progress?.total && progress.total > 0 ? Math.min(1, Math.max(0, progress.loaded / progress.total)) : undefined;
  return (
    <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
      <ActivityIndicator color={spinner} accessibilityLabel={`Loading ${name}`} />
      {progress ? (
        <>
          <View
            accessible
            accessibilityRole="progressbar"
            accessibilityValue={ratio !== undefined ? { min: 0, max: 100, now: Math.round(ratio * 100) } : undefined}
            style={[styles.progressTrack, { backgroundColor: tone.surface }]}
          >
            <View style={[styles.progressFill, { backgroundColor: tone.accent, width: `${Math.round((ratio ?? 0) * 100)}%` }]} />
          </View>
          <Text style={[tone.body, styles.meta]}>
            {progress.total !== undefined ? `${formatFileSize(progress.loaded)} of ${formatFileSize(progress.total)}` : formatFileSize(progress.loaded)}
          </Text>
          <Pressable accessibilityRole="button" accessibilityLabel="Cancel loading" onPress={onCancel} style={[styles.cancel, { backgroundColor: tone.surface, borderColor: tone.border }]}>
            <Text style={[tone.body, styles.cancelText]}>Cancel</Text>
          </Pressable>
        </>
      ) : null}
    </View>
  );
}

function ModeSwitcher({
  viewMode,
  tone,
  onSelect,
}: {
  viewMode: FilePreviewViewMode;
  tone: PreviewTone;
  onSelect: (mode: FilePreviewViewMode) => void;
}) {
  return (
    <View testID="file-preview-mode-switch" accessibilityRole="tablist" style={[styles.switcher, { backgroundColor: tone.surface, borderColor: tone.border }]}>
      {(['preview', 'source'] as const).map(mode => {
        const selected = viewMode === mode;
        const label = mode === 'preview' ? 'Preview' : 'Source';
        return (
          <Pressable
            key={mode}
            accessibilityRole="tab"
            accessibilityLabel={label}
            accessibilityState={{ selected }}
            hitSlop={4}
            onPress={() => onSelect(mode)}
            style={[styles.switchTab, selected && { backgroundColor: tone.accent }]}
          >
            <Text style={[styles.switchLabel, { color: selected ? tone.accentText : tone.title?.color ?? tone.body.color }]}>{label}</Text>
          </Pressable>
        );
      })}
    </View>
  );
}

function ImageStage({
  uri,
  name,
  dimensions,
  size,
  topRoom,
  bottomRoom,
  bottom,
  tone,
  onError,
}: {
  uri: string;
  name: string;
  dimensions?: { width: number; height: number };
  size?: number;
  topRoom: number;
  bottomRoom: number;
  bottom: number;
  tone: PreviewTone;
  onError: () => void;
}) {
  const { width, height } = useWindowDimensions();
  const fitted = imageDisplaySize(dimensions, { width, height: Math.max(120, height - topRoom - bottomRoom) });
  const metaParts = [
    dimensions ? `${dimensions.width} \u00d7 ${dimensions.height}` : undefined,
    size !== undefined ? formatFileSize(size) : undefined,
  ].filter(Boolean);
  return (
    <View style={styles.flex}>
      <ScrollView maximumZoomScale={4} minimumZoomScale={1} centerContent contentContainerStyle={[styles.imageStage, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Image source={{ uri }} accessibilityLabel={name} resizeMode="contain" resizeMethod="resize" onError={onError} style={fitted} />
      </ScrollView>
      {metaParts.length ? (
        <View pointerEvents="none" style={[styles.footer, { bottom: bottom + 12, backgroundColor: tone.surface, borderColor: tone.border }]}>
          <Text style={[tone.body, styles.footerText]}>{metaParts.join(' \u00b7 ')}</Text>
        </View>
      ) : null}
    </View>
  );
}

const MAX_SCROLL_RETRIES = 6;

function SourceLines({
  text,
  line,
  resetKey,
  room,
  tone,
}: {
  text: string;
  line?: number;
  resetKey: string;
  room: { paddingTop: number; paddingBottom: number; paddingHorizontal: number };
  tone: PreviewTone;
}) {
  const listRef = useRef<FlatList<string>>(null);
  const lines = useMemo(() => text.split('\n'), [text]);
  const target = line && line > 0 && line <= lines.length ? line - 1 : undefined;
  const navKey = target !== undefined ? `${resetKey}:${target}` : undefined;
  const pendingTargetRef = useRef<number | undefined>(undefined);
  const retriesRef = useRef(0);
  const timerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const cancelRetry = useCallback(() => {
    if (timerRef.current !== undefined) {
      clearTimeout(timerRef.current);
      timerRef.current = undefined;
    }
    pendingTargetRef.current = undefined;
  }, []);

  useEffect(() => {
    if (!navKey || target === undefined || !listRef.current) return;
    retriesRef.current = 0;
    pendingTargetRef.current = target;
    try { listRef.current.scrollToIndex({ index: target, animated: false, viewPosition: 0.25 }); } catch {}
    return cancelRetry;
  }, [navKey, target, cancelRetry]);

  const handleScrollFailed = useCallback((info: { index: number; averageItemLength: number }) => {
    if (pendingTargetRef.current !== info.index) return;
    if (retriesRef.current >= MAX_SCROLL_RETRIES) {
      cancelRetry();
      return;
    }
    retriesRef.current += 1;
    const step = info.averageItemLength > 0 ? info.averageItemLength : 20;
    try { listRef.current?.scrollToOffset({ offset: Math.max(0, step * info.index), animated: false }); } catch {}
    if (timerRef.current !== undefined) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = undefined;
      if (pendingTargetRef.current !== info.index) return;
      try { listRef.current?.scrollToIndex({ index: info.index, animated: false, viewPosition: 0.25 }); } catch {}
    }, 50);
  }, [cancelRetry]);

  return (
    <FlatList
      ref={listRef}
      testID="file-preview-text"
      data={lines}
      keyExtractor={(_, index) => String(index)}
      contentContainerStyle={room}
      onScrollBeginDrag={cancelRetry}
      onScrollToIndexFailed={handleScrollFailed}
      renderItem={({ item, index }) => (
        <View
          testID={target === index ? 'file-preview-line-active' : undefined}
          style={target === index ? [styles.activeLine, { backgroundColor: tone.surface, borderLeftColor: tone.accent }] : undefined}
        >
          <Text selectable style={tone.mono}>{item || ' '}</Text>
        </View>
      )}
    />
  );
}

function ReadyPreview({
  preview,
  file,
  viewMode,
  requestKey,
  topRoom,
  bottomRoom,
  bottom,
  tone,
  markdown,
  videoPlayer,
  onViewSource,
  onError,
  fallback,
}: {
  preview: Preview;
  file: FilePreviewFile;
  viewMode: FilePreviewViewMode;
  requestKey: string;
  topRoom: number;
  bottomRoom: number;
  bottom: number;
  tone: PreviewTone;
  markdown: (text: string) => ReactNode;
  videoPlayer?: (props: FilePreviewVideoProps) => ReactNode;
  onViewSource: () => void;
  onError: (message: string) => void;
  fallback: (message: string) => ReactNode;
}) {
  const room = { paddingTop: topRoom, paddingBottom: bottomRoom, paddingHorizontal: 16 };
  if (preview.kind === 'video' && videoPlayer) {
    return (
      <PreviewBoundary resetKey={requestKey} fallback={fallback}>
        <View testID="file-preview-video" style={[styles.videoWrap, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
          <RenderSlot render={videoPlayer} value={{ uri: preview.uri, mimeType: preview.mimeType, name: file.name, size: preview.size, autoplay: false, onError }} />
        </View>
      </PreviewBoundary>
    );
  }
  if (preview.kind === 'image') {
    return <ImageStage uri={preview.uri} name={file.name} dimensions={preview.dimensions} size={preview.size} topRoom={topRoom} bottomRoom={bottomRoom} bottom={bottom} tone={tone} onError={() => onError(`Couldn't decode ${file.name}`)} />;
  }
  if (preview.kind === 'markdown' && viewMode === 'preview') {
    return (
      <PreviewBoundary resetKey={`${requestKey}:md`} fallback={fallback}>
        <ScrollView testID="file-preview-markdown" contentContainerStyle={room}><RenderSlot render={markdown} value={preview.text} /></ScrollView>
      </PreviewBoundary>
    );
  }
  if (preview.kind === 'svg' && viewMode === 'preview') {
    return (
      <PreviewBoundary resetKey={`${requestKey}:svg`} fallback={fallback}>
        <SvgFilePreview source={preview.text} name={file.name} topPadding={topRoom} bottomPadding={bottomRoom} tone={tone} onViewSource={onViewSource} />
      </PreviewBoundary>
    );
  }
  if (preview.kind === 'html' && viewMode === 'preview') {
    return (
      <PreviewBoundary resetKey={`${requestKey}:html`} fallback={fallback}>
        <StaticHtmlPreview source={preview.text} topPadding={topRoom} bottomPadding={bottomRoom} tone={tone} onViewSource={onViewSource} />
      </PreviewBoundary>
    );
  }
  return <SourceLines text={'text' in preview ? preview.text : ''} line={file.line} resetKey={requestKey} room={room} tone={tone} />;
}

export function FilePreviewPage({
  host,
  environmentId,
  file,
  top,
  bottom,
  background,
  spinner,
  title,
  body,
  mono,
  close,
  markdown,
  mediaStorage,
  onCopyPath,
  surface = FALLBACK_THEME.fillHover,
  border = FALLBACK_THEME.strokeControl,
  accent = FALLBACK_THEME.accent,
  accentText = FALLBACK_THEME.onAccent,
  videoPlayer,
}: FilePreviewPageProps) {
  const baseKey = JSON.stringify([environmentId, file.blobId, file.path, file.name, file.line]);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [largeMediaAllowedFor, setLargeMediaAllowedFor] = useState<string>();
  const [progress, setProgress] = useState<FilePreviewProgress>();
  const [read, setRead] = useState<Read>();
  const [copiedPathFor, setCopiedPathFor] = useState<string>();
  const [renderErrorState, setRenderErrorState] = useState<{ key: string; message: string }>();
  const [modeState, setModeState] = useState<{ key: string; mode: FilePreviewViewMode }>();
  const controllerRef = useRef<AbortController | undefined>(undefined);
  const disposeRef = useRef<(() => void) | undefined>(undefined);

  const hasVideoPlayer = !!videoPlayer;
  const allowLargeMedia = largeMediaAllowedFor === baseKey;
  const copiedPath = copiedPathFor === baseKey;
  const requestKey = `${baseKey}:${allowLargeMedia ? '1' : '0'}:${reloadNonce}`;
  const renderError = renderErrorState?.key === requestKey ? renderErrorState.message : undefined;
  const tone = useMemo<PreviewTone>(() => ({ body, title, mono, surface, border, accent, accentText }), [body, title, mono, surface, border, accent, accentText]);

  useEffect(() => {
    const controller = new AbortController();
    controllerRef.current = controller;
    setProgress(undefined);
    setRenderErrorState(undefined);
    let active = true;
    const release = () => { disposeRef.current?.(); disposeRef.current = undefined; };
    release();

    void readFilePreview(host, file, environmentId, controller.signal, {
      ...(mediaStorage ? { mediaStorage } : {}),
      allowLargeMedia,
      videoPlaybackSupported: hasVideoPlayer,
      onProgress: next => { if (active && !controller.signal.aborted) setProgress(next); },
    }).then(
      preview => {
        if (!active || controller.signal.aborted) { if ('dispose' in preview) preview.dispose?.(); return; }
        if ('dispose' in preview && preview.dispose) disposeRef.current = preview.dispose;
        setProgress(undefined);
        setRead({ key: requestKey, preview });
      },
      (failure: unknown) => {
        if (!active) return;
        setProgress(undefined);
        setRead(controller.signal.aborted ? { key: requestKey, cancelled: true } : { key: requestKey, error: failure instanceof Error ? failure.message : String(failure) });
      },
    );

    return () => {
      active = false;
      controller.abort();
      if (controllerRef.current === controller) controllerRef.current = undefined;
      release();
    };
  }, [host, file, environmentId, mediaStorage, allowLargeMedia, hasVideoPlayer, requestKey]);

  const current = read?.key === requestKey ? read : undefined;
  const preview = current?.preview;
  const switchFormat: SwitchablePreviewFormat | undefined =
    preview && (preview.kind === 'markdown' || preview.kind === 'svg' || preview.kind === 'html')
      ? switchablePreviewFormat(preview.kind)
      : undefined;
  const viewMode: FilePreviewViewMode = switchFormat
    ? modeState?.key === baseKey ? modeState.mode : initialFilePreviewMode(switchFormat, { ...(file.line !== undefined ? { line: file.line } : {}) })
    : 'source';

  const selectMode = useCallback((next: FilePreviewViewMode) => {
    if (!switchFormat) return;
    rememberFilePreviewMode(switchFormat, next);
    setModeState({ key: baseKey, mode: next });
    setRenderErrorState(undefined);
  }, [switchFormat, baseKey]);
  const retry = useCallback(() => {
    setLargeMediaAllowedFor(undefined);
    setReloadNonce(v => v + 1);
  }, []);
  const cancelLoad = useCallback(() => { controllerRef.current?.abort(); }, []);
  const allowLarge = useCallback(() => setLargeMediaAllowedFor(baseKey), [baseKey]);
  const copyAction: NoticeAction | undefined = file.path && onCopyPath
    ? {
        label: copiedPath ? 'Copied path' : 'Copy path',
        accessibilityLabel: copiedPath ? 'Path copied' : 'Copy path',
        onPress: () => { void Promise.resolve(onCopyPath(file.path!)).then(() => setCopiedPathFor(baseKey), () => {}); },
      }
    : undefined;

  const topRoom = top + 64;
  const bottomRoom = bottom + 16;
  const notice = current
    ? noticeForState({ current, renderError, file, hasVideoPlayer: !!videoPlayer, copyAction, onRetry: retry, onAllowLarge: allowLarge })
    : undefined;
  const boundaryFallback = (message: string) => (
    <PreviewNotice
      alert
      message={`Couldn't render preview: ${message}`}
      topPadding={topRoom}
      bottomPadding={bottomRoom}
      tone={tone}
      actions={[switchFormat ? { label: 'View source', primary: true, onPress: () => selectMode('source') } : { label: 'Retry', primary: true, onPress: retry }]}
    />
  );

  return (
    <View testID="file-preview" style={[styles.flex, { backgroundColor: background }]}>
      {!current ? (
        <LoadingState name={file.name} spinner={spinner} progress={progress} topRoom={topRoom} bottomRoom={bottomRoom} tone={tone} onCancel={cancelLoad} />
      ) : notice ? (
        <PreviewNotice {...notice} topPadding={topRoom} bottomPadding={bottomRoom} tone={tone} />
      ) : preview ? (
        <ReadyPreview
          preview={preview}
          file={file}
          viewMode={viewMode}
          requestKey={requestKey}
          topRoom={topRoom}
          bottomRoom={bottomRoom}
          bottom={bottom}
          tone={tone}
          markdown={markdown}
          videoPlayer={videoPlayer}
          onViewSource={() => selectMode('source')}
          onError={message => {
            disposeRef.current?.();
            disposeRef.current = undefined;
            setRenderErrorState({ key: requestKey, message });
          }}
          fallback={boundaryFallback}
        />
      ) : null}
      <View pointerEvents="box-none" style={[styles.header, { top: top + 8 }]}>
        <Text numberOfLines={1} accessibilityRole="header" style={[{ flex: 1, textAlign: 'right' }, title]}>{file.name}</Text>
        {switchFormat ? <ModeSwitcher viewMode={viewMode} tone={tone} onSelect={selectMode} /> : null}
        {close}
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  flex: { flex: 1 },
  header: { position: 'absolute', left: 16, right: 16, flexDirection: 'row', alignItems: 'center', gap: 10 },
  switcher: { flexDirection: 'row', alignItems: 'center', borderRadius: RADIUS.native.pill, borderWidth: 1, padding: 2 },
  switchTab: { paddingHorizontal: 10, paddingVertical: 6, borderRadius: RADIUS.native.pill, minHeight: 30, justifyContent: 'center' },
  switchLabel: { fontSize: 12, fontWeight: '600' },
  center: { flex: 1, alignItems: 'center', justifyContent: 'center', paddingHorizontal: 24, gap: 12 },
  meta: { fontVariant: ['tabular-nums'], opacity: 0.8 },
  progressTrack: { width: 220, maxWidth: '100%', height: 6, borderRadius: RADIUS.native.pill, overflow: 'hidden' },
  progressFill: { height: 6, borderRadius: RADIUS.native.pill },
  cancel: { paddingHorizontal: 14, paddingVertical: 9, borderRadius: RADIUS.native.pill, borderWidth: 1, minHeight: 40, justifyContent: 'center' },
  cancelText: { fontSize: 14, fontWeight: '600' },
  imageStage: { flexGrow: 1, alignItems: 'center', justifyContent: 'center' },
  footer: { position: 'absolute', alignSelf: 'center', paddingHorizontal: 12, paddingVertical: 5, borderRadius: RADIUS.native.pill, borderWidth: 1 },
  footerText: { fontSize: 12, fontVariant: ['tabular-nums'] },
  videoWrap: { flex: 1, justifyContent: 'center' },
  activeLine: { borderLeftWidth: 3, paddingLeft: 6, marginLeft: -9 },
});
