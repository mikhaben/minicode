import { closeSheet, type SheetContentProps } from './sheetContext';
import { ConfirmContent } from './ConfirmSheet';

export type AutomationDeleteProps = { name: string; machine: string };
/** Delete automation? (mockup app.js:819-823): its runs go with it; the sessions it started stay. */
export function AutomationDeleteSheet({ name, machine, resolve }: SheetContentProps<'auto-delete'>) {
  return <ConfirmContent title="Delete automation?" action="Delete" onConfirm={() => resolve(true)} onCancel={closeSheet}
    text={`“${name || 'Untitled'}” and its run history are deleted from ${machine}. Sessions it started stay.`} />;
}
