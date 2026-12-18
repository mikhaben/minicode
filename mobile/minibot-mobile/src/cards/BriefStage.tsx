import { Text } from 'react-native';
import { type } from '../theme/type';
import { useMinibot } from '@minicode/minibot/demoReact';
import { BriefStageView } from './BriefStageView';
import { colors } from '../theme/tokens';
export function BriefStage() {
  const release = useMinibot(s => s.release);
  const f = useMinibot(state => state.preview.data);
  const [build, reviews, usage] = f.stage.brief;
  if (!build || !reviews || !usage) return <Text style={type.meta}>No brief records.</Text>;
  return <BriefStageView
    build={{ ...build, attention: release !== 'done', value: release === 'done' ? 'Green' : release === 'running' ? 'Rerunning' : 'Failed', sub: release === 'done' ? 'Notarized in 11 minutes with the longer wait' : build.sub }}
    reviews={{ ...reviews, value: <Text>2<Text style={{ color: colors.ink3 }}>/5</Text></Text> }}
    usage={{ ...usage, percent: 64, value: <Text>64<Text style={{ color: colors.ink3 }}>%</Text></Text> }}
  />;
}
