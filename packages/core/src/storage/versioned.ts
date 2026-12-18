export type VersionedDoc<T> = {
  name: string;
  version: number;
  parse(data: unknown): T | undefined;
};

export function documentKey(doc: VersionedDoc<unknown>): string {
  return `${doc.name}.v${doc.version}`;
}
