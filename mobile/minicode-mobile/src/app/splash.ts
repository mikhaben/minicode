import * as SplashScreen from 'expo-splash-screen';


// D48 (perf.md §6): the native splash stays up from module load until home has laid out its first
// rows, cached rows or skeletons. Credentials, the connection and snapshots never hold it.
void SplashScreen.preventAutoHideAsync().catch(() => {});

let hidden = false;
/** Hides the splash the first time home lays out; later calls do nothing. */
export function hideSplash() {
  if (hidden) return;
  hidden = true;
  void SplashScreen.hideAsync().catch(() => {});
}
