import { createPairingScanner } from './scanner';

test('camera waits for sheet readiness, invalid QR stays open, and a valid link resolves once', async () => {
  const resolve = jest.fn(), requestPermission = jest.fn(async () => {});
  const scanner = createPairingScanner({ resolve, requestPermission, errorText: () => 'Invalid QR', changed() {} });
  scanner.update({ granted: false, canAskAgain: true }, false);
  scanner.update({ granted: false, canAskAgain: true }, false);
  expect(requestPermission).toHaveBeenCalledTimes(1);
  scanner.update({ granted: true, canAskAgain: true }, false);
  scanner.scan('https://host.test/pair#code=abc');
  expect(resolve).not.toHaveBeenCalled(); expect(scanner.getSnapshot().camera).toBe(false);
  scanner.update({ granted: true, canAskAgain: true }, true);
  scanner.scan('not a link'); expect(scanner.getSnapshot().error).toBe('Invalid QR');
  scanner.scan(' https://host.test/pair#code=abc '); scanner.scan('https://other.test/pair#code=def');
  expect(resolve).toHaveBeenCalledTimes(1); expect(resolve).toHaveBeenCalledWith('https://host.test/pair#code=abc');
  expect(scanner.getSnapshot().camera).toBe(false);
});

test('cancel rejects late permission failures and scanner callbacks; refused permission never loops', async () => {
  let reject!: (error: Error) => void;
  const resolve = jest.fn(), changed = jest.fn();
  const scanner = createPairingScanner({ resolve, changed, errorText: String, requestPermission: () => new Promise<void>((_, fail) => { reject = fail; }) });
  scanner.update({ granted: false, canAskAgain: false }, true);
  expect(scanner.getSnapshot().refused).toBe(true);
  scanner.update({ granted: false, canAskAgain: true }, true);
  scanner.cancel(); const calls = changed.mock.calls.length;
  reject(new Error('Late failure')); await Promise.resolve();
  scanner.update({ granted: true, canAskAgain: true }, true); scanner.scan('https://host.test/pair#code=abc');
  expect(resolve).not.toHaveBeenCalled(); expect(changed).toHaveBeenCalledTimes(calls);
});
