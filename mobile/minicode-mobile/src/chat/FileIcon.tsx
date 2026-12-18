import { parse, SvgAst, type JsxAST } from 'react-native-svg';
import { fileIconSvg } from './fileIcons';


/** Each icon's markup parsed once; `FILE_ICONS` is a fixed set, so this holds at most one entry per icon. */
const parsed = new Map<string, JsxAST | null>();
function astOf(xml: string): JsxAST | null {
  let ast = parsed.get(xml);
  if (ast === undefined) {
    try { ast = parse(xml); } catch { ast = null; }
    parsed.set(xml, ast);
  }
  return ast;
}

/**
 * The file-type icon for `name`, drawn as `SvgXml` draws its markup, with `SvgXml`'s own props as
 * the override, without parsing the markup on every mount.
 */
export function FileIcon({ name, size }: { name: string; size: number }) {
  const xml = fileIconSvg(name);
  return <SvgAst ast={astOf(xml)} override={{ xml, width: size, height: size }} />;
}
