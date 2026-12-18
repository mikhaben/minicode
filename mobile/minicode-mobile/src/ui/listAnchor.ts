/**
 * Turns off FlashList's maintainVisibleContentPosition. FlashList 2.0.2 anchors it on a zero-size
 * absolute View without `collapsable={false}` (ScrollAnchor.tsx), which Fabric flattens away
 * (ViewShadowNode::initialize), so iOS anchors on whichever recycled cell comes first and moves the
 * offset by that cell's jump: removing rows can scroll the list past its top into blank space.
 */
export const NO_CONTENT_ANCHOR = { disabled: true } as const;
