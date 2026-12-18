import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { Linking } from 'react-native';
import { createSignIn, signInCancellable, type SignInController, type SignInOptions, type SignInView } from '@minicode/core';
import type { SignInProgress } from '@minicode/protocol';

type Page = { open(): Promise<void>; error: string | undefined };

export function useSignIn(options: SignInOptions, onLanded: (progress: SignInProgress) => void): [SignInView, SignInController, Page] {
  const [signIn] = useState(() => createSignIn(options));
  useEffect(() => signIn.attach(), [signIn]);
  const view = useSyncExternalStore(signIn.subscribe, signIn.getState);
  const reported = useRef<SignInProgress | undefined>(undefined);
  useEffect(() => {
    if (!view.landed || reported.current === view.landed) return;
    reported.current = view.landed;
    onLanded(view.landed);
  }, [view.landed, onLanded]);
  const [failedPage, setFailedPage] = useState<string>();
  const requested = useRef<string | undefined>(undefined);
  const open = useCallback(async () => {
    const { progress } = signIn.getState();
    if (!progress || !signInCancellable(progress)) return;
    if (!progress.url) {
      requested.current = progress.signinId;
      return;
    }
    requested.current = undefined;
    setFailedPage(undefined);
    try { await Linking.openURL(progress.url); }
    catch { setFailedPage(progress.signinId); }
  }, [signIn]);
  useEffect(() => signIn.subscribe(() => {
    if (requested.current === undefined) return;
    const { progress } = signIn.getState();
    if (!progress || progress.signinId !== requested.current || !signInCancellable(progress)) requested.current = undefined;
    else if (progress.url) void open();
  }), [signIn, open]);
  const error = view.progress && signInCancellable(view.progress) && failedPage === view.progress.signinId
    ? 'Couldn’t open the sign-in page.' : undefined;
  return [view, signIn, { open, error }];
}
