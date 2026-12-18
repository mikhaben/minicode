afterEach(() => jest.useRealTimers());
test("J1.1 module loading cannot consume the opening steps before native layout", () => {
  jest.useFakeTimers();
  const { appSource, startAppSource } =
    jest.requireActual<typeof import("../demo/source")>("../demo/source");
  jest.advanceTimersByTime(10000);
  expect(appSource.getState().connection).toEqual({
    kind: "connecting",
    step: "reach",
  });
  startAppSource();
  jest.advanceTimersByTime(1400);
  expect(appSource.getState().connection).toEqual({
    kind: "connecting",
    step: "load",
  });
  startAppSource();
  jest.advanceTimersByTime(1999);
  expect(appSource.getState().connection).toEqual({
    kind: "connecting",
    step: "load",
  });
  jest.advanceTimersByTime(1);
  expect(appSource.getState().connection).toEqual({ kind: "online" });
  appSource.dispose();
  jest.useRealTimers();
});
