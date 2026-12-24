import { useMemo } from 'react';
import { View } from 'react-native';
import { parse, SvgAst, type JsxAST, type XmlAST } from 'react-native-svg';
import { decodeSvgEntities, svgAttributeDrawable, svgAttributeDrawn, svgElementDrawn, svgSize, svgTextDrawnIn, themedSvg } from '@minicode/core';
import type { SvgBlock } from '@minicode/protocol';
import { SideScroll } from '../markdown/SideScroll';
import { BODY_PAD_X, Frame, PlainLine } from './Frame';
import type { VisualInk } from './look';

export const MIN_DRAWING_SCALE = 0.8;
export const DRAWING_FAILED = 'This drawing could not be drawn';

export function drawingFit(natural: { width: number; height: number }, room: number): { width: number; height: number; scrolls: boolean } {
  const scale = Math.max(MIN_DRAWING_SCALE, Math.min(1, room / natural.width));
  const width = natural.width * scale;
  return { width, height: natural.height * scale, scrolls: width > room + 0.5 };
}

type Props = XmlAST['props'];

function drawnValue(name: string, value: unknown): unknown {
  if (!svgAttributeDrawable(name)) return undefined;
  if (typeof value !== 'string') return svgAttributeDrawn(name, String(value)) ? value : undefined;
  const text = decodeSvgEntities(value) ?? value;
  return svgAttributeDrawn(name, text) ? text : undefined;
}

function drawnProps(props: Props): Props {
  const kept: Props = {};
  for (const [name, value] of Object.entries(props)) {
    if (name === 'style' && value && typeof value === 'object') {
      kept.style = Object.fromEntries(Object.entries(value).filter(([key, entry]) => drawnValue(key, entry) !== undefined));
      continue;
    }
    const drawn = drawnValue(name, value);
    if (drawn !== undefined) kept[name] = drawn as Props[string];
  }
  return kept;
}

function drawnNode(node: XmlAST): XmlAST {
  const kept: XmlAST = { ...node, styles: undefined, props: drawnProps(node.props), children: [] };
  const holdsText = svgTextDrawnIn(node.tag);
  kept.children = node.children.flatMap((child): (XmlAST | string)[] => typeof child === 'string'
    ? holdsText ? [decodeSvgEntities(child) ?? child] : []
    : svgElementDrawn(child.tag) ? [{ ...drawnNode(child), parent: kept }] : []);
  return kept;
}

function positiveDimension(value: unknown): number | undefined {
  if (typeof value === 'number') return Number.isFinite(value) && value > 0 ? value : undefined;
  if (typeof value !== 'string') return undefined;
  const match = /^\s*([0-9]+(?:\.[0-9]+)?)(?:px)?\s*$/i.exec(value);
  if (!match) return undefined;
  const parsed = Number(match[1]);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : undefined;
}

export function drawnSafeSvg(
  svg: string,
  options?: { family?: string; allowDimensionsFallback?: boolean },
): { ast: JsxAST; width: number; height: number } | undefined {
  let rooted = false;
  try {
    const ast = parse(svg, root => {
      rooted = root.tag === 'svg';
      const kept = drawnNode(root);
      if (options?.family && kept.props.fontFamily === undefined) kept.props.fontFamily = options.family;
      if (options?.allowDimensionsFallback && !svgSize(kept.props.viewBox)) {
        const width = positiveDimension(kept.props.width);
        const height = positiveDimension(kept.props.height);
        if (width && height) kept.props.viewBox = `0 0 ${width} ${height}`;
      }
      return kept;
    });
    const natural = ast && rooted ? svgSize(ast.props.viewBox) : undefined;
    return ast && natural ? { ast, ...natural } : undefined;
  } catch {
    return undefined;
  }
}

export function drawnSvg(svg: string, family?: string): { ast: JsxAST; width: number; height: number } | undefined {
  return drawnSafeSvg(svg, family ? { family } : undefined);
}

export function Drawing({ block, title, width, ink }: { block: SvgBlock; title?: string | null; width: number; ink: VisualInk }) {
  const drawn = useMemo(() => drawnSvg(themedSvg(block.svg, ink.token), ink.fonts.regular.fontFamily), [block.svg, ink]);
  const room = Math.max(0, width - 2 * BODY_PAD_X);
  const fit = drawn && room > 0 ? drawingFit(drawn, room) : undefined;
  const picture = drawn && fit && <SvgAst ast={drawn.ast} override={{ width: fit.width, height: fit.height }} />;
  return <Frame title={title} ink={ink}>
    <View style={{ paddingHorizontal: BODY_PAD_X, paddingTop: 8, paddingBottom: 14 }}>
      {!drawn ? <PlainLine text={DRAWING_FAILED} ink={ink} />
        : !fit ? <View style={{ aspectRatio: drawn.width / drawn.height }} />
        : fit.scrolls ? <SideScroll testID="visual-drawing-scroll" style={{ marginHorizontal: -BODY_PAD_X }} contentStyle={{ paddingHorizontal: BODY_PAD_X }}>{picture}</SideScroll>
        : picture}
    </View>
  </Frame>;
}
