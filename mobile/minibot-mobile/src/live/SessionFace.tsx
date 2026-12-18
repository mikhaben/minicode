import { sessionTone, type AgentTone, type Mascot } from '@minicode/minibot';
import { FaceGlyph } from '../ui/FaceGlyph';
import { TaskFace } from '../ui/TaskFace';

/** A sub-agent's mascot, or a side chat's pebble. */
export function SessionFace({ sessionId, mascot, size, stateTone }: { sessionId: string; mascot?: Mascot; size: number; stateTone?: AgentTone }) {
  if (mascot) return <FaceGlyph size={size} shapeId={mascot.shape} color={mascot.color} stateTone={stateTone} />;
  return <TaskFace tone={sessionTone(sessionId)} size={size} stateTone={stateTone} />;
}
