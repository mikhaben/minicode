import { Linking } from 'react-native';

/** Where a widget tap opens (widgets plan, task 2.5): a chat, a machine's Accounts, or Pair. */
export type WidgetLink = { route: 'Chat'; machine: string; sessionId: string } | { route: 'Accounts'; machine: string } | { route: 'Pair' };

const SEGMENT = '([A-Za-z0-9._~-]+)';
const SESSION = new RegExp(`^minicode://session/${SEGMENT}/${SEGMENT}/?$`);
const ACCOUNTS = new RegExp(`^minicode://accounts/${SEGMENT}/?$`);
const PAIR = /^minicode:\/\/pair\/?$/;

/** The link a widget opened, or null for anything else, which opens nothing. */
export function parseWidgetLink(url: string): WidgetLink | null {
  const session = SESSION.exec(url);
  if (session) return { route: 'Chat', machine: session[1]!, sessionId: session[2]! };
  const accounts = ACCOUNTS.exec(url);
  if (accounts) return { route: 'Accounts', machine: accounts[1]! };
  return PAIR.test(url) ? { route: 'Pair' } : null;
}

/** Opens the link that launched the app, then every later one; the returned stop ends the listening. */
export function routeWidgetLinks(open: (link: WidgetLink) => void): () => void {
  let live = true;
  const take = (url: string | null) => { const link = url ? parseWidgetLink(url) : null; if (live && link) open(link); };
  Linking.getInitialURL().then(take, () => {});
  const subscription = Linking.addEventListener('url', event => take(event.url));
  return () => { live = false; subscription.remove(); };
}
