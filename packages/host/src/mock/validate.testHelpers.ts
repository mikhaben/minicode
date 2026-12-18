import Ajv2020 from "ajv/dist/2020";
import schema from "@minicode/protocol/schema";
import { recordedFixtures } from "./wire";
import type { WireValidator } from "./host";
import { domains } from "./registry";
import type { MockDomain } from "./state";

export { WORLD, HOME } from "./world";
export { presentationDomain, openSession } from "./domains/presentation";
export { filesDomain } from "./domains/files";
export { claude } from "./fixtures/empty/accounts";

/** Construct a mock host with an override without leaving the registry changed. */
export function withMockDomain<T>(stub: MockDomain, build: () => T): T {
  domains.push(stub);
  try {
    return build();
  } finally {
    domains.pop();
  }
}

const ajv = new Ajv2020({ strict: false, validateFormats: false });
ajv.addSchema(schema, "protocol");
const requestSchema = structuredClone(schema);
function stripLimits(value: unknown): void {
  if (!value || typeof value !== "object") return;
  for (const [key, child] of Object.entries(value)) {
    if (key === "maxLength" || key === "maxItems" || key === "maximum") delete (value as Record<string, unknown>)[key];
    else stripLimits(child);
  }
}
stripLimits(requestSchema);
const requests = new Ajv2020({ strict: false, validateFormats: false });
requests.addSchema(requestSchema, "protocol");
export function createWireValidator(): WireValidator {
  return (pointer, value) => {
    const validator = pointer.startsWith("#/methods/") && pointer.endsWith("/params") ? requests : ajv;
    const validate = validator.getSchema(`protocol${pointer}`);
    if (!validate) throw new Error(`missing wire schema ${pointer}`);
    if (validate(value)) return null;
    return validate.errors?.map((error) => `${error.instancePath || "/"}: ${error.message}`).join("; ") ?? "invalid wire value";
  };
}
export function validateRecordedFixtures(): string[] {
  const validate = createWireValidator();
  return recordedFixtures.flatMap(({ def, value, file }) => {
    const error = validate(`#/$defs/${def}`, value);
    return error ? [`${file}: ${def} ${error}`] : [];
  });
}
