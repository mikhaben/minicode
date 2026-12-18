export const RADIUS = {
  desktop: { xs: 4, sm: 6, md: 10, lg: 12, xl: 16, pill: 999 },
  native: { xs: 4, sm: 10, md: 14, lg: 16, xl: 20, pill: 999 },
} as const satisfies Record<"desktop" | "native", Record<"xs" | "sm" | "md" | "lg" | "xl" | "pill", number>>;

export const SHADOW = {
  float: "0 3px 8px rgba(0,0,0,.22)",
  panel: "0 12px 28px -6px rgba(0,0,0,.45)",
  dialog: "0 24px 60px -12px rgba(0,0,0,.6)",
} as const;

export const NATIVE_SHADOW = {
  float: { shadowColor: "#000", shadowOpacity: 0.22, shadowRadius: 8, shadowOffset: { width: 0, height: 3 }, elevation: 6 },
  thumb: { shadowColor: "#000", shadowOpacity: 0.4, shadowRadius: 2, shadowOffset: { width: 0, height: 1 }, elevation: 2 },
} as const;

export const LED = { hot: "#ffffff" } as const;

export const MOTION = { ease: [0.22, 1, 0.36, 1] as const, quick: 160, base: 220, slow: 380 } as const;

export const OPACITY = { disabled: 0.4, pressed: 0.7 } as const;
