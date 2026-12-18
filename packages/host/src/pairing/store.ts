import type { WebHost } from "./client";

export interface StorageLike { getItem(key: string): string | null; setItem(key: string, value: string): void; removeItem(key: string): void }

export function createWebHostStore(storage: StorageLike): { list(): WebHost[]; put(host: WebHost): void; remove(deviceId: string): void } {
  const key = "minicode.webHosts.v1";
  function list(): WebHost[] {
    const raw = storage.getItem(key);
    try {
      const value: unknown = JSON.parse(raw ?? "[]");
      if (!Array.isArray(value)) return [];
      return value.flatMap(item => item && typeof item === "object" && ["deviceId", "environmentId", "baseUrl", "name"].every(field => typeof item[field] === "string")
        ? [{ deviceId: item.deviceId, environmentId: item.environmentId, baseUrl: item.baseUrl, name: item.name }] : []);
    } catch { return []; }
  }
  return { list,
    put(host) {
      const { deviceId, environmentId, baseUrl, name } = host;
      storage.setItem(key, JSON.stringify([...list().filter(item => item.deviceId !== deviceId), { deviceId, environmentId, baseUrl, name }]));
    },
    remove(deviceId) { const rest = list().filter(item => item.deviceId !== deviceId); if (rest.length) storage.setItem(key, JSON.stringify(rest)); else storage.removeItem(key); },
  };
}
