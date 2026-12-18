import { isValidElement, useEffect, useMemo, type ReactNode } from 'react';
import { StyleSheet } from 'react-native';
import { screen } from '@testing-library/react-native';
import type { HostSession } from '@minicode/protocol';
import { ClientProvider } from '../app/ClientContext';
import { retained, type LoadState } from '../app/types';
import { ChatContext, ChatModelsContext, type ChatActions } from '../chat/chatContext';
import { useProjectModels } from '../chat/ComposerMeta';
import type { MachineKey } from '../data/machines';
import { acquireSession, sessionState } from '../data/sessionStore';
import { MotionProvider } from '../motion/MotionProvider';


function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(textOf).join('');
  if (isValidElement<{ children?: ReactNode }>(node)) return textOf(node.props.children);
  return '';
}

export function shownDraft(input: { props: { value?: string; children?: ReactNode } }): string {
  return input.props.value ?? textOf(input.props.children);
}

/** The mock host's own machine (`createMockHost` without `environmentId`). */
export const DEMO: MachineKey = 'mock-local';

/** Holds a session's topic like an open chat does, for tests that read the store directly. */
export function openSession(sessionId: string, machineKey: MachineKey = DEMO) {
  const release = acquireSession(machineKey, sessionId);
  const state = (): LoadState<HostSession> => sessionState(machineKey, sessionId);
  return { state, value: () => retained(state()), release };
}

/**
 * Chat parts outside ChatScreen: the motion clock, the client, the chat context for `sessionId`
 * and its acquired topic. `actions` overrides the handlers (all no-ops by default).
 */
export function ChatHarness({ sessionId, machineKey = DEMO, projectId = 'project-minicode', actions, children }: {
  sessionId: string; machineKey?: MachineKey; projectId?: string; actions?: Partial<ChatActions>; children: ReactNode;
}) {
  useEffect(() => acquireSession(machineKey, sessionId), [machineKey, sessionId]);
  const chat = useMemo<ChatActions>(() => ({
    machineKey, sessionId, projectId, project: { cwd: '/Users/demo/code/minicode', machine: machineKey }, machineName: 'Demo', editLast: () => {}, note: () => {}, signIn: () => {}, ...actions,
  }), [machineKey, sessionId, projectId, actions]);
  const models = useProjectModels(projectId, machineKey);
  return <MotionProvider><ClientProvider><ChatContext.Provider value={chat}><ChatModelsContext.Provider value={models}>{children}</ChatModelsContext.Provider></ChatContext.Provider></ClientProvider></MotionProvider>;
}

/**
 * How the composer field lays out, read from its styles: + and Send pinned to its bottom corners,
 * the input in flow inside its padding, so the input's margins place it against them. "one row":
 * the input on the buttons' line, between them; "two rows": the input across the field, above them.
 */
export function composerRows(): 'one row' | 'two rows' | 'neither' {
  const style = (testID: string) => StyleSheet.flatten(screen.getByTestId(testID, { includeHiddenElements: true }).props.style) as Record<string, unknown>;
  const button = (name: string | RegExp) => StyleSheet.flatten(screen.getByRole('button', { name }).props.style) as Record<string, unknown>;
  const n = (value: unknown) => typeof value === 'number' ? value : NaN;
  const pad = n(style('composer-field').padding), input = style('composer-input');
  const attach = button('Attach'), send = button(screen.queryByRole('button', { name: 'Send' }) ? 'Send' : 'Stop');
  if (attach.position !== 'absolute' || send.position !== 'absolute') return 'neither';
  // Distances from the field's inner edges.
  const left = pad + n(input.marginLeft), right = pad + n(input.marginRight), bottom = pad + n(input.marginBottom);
  const sendBox = n(send.width) + 2 * n(send.margin);
  const attachEnd = n(attach.left) + n(attach.width), sendEnd = n(send.right) + sendBox;
  const buttonsTop = Math.max(n(attach.bottom) + n(attach.height), n(send.bottom) + sendBox);
  if (bottom === n(attach.bottom) && bottom === n(send.bottom) && left >= attachEnd && right >= sendEnd) return 'one row';
  if (bottom >= buttonsTop && left < attachEnd && right < sendEnd) return 'two rows';
  return 'neither';
}
