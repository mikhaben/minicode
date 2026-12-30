# Minicode Widget

Minicode Widget is a separate Mac app that shows this Mac's coding-agent accounts as usage rings in a notch on a screen edge. Hovering a ring opens a card with every limit for that account. It only reads: it subscribes to the local daemon's account and usage records and never sends a command, so it has no Update now, sign-in, reset or account actions. Those stay in Minicode, MiniBot or the daemon. Its only controls are its own Settings: what to show and how.

## Sub-features

- `connection`: a `cli` client named `minicode-widget` (`minicode-widget-dev` in debug builds), so its connection never wakes the daemon's desktop work, connects to the local daemon through its Unix socket `~/.minicode/<namespace>/server/host.sock`, reconnecting as the other desktops do. The namespace is `MINICODE_NAMESPACE`, else `prod` in release builds and `dev` in debug ones. A missing socket reads as "Minicode isn't running".
- `readings`: one reading per login of Claude, Codex, OpenCode and Antigravity, named, ordered and worded by the shared account rules Minicode uses. A failed usage read turns stale after five hours; a login that needs signing in, or whose usage Minicode cannot read, is inactive.
- `notch` sits on the left, right or top edge of the selected display. On a Mac with a camera cutout the top notch folds into the cutout. The borderless panel stays out of keyboard focus. Hover or click the folded tab to unfold the rings. Each ring shows a provider mark, usage and an initial when the provider has multiple logins. Stale readings have dashed tracks. The arc at the end opens Settings. Clicks outside the notch and card pass through.
- `full-screen` defaults to off. When Show in full screen is off, the panel stays out of full-screen Spaces. If a frontmost app window covers the entire selected display, including a borderless game, the widget hides the panel and removes its mouse monitors. When the game leaves it restores the panel and any pin. The panel belongs to every desktop Space. If macOS orders it out, or drops it from the active Space (for example after a Space is closed), the widget notices within a poll tick and puts it back on the active Space without hiding it. When macOS refuses, it retries once per Space, display, wake or activation transition rather than on every tick, and it waits while a menu is open. Existing settings keep their saved choice.
- `card` opens beside its ring on hover or click, according to Settings. One card glides between rings and fades out on dismissal. Reduce Motion switches accounts immediately. The card shows the account's initial, name, email, plan, limits and optional reset rows. Stale readings include the cause and age. Spotlight puts the account's primary limit in the large first bar regardless of which limit the ring shows, keeping the remaining limits in order. Minimal, Linear and Dot-matrix keep the original limit order. Critical bars glow.
- `pin-and-order` toggles Keep open only from the right-click menu, alongside Settings… and Quit Minicode Widget; left-clicking the folded notch expands it transiently without pinning. The gear, rings and enabled menu items show a pointing hand. With multiple rings, hold Option or Command over a ring for an open hand and drag to reorder. The hand closes during the drag. Hidden rings keep their saved positions.
- `settings`: one frosted-glass page with the Swift widget's content. Accounts lists every login with its mark, name and email, a show toggle and the limit its ring reads (a window, or Most used; dimmed while the ring is hidden), beside a Connected to Minicode, Connecting or Not connected badge. Notch has Side, Display (only with more than one display or a saved one), Size, Show card, Hide inactive accounts and Show in full screen. Card has Layout and Show limit resets. Alert thresholds has Warning at and Critical at, kept at least a point apart. Startup has Launch at login, offered only when the app runs from `/Applications` or `~/Applications`. A footer names the version. The app shows in the Dock and takes ⌘Q, ⌘W and Escape only while Settings is open.
- `storage`: settings live in `settings.json` in the app's data folder, written atomically. A broken file reads as defaults; an unreadable field falls back on its own and values are clamped.

## How a user gets there

- Install it with `pnpm --filter @minicode/desktop install:widget` (see [DEV.md](../../DEV.md#minicode-widget)); it starts with no Dock icon.
- Hover the edge tab to unfold the notch, then hover or click a ring for its card.
- Open Settings from the arc at the notch's end, from the right-click menu, or by opening the app again.

## Where it lives

- [desktop/apps/minicode-widget](../../desktop/apps/minicode-widget/src/main.rs): the app. [connect.rs](../../desktop/apps/minicode-widget/src/connect.rs) builds the subscription-only feed; [readings.rs](../../desktop/apps/minicode-widget/src/readings.rs) turns account records into readings with the shared rules in [accounts rules](../../desktop/crates/client/src/rules/accounts.rs).
- [notch/mod.rs](../../desktop/apps/minicode-widget/src/notch/mod.rs) observes the feed and preferences. [presentation.rs](../../desktop/apps/minicode-widget/src/notch/presentation.rs) prepares the rings, cards and time labels. [NotchEntry.swift](../../desktop/apps/minicode-widget/swift/NotchEntry.swift) decodes each changed snapshot in process. Swift sends back only Settings, Quit or a reordered list of visible keys.
- [NotchWindowController.swift](../../desktop/apps/minicode-widget/swift/NotchWindowController.swift) owns the panel, pointer tracking, display placement and menu. [FullScreen.swift](../../desktop/apps/minicode-widget/swift/FullScreen.swift) compares frontmost window bounds with the selected display. [NotchViews.swift](../../desktop/apps/minicode-widget/swift/NotchViews.swift) draws and animates the notch. [NotchCard.swift](../../desktop/apps/minicode-widget/swift/NotchCard.swift) measures and renders its cards.
- [settings/window.rs](../../desktop/apps/minicode-widget/src/settings/window.rs): the Settings window on the shared settings controls; [settings/store.rs](../../desktop/apps/minicode-widget/src/settings/store.rs) reads and writes `settings.json`.
- [macos.rs](../../desktop/apps/minicode-widget/src/macos.rs) connects Rust to Swift on the main thread and supplies display names and login item controls. [build.rs](../../desktop/apps/minicode-widget/build.rs) links Swift into the widget executable.
- [local_socket_url](../../desktop/crates/connection/src/lib.rs): the `unix://` transport shared by the connection crate.
- [install-widget.mjs](../../desktop/scripts/install-widget.mjs) and [bundle/](../../desktop/apps/minicode-widget/bundle/Info.plist): the app bundle (`LSUIElement`, the shiba icon), signing and install. It needs no daemon payload, so it is not part of the release packages.

## How to prove it

Preconditions: `pnpm install --frozen-lockfile` in the worktree (the Settings capture starts the mock host).

- Run `(cd desktop && minicode-cli jobs run -- cargo nextest run -p minicode-widget)` for the shared readings, selection, preferences and Swift checks. The Swift tests decode Rust fixtures for all four layouts, exercise the menu and verify panel flags, shapes, screen placement and synthetic full-screen windows.
- For off-screen renders run the command below and inspect the resulting PNGs. The notch captures include each layout, stale and critical readings, a reset credit, folded and open states, side edges and the top camera cutout. The Settings captures show demo accounts at the opening and minimum widths.

  ```sh
  (cd desktop && MINICODE_WIDGET_CAPTURE_OUT=/tmp/minicode-widget-captures minicode-cli jobs run -- cargo nextest run -p minicode-widget --run-ignored all captures)
  ```

- **Mock readings.** From `desktop/`, run `target/debug/minicode-widget --dump --mock-url <url> --ticket <ticket> --data-root <dir>` with the mock server's URL and ticket and a fresh scratch directory. Check the connection state and each synthetic account's meters.
- **Installer.** `node --test desktop/scripts/install-widget.test.mjs`; `node desktop/scripts/install-widget.mjs --dry-run` prints every step.

The tests cover cursor choices, modifier clicks and menu highlighting. Verify the actual cursor with another app active, Option-drag and Command-drag, full-screen Spaces and Launch at login on a real display.

## Gotchas

- [WidgetCursor.swift](../../desktop/apps/minicode-widget/swift/WidgetCursor.swift) uses the private macOS `SetsCursorInBackground` property so hovering the panel can change the cursor without activating the widget. If macOS declines, the widget logs the failure and continues with foreground cursor support.

- Swift borrows the snapshot only during the call. Rust copies callbacks into a queue before acting on them so a synchronous AppKit callback cannot reenter a GPUI entity update.
- Off-screen captures omit live desktop blur and animation timing. Check those on a display along with click-through, interrupted folds, switching Spaces, and full-screen games on the same and a second monitor.
- The app runs as an accessory with no Dock icon. Settings switches it to a regular app while the window is open and back when it closes.
- Launch at login registers the running bundle with `SMAppService`, so it works only from an Applications folder. An ad hoc signature changes with each build, and macOS then treats the app as new; install with `MINICODE_CODESIGN_IDENTITY` set.
