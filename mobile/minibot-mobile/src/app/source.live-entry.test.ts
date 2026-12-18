jest.mock('@minicode/minibot/demo', () => { throw new Error('The installed live graph evaluated MiniBot fixtures'); });

test('the installed application and live composition import without evaluating demo fixtures', () => {
  const app = jest.requireActual<typeof import('../../App')>('../../App');
  const live = jest.requireActual<typeof import('../live/LiveApp')>('../live/LiveApp');
  expect(typeof app.default).toBe('function');
  expect(typeof live.LiveApp).toBe('function');
});
