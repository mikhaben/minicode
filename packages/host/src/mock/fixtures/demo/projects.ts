import { WORLD } from "../../world";
import { wire } from "../../wire";

wire("ProjectsListParams", {});
export const projects = WORLD.demo.map(({ id, name, cwd }) => wire("HostProject", { id, name, cwd }));
