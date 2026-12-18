import { useMinibot } from "@minicode/minibot/demoReact";
import { FaceGlyph } from "./FaceGlyph";
export function Face({ size, live = false }: { size: number; live?: boolean }) {
  const mini = useMinibot(s => s.mini);
  return <FaceGlyph size={size} live={live} shapeId={mini.shape} color={mini.color} />;
}
