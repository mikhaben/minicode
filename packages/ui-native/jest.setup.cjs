jest.mock("react-native-worklets", () => require("react-native-worklets/src/mock"));
jest.mock("react-native-reanimated", () => require("react-native-reanimated/mock"));
jest.mock("expo-video", () => {
  const React = require("react");
  const { View } = require("react-native");
  const useVideoPlayer = jest.fn((source, setup) => {
    const [player] = React.useState(() => {
      const listeners = new Map();
      const instance = {
        source,
        loop: false,
        staysActiveInBackground: false,
        showNowPlayingNotification: false,
        playing: false,
        status: "idle",
        play: jest.fn(() => { instance.playing = true; }),
        pause: jest.fn(() => { instance.playing = false; }),
        release: jest.fn(),
        addListener: jest.fn((event, listener) => {
          const set = listeners.get(event) ?? new Set();
          set.add(listener);
          listeners.set(event, set);
          return { remove: jest.fn(() => set.delete(listener)) };
        }),
        emit(event, payload) {
          if (event === "statusChange" && payload?.status) instance.status = payload.status;
          for (const listener of [...(listeners.get(event) ?? [])]) listener(payload);
        },
      };
      setup?.(instance);
      return instance;
    });
    React.useEffect(() => () => { player.release(); }, [player]);
    return player;
  });
  const VideoView = props => React.createElement(View, props);
  return { useVideoPlayer, VideoView };
});
