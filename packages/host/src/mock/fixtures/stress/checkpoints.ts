import { wire } from "../../wire";
import { records as demoRecords, review as demoReview } from "../demo/checkpoints";
export const records = structuredClone(demoRecords);
export const review = wire("CheckpointStatus", structuredClone(demoReview));
