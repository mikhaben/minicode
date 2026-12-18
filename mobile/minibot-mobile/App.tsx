import './src/app/runtime';
import { lazy, Suspense, useEffect, useState } from 'react';
import { Linking, StyleSheet, View } from 'react-native';
import { SafeAreaProvider } from 'react-native-safe-area-context';
import { InstalledApp } from './src/live/LiveApp';
import { hideSplash } from './src/app/splash';
const DemoApp = __DEV__ ? lazy(() => import('./src/demo/DemoApp')) : undefined;
export default function App() {
  const [mode, setMode] = useState<'live' | 'demo' | 'synthetic'>(__DEV__ && process.env.EXPO_PUBLIC_MINIBOT_SOURCE === 'host-mock' ? 'synthetic' : __DEV__ && process.env.EXPO_PUBLIC_MINIBOT_SOURCE === 'demo' ? 'demo' : 'live'), [ready, setReady] = useState(!__DEV__);
  const [demoLink, setDemoLink] = useState<string>();
  const [syntheticCase, setSyntheticCase] = useState<string | undefined>(__DEV__ ? process.env.EXPO_PUBLIC_MINIBOT_CASE : undefined);
  const [previewPath, setPreviewPath] = useState<string>();
  useEffect(() => {
    if (!__DEV__) return;
    let alive = true;
    const accept = (url: string | null) => {
      if (!alive) return;
      try { const parsed = url ? new URL(url) : null; if (parsed?.hostname === 'dev') { if (parsed.searchParams.has('scenario')) setDemoLink(url ?? undefined); setSyntheticCase(parsed.searchParams.get('case') ?? undefined); setPreviewPath(parsed.searchParams.get('screen') ?? undefined); setMode(parsed.searchParams.has('scenario') ? 'demo' : parsed.searchParams.get('source') === 'host-mock' ? 'synthetic' : 'live'); } }
      catch { setMode('live'); }
      setReady(true);
    };
    void Linking.getInitialURL().then(accept, () => accept(null));
    const listener = Linking.addEventListener('url', event => accept(event.url));
    return () => { alive = false; listener.remove(); };
  }, []);
  // Source replacement must not discard the root safe-area measurement.
  return <SafeAreaProvider>{!ready ? null : mode === 'demo' && DemoApp ? <View style={styles.demo} onLayout={hideSplash}><Suspense fallback={null}><DemoApp key={demoLink} link={demoLink} /></Suspense></View> : <InstalledApp key={`${mode}:${syntheticCase}:${previewPath}`} synthetic={mode === 'synthetic'} syntheticCase={syntheticCase} previewPath={previewPath} />}</SafeAreaProvider>;
}
const styles = StyleSheet.create({ demo: { flex: 1 } });
