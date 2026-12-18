export type ComposerPrimaryInput = {
  undoPending?: boolean; disabled?: boolean; sendDisabled?: boolean; busy?: boolean;
  waiting?: boolean; hasValue?: boolean; allowBusySubmit?: boolean;
};

/** The composer's existing action branch; an idle Send still checks draft readiness. */
export function composerPrimaryAction(input: ComposerPrimaryInput): "undo" | "disabled-send" | "send" | "stop" {
  const { undoPending, disabled, sendDisabled, busy, waiting, hasValue, allowBusySubmit } = input;
  if (undoPending) return "undo";
  if (disabled || (sendDisabled && !busy && !waiting)) return "disabled-send";
  if (busy || waiting) return hasValue && !sendDisabled && (!busy || allowBusySubmit) ? "send" : "stop";
  return "send";
}
