const HOST = /^(?:[a-z][a-z0-9+.-]*:\/\/)?(?:[^@/?#]*@)?(\[[^\]]*\]|[^:/?#]*)/i;

function inTailnetRange(host: string): boolean {
  const octets = host.split(".");
  if (octets.length !== 4 || !octets.every(octet => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)) return false;
  const [first, second] = octets.map(Number);
  return first === 100 && second >= 64 && second <= 127;
}

export function isTailnetAddress(address: string): boolean {
  const host = (HOST.exec(address.trim())?.[1] ?? "").toLowerCase().replace(/\.$/, "");
  return host.endsWith(".ts.net") || inTailnetRange(host);
}
