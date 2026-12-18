import { useCallback, useEffect, useState } from 'react';
import * as Clipboard from 'expo-clipboard';
import { errorMessage } from '../app/types';
import { toast } from '../ui/Toast';


/** How long a copy button shows its check after a copy (owner's choice: 2 s). */
const COPIED_MS = 2000;

/** Writes `text` to the clipboard on the user's tap (D27, D78) and says so; resolves whether it did. */
export function copyText(text: string): Promise<boolean> {
  return Clipboard.setStringAsync(text).then(
    () => { toast({ text: 'Copied' }); return true; },
    error => { toast({ text: `Couldn't copy: ${errorMessage(error)}` }); return false; },
  );
}

/** A copy button's state: `copied` holds for two seconds after each copy that went through. */
export function useCopy(): { copied: boolean; copy: (text: string) => void } {
  const [copiedAt, setCopiedAt] = useState<number>();
  useEffect(() => {
    if (copiedAt === undefined) return;
    const timer = setTimeout(() => setCopiedAt(undefined), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copiedAt]);
  const copy = useCallback((text: string) => { void copyText(text).then(done => { if (done) setCopiedAt(Date.now()); }); }, []);
  return { copied: copiedAt !== undefined, copy };
}
