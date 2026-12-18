import { sessionFixtures } from "../../sessionFixtures";
import { wire } from "../../wire";

wire("SessionsListLinkedParams", {});
export const sessions = sessionFixtures("stress").map((session) => wire("HostSession", session));
