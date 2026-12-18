import * as SplashScreen from 'expo-splash-screen';

void SplashScreen.preventAutoHideAsync().catch(() => {});

export const SPLASH_HELD_MAX_MS = 1000;

let hidden = false;
export function hideSplash() {
  if (hidden) return;
  hidden = true;
  void SplashScreen.hideAsync().catch(() => {});
}
