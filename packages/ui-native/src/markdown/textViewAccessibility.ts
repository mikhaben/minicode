import { Children, isValidElement, type ReactNode } from 'react';
import type { AccessibilityActionEvent, AccessibilityRole, TextProps } from 'react-native';

type Link = { label: string; open: () => void };
type InlineProps = { children?: ReactNode; accessibilityRole?: AccessibilityRole; accessibilityLabel?: string; onPress?: unknown };

const ZERO_WIDTH_SPACE = /​/g;
const LINK_ACTION = 'open-link-';

function textOf(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(textOf).join('');
  if (isValidElement<InlineProps>(node)) {
    const { accessibilityRole, accessibilityLabel, children } = node.props;
    return accessibilityRole === 'link' && accessibilityLabel !== undefined ? accessibilityLabel : textOf(children);
  }
  return '';
}

function linksOf(node: ReactNode, into: Link[]): Link[] {
  Children.forEach(node, child => {
    if (!isValidElement<InlineProps>(child)) return;
    const { accessibilityRole, onPress, children } = child.props;
    if (accessibilityRole === 'link' && typeof onPress === 'function') into.push({ label: textOf(child), open: onPress as () => void });
    else linksOf(children, into);
  });
  return into;
}

export function textViewAccessibility(content: ReactNode, role: 'text' | 'header' = 'text', own: Pick<TextProps, 'accessibilityActions' | 'onAccessibilityAction'> = {}): TextProps {
  const links = linksOf(content, []);
  const actions = [...own.accessibilityActions ?? [], ...links.map((link, index) => ({ name: `${LINK_ACTION}${index}`, label: `Open ${link.label}` }))];
  return {
    accessible: true,
    accessibilityRole: role,
    accessibilityLabel: textOf(content).replace(ZERO_WIDTH_SPACE, ''),
    ...(actions.length ? {
      accessibilityActions: actions,
      onAccessibilityAction: (event: AccessibilityActionEvent) => {
        const { actionName } = event.nativeEvent;
        if (actionName.startsWith(LINK_ACTION)) links[Number(actionName.slice(LINK_ACTION.length))]?.open();
        else own.onAccessibilityAction?.(event);
      },
    } : {}),
  };
}
