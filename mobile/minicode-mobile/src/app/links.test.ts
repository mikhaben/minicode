import { parseWidgetLink } from './links';

// Widgets plan task 2.5. Defects: a widget tap that lands on the wrong screen, or a malformed or
// foreign URL that navigates somewhere instead of nowhere.
test.each([
  ['minicode://session/0f1e2d3c-aaaa-bbbb-cccc-111122223333/s-9', { route: 'Chat', machine: '0f1e2d3c-aaaa-bbbb-cccc-111122223333', sessionId: 's-9' }],
  ['minicode://accounts/env-1', { route: 'Accounts', machine: 'env-1' }],
  ['minicode://pair', { route: 'Pair' }],
  ['minicode://session/env-1', null],
  ['minicode://session/env-1/s-9/extra', null],
  ['minicode://accounts/../etc', null],
  ['https://example.com/session/env-1/s-9', null],
  ['minicode://settings', null],
])('%s', (url, expected) => {
  expect(parseWidgetLink(url)).toEqual(expected);
});
