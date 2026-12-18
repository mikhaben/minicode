import type { AccountView, ApprovalDecision, QuestionReply } from '@minicode/protocol';
import type { ClockFormat, TurnRequest, LoginUsage } from '@minicode/core';
import type { ReactNode } from 'react';
export type Tokens = { foreground: string; background: string; accent: string; caret?: string; onAccent?: string; error: string; muted?: string; surface?: string; border?: string; fontSize?: number; fontFamily?: string };
export type RequestProps = { request: TurnRequest; pending: boolean; onApprove(decision: ApprovalDecision): void; onAnswer(reply: QuestionReply): void; answerKey: string; tokens?: Tokens; radius: number; disabledOpacity: number; pressedOpacity: number };
export type AccountProps = { account: Pick<AccountView, 'status' | 'expiresAt'>; usage: LoginUsage; tokens: Tokens; clock: ClockFormat; provider: string; now?: number; showProblem?: boolean; children?: ReactNode; reading?: ReactNode; failure?: ReactNode; renderAction(action: { label: string; onPress(): void }): ReactNode };
export type PairingProps = { value: string; error?: string; busy: boolean; onChange(value: string): void; onSubmit(): void; onPaste(): void; onScan?(): void; tokens?: Tokens; input?: ReactNode; scan?: ReactNode; submit?: ReactNode; submitLabel?: string | null; children?: ReactNode; errorContent?: ReactNode };
