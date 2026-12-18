import { modelCatalog } from "../../modelFixtures";
import { wire } from "../../wire";
export const catalog = wire("HostModelCatalog", modelCatalog());
