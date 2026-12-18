import { wire } from "../../wire";
export const records: { sessionId: string; cwd: string; relative: string; original: string; current: string; exact: boolean; segments?: [string, string][] }[] = [];
export const review = wire("CheckpointStatus", { files: [] });
