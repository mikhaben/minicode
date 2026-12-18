import { useMinibot } from '@minicode/minibot/demoReact';
import { UsageStageView } from './UsageStageView';
export function UsageStage() {
  const f = useMinibot(state => state.preview.data);
  const [whole, fraction] = f.stage.usage.value.split(".");
  return <UsageStageView title="Claude this week" whole={whole} fraction={fraction ? `.${fraction}` : ""} sub={f.stage.usage.sub} stats={f.stage.usage.stats} days={f.usage} />;
}
