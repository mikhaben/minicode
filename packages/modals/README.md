# @minicode/modals

The shared promise-based modal registry for both Expo phones. [The public entry](src/index.ts) owns `createModals`; dismissal resolves an open with `undefined`. Providers deduplicate repeat opens and report a hit stack limit rather than silently dropping a request.

Use the `/gorhom` entry for the bottom-sheet adapter and `/testing` for its native double; [package.json](package.json) owns exports and check commands. Apps register their own sheets on this registry instead of creating another one.
