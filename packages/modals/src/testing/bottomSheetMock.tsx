import { Component, type ReactNode } from 'react';

// Replaces BottomSheetModal in the library's own mock (jest.setup.ts), which
// renders children at all times and never calls onDismiss. This modal mounts
// its content on present() and fires onDismiss when dismissed or closed
// (enableDismissOnClose defaults to true), as the real BottomSheetModal does
// after its close animation. Presenting follows the provider's stack rules
// (BottomSheetModalProvider.tsx handleMountSheet): 'replace' dismisses the
// sheet on top, 'push' and 'switch' keep it. The open animation never
// finishes on its own: a test calls `settleSheets()` to fire onChange(0),
// the moment the real sheet reports it has opened.
type ModalProps = {
  children?: ReactNode | ((info: { data: unknown }) => ReactNode);
  onDismiss?: () => void;
  onChange?: (index: number) => void;
  enableDismissOnClose?: boolean;
  stackBehavior?: 'replace' | 'push' | 'switch';
};

const stack: BottomSheetModal[] = [];

export class BottomSheetModal extends Component<ModalProps, { presented: boolean; data: unknown }> {
  state = { presented: false, data: undefined as unknown };
  present = jest.fn((data?: unknown) => {
    if (this.state.presented) return;
    const top = stack[stack.length - 1];
    if (top && (this.props.stackBehavior ?? 'switch') === 'replace') top.dismiss();
    stack.push(this);
    this.setState({ presented: true, data });
  });
  dismiss = jest.fn(() => { this.finish(); });
  close = jest.fn(() => { if (this.props.enableDismissOnClose !== false) this.finish(); });
  forceClose = jest.fn(() => { if (this.props.enableDismissOnClose !== false) this.finish(); });
  snapToIndex = jest.fn();
  snapToPosition = jest.fn();
  expand = jest.fn();
  collapse = jest.fn();
  minimize = jest.fn();
  private finish() {
    if (!this.state.presented) return;
    stack.splice(stack.indexOf(this), 1);
    this.setState({ presented: false, data: undefined });
    this.props.onDismiss?.();
  }
  componentWillUnmount() {
    const index = stack.indexOf(this);
    if (index >= 0) stack.splice(index, 1);
  }
  render() {
    if (!this.state.presented) return null;
    const { children } = this.props;
    return typeof children === 'function' ? children({ data: this.state.data }) : children ?? null;
  }
}

/** The presented sheets, bottom first. */
export function presentedSheets(): readonly BottomSheetModal[] { return [...stack]; }
/** Finishes every presented sheet's open animation: onChange(0), as gorhom reports a settled snap. */
export function settleSheets() { for (const sheet of [...stack]) sheet.props.onChange?.(0); }
