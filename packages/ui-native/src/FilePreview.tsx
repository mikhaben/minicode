import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { ActivityIndicator, FlatList, Image, ScrollView, Text, View, useWindowDimensions, type ColorValue, type TextStyle } from 'react-native';
import { readFilePreview, type FilePreview as Preview, type FilePreviewFile } from '@minicode/core';

/** Opens a message's file or an agent's file reference; absent where the screen has no viewer. */
export type FileOpen = { openFile(file: FilePreviewFile): void; openReference(reference: string): void };
const FileOpenContext = createContext<FileOpen | undefined>(undefined);
export const FileOpenProvider = FileOpenContext.Provider;
export const useFileOpen = () => useContext(FileOpenContext);

type Read = { key: string; preview?: Preview; error?: string };

/**
 * A file's read-only page: an image that pinches, Markdown as a message draws it, any other text line by line.
 * Text scrolls as a list because a single iOS Text over a few hundred KB stalls its layout. Each app supplies the look, the close button and its Markdown.
 */
export function FilePreviewPage({ host, environmentId, file, top, bottom, background, spinner, title, body, mono, close, markdown }: {
  host: Parameters<typeof readFilePreview>[0]; environmentId?: string; file: FilePreviewFile; top: number; bottom: number;
  background: ColorValue; spinner: ColorValue; title: TextStyle; body: TextStyle; mono: TextStyle; close: ReactNode; markdown(text: string): ReactNode;
}) {
  const { width, height } = useWindowDimensions();
  const key = JSON.stringify([environmentId, file.blobId, file.path]);
  const [read, setRead] = useState<Read>();
  useEffect(() => {
    const controller = new AbortController();
    void readFilePreview(host, file, environmentId, controller.signal).then(preview => {
      if (!controller.signal.aborted) setRead({ key, preview });
    }, (failure: unknown) => { if (!controller.signal.aborted) setRead({ key, error: failure instanceof Error ? failure.message : String(failure) }); });
    return () => controller.abort();
  }, [host, file, environmentId, key]);
  const current = read?.key === key ? read : undefined, preview = current?.preview;
  const lines = useMemo(() => preview?.kind === 'text' ? preview.text.split('\n') : [], [preview]);
  const room = { paddingTop: top + 56, paddingBottom: bottom + 16, paddingHorizontal: 16 };
  return <View testID="file-preview" style={{ flex: 1, backgroundColor: background }}>
    {!current ? <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center' }}><ActivityIndicator color={spinner} accessibilityLabel={`Loading ${file.name}`} /></View>
      : current.error ? <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center', padding: 24 }}><Text accessibilityRole="alert" style={[body, { textAlign: 'center' }]}>{current.error}</Text></View>
      : preview?.kind === 'binary' || preview?.kind === 'non-utf8' ? <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center', padding: 24 }}><Text accessibilityRole="alert" style={[body, { textAlign: 'center' }]}>{`${preview.kind === 'binary' ? 'Binary file' : 'Non-UTF-8 file'}, ${preview.size} bytes`}</Text></View>
      : preview?.kind === 'image' ? <ScrollView maximumZoomScale={4} minimumZoomScale={1} centerContent contentContainerStyle={{ flexGrow: 1, alignItems: 'center', justifyContent: 'center' }}><Image source={{ uri: preview.uri }} accessibilityLabel={file.name} resizeMode="contain" style={{ width, height }} /></ScrollView>
      : preview?.kind === 'markdown' ? <ScrollView contentContainerStyle={room}>{markdown(preview.text)}</ScrollView>
      : <FlatList testID="file-preview-text" data={lines} keyExtractor={(_, index) => String(index)} contentContainerStyle={room} renderItem={({ item }) => <Text selectable style={mono}>{item || ' '}</Text>} />}
    <View pointerEvents="box-none" style={{ position: 'absolute', top: top + 8, left: 16, right: 16, flexDirection: 'row', alignItems: 'center', gap: 12 }}>
      <Text numberOfLines={1} accessibilityRole="header" style={[{ flex: 1, textAlign: 'right' }, title]}>{file.name}</Text>
      {close}
    </View>
  </View>;
}
