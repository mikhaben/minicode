import { expect, it } from 'vitest';
import { estimateSessionCacheBytes } from './sessionCache';
it('counts shared objects once and can estimate cycles without serialization', () => {
  const leaf = { text: 'shared transcript' };
  const shared = { a: leaf, b: leaf };
  const separate = { a: { ...leaf }, b: { ...leaf } };
  expect(estimateSessionCacheBytes(shared)).toBeLessThan(estimateSessionCacheBytes(separate));
  const cycle: { self?: unknown } = {}; cycle.self = cycle;
  expect(estimateSessionCacheBytes(cycle)).toBeGreaterThan(0);
  expect(estimateSessionCacheBytes(shared)).toBe(estimateSessionCacheBytes(shared));
});
