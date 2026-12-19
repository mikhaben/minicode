import type { StoryProject } from "../story";
import { atlasMaps } from "./atlasMaps";
import { auroraWeb } from "./auroraWeb";
import { ferryCli } from "./ferryCli";
import { lumenUi } from "./lumenUi";
import { orbitApi } from "./orbitApi";
import { pocketLedger } from "./pocketLedger";
import { signalLab } from "./signalLab";
import { tidepool } from "./tidepool";

export const STORY_PROJECTS: readonly StoryProject[] = [auroraWeb, orbitApi, tidepool, lumenUi, ferryCli, pocketLedger, atlasMaps, signalLab];
