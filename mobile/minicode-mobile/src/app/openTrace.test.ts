// The owner's phone trace (2026-10-13). Defects: lines without the shared prefix or session, a tap
// that restarts its row's touch-down clock, commits counted for another chat, or trace output in
// tests and release builds.
test('a chat open logs one prefixed line per phase, timed from its touch-down, with its commit count', () => {
  const log = jest.spyOn(console, 'log').mockImplementation(() => {});
  const env = process.env.NODE_ENV;
  try {
    jest.isolateModules(() => {
      const quiet = jest.requireActual<typeof import('./openTrace')>('./openTrace');
      quiet.traceOpen('s1', 'screen commit');
      expect(log).not.toHaveBeenCalled();
    });
    process.env.NODE_ENV = 'development';
    jest.isolateModules(() => {
      const trace = jest.requireActual<typeof import('./openTrace')>('./openTrace');
      trace.traceOpenStart('s1', 'touch-down');
      trace.traceOpenStart('s1', 'tap');
      trace.traceCommit('s1');
      trace.traceCommit('s2');
      trace.traceOpen('s1', 'growth', '+8 turns');
    });
    const lines = log.mock.calls.map(call => String(call[0]).replace(/\+\d+ms/, '+Nms'));
    expect(lines).toEqual([
      '[perf] chat-open s1 touch-down +Nms',
      '[perf] chat-open s1 tap +Nms',
      '[perf] chat-open s1 growth +Nms +8 turns commits=1',
    ]);
  } finally { process.env.NODE_ENV = env; log.mockRestore(); }
});
