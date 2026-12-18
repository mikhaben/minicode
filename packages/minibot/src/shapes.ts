import type { MinibotTone } from "@minicode/protocol";
import type { Shape, ShapeId } from "./types";
const f2 = (n: number) => n.toFixed(2);
const roundPoly = (
  points: readonly (readonly [number, number])[],
  radius: number,
) => {
  const cx = points.reduce((s, p) => s + p[0], 0) / points.length;
  const cy = points.reduce((s, p) => s + p[1], 0) / points.length;
  const outward = (
    p: readonly [number, number],
    q: readonly [number, number],
  ) => {
    const dx = q[0] - p[0],
      dy = q[1] - p[1],
      len = Math.hypot(dx, dy);
    let nx = dy / len,
      ny = -dx / len;
    if (((p[0] + q[0]) / 2 - cx) * nx + ((p[1] + q[1]) / 2 - cy) * ny < 0) {
      nx = -nx;
      ny = -ny;
    }
    return [nx, ny] as const;
  };
  let d = "";
  points.forEach((p, i) => {
    const q = points[(i + 1) % points.length],
      r = points[(i + 2) % points.length];
    const [nx, ny] = outward(p, q),
      [mx, my] = outward(q, r);
    const a = [p[0] + radius * nx, p[1] + radius * ny],
      b = [q[0] + radius * nx, q[1] + radius * ny],
      c = [q[0] + radius * mx, q[1] + radius * my];
    const sweep =
      (b[0] - q[0]) * (c[1] - q[1]) - (b[1] - q[1]) * (c[0] - q[0]) > 0 ? 1 : 0;
    d += `${i ? "L" : "M"}${f2(a[0])} ${f2(a[1])}L${f2(b[0])} ${f2(b[1])}A${radius} ${radius} 0 0 ${sweep} ${f2(c[0])} ${f2(c[1])}`;
  });
  return `${d}Z`;
};
const polar = (cx: number, cy: number, radius: (a: number) => number) => {
  const pts = [];
  for (let i = 0; i < 120; i++) {
    const a = (i / 120) * Math.PI * 2;
    pts.push(
      `${f2(cx + radius(a) * Math.cos(a))} ${f2(cy + radius(a) * Math.sin(a))}`,
    );
  }
  return `M${pts.join("L")}Z`;
};
const beanX = 46 * Math.cos((-10 * Math.PI) / 180),
  beanY = 46 * Math.sin((-10 * Math.PI) / 180);
/* id, name, outline, where the eyes sit */
const outlines: readonly (readonly [
  ShapeId,
  string,
  string,
  readonly [number, number],
])[] = [
  ["circle", "Circle", "M94 50A44 44 0 1 0 6 50A44 44 0 1 0 94 50Z", [56, 44]],
  [
    "squircle",
    "Squircle",
    "M39 7H61A32 32 0 0 1 93 39V61A32 32 0 0 1 61 93H39A32 32 0 0 1 7 61V39A32 32 0 0 1 39 7Z",
    [55, 44],
  ],
  [
    "triangle",
    "Triangle",
    roundPoly(
      [
        [24, 16],
        [86, 48],
        [30, 86],
      ],
      10,
    ),
    [50, 49],
  ],
  [
    "bean",
    "Bean",
    `M${50 + beanX} ${52 + beanY}A46 35 -10 1 0 ${50 - beanX} ${52 - beanY}A46 35 -10 1 0 ${50 + beanX} ${52 + beanY}Z`,
    [57, 46],
  ],
  [
    "arch",
    "Arch",
    "M10 52 A40 40 0 0 1 90 52 V78 A12 12 0 0 1 78 90 H22 A12 12 0 0 1 10 78 Z",
    [53, 54],
  ],
  [
    "blob",
    "Blob",
    polar(
      50,
      50,
      (a) => 39 + 4 * Math.sin(3 * a + 1) + 3 * Math.cos(2 * a - 0.5),
    ),
    [55, 45],
  ],
  [
    "flower",
    "Flower",
    polar(50, 50, (a) => 39 + 6 * Math.cos(8 * a)),
    [55, 46],
  ],
  [
    "star",
    "Star",
    polar(50, 52, (a) => 36 + 9 * Math.cos(5 * (a + Math.PI / 2))),
    [52, 50],
  ],
  [
    "drop",
    "Drop",
    polar(47, 53, (a) => 34 + 15 * Math.max(0, Math.cos(a + Math.PI / 4)) ** 3),
    [50, 54],
  ],
  [
    "pill",
    "Pill",
    polar(
      50,
      50,
      (a) =>
        1 /
        ((Math.abs(Math.cos(a)) / 33) ** 2.6 +
          (Math.abs(Math.sin(a)) / 45) ** 2.6) **
          (1 / 2.6),
    ),
    [55, 42],
  ],
];

export const SHAPES: readonly Shape[] = outlines.map(([id, name, d, eyes]) => ({
  id,
  name,
  d,
  eyes,
}));
export const DEFAULT_SHAPE: ShapeId = "squircle";
export const FACE_COLORS = [
  { name: "Mint", value: "#3EF0B1" },
  { name: "Lime", value: "#C6F24E" },
  { name: "Sky", value: "#5AC8FF" },
  { name: "Coral", value: "#FF8A65" },
  { name: "Pearl", value: "#E9E7E1" },
] as const;
/** The personalities a profile's tone names: how settings label each, describe it, and sound in it. */
export const TONES = [
  {
    id: "brief",
    name: "Brief",
    detail: "Short, direct replies.",
    sample: "Build’s green. 11 minutes, upload skipped.",
  },
  {
    id: "warm",
    name: "Warm",
    detail: "Friendly replies with the important details.",
    sample:
      "Good news: the build is green. It took 11 minutes, and I skipped the upload like you asked.",
  },
  {
    id: "thorough",
    name: "Thorough",
    detail: "Detailed replies that explain the work and its outcome.",
    sample:
      "Green after 11 minutes. Notarization took 9 of them, so the 30-minute limit has room. Upload skipped.",
  },
] as const satisfies readonly {
  id: Exclude<MinibotTone, "unknown">;
  name: string;
  detail: string;
  sample: string;
}[];
export const TASK_FACE = {
  box: 40,
  body: { x: 2, y: 2.5, w: 34, h: 32, r: 14 },
  eyes: [
    { x: 12.2, y: 11, w: 4.6, h: 10.5, r: 2.3 },
    { x: 21.6, y: 11, w: 4.6, h: 10.5, r: 2.3 },
  ],
} as const;
export const eyeRects = (
  shape: Shape,
): readonly { x: number; y: number; w: 9; h: 20; r: 4.5 }[] =>
  [shape.eyes[0] - 9.5, shape.eyes[0] + 9.5].map((x) => ({
    x: x - 4.5,
    y: shape.eyes[1] - 10,
    w: 9,
    h: 20,
    r: 4.5,
  }));
