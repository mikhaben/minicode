import { wire } from "../../wire";

/** The local machine's phone alerts work; the remote machine's last one failed on credentials. */
export const phonesOf = (app: string, remote: boolean) => [
  wire("PushPhone", { deviceId: "device-iphone", app, name: "Alex’s iPhone", updatedAt: 0, ...remote ? { lastError: "InvalidCredentials" } : {} }),
  wire("PushPhone", { deviceId: "device-iphone-15", app, name: "iPhone 15", updatedAt: 0 }),
];
export const sample = phonesOf("minicode", true);
