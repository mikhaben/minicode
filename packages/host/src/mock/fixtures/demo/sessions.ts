import { sessionFixtures } from "../../sessionFixtures";
import { wire } from "../../wire";

wire("SessionsListLinkedParams", {});
export const sessions = sessionFixtures("demo").map((session) => wire("HostSession", session));
