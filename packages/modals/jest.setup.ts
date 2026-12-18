import 'react-native-gesture-handler/jestSetup';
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
  useFrameCallback: () => {
    const React = require('react') as typeof import('react');
    const [frame] = React.useState(() => {
      const callback = { isActive: false, callbackId: 0, setActive(value: boolean) { callback.isActive = value; } };
      return callback;
    });
    return frame;
  },
}));
jest.mock('@gorhom/bottom-sheet', () => ({
  ...jest.requireActual('@gorhom/bottom-sheet/mock'),
  BottomSheetModal: require('./src/testing/bottomSheetMock').BottomSheetModal,
}));
