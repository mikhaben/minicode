const inputs = [
  { locale: "en", names: ["zebra", "éclair", "Eclair", "eclair", "Éclair", "Alpha", "alpha", "äpfel", "apple"] },
  { locale: "en", names: ["résumé", "Resume", "resume", "Résumé", "_file", "file-2", "file-10", "file", "File"] },
  { locale: "en", names: ["é", "e\u0301", "z", "Z", "ø", "o", "Ö", "oe"] },
  { locale: "en", names: ["zebra", "éclair", "Alpha", "alpha", "Éclair", "Résumé", "resume"] },
];

export const COLLATION_VECTORS: Record<string, () => string> = {
  "collation/order": () => `${JSON.stringify(inputs.map((input) => ({
    input,
    output: [...input.names].sort(new Intl.Collator(input.locale).compare),
  })), null, 2)}\n`,
};
