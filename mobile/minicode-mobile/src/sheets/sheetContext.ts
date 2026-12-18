import { createModals, type ModalContentProps } from '@minicode/modals';
import type { GorhomSizing } from '@minicode/modals/gorhom';
import type { SheetDefs } from './registry';

export type SheetKind = keyof SheetDefs;
export type SheetProps<K extends SheetKind> = SheetDefs[K]['props'];
export type SheetResult<K extends SheetKind> = SheetDefs[K]['result'];
export type SheetConfig = {
  stackBehavior?: 'push' | 'replace';
  sizing?: GorhomSizing;
  onDismissed?: (value: unknown) => void;
};
export type SheetContentProps<K extends SheetKind> = SheetProps<K> & ModalContentProps<SheetDefs[K]>;

export const sheets = createModals<SheetDefs, SheetConfig>();
export const openSheet = sheets.open;
export const closeSheet = sheets.close;
export const openSheetUntilClosed = sheets.openUntilClosed;
export const useSheetOpened = sheets.useOpened;
export const useSheetReady = sheets.useReady;
export const SheetVisibilityContext = sheets.VisibilityContext;
