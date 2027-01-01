# Mini for iOS and Android

MiniBot's phone client pairs directly with Minicode daemons. It is a separate app/credential namespace, with one endless home session per machine. Read [AGENTS.md](AGENTS.md) for phone-specific constraints, [the root instructions](../../AGENTS.md) for shared ownership and safety, and [DEV.md](../../DEV.md#build-the-phone-apps-for-your-devices) for device builds.

## Live and demo

[Local connections](../../docs/features/connections.md#local-connections-between-trusted-devices) use the shared native LanSocket module in both builds. A JavaScript update alone cannot add the module. If the OS cannot resolve the Mac's local name or denies local access, the phone retains its saved origin.

Installed builds use live paired machines and never fall back to fixtures. Development builds can select a separate interactive demo or protocol-shaped synthetic source using the live screens. Their exact cases and destinations are owned by [MOBILE_SYNTHETIC_CASES](src/app/source.synthetic.ts), not a copied list here.

For an onboarded empty home, open `minibot://dev?source=host-mock&case=home` after Metro loads. `EXPO_PUBLIC_MINIBOT_SOURCE=host-mock` selects it at startup; `EXPO_PUBLIC_MINIBOT_CASE` selects the case. `source=demo` and `scenario=needs-you` select the separate fixture demo. Release builds ignore development selectors.

Synthetic sources inject fake camera/photos/files, pairing links and system actions. They never use the real credential store, clipboard, camera, service or backend. Explicit loading/uncertain cases remain held until an action releases them, not until a timeout invents success. Neither synthetic nor demo checks establish real native permissions, network or credential behavior.

[Shared MiniBot rules](../../packages/minibot/src/index.ts) own home/session activity, reports, routines and machine state. Device presentation remains phone-owned. Live unsupported settings/cards are not fixture-backed controls; development-only previews stay visibly unsaved with backend actions disabled.

A send clears only its acknowledged draft revision. Pending uploads/drafts survive navigation/reconnects within the running app. Uncertain commands offer explicit same-command retry and are not resent automatically. Stop distinguishes foreground work from a confirmed recursive stop of background work; acceptance alone does not clear it. Shared read-only file previews support Markdown, static HTML, and SVG Source/Preview switching with per-format in-memory session preferences, reject active or external SVG/HTML content, confirm and stream local/uploaded videos and large raster images (up to 256 MiB for confirmed path media using `files.readBytes` purpose `media` above 25 MiB, keeping 20 MiB blob and 8 MiB text caps) into app-private cache files swept on launch and disconnect, play verified local video containers via `expo-video` with native controls and no autoplay, and preserve the photo viewer while keeping arbitrary files non-executable.

## Development

Reanimated's `FORCE_REACT_RENDER_FOR_SETTLED_ANIMATIONS` stays false: enabling it can lose a settled animated value across suspend and let a later React commit revert it. Changing the flag requires prebuild, CocoaPods on iOS and a native rebuild. Release identity comes from the generated `.app-release.js` stamped by Metro, because `EXPO_PUBLIC_` release values can remain stale in export caches; restart Metro to take a changed release.

Install dependencies at the workspace root. [package.json](package.json) owns the app's commands; Metro runs offline/localhost-only on 8082. Keep watch mode on during iteration: Expo's CI mode disables it, so reload can serve stale JS. An installed Debug Simulator build accepts `-RCT_jsLocation localhost:8082`; `jsLocation` is not the same argument.

[app.json](app.json) supplies native project defaults. [app.config.ts](app.config.ts) resolves [local build settings](../../DEV.md#build-the-phone-apps-for-your-devices). Run prebuild and then CocoaPods inside this app's `ios/` directory; Xcode builds `Mini.xcworkspace`, scheme `Mini`. Android uses the generated project and Android SDK/Gradle. Native-module/font/permission changes require rebuilding native code. Offline `export:ios`/`export:android` only produce JS bundles and do not prove native readiness.

The `test` package script checks the iOS bundle budget before Jest. Direct named Jest invocations avoid treating that bundle export as a focused test; a package script remains a heavy check. Tests use injected native doubles. [TESTING.md](../../test/TESTING.md) owns Simulator isolation, driver limitations and cleanup; there is no phone replay target.

For iOS runtime tests use `localhost:8082`, since Metro may listen on IPv6 and reject a `127.0.0.1` JS location. Camera capture needs a real device. Real-iPhone installation is owner-approved EAS preview work described in the root DEV handbook.

The desktop sibling is GPUI, not a source of phone layout permission. Static checks and JS bundles do not establish keyboard/gesture behavior, fonts, Android runtime behavior or visual parity.
