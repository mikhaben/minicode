# MiniBot mobile

Mini is the Expo iOS/Android client. Read [README.md](README.md) for live/demo selection, phone-owned presentation and native setup. Use native-stack, not Expo Router.

Live screens never import demo hooks or fixture state. Share presentation through props, not fixture state. Unsupported controls/cards appear only on an explicitly synthetic source, visibly unsaved with backend writes disabled. No paired machine means a pairing prompt, not invented data.

[Sheet](src/modals/Sheet.tsx) owns sheet headers, close controls and body spacing. List bodies use its shared bottom-inset helper instead of duplicating spacing. [SheetCard](src/modals/SheetCard.tsx) keeps Gorhom content `accessible={false}` so iOS exposes individual controls rather than one adjustable element. Open sheets consume Android Back before navigation.

Generated native projects take shared defaults from `app.json` and [local build settings](../../DEV.md#build-the-phone-apps-for-your-devices) through `app.config.ts`. Run CocoaPods inside this app's `ios/`, not through root `--project-directory`, because Expo autolinking resolves from cwd. Preserve the scene-support plugin for Xcode and Android's font aliases for iOS/PostScript names. Native config/font changes need a native rebuild. Floating surfaces are flat [FloatSurface](src/ui/FloatSurface.tsx) with the shared `shadows.float`; the app has no blur.

Splash artwork combines `assets/mini.icon/Assets/body.svg` then `eyes.svg` at their original coordinates, rasterized to 720 px for the 240 pt launch image. Refresh both splash PNGs when that source changes. `expo-splash-screen` selects the light/dark PNG and the matching phone palette background through `app.json`.

Simulator routes, driver limitations and proof boundaries live in [TESTING.md](../../test/TESTING.md#ios-sim). Development links are synthetic setup, not driven runtime coverage.
