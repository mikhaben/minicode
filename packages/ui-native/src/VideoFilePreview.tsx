import { useEffect, useRef } from 'react';
import { AppState, StyleSheet } from 'react-native';
import { VideoView, useVideoPlayer } from 'expo-video';
import type { FilePreviewVideoProps } from './FilePreview';

const PLAYLIST_EXT = /\.(?:m3u8?|mpd|pls|asx|smil|xspf|ram)$/i;

function isSafeLocalVideoUri(uri: string): boolean {
  if (!uri.startsWith('file://')) return false;
  const base = uri.split(/[?#]/)[0] ?? '';
  return !PLAYLIST_EXT.test(base);
}

export function NativeVideoPlayer({ uri, name, onError }: FilePreviewVideoProps) {
  const safe = isSafeLocalVideoUri(uri);
  const onErrorRef = useRef(onError);
  const reportedRef = useRef<string | undefined>(undefined);
  useEffect(() => {
    onErrorRef.current = onError;
  }, [onError]);

  const player = useVideoPlayer(safe ? { uri, contentType: 'progressive' } : null, instance => {
    instance.loop = false;
    instance.staysActiveInBackground = false;
    instance.showNowPlayingNotification = false;
  });

  useEffect(() => {
    reportedRef.current = undefined;
    if (!safe) {
      reportedRef.current = uri;
      onErrorRef.current('Only local video files can be played.');
      return;
    }
    const fail = (detail?: string) => {
      if (reportedRef.current === uri) return;
      reportedRef.current = uri;
      try { player.pause(); } catch {}
      const reason = detail?.trim();
      onErrorRef.current(
        reason ? `Couldn't play ${name}: ${reason}` : `Couldn't play ${name}. This video codec or container may not be supported on this device.`,
      );
    };
    if (player.status === 'error') fail();
    const statusSub = player.addListener('statusChange', ({ status, error }) => {
      if (status === 'error') fail(error?.message);
    });
    const appStateSub = AppState.addEventListener('change', state => {
      if (state !== 'active') {
        try { player.pause(); } catch {}
      }
    });
    return () => {
      statusSub.remove();
      appStateSub.remove();
      try { player.pause(); } catch {}
    };
  }, [player, safe, uri, name]);

  if (!safe) return null;

  return (
    <VideoView
      testID="file-preview-video-view"
      player={player}
      nativeControls
      contentFit="contain"
      allowsPictureInPicture={false}
      startsPictureInPictureAutomatically={false}
      style={styles.player}
    />
  );
}

const styles = StyleSheet.create({
  player: { flex: 1, width: '100%' },
});
