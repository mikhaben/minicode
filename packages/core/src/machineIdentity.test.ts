import { describe, expect, it } from "vitest";
import { adoptDeviceIdentity, editDeviceIdentity, machineIdentityParams, machineNameProblem } from "./machineIdentity";

// Backend `backend.identity.set`: a blank name is refused, so clearing goes as `clearName`; a field left out is kept.
describe("machineIdentityParams", () => {
  it("clears a blank name and sends only what changed", () => {
    expect(machineIdentityParams({ name: "  " })).toEqual({ clearName: true });
    expect(machineIdentityParams({ name: " Atlas " })).toEqual({ name: "Atlas" });
    expect(machineIdentityParams({ icon: "server" })).toEqual({ icon: "server" });
  });
});

// Backend `name_change`: past 100 characters is `limit_exceeded` (`name_chars`); a control character is refused.
describe("machineNameProblem", () => {
  it("names the limit and the asked length, and accepts the limit itself", () => {
    expect(machineNameProblem("x".repeat(100))).toBeUndefined();
    expect(machineNameProblem("x".repeat(101))).toMatch(/name_chars=100, asked for 101$/);
    expect(machineNameProblem("a\u0007b")).toBeDefined();
    expect(machineNameProblem("")).toBeUndefined();
  });
});

// Backend D252: each device owns its identity, the newer copy wins, and a usable name is required.
describe("device identity", () => {
  const saved = { name: "Mini Mac", updatedAt: 5 };
  it("stamps an edit so it wins, keeps what wasn't changed and refuses a blank name", () => {
    expect(editDeviceIdentity({ ...saved, icon: "laptop" }, { name: " Desk " }, 9)).toEqual({ name: "Desk", icon: "laptop", updatedAt: 9 });
    expect(editDeviceIdentity(saved, { icon: "rocket" }, 9)).toEqual({ name: "Mini Mac", icon: "rocket", updatedAt: 9 });
    expect(() => editDeviceIdentity(saved, { name: " " }, 9)).toThrow("blank");
  });
  it("adopts only a newer usable copy from a machine", () => {
    expect(adoptDeviceIdentity(saved, { name: "Kitchen", icon: "home", updatedAt: 6 })).toEqual({ name: "Kitchen", icon: "home", updatedAt: 6 });
    expect(adoptDeviceIdentity(saved, { name: "Old", updatedAt: 5 })).toBeUndefined();
    expect(adoptDeviceIdentity(saved, { name: " ", updatedAt: 6 })).toBeUndefined();
  });
});
