import { useState } from 'react';
import type { ModalContentProps } from '@minicode/modals';
import { Choice, Time, Toggle } from '../settings/controls';
import { EditTextModal } from '../modals/EditTextModal';
import { liveModals, type LiveModalDefs } from '../modals/modals';
import { useRuntime } from './runtime';
import { PreviewTag } from '../ui/PreviewTag';
import { useBotName } from './Chrome';

/** Marks the controls after it as a local preview: sample data when the runtime has it, otherwise layouts that save nothing. */
export function PreviewNotice() {
  const { preview } = useRuntime();
  return <PreviewTag message={preview?.message} />;
}
export function PreviewToggle({ title, sub, icon, initial = false }: Pick<Parameters<typeof Toggle>[0], 'title' | 'sub' | 'icon'> & { initial?: boolean }) {
  const [value, setValue] = useState(initial);
  return <Toggle title={title} sub={sub} icon={icon} value={value} onChange={setValue} />;
}
export function PreviewChoice({ title, options, notes, value, onChange }: { title: string; options: readonly string[]; notes?: readonly string[]; value: string; onChange(value: string): void }) {
  return <Choice title={title} value={value} options={options} notes={notes} onChange={onChange} onPick={() => liveModals.openUntilClosed('choice', { title: `${title} · preview`, options, notes, selected: value })} />;
}
export function PreviewTime({ title, value, onChange }: { title: string; value: string; onChange(value: string): void }) {
  return <Time title={title} value={value} onChange={onChange} onPick={() => liveModals.openUntilClosed('time', { title: `${title} · preview`, value })} />;
}
export function MemoryEditor({ title, value = "", resolve }: ModalContentProps<LiveModalDefs['memory-editor']> & LiveModalDefs['memory-editor']['props']) {
  return <EditTextModal title={title} value={value} placeholder={`Something ${useBotName()} should remember`} yes="Save" savingUnavailable data={undefined} resolve={resolve} onClose={liveModals.close} />;
}
