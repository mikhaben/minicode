import { FIXTURE } from '@minicode/minibot/demo';
import { useMinibot, useDispatch } from '@minicode/minibot/demoReact';
import { MiniAppearanceForm } from './MiniAppearanceForm';
export function Mini() {
  const mini = useMinibot(s => s.mini), dispatch = useDispatch();
  return <MiniAppearanceForm value={mini} personas={FIXTURE.personas} onChange={({ persona, ...patch }) => dispatch({ type: 'mini', patch: { ...patch, ...(persona === undefined ? {} : { persona: persona as typeof mini.persona }) } })} />;
}
