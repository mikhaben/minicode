import { expect, test } from "vitest";
import { checkPairingLink, clipboardLink, isPairingLink, NO_CLIPBOARD_LINK, NO_SCANNED_LINK, scanError } from "./check";

// Defect: Continue lights up for text that is not a pairing link, or stays off for one that is.
test('Continue needs a pairing link', () => {
  expect(isPairingLink('')).toBe(false);
  expect(isPairingLink('abc')).toBe(false);
  expect(isPairingLink('http://host.example/pair#code=abc')).toBe(false);
  expect(isPairingLink(' https://host.example/pair#code=abc ')).toBe(true);
});

// Root D07, E18. Defect: Connect confirms a link for another machine.
test('Connect takes only a link for its own machine', () => {
  const atlas = { name: 'Atlas', baseUrl: 'https://Atlas.test/' };
  expect(checkPairingLink(' https://atlas.test/pair#code=abc ', atlas)).toEqual({ link: 'https://atlas.test/pair#code=abc', baseUrl: 'https://atlas.test' });
  expect(checkPairingLink('https://borealis.test/pair#code=abc', atlas)).toEqual({ error: 'This pairing link is for another machine, not Atlas' });
  expect(checkPairingLink('https://borealis.test/pair#code=abc')).toEqual({ link: 'https://borealis.test/pair#code=abc', baseUrl: 'https://borealis.test' });
});

// Owner 2026-10-13. Defects: a clipboard without a pairing link fills the field with its text, its
// error stays up for good, or a link that is only insecure reads as "no pairing link".
test('Paste fills the field with a link and otherwise says why not', () => {
  expect(clipboardLink(' https://host.example/pair#code=abc\n')).toEqual({ link: 'https://host.example/pair#code=abc' });
  expect(clipboardLink('')).toEqual({ error: { text: NO_CLIPBOARD_LINK, transient: true } });
  expect(clipboardLink('shopping list')).toEqual({ error: { text: NO_CLIPBOARD_LINK, transient: true } });
  expect(clipboardLink('http://host.example/pair#code=abc')).toEqual({ error: { text: 'Pairing requires HTTPS except on a loopback host' } });
});

// Defect: a scanned code that is not a pairing link reads as advice to type a link.
test('a scanned code that is not a pairing link says so', () => {
  expect(scanError(Object.assign(new Error('Enter a valid host pairing link'), { reason: 'invalid_link' }))).toBe(NO_SCANNED_LINK);
  expect(scanError(Object.assign(new Error('Pairing requires HTTPS except on a loopback host'), { reason: 'insecure_link' }))).toBe('Pairing requires HTTPS except on a loopback host');
});
