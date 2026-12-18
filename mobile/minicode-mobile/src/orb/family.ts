export type OrbFamily = 'dots' | 'rings' | 'lattice' | 'matrix';
export const ORB_FAMILIES: readonly OrbFamily[] = ['dots', 'rings', 'lattice', 'matrix'];
export const DEFAULT_ORB_FAMILY: OrbFamily = 'rings';
export const ORB_FAMILY_LABEL: Record<OrbFamily, string> = { dots: 'Dots', rings: 'Rings', lattice: 'Lattice', matrix: 'Matrix' };
