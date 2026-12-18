import { useEffect, useState } from 'react';

/** An error under the pairing field; a `transient` one hides itself. */
type FieldError = { text: string; transient?: boolean };

/** How long the clipboard error stays up (owner, 2026-10-13: "close it after ~10 s"). */
export const CLIPBOARD_ERROR_MS = 10_000;

/** The pairing field's error: a transient one clears itself after `CLIPBOARD_ERROR_MS`, and its timer stops when replaced or unmounted. */
export function useFieldError(): [FieldError | undefined, (error: FieldError | undefined) => void] {
  const [error, setError] = useState<FieldError>();
  useEffect(() => {
    if (!error?.transient) return;
    const timer = setTimeout(() => setError(undefined), CLIPBOARD_ERROR_MS);
    return () => clearTimeout(timer);
  }, [error]);
  return [error, setError];
}
