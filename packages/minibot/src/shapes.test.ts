import { SHAPES, eyeRects, TASK_FACE } from "./shapes";
import original from "./shapes.approved.json";
describe("mock geometry", () => {
  it("preserves every outline and eye center", () => {
    expect(SHAPES.map((s) => [s.id, s.name, s.d, s.eyes])).toEqual(original);
    expect(eyeRects(SHAPES[1])).toEqual([
      { x: 41, y: 34, w: 9, h: 20, r: 4.5 },
      { x: 60, y: 34, w: 9, h: 20, r: 4.5 },
    ]);
    expect(TASK_FACE.eyes[0]).toEqual({
      x: 12.2,
      y: 11,
      w: 4.6,
      h: 10.5,
      r: 2.3,
    });
  });
});
