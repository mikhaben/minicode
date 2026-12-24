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
  htmlRenderer?: (props: { html: string; onError: (message: string) => void }) => ReactNode;
};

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
  static getDerivedStateFromProps(
    props: { resetKey: string },
    state: { error?: string; key?: string },
  ) {
    if (state.key !== props.resetKey) return { error: undefined, key: props.resetKey };
    return null;
  }
  componentDidCatch() {}
  render() {
    if (this.state.error) return this.props.fallback(this.state.error);
    return this.props.children;
  }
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
  htmlRenderer,
}: FilePreviewPageProps) {
  const { width, height } = useWindowDimensions();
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
  const listRef = useRef<FlatList<string>>(null);

  const allowLargeMedia = largeMediaAllowedFor === baseKey;
  const copiedPath = copiedPathFor === baseKey;
  const requestKey = `${baseKey}:${allowLargeMedia ? '1' : '0'}:${reloadNonce}`;
  const renderError = renderErrorState?.key === requestKey ? renderErrorState.message : undefined;

  useEffect(() => {
    const controller = new AbortController();
    controllerRef.current = controller;
    setProgress(undefined);
    setRenderErrorState(undefined);
    let active = true;

    const releaseCurrent = () => {
      disposeRef.current?.();
      disposeRef.current = undefined;
    };
    releaseCurrent();

    void readFilePreview(host, file, environmentId, controller.signal, {
      ...(mediaStorage ? { mediaStorage } : {}),
      allowLargeMedia,
      onProgress: next => {
        if (active && !controller.signal.aborted) setProgress(next);
      },
    }).then(
      preview => {
        if (!active || controller.signal.aborted) {
          if ('dispose' in preview) preview.dispose?.();
          return;
        }
        if ('dispose' in preview && preview.dispose) {
          disposeRef.current = preview.dispose;
        }
        setProgress(undefined);
        setRead({ key: requestKey, preview });
      },
      (failure: unknown) => {
        if (!active) return;
        setProgress(undefined);
        if (controller.signal.aborted) {
          setRead({ key: requestKey, cancelled: true });
          return;
        }
        setRead({ key: requestKey, error: failure instanceof Error ? failure.message : String(failure) });
      },
    );

    return () => {
      active = false;
      controller.abort();
      if (controllerRef.current === controller) controllerRef.current = undefined;
      releaseCurrent();
    };
  }, [host, file, environmentId, mediaStorage, allowLargeMedia, requestKey]);

  const current = read?.key === requestKey ? read : undefined;
  const preview = current?.preview;
  const switchFormat: SwitchablePreviewFormat | undefined =
    preview && (preview.kind === 'markdown' || preview.kind === 'svg' || preview.kind === 'html')
      ? switchablePreviewFormat(preview.kind)
      : undefined;

  const viewMode: FilePreviewViewMode = switchFormat
    ? modeState?.key === baseKey
      ? modeState.mode
      : initialFilePreviewMode(switchFormat, { ...(file.line !== undefined ? { line: file.line } : {}) })
    : 'source';

  const selectMode = useCallback(
    (next: FilePreviewViewMode) => {
      if (!switchFormat) return;
      rememberFilePreviewMode(switchFormat, next);
      setModeState({ key: baseKey, mode: next });
      setRenderErrorState(undefined);
    },
    [switchFormat, baseKey],
  );

  const retry = useCallback(() => {
    setRenderErrorState(undefined);
    setReloadNonce(value => value + 1);
  }, []);

  const cancelLoad = useCallback(() => {
    controllerRef.current?.abort();
  }, []);

  const copyPath = useCallback(() => {
    if (!file.path || !onCopyPath) return;
    void Promise.resolve(onCopyPath(file.path)).then(
      () => setCopiedPathFor(baseKey),
      () => {},
    );
  }, [file.path, onCopyPath, baseKey]);

  const showingSource =
    preview?.kind === 'text' ||
    ((preview?.kind === 'markdown' || preview?.kind === 'svg' || preview?.kind === 'html') && viewMode === 'source');

  const lines = useMemo(
    () =>
      showingSource && preview && 'text' in preview
        ? preview.text.split('\n')
        : [],
    [showingSource, preview],
  );

  const targetLineIndex =
    showingSource && file.line && file.line > 0 && file.line <= lines.length ? file.line - 1 : undefined;

  useEffect(() => {
    if (targetLineIndex === undefined || !listRef.current) return;
    try {
      listRef.current.scrollToIndex({ index: targetLineIndex, animated: false, viewPosition: 0.25 });
    } catch {
    }
  }, [targetLineIndex, requestKey]);

  const topRoom = top + 64;
  const bottomRoom = bottom + 16;
  const room = { paddingTop: topRoom, paddingBottom: bottomRoom, paddingHorizontal: 16 };

  const pathActions = (
    <View style={styles.actions}>
      {file.path && onCopyPath ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
          onPress={copyPath}
          style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
        >
          <Text style={[body, styles.secondaryButtonText]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
        </Pressable>
      ) : null}
    </View>
  );

  const renderFallback = (message: string) => (
    <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
      <Text accessibilityRole="alert" style={[body, styles.centeredText]}>{`Couldn't render preview: ${message}`}</Text>
      <View style={styles.actions}>
        {switchFormat ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="View source"
            onPress={() => selectMode('source')}
            style={[styles.primaryButton, { backgroundColor: accent }]}
          >
            <Text style={[styles.primaryButtonText, { color: accentText }]}>View source</Text>
          </Pressable>
        ) : (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Retry"
            onPress={retry}
            style={[styles.primaryButton, { backgroundColor: accent }]}
          >
            <Text style={[styles.primaryButtonText, { color: accentText }]}>Retry</Text>
          </Pressable>
        )}
      </View>
    </View>
  );

  let content: ReactNode;
  if (!current) {
    const ratio = progress?.total && progress.total > 0 ? Math.min(1, Math.max(0, progress.loaded / progress.total)) : undefined;
    content = (
      <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <ActivityIndicator color={spinner} accessibilityLabel={`Loading ${file.name}`} />
        {progress ? (
          <>
            <View
              accessible
              accessibilityRole="progressbar"
              accessibilityValue={ratio !== undefined ? { min: 0, max: 100, now: Math.round(ratio * 100) } : undefined}
              style={[styles.progressTrack, { backgroundColor: surface }]}
            >
              <View style={[styles.progressFill, { backgroundColor: accent, width: `${Math.round((ratio ?? 0) * 100)}%` }]} />
            </View>
            <Text style={[body, styles.meta]}>
              {progress.total !== undefined
                ? `${formatFileSize(progress.loaded)} of ${formatFileSize(progress.total)}`
                : formatFileSize(progress.loaded)}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Cancel loading"
              onPress={cancelLoad}
              style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
            >
              <Text style={[body, styles.secondaryButtonText]}>Cancel</Text>
            </Pressable>
          </>
        ) : null}
      </View>
    );
  } else if (current.cancelled) {
    content = (
      <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text style={[body, styles.centeredText]}>Loading cancelled.</Text>
        <View style={styles.actions}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Retry"
            onPress={retry}
            style={[styles.primaryButton, { backgroundColor: accent }]}
          >
            <Text style={[styles.primaryButtonText, { color: accentText }]}>Retry</Text>
          </Pressable>
          {file.path && onCopyPath ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
              onPress={copyPath}
              style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
            >
              <Text style={[body, styles.secondaryButtonText]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  } else if (current.error || renderError) {
    content = (
      <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text accessibilityRole="alert" style={[body, styles.centeredText]}>{renderError ?? current.error}</Text>
        <View style={styles.actions}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Retry"
            onPress={retry}
            style={[styles.primaryButton, { backgroundColor: accent }]}
          >
            <Text style={[styles.primaryButtonText, { color: accentText }]}>Retry</Text>
          </Pressable>
          {file.path && onCopyPath ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
              onPress={copyPath}
              style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
            >
              <Text style={[body, styles.secondaryButtonText]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  } else if (preview?.kind === 'binary' || preview?.kind === 'non-utf8') {
    content = (
      <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text accessibilityRole="alert" style={[body, styles.centeredText]}>
          {`${preview.kind === 'binary' ? 'Binary file' : 'Non-UTF-8 file'}, ${preview.size} bytes`}
        </Text>
        {pathActions}
      </View>
    );
  } else if (preview?.kind === 'unsupported') {
    content = (
      <View testID="file-preview-unsupported" style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text style={[title, styles.cardTitle]}>{preview.label}</Text>
        <Text style={[body, styles.centeredText]}>
          {preview.size !== undefined
            ? `${formatFileSize(preview.size)} (${preview.size} bytes) \u00b7 Preview isn't supported for this file type.`
            : "Preview isn't supported for this file type."}
        </Text>
        {file.path ? <Text numberOfLines={2} style={[mono, styles.pathLine]}>{file.path}</Text> : null}
        <View style={styles.actions}>
          {file.path && onCopyPath ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
              onPress={copyPath}
              style={[styles.primaryButton, { backgroundColor: accent }]}
            >
              <Text style={[styles.primaryButtonText, { color: accentText }]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
            </Pressable>
          ) : null}
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Retry"
            onPress={retry}
            style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
          >
            <Text style={[body, styles.secondaryButtonText]}>Retry</Text>
          </Pressable>
        </View>
      </View>
    );
  } else if (preview?.kind === 'image-confirm') {
    content = (
      <View testID="file-preview-image-confirm" style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text style={[title, styles.cardTitle]}>{formatFileSize(preview.size)}</Text>
        <Text style={[body, styles.centeredText]}>Large image. Load it on demand to save bandwidth and memory.</Text>
        <View style={styles.actions}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`Load image (${formatFileSize(preview.size)})`}
            onPress={() => setLargeMediaAllowedFor(baseKey)}
            style={[styles.primaryButton, { backgroundColor: accent }]}
          >
            <Text style={[styles.primaryButtonText, { color: accentText }]}>Load image</Text>
          </Pressable>
          {file.path && onCopyPath ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
              onPress={copyPath}
              style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
            >
              <Text style={[body, styles.secondaryButtonText]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  } else if (preview?.kind === 'video-confirm') {
    content = (
      <View testID="file-preview-video-confirm" style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text style={[title, styles.cardTitle]}>
          {preview.size !== undefined ? `Video \u00b7 ${formatFileSize(preview.size)}` : 'Video'}
        </Text>
        <Text style={[body, styles.centeredText]}>
          {videoPlayer
            ? 'Load this video into temporary storage to play it. Playback never starts automatically.'
            : 'Video playback is not enabled in this build yet.'}
        </Text>
        {file.path ? <Text numberOfLines={2} style={[mono, styles.pathLine]}>{file.path}</Text> : null}
        <View style={styles.actions}>
          {videoPlayer ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Load video"
              onPress={() => setLargeMediaAllowedFor(baseKey)}
              style={[styles.primaryButton, { backgroundColor: accent }]}
            >
              <Text style={[styles.primaryButtonText, { color: accentText }]}>Load video</Text>
            </Pressable>
          ) : null}
          {file.path && onCopyPath ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copiedPath ? 'Path copied' : 'Copy path'}
              onPress={copyPath}
              style={[styles.secondaryButton, { backgroundColor: surface, borderColor: border }]}
            >
              <Text style={[body, styles.secondaryButtonText]}>{copiedPath ? 'Copied path' : 'Copy path'}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  } else if (preview?.kind === 'video') {
    content = videoPlayer ? (
      <PreviewBoundary resetKey={requestKey} fallback={renderFallback}>
        <View testID="file-preview-video" style={[styles.videoWrap, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
          <RenderSlot
            render={videoPlayer}
            value={{
              uri: preview.uri,
              mimeType: preview.mimeType,
              name: file.name,
              size: preview.size,
              autoplay: false,
              onError: message => setRenderErrorState({ key: requestKey, message }),
            }}
          />
        </View>
      </PreviewBoundary>
    ) : (
      <View style={[styles.center, { paddingTop: topRoom, paddingBottom: bottomRoom }]}>
        <Text style={[body, styles.centeredText]}>Video playback is not enabled in this build yet.</Text>
        {pathActions}
      </View>
    );
  } else if (preview?.kind === 'image') {
    const fitted = imageDisplaySize(preview.dimensions, { width, height: Math.max(120, height - topRoom - bottomRoom) });
    const metaParts = [
      preview.dimensions ? `${preview.dimensions.width} \u00d7 ${preview.dimensions.height}` : undefined,
      preview.size !== undefined ? formatFileSize(preview.size) : undefined,
    ].filter(Boolean);
    content = (
      <View style={styles.flex}>
        <ScrollView
          maximumZoomScale={4}
          minimumZoomScale={1}
          centerContent
          contentContainerStyle={[styles.imageStage, { paddingTop: topRoom, paddingBottom: bottomRoom }]}
        >
          <Image
            source={{ uri: preview.uri }}
            accessibilityLabel={file.name}
            resizeMode="contain"
            resizeMethod="resize"
            onError={() => setRenderErrorState({ key: requestKey, message: `Couldn't decode ${file.name}` })}
            style={{ width: fitted.width, height: fitted.height }}
          />
        </ScrollView>
        {metaParts.length ? (
          <View pointerEvents="none" style={[styles.footer, { bottom: bottom + 12, backgroundColor: surface, borderColor: border }]}>
            <Text style={[body, styles.footerText]}>{metaParts.join(' \u00b7 ')}</Text>
          </View>
        ) : null}
      </View>
    );
  } else if (preview?.kind === 'markdown' && viewMode === 'preview') {
    content = (
      <PreviewBoundary resetKey={`${requestKey}:md`} fallback={renderFallback}>
        <ScrollView testID="file-preview-markdown" contentContainerStyle={room}>
          <RenderSlot render={markdown} value={preview.text} />
        </ScrollView>
      </PreviewBoundary>
    );
  } else if (preview?.kind === 'svg' && viewMode === 'preview') {
    content = (
      <PreviewBoundary resetKey={`${requestKey}:svg`} fallback={renderFallback}>
        <SvgFilePreview
          source={preview.text}
          name={file.name}
          topPadding={topRoom}
          bottomPadding={bottomRoom}
          body={body}
          surface={surface}
          border={border}
          accent={accent}
          accentText={accentText}
          onViewSource={() => selectMode('source')}
        />
      </PreviewBoundary>
    );
  } else if (preview?.kind === 'html' && viewMode === 'preview') {
    content = (
      <PreviewBoundary resetKey={`${requestKey}:html`} fallback={renderFallback}>
        <StaticHtmlPreview
          source={preview.text}
          topPadding={topRoom}
          bottomPadding={bottomRoom}
          title={title}
          body={body}
          mono={mono}
          surface={surface}
          border={border}
          accent={accent}
          accentText={accentText}
          onViewSource={() => selectMode('source')}
          {...(htmlRenderer ? { htmlRenderer } : {})}
        />
      </PreviewBoundary>
    );
  } else {
    content = (
      <FlatList
        ref={listRef}
        testID="file-preview-text"
        data={lines}
        keyExtractor={(_, index) => String(index)}
        contentContainerStyle={room}
        onScrollToIndexFailed={() => {}}
        renderItem={({ item, index }) => {
          const highlighted = targetLineIndex === index;
          return (
            <View
              testID={highlighted ? 'file-preview-line-active' : undefined}
              style={highlighted ? [styles.activeLine, { backgroundColor: surface, borderLeftColor: accent }] : undefined}
            >
              <Text selectable style={mono}>{item || ' '}</Text>
            </View>
          );
        }}
      />
    );
  }

  return (
    <View testID="file-preview" style={[styles.flex, { backgroundColor: background }]}>
      {content}
      <View pointerEvents="box-none" style={[styles.header, { top: top + 8 }]}>
        <Text numberOfLines={1} accessibilityRole="header" style={[{ flex: 1, textAlign: 'right' }, title]}>{file.name}</Text>
        {switchFormat ? (
          <View
            testID="file-preview-mode-switch"
            accessibilityRole="tablist"
            style={[styles.switcher, { backgroundColor: surface, borderColor: border }]}
          >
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
                  onPress={() => selectMode(mode)}
                  style={[styles.switchTab, selected && { backgroundColor: accent }]}
                >
                  <Text style={[styles.switchLabel, selected ? { color: accentText } : { color: title.color ?? body.color }]}>
                    {label}
                  </Text>
                </Pressable>
              );
            })}
          </View>
        ) : null}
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
  centeredText: { textAlign: 'center' },
  cardTitle: { textAlign: 'center', fontSize: 17, fontWeight: '600' },
  pathLine: { textAlign: 'center', opacity: 0.7 },
  meta: { fontVariant: ['tabular-nums'], opacity: 0.8 },
  progressTrack: { width: 220, maxWidth: '100%', height: 6, borderRadius: RADIUS.native.pill, overflow: 'hidden' },
  progressFill: { height: 6, borderRadius: RADIUS.native.pill },
  actions: { flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', justifyContent: 'center', gap: 10, marginTop: 4 },
  primaryButton: { paddingHorizontal: 16, paddingVertical: 10, borderRadius: RADIUS.native.pill, minHeight: 40, justifyContent: 'center' },
  primaryButtonText: { fontSize: 14, fontWeight: '600' },
  secondaryButton: { paddingHorizontal: 14, paddingVertical: 9, borderRadius: RADIUS.native.pill, borderWidth: 1, minHeight: 40, justifyContent: 'center' },
  secondaryButtonText: { fontSize: 14, fontWeight: '600' },
  imageStage: { flexGrow: 1, alignItems: 'center', justifyContent: 'center' },
  footer: { position: 'absolute', alignSelf: 'center', paddingHorizontal: 12, paddingVertical: 5, borderRadius: RADIUS.native.pill, borderWidth: 1 },
  footerText: { fontSize: 12, fontVariant: ['tabular-nums'] },
  videoWrap: { flex: 1, justifyContent: 'center' },
  activeLine: { borderLeftWidth: 3, paddingLeft: 6, marginLeft: -9 },
});
