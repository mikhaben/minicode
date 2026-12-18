# @minicode/minibot

Shared MiniBot behavior for the native desktop and Expo phone: home-session ownership over the client, bot profile, machine state, routines, activity/reports and theme rules. [The public entry](src/index.ts) and [React bindings](src/react.tsx) own the exported API.

Live imports never initialize fixture state. Explicit development fixtures/reducers are exposed through the package's demo entries; [package.json](package.json) owns those boundaries. Tests use injected sources and manual scheduling, not owner stores or real services.

Frozen cross-language vectors are governed by [the vector contract](../core/vectors/README.md). Use the package's named tests for an affected rule; do not rewrite immutable vector origins or infer live behavior from demo data. The root instructions own the Jest environment flag and heavy-check policy.
