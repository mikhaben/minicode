/* eslint-disable @typescript-eslint/no-require-imports -- jest.mock factories run before imports are initialized, so they require lazily. */
import 'react-native-gesture-handler/jestSetup';
import '@shopify/flash-list/jestSetup';
import mockSafeAreaContext from 'react-native-safe-area-context/jest/mock';
import { fakeFileSystem } from './src/testing/fakeFileSystem';

jest.mock('react-native-safe-area-context', () => mockSafeAreaContext);
jest.mock('react-native-worklets', () => require('react-native-worklets/src/mock'));
// The official mock creates a new shared value on every render and has no useFrameCallback. Here a
// shared value keeps its identity like the real hook's, and the frame callback records activation
// without ever calling back, so the clock's time stays where a test sets it.
jest.mock('react-native-reanimated', () => ({
  ...require('react-native-reanimated/mock'),
  // Clock-driven transitions evaluate easing directly; the library mock stubs its factories.
  Easing: jest.requireActual('react-native-reanimated/src/Easing').Easing,
  // The library mock leaves it out ("ADD ME IF NEEDED"); with no layout animations it only renders its children.
  LayoutAnimationConfig: ({ children }: { children: unknown }) => children,
  useSharedValue: (init: unknown) => {
    const React = require('react') as typeof import('react');
    const [value] = React.useState(() => require('react-native-reanimated/mock').useSharedValue(init));
    return value;
  },
  useDerivedValue: (processor: () => unknown) => {
    const React = jest.requireActual<typeof import('react')>('react');
    const [derived] = React.useState(() => {
      const value = { value: undefined as unknown, get: () => value.value };
      return value;
    });
    derived.value = processor();
    return derived;
  },
  useAnimatedReaction: (prepare: () => unknown, react: (prepared: unknown, previous: unknown) => void) => { react(prepare(), null); },
  useFrameCallback: () => {
    const React = require('react') as typeof import('react');
    const [frame] = React.useState(() => {
      const callback = { isActive: false, callbackId: 0, setActive(value: boolean) { callback.isActive = value; } };
      return callback;
    });
    return frame;
  },
}));
jest.mock('@bsky.app/react-native-uitextview/lib/commonjs/RNUITextViewNativeComponent', () => ({ __esModule: true, default: 'RCTText' }));
jest.mock('@bsky.app/react-native-uitextview/lib/commonjs/RNUITextViewChildNativeComponent', () => {
  const React = jest.requireActual<typeof import('react')>('react');
  const RNUITextViewChild = ({ text, ...props }: { text: string }) => React.createElement('RCTText', props, text);
  return { __esModule: true, default: RNUITextViewChild };
});
jest.mock('react-native-keyboard-controller', () => require('react-native-keyboard-controller/jest'));
jest.mock('expo-file-system', () => require('./src/testing/fakeFileSystem').expoFileSystemModule);
jest.mock('expo-notifications', () => require('./src/testing/notifications').expoNotificationsModule);
jest.mock('@bacons/apple-targets', () => require('./src/testing/widgetStorage').appleTargetsModule);
jest.mock('expo-task-manager', () => require('./src/testing/backgroundTasks').expoTaskManagerModule);
jest.mock('expo-background-task', () => require('./src/testing/backgroundTasks').expoBackgroundTaskModule);
beforeEach(() => { fakeFileSystem.reset(); require('./src/testing/notifications').notificationsFake.reset(); });

// flash-list 2.0.2's jestSetup maps FlashList to `RecyclerView`, an export
// 2.0.2 no longer has (FlashList is RecyclerView), leaving it undefined. Keep
// its layout-measurement mocks and restore the real module; doMock runs here,
// after the import, where a hoisted jest.mock would be overridden by it.
jest.doMock('@shopify/flash-list', () => jest.requireActual('@shopify/flash-list'));

jest.mock('@gorhom/bottom-sheet', () => ({
  ...jest.requireActual('@gorhom/bottom-sheet/mock'),
  BottomSheetModal: require('@minicode/modals/testing').BottomSheetModal,
}));

jest.mock('expo-blur', () => {
  const { View } = require('react-native');
  return { BlurView: View, BlurTargetView: View };
});
jest.mock('@react-native-masked-view/masked-view', () => {
  const React = require('react') as typeof import('react');
  const { View } = require('react-native');
  function MaskedView({ maskElement, children, ...props }: { maskElement?: React.ReactNode; children?: React.ReactNode }) {
    return React.createElement(View, props, maskElement, children);
  }
  return { __esModule: true, default: MaskedView };
});
jest.mock('expo-linear-gradient', () => {
  const { View } = require('react-native');
  return { LinearGradient: View };
});
jest.mock('expo-haptics', () => ({
  NotificationFeedbackType: { Success: 'success', Warning: 'warning', Error: 'error' },
  ImpactFeedbackStyle: { Light: 'light', Medium: 'medium', Heavy: 'heavy', Soft: 'soft', Rigid: 'rigid' },
  notificationAsync: jest.fn(async () => {}),
  impactAsync: jest.fn(async () => {}),
  selectionAsync: jest.fn(async () => {}),
}));
jest.mock('expo-clipboard', () => ({
  setStringAsync: jest.fn(async () => true),
  getStringAsync: jest.fn(async () => ''),
  hasStringAsync: jest.fn(async () => false),
}));
jest.mock('expo-image-picker', () => {
  const granted = { status: 'granted', granted: true, canAskAgain: true, expires: 'never' };
  return {
    PermissionStatus: { GRANTED: 'granted', DENIED: 'denied', UNDETERMINED: 'undetermined' },
    launchCameraAsync: jest.fn(async () => ({ canceled: true, assets: null })),
    launchImageLibraryAsync: jest.fn(async () => ({ canceled: true, assets: null })),
    requestCameraPermissionsAsync: jest.fn(async () => granted),
    requestMediaLibraryPermissionsAsync: jest.fn(async () => granted),
    getCameraPermissionsAsync: jest.fn(async () => granted),
    getMediaLibraryPermissionsAsync: jest.fn(async () => granted),
  };
});
jest.mock('expo-document-picker', () => ({
  getDocumentAsync: jest.fn(async () => ({ canceled: true, assets: null })),
}));
jest.mock('expo-network', () => ({ addNetworkStateListener: jest.fn(() => ({ remove: jest.fn() })), getNetworkStateAsync: jest.fn(async () => ({ isConnected: true, type: 'WIFI' })) }));
// The scanner renders as a plain view with camera permission granted; tests fire `barcodeScanned` on it.
jest.mock('expo-camera', () => {
  const { View } = require('react-native');
  return { CameraView: View, useCameraPermissions: () => [{ granted: true, canAskAgain: true }, jest.fn()] };
});
jest.mock('expo-video', () => {
  const React = jest.requireActual<typeof import('react')>('react');
  const { View } = jest.requireActual<typeof import('react-native')>('react-native');
  const useVideoPlayer = jest.fn((source: unknown, setup?: (player: Record<string, unknown>) => void) => {
    const [player] = React.useState(() => {
      const listeners = new Map<string, Set<(payload: unknown) => void>>();
      const instance: Record<string, unknown> = {
        source,
        loop: false,
        staysActiveInBackground: false,
        showNowPlayingNotification: false,
        playing: false,
        status: 'idle',
        play: jest.fn(() => { instance.playing = true; }),
        pause: jest.fn(() => { instance.playing = false; }),
        release: jest.fn(),
        addListener: jest.fn((event: string, listener: (payload: unknown) => void) => {
          const set = listeners.get(event) ?? new Set();
          set.add(listener);
          listeners.set(event, set);
          return { remove: jest.fn(() => set.delete(listener)) };
        }),
        emit(event: string, payload: unknown) {
          if (event === 'statusChange' && payload && typeof payload === 'object' && 'status' in payload) {
            instance.status = (payload as { status: string }).status;
          }
          for (const listener of [...(listeners.get(event) ?? [])]) listener(payload);
        },
      };
      setup?.(instance);
      return instance;
    });
    React.useEffect(() => () => { (player.release as () => void)(); }, [player]);
    return player;
  });
  const VideoView = (props: Record<string, unknown>) => React.createElement(View, props);
  return { useVideoPlayer, VideoView };
});

jest.mock('expo-secure-store', () => ({
  WHEN_UNLOCKED_THIS_DEVICE_ONLY: 7,
  getItemAsync: jest.fn(async () => null),
  setItemAsync: jest.fn(async () => {}),
  deleteItemAsync: jest.fn(async () => {}),
}));

// Tests never reach the network. A test that needs `fetch` or `WebSocket`
// replaces it; anything else fails here, and again after the test in case the
// code under test swallowed the error.
const unstubbed: string[] = [];
function refuse(name: string, target: unknown): never {
  const message = `Unstubbed ${name} in a test: ${String(target)}. Replace globalThis.${name} in the test.`;
  unstubbed.push(message);
  throw new Error(message);
}
Object.defineProperty(globalThis, 'fetch', {
  configurable: true,
  writable: true,
  value: (input: unknown) => refuse('fetch', input),
});
Object.defineProperty(globalThis, 'WebSocket', {
  configurable: true,
  writable: true,
  value: class {
    constructor(url: unknown) {
      refuse('WebSocket', url);
    }
  },
});
afterEach(() => {
  if (unstubbed.length) throw new Error(unstubbed.splice(0).join('\n'));
});
