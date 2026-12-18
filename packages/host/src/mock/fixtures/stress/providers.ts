import { wire } from "../../wire";
export const pi = wire("ProviderBinary", {
  path: "/mock/a-very-long-configured-path/to-the-pi-cli/bin/pi",
  error: "Pi CLI returned no version",
});
