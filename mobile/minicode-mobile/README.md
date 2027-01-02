# Minicode for iPhone

The iOS client connects to every paired machine at once. Installed builds have no demo source; tests serve synthetic paired machines. Read [the root instructions](../../AGENTS.md) for ownership/safety, [DEV.md](../../DEV.md#build-the-phone-apps-for-your-devices) for device builds, and [the feature map](../../docs/features/README.md) for cross-platform behavior.

## Runtime and limits

[Local connections](../../docs/features/connections.md#local-connections-between-trusted-devices) require the native LanSocket module and iOS Local Network permission. Builds without the module keep using the saved origin. Pair through that origin even when the Mac is on the same Wi-Fi.

[hostRuntime](src/app/hostRuntime.ts) supplies machine-qualified routing over the shared native platform runtime. Credentials stay in SecureStore; preferences/cache/drafts belong to the phone. A project's identity and notes belong to its machine. Never merge machine settings into device preferences.

Uncertain commands are explicitly retried with their original ID and parameters. Disconnect revokes when possible, removes the credential and keeps the machine entry/drafts; pairing a reset machine warns before replacing an entry containing drafts or unsent commands.

There is no Android or web target, terminal/editor, file mentions or live tool-output view. The phone does not keep a daemon running in the background. Camera permission covers QR pairing and attachments; it never requests a microphone. Markdown links and remote image URLs do not perform network actions. Read-only file previews support Markdown, static HTML, and SVG Source/Preview switching (with per-format in-memory session preferences and line references opening Source), reject active or external SVG/HTML content, confirm and stream local/uploaded videos and large raster images (up to 256 MiB for confirmed path media using `files.readBytes` purpose `media` above 25 MiB, keeping 20 MiB blob and 8 MiB text caps) into app-private cache files swept on launch and disconnect, play verified local video containers via `expo-video` with native controls and no autoplay, and offer safe path copy for unsupported files without executing arbitrary files.

Home Screen widgets depend on [the snapshot writer/background task](src/widgets/background.ts), the App Group and notification extension. A locked cold launch cannot read machine credentials and writes nothing; a force-quit app receives neither background wake path. No Lock Screen widgets or Live Activities are provided. Simulator pushes do not prove notification-service-extension or background delivery.

## Development and proof

The chat shows the newest prose after a stretch of work, with earlier updates available through Worked on a finished turn or the Earlier updates control while it runs. Copy and Add to notes use the latest reply and task text. Answered async and native questions appear as expandable history beside their answer time. Older child sessions join the feed when their history window is loaded. New session places its grouped Machine (when several machines exist), Project and Run in selectors immediately above the bottom composer beneath the project mark and "What are we building?" heading; Run in overrides checkout locally for that draft without changing the Settings default.

Install the root pnpm workspace once; do not install dependencies separately here. [package.json](package.json) owns start, lint, test, export and prebuild commands. Metro starts offline/localhost-only on 8081. Root `pnpm check` covers phone typechecks/tests, the shared code-standards guard and this app's `lint` command, which runs Expo lint and the structure check.

[metro.config.js](metro.config.js) runs each module at its first use, not at launch. A module that must run before the first render is imported for its effect in [index.ts](index.ts), as the runtime and the splash screen are. Screens register through `getComponent` and sheets through `get component()`, so each loads as it first opens; the structure check refuses the eager forms. The chat and New session load once Home is ready and the phone is idle.

Jest exercises the live screens over [synthetic machines](src/testing/machines.ts), native doubles and a manual scheduler. A highlighted command/skill draft is rendered as styled children, not the field's `value`; tests use `shownDraft` from [chat helpers](src/testing/chat.tsx). Synthetic fixtures do not prove real native permissions, gestures, keyboard behavior, VoiceOver, Hermes or visual fidelity. The phone has no replay target; use [TESTING.md](../../test/TESTING.md) for Simulator mechanics and known gaps.

## Generated iOS project

Reanimated's `FORCE_REACT_RENDER_FOR_SETTLED_ANIMATIONS` stays false: enabling it can lose a settled animated value across suspend and let a later React commit revert it. Changing the flag requires a native rebuild. Release identity comes from the generated `.app-release.js` stamped by Metro, because `EXPO_PUBLIC_` release values can remain stale in export caches; restart Metro to take a changed release.

[app.json](app.json) and [app.config.ts](app.config.ts) own the ignored generated `ios/` project and widget targets; never hand-edit generated native files. A new native module, font, entitlement or Reanimated configuration requires prebuild, CocoaPods and a native rebuild, not just a JS export. Run CocoaPods inside the generated `ios/` directory.

```sh
pnpm --filter @minicode/minicode-mobile prebuild:ios
(cd mobile/minicode-mobile/ios && COCOAPODS_DISABLE_STATS=true pod install)
```

The [iOS text view patch](../../patches/@bsky.app__react-native-uitextview@2.7.2.patch) applies selectable text and its frame together during Fabric mounting. Deferring either can leave a streaming paragraph drawing over the next row. Measurement and drawing must give inline icons the same font and paragraph attributes as their labels so wrapped links get their full height. Copy omits the layout characters that keep each icon beside its label. The patch also centres glyphs within their line height and draws a padded, rounded box on each line of inline code. A text view watches for taps across the window only while it holds a selection; a watcher for every text view made each touch slower as a chat grew. Changing the patch requires a native rebuild.

`prebuild:ios:lean` omits widgets and notification extensions for app-code iteration; widget writes then fail visibly rather than proving widget readiness. [check-widget-snapshot.sh](scripts/check-widget-snapshot.sh) compiles the shared Swift decoder against Jest's snapshot fixture.

A compile-only Simulator build may use `CODE_SIGNING_ALLOWED=NO`; a build intended to run needs default ad-hoc signing for Keychain entitlements, or Home can remain loading. Real-iPhone installation requires owner approval. EAS preview setup belongs to the root DEV handbook.

Dependency installation/CocoaPods may download dependencies; offline exports do not install or launch an app. Keep generated build products owned by this worktree and coordinate cleanup without deleting shared caches.
