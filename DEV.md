# Developing and releasing Minicode

Setup, installation and release procedures. Commands here can affect real devices, accounts and services; reading them is not approval to run them. Use [test/TESTING.md](test/TESTING.md) for synthetic proof and [AGENTS.md](AGENTS.md) for check boundaries. Run commands from the repository root unless stated otherwise. Backend data and payload procedures belong to [backend/DEV.md](backend/DEV.md).

## Setup

Use Node 24.19.0 and pnpm 11.20.0; the workspace pins dependencies in `pnpm-lock.yaml`. Install once at the root, not separately inside either app:

```sh
npm install --global pnpm@11.20.0
pnpm install --frozen-lockfile
```

The native desktop and the daemon in `backend/` need Rust from rustup; each one's `rust-toolchain.toml` selects the version. On macOS, install Xcode's command-line tools. With Homebrew rustup, add it to PATH:

```sh
export PATH=/opt/homebrew/opt/rustup/bin:$PATH
```

On Debian/Ubuntu, native desktop builds need these system packages:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config cmake clang libclang-dev curl ca-certificates file git xz-utils python3 dpkg-dev rpm libarchive-tools libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig1-dev libfreetype6-dev libdbus-1-dev libasound2-dev libgtk-3-dev libglib2.0-dev-bin librsvg2-common
```

The iOS Simulator needs macOS, Xcode with an iOS Simulator runtime, and CocoaPods. No Apple developer account is needed for a Simulator build.

## Optional checks

Run the relevant command when editing these sources. The regular checks need none of these extra tools. The dependency and script audits report existing findings too.

```sh
node scripts/check-swift.mjs
git ls-files -z 'scripts/*.sh' '*/scripts/*.sh' | xargs -0 shellcheck --norc
ruff check --isolated backend/server/tests/perf-audit
minicode-cli jobs run -- node scripts/check-rust-visibility.mjs
(cd backend && cargo deny --config ../deny.toml --workspace --locked check)
(cd desktop && cargo deny --config ../deny.toml --workspace --locked check)
(cd backend && cargo machete --skip-patterns fixtures crates server xtask)
(cd desktop && cargo machete crates apps packaging)
```

The Swift check uses SwiftLint and the existing comment exceptions in `.swiftlint.baseline`. The visibility check counts `unreachable_pub` diagnostics per file in both workspaces. Cargo Deny reads the advisory database over the network and checks [the license list](deny.toml).

## Build and exercise the desktops

The desktops are native GPUI applications: Minicode and Mini. `minicode-cli jobs run` queues builds and suites against this machine's slots; without Minicode installed, drop the prefix and run those commands one at a time. Build both shipping binaries with:

```sh
minicode-cli jobs run -- pnpm build
```

For isolated development, drive the desktops with the [native replay](test/TESTING.md#native-replay) rather than an installed service.

## Record a demo

`pnpm demo` opens the installed Minicode on made-up sessions for screen recordings. Nothing is built and the app never reaches the real daemon. It starts on the app's default look, and Settings works as usual: the appearance, shortcuts and background photos you pick are kept for the next demo in `~/Library/Application Support/Minicode Demo`, apart from your own Minicode. Settings a machine owns, such as accounts and providers, start over with the sessions. Install Minicode first, or pass `--app <Minicode.app or its executable>`.

```sh
pnpm demo
pnpm demo --seed 42
```

Each run draws new sessions, and the terminal prints the seed that brings the same ones back. Five to eight sessions work at a time, one or two wait on a question or an approval, and agent sessions start and report back. As sessions finish, others take their place. The terminal also suggests prompts for a new session: one close to a known story plays that story, and any other prompt gets a plan.

The stories, their models and their timing live in `packages/host/src/mock/showcase`, served by the mock server's `--fixture showcase`. The boundary check refuses any import of that folder from app code, so the shipped apps carry none of it.

## CI verification

The [CI workflow](.github/workflows/ci.yml) checks pull requests into `main`, pushes to `main` and manual runs. In GitHub Actions, select **CI** and then **Run workflow** to run the same gates on demand.

| Job | Command |
| --- | --- |
| Workspace (macOS) | `pnpm check` |
| Native (macOS) | `pnpm check:native` on Apple silicon |
| Backend (Linux) | `cargo xtask check` on x64 |

The native job checks for a Metal device and Xcode's shader tools before running the full gate. Until a hosted run proves the runner has enough disk and memory and can run the Metal tests within the job timeout, use a Metal-capable Mac for native acceptance. A weekly run at 03:17 UTC on Mondays checks the backend gate on ARM64. A newer run for the same pull request or ref cancels the older one.

CI has read-only repository access, uses no secrets and does not run `pull_request_target`. Every third-party action is pinned to a full commit SHA. Pull requests restore cached dependencies; only pushes to `main` and the scheduled job save caches. CI keeps failed gate logs for seven days. See [workflow checks](test/TESTING.md#github-actions) for local validation.

## Run the iPhone app in the Simulator

```sh
pnpm --filter @minicode/minicode-mobile exec expo run:ios
```

Expo generates `mobile/minicode-mobile/ios/`, installs native dependencies, builds the app, and launches it in the Simulator with Metro. The app has no mock data: it starts with no machine and offers Add a machine. Pair it with a running daemon (Pair a device in the desktop's Settings → Connections shows a QR code and a link) to see sessions. Generated `ios/` files are ignored; change `mobile/minicode-mobile/app.json` or app source instead. See [the mobile README](mobile/minicode-mobile/README.md) for the current feature limits and build-only commands.

## Run MiniBot

Mini pairs directly with live daemons. Its native desktop is `desktop/apps/minibot`; Settings → Machines requires explicit Install and Start for first local setup and shares Minicode's [local service controls](docs/features/connections.md#local-service-states).

The Expo app targets iOS and Android and pairs directly with machines. For iOS, use `pnpm --filter @minicode/minibot-mobile exec expo run:ios --port 8082` on a simulator or connected iPhone; camera capture needs a real device. Development builds accept `minibot://dev?scenario=…` demo links. The [mobile README](mobile/minibot-mobile/README.md#development) covers generated native projects and Android SDK/Gradle setup. `export:ios` and `export:android` only bundle JavaScript; they do not compile, install or validate native behavior.

See the [phone README](mobile/minibot-mobile/README.md) for live/demo boundaries and the synthetic source selector. Native proof recipes are in [the feature map](docs/features/README.md).

## Build the phone apps for your devices

Both phone apps ship as source. The Simulator needs no Apple or Expo account. To sign for your iPhone, copy [`.env.example`](.env.example) to `.env` at the repository root and set `APPLE_TEAM_ID` to your Apple team. If your team cannot use the checked-in bundle IDs, set `MINICODE_IOS_BUNDLE_IDENTIFIER` or `MINIBOT_IOS_BUNDLE_IDENTIFIER` to an ID registered to it. The push entitlement needs a paid Apple Developer account.

Both Expo configs read root `.env` and `.env.local` through [the build settings resolver](scripts/expo-build-config.cjs); `.env.local` overrides `.env`, and variables already set in the build's environment override both. Unset values keep the checked-in app IDs and select no Apple team or Expo project. Keep tokens, key files and certificate passwords out of these files. Both files are ignored by Git, left out of source exports and not uploaded to EAS.

Minicode's widgets and notification extension need the App Group `group.com.mikeben.minicode` on your team. If your team cannot register it, set `MINICODE_WIDGETS=0` to build without the widget targets.

Pairing and chat work without an Expo project; push notifications do not. Use an Expo project you own for each app: copy its owner and project ID from the Expo dashboard to `MINICODE_EXPO_OWNER` and `MINICODE_EXPO_PROJECT_ID`, or `MINIBOT_EXPO_OWNER` and `MINIBOT_EXPO_PROJECT_ID`. Do not put personal project settings in `app.json`. Then give Expo the push credentials:

- **iPhone.** Run `eas credentials` from the app's folder, choose iOS and set up a push notifications key. Apple issues the key only to a paid developer account.
- **MiniBot on Android.** Put your Firebase project's client config at `mobile/minibot-mobile/google-services.json`; Git ignores it. Set `MINIBOT_ANDROID_PACKAGE` when you need another application ID; it must match the Firebase config. Generate an FCM V1 service account key in Firebase and upload it with `eas credentials` (Android, then Google Service Account, then the FCM V1 push key). Keep the service account key outside the checkout.

The preview profiles do not prompt for push setup, so these steps also apply to EAS preview builds. [Expo push setup](https://docs.expo.dev/push-notifications/push-notifications-setup/) · [FCM V1 credentials](https://docs.expo.dev/push-notifications/fcm-credentials/)

## Run the iPhone app on your iPhone

With the iPhone connected by cable (or paired over Wi-Fi in Xcode) and Developer Mode on:

```sh
pnpm --filter @minicode/minicode-mobile ios:device
```

Expo builds a debug app signed with the Apple team from your [local build settings](#build-the-phone-apps-for-your-devices), installs it on the iPhone you pick and starts Metro. The app loads its JavaScript from that Metro, so the Mac and the iPhone need the same network while you use it. Pass the device's name or UDID after `--` to skip the picker. For an app that runs without the Mac, use an EAS preview build.

The first build for a Mac that has no development profile for `com.mikeben.minicode` can stop with "No profiles for 'com.mikeben.minicode' were found". Let Xcode create one once, then run `ios:device` again:

```sh
cd mobile/minicode-mobile && xcodebuild -workspace ios/Minicode.xcworkspace -scheme Minicode -configuration Debug -destination id=<device UDID> -derivedDataPath ios/build DEVELOPMENT_TEAM=<your team id> CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates -allowProvisioningDeviceRegistration build
```

`xcrun devicectl list devices` prints the UDID.

## Install the iPhone apps (EAS preview builds)

EAS preview builds are ad hoc builds signed for the iPhones registered in your Apple developer account, installed from a link. They use the Expo project, Apple team and push credentials from [Build the phone apps for your devices](#build-the-phone-apps-for-your-devices). The cloud worker does not receive your local env files, so the `preview` profiles in [Minicode's eas.json](mobile/minicode-mobile/eas.json) and [MiniBot's eas.json](mobile/minibot-mobile/eas.json) set the Expo owner, project ID and Apple team in `env`. They name the maintainer's Expo projects and team; replace them with yours, and add any bundle ID override there too.

Build from the app's folder, so EAS finds `eas.json` (the `eas` CLI is installed globally and logged in to your Expo account):

```sh
(cd mobile/minicode-mobile && pnpm deploy:ios-preview)
(cd mobile/minibot-mobile && pnpm deploy:ios-preview)
```

EAS uploads the repository without what the root `.easignore` leaves out (git history, `docs/`, `backend/`, desktop tooling sources but not workspace manifests); that file alone decides, so a new `.gitignore` rule belongs there too. EAS installs the pnpm workspace with the pinned Node and pnpm versions, generates `ios/` and builds in the cloud. The first build asks you to sign in to Apple, then creates or reuses the distribution certificate and an ad hoc provisioning profile. Choose your iPhone from the device list. When the build finishes, open its link or QR code on the iPhone to install it. Commit changes before building; EAS builds what git tracks.

An iPhone that isn't in the profile can't install the build. Register it with `eas device:create`, then build again; EAS regenerates the profile with the new device. On the iPhone, internal builds need Developer Mode (Settings → Privacy & Security → Developer Mode).

An agent, or any shell without a terminal, builds with `eas build --platform ios --profile preview --non-interactive --no-wait` from the app's folder. That mode reuses Expo's stored credentials without logging in to Apple or checking them. A new capability or device requires a refreshed ad hoc profile; reusing an invalid profile can fail in the cloud and consume a build. Without configured App Store Connect API credentials for `--refresh-ad-hoc-provisioning-profile`, run `pnpm deploy:ios-preview` per app in a real terminal to refresh it. Do not script Apple's interactive prompts. Ctrl+C after the upload leaves the cloud build running.

Each app's version comes from `version` in its `app.json`; EAS manages the build number remotely (`appVersionSource: remote`).

## Release

The release workflow runs only in a private repository; a public checkout installs from source. One tag releases the daemon and native GPUI desktop packages from one commit. Both macOS jobs require the signing secrets in [backend/DEV.md](backend/DEV.md#signing-secrets); missing secrets fail the build rather than produce ad-hoc releases. Certificate variables are scoped to the temporary-keychain import; packaging receives only `MINICODE_CODESIGN_IDENTITY` and never notarizes.

To prove packaging without publishing a release, push the committed changes to `main`, then dispatch the workflow:

```sh
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
gh workflow run release.yml --repo "$repo" --ref main
gh run watch --repo "$repo"
```

`workflow_dispatch` builds and validates the same packages without publishing and accepts matching `-dev` versions. The canonical desktop versions in `desktop/packaging/apps/{minicode,minibot}/app.json` must equal `[workspace.package].version` in `backend/Cargo.toml`. Both macOS artifacts contain a signed app archive; separate smoke artifacts retain packaged-executable captures and logs. Linux jobs install deb/rpm packages in clean images and launch those installs and the AppImage as a non-root user under Xvfb, offline.

A release is a `v<version>` tag equal to the daemon's version. Between releases `main` carries the next version with `-dev`, e.g. `0.2.0-dev` (backend D287), so a local build never claims to be a release, and the workflow refuses to publish a `-dev` version or a tag that differs from it. To publish `v0.2.0`, land the release version, push its tag, then land the next `-dev` version.

Each version change is an ordinary task under the repository's [Delivery](AGENTS.md#delivery) line: a task worktree on a branch from `origin/main`, the five version files staged by name, `minicode-cli jobs run --lock minicode-gate -- pnpm check`, `minicode-cli jobs run --lock minicode-gate -- pnpm check:native` and `minicode-cli jobs run --lock minicode-gate -- pnpm check:backend` green, then `main` fast-forwarded to the branch and pushed. In the task worktree, set `[workspace.package].version` in `backend/Cargo.toml` and `"version"` in both desktop descriptors to the same value, then:

```sh
(cd backend && cargo update --workspace --offline)
(cd desktop && cargo update --workspace --offline)
git add backend/Cargo.toml backend/Cargo.lock desktop/Cargo.lock desktop/packaging/apps/minicode/app.json desktop/packaging/apps/minibot/app.json
git commit -m "chore(workspace): release 0.2.0"
```

The desktop lockfile records the backend crates' versions too; without its update every `--locked` desktop build refuses to start.

Pushing the tag publishes the release, so it is a separate step the owner authorizes; landing the version change does not authorize it. Tag the pushed release commit, not a local one:

```sh
git fetch origin && git log -1 --format='%H %s' origin/main
git tag -a v0.2.0 -m "Minicode v0.2.0" origin/main && git push origin v0.2.0
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
gh run watch --repo "$repo"
```

Then land `0.3.0-dev` the same way, as `chore(workspace): open 0.3.0-dev`.

[The release workflow](.github/workflows/release.yml) and [release plan](desktop/scripts/release-plan.mjs) own the platform/asset matrix. Native desktop jobs consume the daemon job's read-only payload with `--payload`, without rebuilding it. They preserve complete manifest/version bytes and compare each extracted package's payload with the input. Linux fetches dependencies during image preparation and disables network during packaging/launch. Only a tag push publishes; `SHA256SUMS` covers the published assets.

Release checkouts require complete Git history (`fetch-depth: 0`); shallow checkouts are refused before path-limited provenance lookup. Local source builds follow [Install on macOS](#install-on-macos). `node desktop/scripts/release-plan.mjs --dry-run` validates the job/asset matrix without signing, downloading or publishing. Each package includes only its platform's daemon; the unchanged all-target manifest lets that daemon verify remote-platform files downloaded from the same release. Developer downloads resolve the repository from the checkout's GitHub origin; CI supplies `github.repository`. A `-dev` build has no release from which to fetch another platform's daemon, so a source install carries [its own Linux daemons](#set-up-linux-machines). Windows and Intel Macs are unsupported.

If a run fails for a transient reason, `gh run rerun <run id> --repo "$repo"`. If the code needs a fix, deleting the tag (`git push --delete origin v0.2.0 && git tag -d v0.2.0`) and tagging again need the owner's authority like the first tag; the fix lands as an ordinary task.

### Third-party notices

Every package carries the files [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) lists, and the daemon's release assets carry `LICENSE` and `crates.NOTICE`. Three of them are generated: `backend/crates.NOTICE`, `desktop/apps/minicode/crates.NOTICE` and `desktop/apps/minibot/crates.NOTICE` list the Rust crates compiled into the daemon and each app for its release targets, with each crate's license text. Each file records a digest of its lockfile, every Cargo manifest in the workspaces it builds from, [the cargo-about config](scripts/crate-notices/about.toml), [the template](scripts/crate-notices/notices.hbs) and the upstream license copies in [supplements](scripts/crate-notices/supplements). The notices assume the release builds' default features. `pnpm check` fails when a lockfile or manifest change leaves them stale, when a release build selects features, or when one carries cargo-about's generic license text for a crate that ships no license file. Regenerate them after any `Cargo.lock` or `Cargo.toml` change, with network access:

```sh
cargo install cargo-about --locked --version 0.9.3 --features cli --root /tmp/cargo-about-0.9.3
PATH=/tmp/cargo-about-0.9.3/bin:$PATH node scripts/crate-notices.mjs
```

The script refuses another cargo-about version and writes nothing when cargo-about would use its own SPDX text for a crate, which drops the crate's copyright line. Clarify that crate in `about.toml` with the license file from its repository at the published commit and that file's checksum, then run it again. When cargo-about cannot fetch the file, because the crate name covers several versions with different texts or its repository is not on GitHub, GitLab or Bitbucket, copy the upstream file into `supplements` and add its pinned URL to `supplements/sources.json`; `pnpm check` fails on a copy without a source.

## Native packaging and installation

Native packaging identities, versions and assets belong to `desktop/packaging/apps/{minicode,minibot}/app.json`, consumed by both the Rust packager and JavaScript installer. The bundles are `Minicode.app` and `Mini.app`; archive names are `Minicode-darwin-arm64.zip` and `MiniBot-darwin-arm64.zip`. The apps share the [daemon lifecycle](docs/features/connections.md#local-service-states).

Each app icon has one Icon Composer source with light and dark appearances: `mobile/minibot-mobile/assets/mini.icon` (MiniBot's phone and desktop) and `mobile/minicode-mobile/assets/minicode.icon` (Minicode's phone, through `ios.icon`). After editing MiniBot's, rebuild the desktop set from a copy named `AppIcon.icon`, so the catalog's icon is `AppIcon`: `xcrun actool AppIcon.icon --compile <out> --app-icon AppIcon --platform macosx --minimum-deployment-target 14.0 --output-partial-info-plist <out>/p.plist`, then copy `Assets.car` and `AppIcon.icns` (as `icon.icns`) into `desktop/packaging/apps/minibot/icons/` and refresh the PNG and ICO sizes from `iconutil -c iconset <out>/AppIcon.icns`.

## Install on macOS

Use an Apple-silicon Mac. Complete [Setup](#setup), then commit tracked changes under `backend/` before packaging. From your checkout, build and install both apps:

```sh
pnpm --filter @minicode/desktop install:app --app minicode --app minibot
```

The installer builds one daemon payload for both apps, validates their payloads and shared helper signatures, asks before quitting each selected app, replaces its bundle under `~/Applications`, and opens it. A single `--app minicode` or `--app minibot` installs only that app; `--dry-run` prints the steps without building or replacing anything. It does not retire previews or their preferences.

Local builds need no Apple signing identity. [Building the payload locally](backend/DEV.md#building-the-payload-locally) explains support for shallow checkouts and missing GitHub origins, build stamps and unordered-update confirmation.

With `MINICODE_CODESIGN_IDENTITY` unset, local builds sign ad hoc and print: "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild." The app and its bundled helper must still share one signing identity. To preserve grants across rebuilds, use the same certificate for both, such as your Apple Development identity:

```sh
MINICODE_CODESIGN_IDENTITY="Apple Development: <name> (<team id>)" pnpm --filter @minicode/desktop install:app --app minicode --app minibot
```

To keep the identity out of your shell history, set `MINICODE_CODESIGN_IDENTITY` in the repository root's ignored `.env` and pass that file to the installer. The installer reads no env file unless you pass one:

```sh
node --env-file=.env desktop/scripts/install-app.mjs --app minicode --app minibot
```

The [Connections feature](docs/features/connections.md#local-service-states) describes the shared service's controls and recovery for each state.

For a published macOS release, authenticate `gh` to the private repository and choose a tag:

```sh
pnpm --filter @minicode/desktop install:app --app minicode --app minibot --release v0.2.0
```

Release downloads require a committed payload stamp and non-ad-hoc signatures; they retain checksum and shared-identity validation. A downloaded macOS release is not notarized and can be refused by Gatekeeper. Local source installation is the available path without release-signing credentials. This installer does not update desktop apps automatically.

### Set up Linux machines

To add a Linux server under **Settings → Connections**, the installed app needs the Linux daemon of its own build. Install the pinned cross-build tools once in the checkout you install from:

```sh
backend/scripts/install-linux-build-tools.sh
```

It adds the two Linux Rust targets and puts Zig and cargo-zigbuild in `backend/target/tools`, so `cargo clean` in `backend/` removes them. From then on `install:app` builds the `linux-x64` and `linux-arm64` daemons too and packs them into the app. Without the tools it builds only the Mac daemon and names what is missing.

The server needs glibc 2.28 or later and systemd.

## Minicode Widget

Minicode Widget is a separate, view-only app for macOS 14 or later. Building it requires the Swift 6 compiler and macOS SDK through `xcrun`. Cargo links the SwiftUI notch into the Rust executable. The app has its own installer and ships without a daemon payload. Run the installer from your checkout.

```sh
MINICODE_CODESIGN_IDENTITY="Apple Development: <name> (<team id>)" pnpm --filter @minicode/desktop install:widget
```

It builds `minicode-widget` in release mode, bundles `Minicode Widget.app` from `desktop/apps/minicode-widget/bundle/` with the workspace version, signs it under the hardened runtime, asks before quitting a running copy, replaces `~/Applications/Minicode Widget.app` and opens it. `--dry-run` prints the steps. Without `MINICODE_CODESIGN_IDENTITY` it signs ad hoc, and macOS then treats each rebuild as a new app, so Launch at login has to be turned on again. The app reads the `prod` daemon; set `MINICODE_NAMESPACE` to read another.

## Install on Linux

Use a desktop session with systemd user services and a running Secret Service keyring such as GNOME Keyring or KWallet's Secret Service support. Peer credentials never fall back to plaintext. A missing or locked keyring is reported when pairing needs to read or save credentials.

Download a published release. Choose `linux-x64` for x86_64 or `linux-arm64` for aarch64, then verify the files you downloaded:

```sh
target=linux-x64; tag=v0.2.0
gh release download "$tag" --repo <owner>/<repo> --pattern "Minicode-$target.*" --pattern SHA256SUMS --dir minicode-release
(cd minicode-release && sha256sum --ignore-missing --check SHA256SUMS)
```

Do not install if any checksum fails. Use the same `target` variable in the following commands.

On Debian, Ubuntu, or Linux Mint:

```sh
sudo apt install "./minicode-release/Minicode-$target.deb"
```

On Fedora or a compatible RPM desktop:

```sh
sudo dnf install "./minicode-release/Minicode-$target.rpm"
```

For the AppImage, no root install is needed:

```sh
chmod +x "minicode-release/Minicode-$target.AppImage"
"./minicode-release/Minicode-$target.AppImage"
```

Native Linux runtime and packaging prerequisites are defined by `desktop/scripts/docker/linux-native.Dockerfile` and validated by `desktop/scripts/docker/linux-runtime.sh`; no browser engine runs in the desktop app.

AppImage also needs a compatible desktop and FUSE runtime. On Ubuntu 22.04/24.04, the FUSE 2 library packages are `libfuse2`/`libfuse2t64` respectively. If FUSE is unavailable, run with `APPIMAGE_EXTRACT_AND_RUN=1` before the AppImage command. Packages target glibc 2.35 or newer; they are not for musl-based distributions such as Alpine. There is no Linux `install:app` script.

Launch Minicode from the application menu, or run the AppImage. The app installs the daemon as `minicode-host.service` in your systemd user manager, and keeps it running after the window closes. Inspect it with `systemctl --user status minicode-host.service`; stop, start or restart it from this computer's entry in Settings → Connections.

The backend installer requires lingering so the service can outlive logout. It tries to enable it, then checks `Linger=yes`. If policy refuses and lingering is still off, installation fails with `linger_disabled`. An administrator must run:

```sh
sudo loginctl enable-linger "$(id -un)"
```

Then retry in Minicode. Uninstalling the service leaves lingering enabled because other user services may need it.

## Reset daemon data

The daemon's production/development namespaces are `~/.minicode/prod` and `~/.minicode/dev`. Never delete `~/.minicode` itself: it also holds managed worktrees. Before the first public release, schemas change in place and incompatible databases refuse startup instead of migrating or deleting themselves. The active harness login lives outside the daemon's namespace. Read [the backend's data-folder notes](backend/DEV.md#data-folders) for what a database-only versus namespace reset loses, parked-login recovery and backup/refusal handling.

When database preflight refuses an update, both apps show Update not installed with its message.
The serving daemon keeps running; that bundled candidate is not retried automatically. Read the
refusal and choose a build that can open the database, restore a suitable backup, or explicitly
reset data below. After resolving it, press Update to retry the candidate; bundling another build
also permits an automatic attempt. Restart alone does not resolve a database-format refusal.

Stop in the app or run `minicode-host service uninstall`, then quit both desktop apps before deleting data. Delete the named database and its `-wal` and `-shm` sidecars, or delete the namespace data folder only when you intend to erase all its daemon data. Reopen the app and choose Start for an intact install, Repair and Start for damage, or Install and Start when absent. The repair and install actions reinstall the bundled runtime and login service. Project checkouts are outside the namespace; devices may need pairing again.
