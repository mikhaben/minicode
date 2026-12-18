import { View } from 'react-native';
import { placesBehindToken, readAccounts, refreshUnresolved, type LoginProvider } from '@minicode/core';
import type { AccountPlace } from '@minicode/protocol';
import type { MachineKey } from '../data/machines';
import { useTheme } from '../theme/ThemeProvider';
import { HarnessLogo } from '../ui/HarnessLogo';
import { SheetHeader } from './SheetHeader';
import { SheetRow } from './SheetRow';
import { SheetTile } from './sheetParts';
import type { SheetContentProps } from './sheetContext';


/** What the user picked for a login. */
export type LoginAction =
  | { kind: 'signin' } | { kind: 'replace' } | { kind: 'showToken' } | { kind: 'reset' } | { kind: 'rename' } | { kind: 'remove' }
  | { kind: 'place' } | { kind: 'activate'; placeId: string } | { kind: 'park'; placeId: string };

/**
 * `problem` is the login's `loginProblem`; `reset` offers Use reset; `place` offers the sheet that
 * picks where it goes; `others` names the login each place holds now, by place id.
 */
export type LoginActionsProps = {
  machine: MachineKey; provider: LoginProvider; accountId: string; name: string;
  problem: boolean; reset: boolean; place: 'activate' | 'move' | undefined; others: Readonly<Record<string, string>>;
};

/**
 * A login's actions (mockup `acctSheet`, app.js:677-690): Sign in again or Replace while it needs
 * the user, Use in each CLI that holds it behind a token (D270), Move to or Activate in, Use reset,
 * Park, Rename, Show its token or key, and Remove, which only a parked login shows.
 */
export function LoginActionsSheet({ machine, provider, accountId, name, problem, reset, place: placeAction, others, resolve }: SheetContentProps<'login-actions'>) {
  const theme = useTheme();
  const snapshot = readAccounts(machine)[provider]?.snapshot;
  const login = snapshot?.accounts.find(account => account.id === accountId);
  const places: readonly AccountPlace[] = snapshot?.places ?? [];
  if (!login) return <View><SheetHeader title={name} /></View>;
  const active = login.placeIds.length > 0;
  const secret = login.kind === 'token' || login.kind === 'key';
  const behind = placesBehindToken(login, places);
  const needsSignIn = refreshUnresolved(login);
  return <View>
    <SheetHeader title={name} />
    {needsSignIn && !secret && provider !== 'opencode' && <SheetRow role="button" title="Sign in again" lead={<SheetTile icon="globe" />} onPress={() => resolve({ kind: 'signin' })} />}
    {problem && secret && <SheetRow role="button" title={login.kind === 'key' ? 'Replace API key' : 'Replace setup token'} lead={<SheetTile icon="key" />} onPress={() => resolve({ kind: 'replace' })} />}
    {!needsSignIn && places.filter(place => behind.includes(place.id)).map(place => <SheetRow key={place.id} role="button" title={`Use in ${place.harness}`}
      {...(others[place.id] ? { subtitle: `${others[place.id]} gets parked` } : {})} lead={<HarnessLogo harness={place.harness} size={20} />} onPress={() => resolve({ kind: 'activate', placeId: place.id })} />)}
    {!needsSignIn && placeAction && <SheetRow role="button" title={placeAction === 'move' ? 'Move to…' : 'Activate in…'} lead={<SheetTile icon="right" />} onPress={() => resolve({ kind: 'place' })} />}
    {reset && <SheetRow role="button" title="Use reset" lead={<SheetTile icon="undo" />} onPress={() => resolve({ kind: 'reset' })} />}
    {login.placeIds.filter(placeId => !behind.includes(placeId)).map(placeId => <SheetRow key={placeId} role="button" title={login.placeIds.length > 1 ? `Park from ${places.find(place => place.id === placeId)?.harness ?? placeId}` : 'Park'}
      lead={<SheetTile icon="archive" />} onPress={() => resolve({ kind: 'park', placeId })} />)}
    <SheetRow role="button" title="Rename" lead={<SheetTile icon="pencil" />} onPress={() => resolve({ kind: 'rename' })} />
    {secret && <SheetRow role="button" title={login.kind === 'key' ? 'Show API key' : 'Show setup token'} lead={<SheetTile icon="key" />} onPress={() => resolve({ kind: 'showToken' })} />}
    {!active && <SheetRow role="button" danger title="Remove" lead={<SheetTile icon="trash" color={theme.failed} />} onPress={() => resolve({ kind: 'remove' })} />}
  </View>;
}
