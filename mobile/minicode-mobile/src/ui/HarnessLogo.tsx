import { memo } from 'react';
import { parse, SvgAst, type JsxAST } from 'react-native-svg';
import { companyMark, monoProviderMark, providerMark } from '@minicode/core';
import { useTheme } from '../theme/ThemeProvider';


/** Each logo's markup parsed once; parsing per mount cost a few ms per turn header. */
const parsed = new Map<string, JsxAST | null>();
function astOf(harness: string, mark: 'brand' | 'mono' | 'company'): JsxAST | null | undefined {
  const xml = mark === 'company' ? companyMark(harness) ?? providerMark(harness) : mark === 'mono' ? monoProviderMark(harness) : providerMark(harness);
  if (!xml) return undefined;
  const key = `${mark}:${harness}`;
  if (!parsed.has(key)) parsed.set(key, parse(xml));
  return parsed.get(key);
}

/** A harness logo; its `currentColor` parts take `color` (`text` by default). Unknown harnesses draw nothing. */
export const HarnessLogo = memo(function HarnessLogo({ harness, size = 14, color, mono = false, company = false }: { harness: string; size?: number; color?: string; mono?: boolean; company?: boolean }) {
  const theme = useTheme();
  const ast = astOf(harness, company ? 'company' : mono ? 'mono' : 'brand');
  if (!ast) return null;
  return <SvgAst ast={ast} override={{ width: size, height: size, color: color ?? theme.text, accessibilityElementsHidden: true, importantForAccessibility: 'no-hide-descendants' }} />;
});
