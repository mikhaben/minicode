import { prefsSnapshot, updatePrefs, type Prefs } from './prefs';
import { toast } from '../ui/Toast';


/** `updatePrefs` for a user's change: a failed write keeps the old value and says so in a toast. */
export function savePrefs(patch: Partial<Prefs> | ((prefs: Prefs) => Partial<Prefs>)): boolean {
  const saved = updatePrefs(patch);
  if (!saved) toast({ text: prefsSnapshot().error ?? "Couldn't save settings" });
  return saved;
}
