import { DEFAULT_APPEARANCE, deriveTheme } from '@minicode/theme';
import { font } from '../theme/type';


/** The shared group label's type (ui/GroupLabel): an inline action's size in the label color. */
export const GROUP_LABEL_STYLE = { fontSize: font.meta, color: deriveTheme(DEFAULT_APPEARANCE).textTertiary, fontWeight: '500' } as const;
