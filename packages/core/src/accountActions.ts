import type { UsageFailureReason } from "@minicode/protocol";

export type AccountAction = { label: string; url: string };

const ACCOUNT_ACTIONS: Record<string, Partial<Record<UsageFailureReason, AccountAction>>> = {
  claude: {
    subscriptionPaused: { label: "Open billing", url: "https://claude.ai/settings/billing" },
    creditsExhausted: { label: "Open billing", url: "https://claude.ai/settings/billing" },
  },
  codex: {
    creditsExhausted: { label: "Add credits", url: "https://chatgpt.com/settings/usage" },
    noSubscription: { label: "See plans", url: "https://chatgpt.com/explore/plus" },
  },
  opencode: {
    creditsExhausted: { label: "Open billing", url: "https://opencode.ai/console" },
    noSubscription: { label: "See plans", url: "https://opencode.ai/go" },
  },
};

export function accountAction(provider: string, reason: UsageFailureReason): AccountAction | null {
  return ACCOUNT_ACTIONS[provider]?.[reason] ?? null;
}
