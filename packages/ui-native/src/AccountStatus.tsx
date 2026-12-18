import { Linking, Text, View } from 'react-native';
import { accountAction, failedReadText, isStaleRead, loginProblem, staleReadText } from '@minicode/core';
import type { AccountProps } from './types';
export function AccountStatus({ account, usage, tokens, clock, provider, now = Date.now(), showProblem = true, children, reading, renderAction }: AccountProps) {
  const problem = loginProblem(account, now);
  const text = { color: tokens.foreground, fontSize: tokens.fontSize, fontFamily: tokens.fontFamily };
  const stale = usage.kind === 'windows' && usage.failedRead && isStaleRead(usage.failedRead, now) ? usage.failedRead : null;
  const action = usage.kind === 'blocked' ? accountAction(provider, usage.reason) : null;
  return <View style={{ gap: 10 }}>{showProblem && (problem || account.status === 'unknown') && <Text style={[text, { color: tokens.error }]}>{problem ?? 'Account status unknown'}</Text>}
    {usage.kind === 'reading' ? reading ?? <Text accessibilityRole="text" style={[text, { color: tokens.muted }]}>Reading usage…</Text> : usage.kind === 'unavailable' ? <Text style={[text, { color: tokens.muted }]}>{usage.message}</Text> : usage.kind === 'blocked' ? <>
      <Text style={[text, { color: tokens.error }]}>{usage.message}</Text>
      {action && <View style={{ alignItems: 'flex-start' }}>{renderAction({ label: action.label, onPress: () => { void Linking.openURL(action.url); } })}</View>}
    </> : stale ? <Text style={[text, { color: tokens.error }]}>{staleReadText(stale, now, clock)}</Text> : <>
      {children ?? usage.windows.map(window => <Text key={window.kind + (window.model ?? '')} style={text}>{window.label} {Math.round(window.usedPercent)}%</Text>)}
      {usage.failedRead && <Text style={[text, { color: tokens.error }]}>{failedReadText(usage.failedRead, now)}</Text>}
    </>}
  </View>;
}
