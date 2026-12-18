import { Component as ReactComponent, memo, useMemo, useState, type ReactNode } from 'react';
import { View, type LayoutChangeEvent } from 'react-native';
import { unknownBlockLine, visualSummary } from '@minicode/core';
import { isKnownComponent, type Component, type RowBlock, type VisualBlock } from '@minicode/protocol';
import { AxisChart } from './AxisChart';
import { Donut, DONUT_LEGEND_MIN } from './Donut';
import { Drawing, DRAWING_FAILED } from './Drawing';
import { Empty, Frame, PlainLine } from './Frame';
import { visualInk, type VisualInk, type VisualLook } from './look';
import { Callout, Meters, Stats } from './Numbers';
import { Ranks } from './Ranks';

const BLOCK_GAP = 8;
const ROW_GAP = 12;
const MAX_DEPTH = 4;
const EMPTY_HEIGHT = 84;
export const ROW_COLUMN_MIN = DONUT_LEGEND_MIN;

export function rowColumns(width: number, blocks: number): number {
  return blocks >= 2 && width >= 2 * ROW_COLUMN_MIN + ROW_GAP ? 2 : 1;
}

class Contained extends ReactComponent<{ title?: string | null; ink: VisualInk; children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    const { title, ink, children } = this.props;
    return this.state.failed ? <Frame title={title} ink={ink}><PlainLine text={DRAWING_FAILED} ink={ink} /></Frame> : children;
  }
}

type BlockProps = { block: Component; title?: string | null; width: number; ink: VisualInk; depth?: number };

function Block(props: BlockProps) {
  const own = 'title' in props.block && typeof props.block.title === 'string' ? props.block.title : undefined;
  return <Contained title={own ?? props.title} ink={props.ink}><BlockDrawing {...props} /></Contained>;
}

function BlockDrawing({ block, title, width, ink, depth = 0 }: BlockProps) {
  if (depth >= MAX_DEPTH) return <PlainLine text={unknownBlockLine('nested')} ink={ink} />;
  if (!isKnownComponent(block)) return <PlainLine text={unknownBlockLine(block.kind)} ink={ink} />;
  switch (block.kind) {
    case 'stats': return <Stats stats={block} width={width} ink={ink} />;
    case 'meters': return <Meters meters={block} title={block.title ?? title} ink={ink} />;
    case 'callout': return <Callout callout={block} ink={ink} />;
    case 'svg': return <Drawing block={block} title={block.title ?? title} width={width} ink={ink} />;
    case 'row': return <Row row={block} width={width} ink={ink} depth={depth + 1} />;
    case 'chart': {
      const named = block.title ?? title;
      switch (block.type) {
        case 'bar': case 'line': case 'area': return <AxisChart chart={block} title={named} width={width} ink={ink} />;
        case 'horizontalBar': return <Ranks chart={block} title={named} ink={ink} />;
        case 'donut': return <Donut chart={block} title={named} width={width} ink={ink} />;
        case 'unknown': default: return <PlainLine text={unknownBlockLine('chart')} ink={ink} />;
      }
    }
  }
}

function Row({ row, width, ink, depth }: { row: RowBlock; width: number; ink: VisualInk; depth: number }) {
  if (row.blocks.length === 0) return <Frame ink={ink}><Empty text="No data to show" height={EMPTY_HEIGHT} ink={ink} /></Frame>;
  const columns = rowColumns(width, row.blocks.length);
  const cell = columns === 2 ? (width - ROW_GAP) / 2 : width;
  return <View testID="visual-row" style={{ flexDirection: columns === 2 ? 'row' : 'column', flexWrap: columns === 2 ? 'wrap' : undefined, gap: columns === 2 ? ROW_GAP : BLOCK_GAP }}>
    {row.blocks.map((block, index) => <View key={index} style={columns === 2 ? { width: cell } : undefined}>
      <Block block={block} width={cell} ink={ink} depth={depth} />
    </View>)}
  </View>;
}

export const Visual = memo(function Visual({ block, look, testID }: { block: VisualBlock; look: VisualLook; testID?: string }) {
  const ink = useMemo(() => visualInk(look), [look]);
  const [width, setWidth] = useState(0);
  const label = useMemo(() => visualSummary(block), [block]);
  const onLayout = (event: LayoutChangeEvent) => {
    const next = Math.floor(event.nativeEvent.layout.width);
    if (next !== width) setWidth(next);
  };
  const titled = block.blocks.length === 1 ? block.title : undefined;
  return <View testID={testID ?? `visual-${block.id}`} onLayout={onLayout} accessible accessibilityRole="image" accessibilityLabel={label} style={{ gap: BLOCK_GAP }}>
    {width > 0 && block.blocks.map((component, index) => <Block key={`${block.revision}:${index}`} block={component} title={titled} width={width} ink={ink} />)}
  </View>;
});
