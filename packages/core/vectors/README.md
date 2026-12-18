# Shared test vectors

The manifest joins shared TypeScript/Rust rule vectors with immutable historical and native contracts. It routes verification by owner:

- TypeScript: each live package's `src/vectors.test.ts` verifies the entries it owns and rejects missing writers. Frozen `minicode-vectors` entries do not claim a live TypeScript producer.
- Rust: `desktop/crates/vectors/tests/vectors.rs` dispatches every manifest id to its Rust implementation, prints `vectors: <id> ok` per module and fails naming an id it cannot run.

A manifest entry is `{ "id": "<area>/<rule>", "package": "@minicode/<package>", "file": "<area>/<rule>.json", "kind": "pure" | "trace" }`. A `pure` file is `[{ "input": {...}, "output": {...} }]`.

Live TypeScript producers write vectors from the real implementation. Entries owned by `minicode-vectors` are frozen contracts: their `origin.commit` and `origin.path` identify an immutable retired producer or the native source establishing an explicitly reviewed contract, not a live writer. Do not regenerate those fixtures from another implementation. Each live package's `scripts/write-vectors.ts` owns its writers. Vitest packages regenerate through their vectors test's snapshot-update mode, for example:

```sh
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @minicode/theme exec vitest run src/vectors.test.ts -u
```

MiniBot uses Jest instead: [its vectors test](../../minibot/src/vectors.test.ts) writes only with `MINICODE_WRITE_VECTORS=1`. Do not use Vitest's update flag for it.

The same switch enables the separate [MiniBot preview-data test](../../minibot/src/previewData.test.ts) to regenerate its checked-in preview JSON; run that named Jest file when its fixture scenarios change.

The active `editor/languages` contract uses `editor/languages-native.json`: Makefile resolves to `makefile` and dotenv to `properties`, as established by the native syntax feature's pinned source. Its other cases are preserved from the immutable `editor/languages.json`; that historical file remains byte-for-byte intact and is not regenerated. The replacement's provenance names the native contract source, not the retired TypeScript writer. `vectorManifest.test.ts` checks the historical bytes, the complete retained case set and the two reviewed expectations.

The active `editor/token-corpus` contract uses `editor/token-corpus-synthetic.json`, recorded by the retired writer at its origin commit with the `editor-tokens/synthetic.*` files and `Dockerfile.synthetic`, which are written for this project, in place of the copied `sample.*` files of the same languages and `Dockerfile`. Its other 24 cases equal the immutable `editor/token-corpus.json`, which stays byte-for-byte intact. `vectorManifest.test.ts` checks the historical bytes, the retained cases and that the replacements cover the same languages and token classes.

`packages/core`'s rules run in Rust from `desktop/crates/client` (`minicode_app_client::rules`), or, for the rules the daemon shares, from `backend/crates/core/display` (`minicode_display`). Then port the change to Rust until `cargo nextest run --workspace --locked -E 'binary_id(minicode-vectors::vectors)'` passes in `desktop/`. Colours compare within half a byte per channel.
