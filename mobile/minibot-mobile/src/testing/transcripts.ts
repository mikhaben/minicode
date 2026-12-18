import type { HostSession } from '@minicode/protocol';
import { transcriptFileName, transcriptIndexName, transcriptKey, type TranscriptFiles } from '../app/transcripts';

export type SeededTranscript = { ref: { environmentId: string; sessionId: string }; value: HostSession; cursor?: string; savedAt: number };
export function memoryTranscripts(seeded: readonly SeededTranscript[] = []) {
  const files = new Map<string, string>(), reads: string[] = [], writes: string[] = [];
  for (const item of seeded) files.set(transcriptFileName(transcriptKey(item.ref), item.value.revision), JSON.stringify({ value: item.value, ...(item.cursor === undefined ? {} : { cursor: item.cursor }) }));
  if (seeded.length) files.set(transcriptIndexName(1), JSON.stringify({ v: 1, entries: seeded.map(item => ({ key: transcriptKey(item.ref), projectId: item.value.projectId, revision: item.value.revision, bytes: 1, savedAt: item.savedAt })) }));
  const api: TranscriptFiles = { read(name) { reads.push(name); return files.get(name); }, write(name, text) { writes.push(name); files.set(name, text); }, remove(name) { files.delete(name); }, names: () => [...files.keys()] };
  const indexFile = () => [...files.keys()].filter(name => /^index\.\d+\.json$/.test(name)).sort((a, b) => Number(b.split('.')[1]) - Number(a.split('.')[1]))[0];
  const entries = () => { const name = indexFile(); return name ? (JSON.parse(files.get(name)!) as { entries: { key: string; revision: number }[] }).entries : []; };
  const indexedName = (key: string) => transcriptFileName(key, entries().find(entry => entry.key === key)!.revision);
  const oldestFirst = () => entries().map(entry => JSON.parse(entry.key)[1] as string).reverse();
  const copyOf = (key: string) => JSON.parse(files.get(indexedName(key))!) as { value: HostSession; cursor?: string };
  const nameOf = (ref: SeededTranscript['ref']) => indexedName(transcriptKey(ref));
  return { api, files, reads, writes, indexFile, entries, oldestFirst, copyOf, nameOf };
}
