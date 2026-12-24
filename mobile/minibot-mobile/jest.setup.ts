/* eslint-disable @typescript-eslint/no-require-imports */
import "react-native-gesture-handler/jestSetup";
import mockSafeAreaContext from "react-native-safe-area-context/jest/mock";
jest.mock("react-native-safe-area-context", () => mockSafeAreaContext);
jest.mock("react-native-worklets", () =>
  require("react-native-worklets/src/mock"),
);
jest.mock("react-native-reanimated", () =>
  require("react-native-reanimated/mock"),
);
jest.mock("react-native-keyboard-controller", () =>
  require("react-native-keyboard-controller/jest"),
);
jest.mock("@bsky.app/react-native-uitextview/lib/commonjs/RNUITextViewNativeComponent", () => ({ __esModule: true, default: "RCTText" }));
jest.mock("@bsky.app/react-native-uitextview/lib/commonjs/RNUITextViewChildNativeComponent", () => {
  const React = jest.requireActual<typeof import("react")>("react");
  const RNUITextViewChild = ({ text, ...props }: { text: string }) => React.createElement("RCTText", props, text);
  return { __esModule: true, default: RNUITextViewChild };
});
jest.mock("@gorhom/bottom-sheet", () => ({
  ...jest.requireActual("@gorhom/bottom-sheet/mock"),
  BottomSheetModal: require("@minicode/modals/testing").BottomSheetModal,
}));
jest.mock("expo-notifications", () => require("./src/testing/notifications").expoNotificationsModule);
beforeEach(() => require("./src/testing/notifications").notificationsFake.reset());
jest.mock("expo-haptics", () => ({
  ImpactFeedbackStyle: { Light: "light", Medium: "medium" },
  impactAsync: jest.fn(async () => {}),
}));
jest.mock("expo-clipboard", () => ({ setStringAsync: jest.fn(async () => true), getStringAsync: jest.fn(async () => '') }));
jest.mock('expo-camera', () => ({ CameraView: require('react-native').View, useCameraPermissions: () => [{ granted: true, canAskAgain: true }, jest.fn(async () => ({ granted: true, canAskAgain: true }))] }));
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
jest.mock('expo-network', () => ({ getNetworkStateAsync: jest.fn(async () => ({ isConnected: false })), addNetworkStateListener: jest.fn(() => ({ remove() {} })) }));
jest.mock('expo-secure-store', () => ({ getItemAsync: jest.fn(async () => { throw new Error('Real secret store forbidden'); }), setItemAsync: jest.fn(async () => { throw new Error('Real secret store forbidden'); }), deleteItemAsync: jest.fn(async () => { throw new Error('Real secret store forbidden'); }) }));
jest.mock('expo-crypto', () => ({ getRandomBytes: jest.fn(() => new Uint8Array(16)) }));
jest.mock("expo-image-picker", () => ({
  requestCameraPermissionsAsync: jest.fn(async () => ({ granted: true })),
  launchCameraAsync: jest.fn(async () => ({ canceled: true, assets: null })),
  launchImageLibraryAsync: jest.fn(async () => ({ canceled: true, assets: null })),
}));
jest.mock("expo-document-picker", () => ({
  getDocumentAsync: jest.fn(async () => ({ canceled: true, assets: null })),
}));
jest.mock("expo-file-system", () => ({
  Paths: { cache: 'synthetic:cache', document: 'synthetic:documents' },
  File: jest.fn(() => { throw new Error("No synthetic file seeded"); }),
}));
Object.defineProperty(globalThis, "structuredClone", {
  value: (value: unknown) => require('node:v8').deserialize(require('node:v8').serialize(value)),
  configurable: true,
});
Object.defineProperty(globalThis, "fetch", {
  configurable: true,
  value: () => {
    throw new Error("Network is forbidden in MiniBot tests");
  },
});
Object.defineProperty(globalThis, "WebSocket", {
  configurable: true,
  value: class {
    constructor() {
      throw new Error("Network is forbidden in MiniBot tests");
    }
  },
});
jest.mock("./src/app/frameNotify", () => {
  const actual = jest.requireActual<typeof import("./src/app/frameNotify")>("./src/app/frameNotify");
  const microtaskFrame = (run: () => void) => { void Promise.resolve().then(run); return 0; };
  return { frameNotify: jest.fn((frame?: (run: () => void) => number, cancelFrame?: (handle: number) => void) => actual.frameNotify(frame ?? microtaskFrame, cancelFrame ?? (() => {}))) };
});
