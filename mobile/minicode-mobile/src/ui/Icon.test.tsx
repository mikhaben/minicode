import { render, screen } from '@testing-library/react-native';
import ZapIcon from '@hugeicons/core-free-icons/ZapIcon';
import { DEFAULT_APPEARANCE } from '@minicode/theme';
import { AppearanceTheme } from '../theme/ThemeProvider';
import { Icon } from './Icon';

test("automations wear the Zap bolt, the desktop's AUTOMATION_ICON", async () => {
  await render(<AppearanceTheme appearance={DEFAULT_APPEARANCE}><Icon name="automation" /></AppearanceTheme>);
  const drawn = JSON.stringify(screen.toJSON());
  const bolt = (ZapIcon as unknown as readonly (readonly [string, { d?: string }])[]).map(([, attrs]) => attrs.d).filter((d): d is string => !!d);
  expect(bolt.length).toBeGreaterThan(0);
  for (const d of bolt) expect(drawn).toContain(d);
});
