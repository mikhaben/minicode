import { describe, expect, test } from "vitest";
import { isTailnetAddress } from "./tailnet";

describe("a tailnet address", () => {
  test.each([
    "http://100.64.0.1:3785", "https://100.127.255.254", "100.100.100.100", "wss://studio.tail1234.ts.net/ws", "https://STUDIO.Tail1234.TS.NET.:443", "http://user@100.80.1.2:3785/x",
  ])("%s is on a tailnet whatever its scheme, port, path or case", (address) => {
    expect(isTailnetAddress(address)).toBe(true);
  });
  test.each([
    "http://100.63.255.255", "http://100.128.0.1", "http://10.0.0.5:3785", "http://192.168.1.20", "https://ts.net", "https://example.com/ts.net",
    "https://studio.ts.net.example.com", "http://100.64.0.1.example.com", "http://100.64.0", "http://100.64.0.256", "",
  ])("%s, a LAN, public or look-alike address, is not", (address) => {
    expect(isTailnetAddress(address)).toBe(false);
  });
});
