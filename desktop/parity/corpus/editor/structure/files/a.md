# Developing and releasing Lantern

How to run the Lantern desktop and phone apps, package them, and install them. Run commands from the repository root unless a section says otherwise. Contributor rules are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Setup

Use Node 24 and pnpm 10; the workspace pins dependencies in `pnpm-lock.yaml`. Install once at the root, not inside each app:

```sh
npm install --global pnpm@10
pnpm install --frozen-lockfile
```

The desktop shell needs Rust from rustup; `rust-toolchain.toml` selects the version. On macOS, install Xcode's command-line tools. With a custom rustup location, add it to PATH:

```sh
export PATH=$HOME/.cargo/bin:$PATH
```

On Debian/Ubuntu, desktop builds need these system packages:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libgtk-3-dev libssl-dev libdbus-1-dev rpm xdg-utils
```

The phone simulator needs macOS and Xcode with a simulator runtime. No developer account is needed for a simulator build.

## Run the desktop

For layout work without a sync server, start the dev server and open `http://localhost:5173/?scenario=demo` in a browser:

```sh
pnpm --filter @lantern/desktop dev
```

The browser uses sample notes. For the desktop shell against a local sync server, build the server first, then start the shell:

```sh
(cd server && cargo build --locked -p lantern-sync)
pnpm --filter @lantern/desktop shell
```

Or run both steps with one command. It also stops a running sync server first, so the shell starts the new build:

```sh
scripts/dev.sh
```

The debug shell keeps its notes in `~/.lantern/dev`; release data is separate, in `~/.lantern/release`. `LANTERN_SYNC_BIN` can point to another server executable. Closing the window leaves the sync server running; stop or restart it from Settings → Sync.

## Run the phone app in the simulator

```sh
pnpm --filter @lantern/phone exec expo run:ios
```

Expo generates `apps/phone/ios/`, installs native dependencies, builds the app, and opens it in the simulator. The app starts with an empty notebook and offers Connect a server. Scan the code shown in the desktop's Settings → Sync to see your notes. Generated `ios/` files are ignored; change `apps/phone/app.json` or app source instead. See [the phone README](apps/phone/README.md) for current limits.

## Run the web clipper

The clipper is a browser extension that saves the current page into a notebook. Load `apps/clipper/dist` as an unpacked extension after `pnpm --filter @lantern/clipper build`. It talks only to a local sync server and refuses remote hosts. A `?scenario=` query on its options page selects a demo state.

The clipper's popup and options page share one settings store. Use `pnpm --filter @lantern/clipper test` for its checks. The [clipper README](apps/clipper/README.md#development) covers browser permissions and how to reload the extension during development.

Saved clips appear in the inbox notebook with their source address. Images stay links unless you choose Keep a copy. See the app READMEs for limits and checks: [desktop](apps/desktop/README.md), [phone](apps/phone/README.md).

## Run the phone app on a device

With the phone connected by cable and Developer Mode on:

```sh
pnpm --filter @lantern/phone ios:device
```

Expo builds a debug app signed with your team, installs it on the device you pick and starts Metro. The app loads its JavaScript from Metro, so the computer and the phone need the same network. Pass the device's name after `--` to skip the picker.

The first build for a computer without a development profile can stop with "No profiles were found". Let Xcode create one once, then run `ios:device` again:

```sh
cd apps/phone && xcodebuild -workspace ios/Lantern.xcworkspace -scheme Lantern -configuration Debug -destination id=<device id> -derivedDataPath ios/build DEVELOPMENT_TEAM=<team id> CODE_SIGN_STYLE=Automatic -allowProvisioningUpdates build
```

`xcrun devicectl list devices` prints the device id.

## Install the phone app (preview builds)

Preview builds are ad hoc builds signed for registered devices and installed from a link. Set your own team and bundle identifier in [apps/phone/app.json](apps/phone/app.json) and keep one `preview` profile in [apps/phone/eas.json](apps/phone/eas.json).

Build from the app's folder, so the build tool finds `eas.json`:

```sh
(cd apps/phone && pnpm build:preview)
(cd apps/phone && pnpm build:preview -- --clear-cache)
```

The build service uploads the repository without what the root `.easignore` leaves out, installs the workspace, generates `ios/` and builds in the cloud. The first build asks you to sign in and creates or reuses a distribution certificate and an ad hoc profile. Choose your device from the list. When the build finishes, open its link on the phone to install it.

A device that isn't in the profile can't install the build. Register it, then build again; the service regenerates the profile with the new device. Internal builds need Developer Mode on the phone.

A shell without a terminal builds with `eas build --platform ios --profile preview --non-interactive --no-wait`. That mode reuses stored credentials without checking them. A new capability or a new device needs a refreshed profile, and only an interactive run makes one. Run `pnpm build:preview` in a real terminal when that happens. Reusing an old profile in a non-interactive build can fail in the cloud and spend a build.

Each app's version comes from `version` in its `app.json`; the build service manages the build number.

## Release the desktop

Releases come from tags on the default branch. Before the first release, read [the signing guide](docs/signing.md) and add the signing secrets to the repository.

Every package includes the sync server built from the same commit. The release workflow builds it once per platform and checks that an ordinary user can run it after a root install.

To check packaging without publishing a release, dispatch the workflow on the default branch:

```sh
gh workflow run release.yml --ref main
gh run watch
```

`workflow_dispatch` builds the same packages and uploads workflow artifacts, but publishes no release. Each macOS artifact contains one zip; each Linux artifact contains its three packages.

A release is a `v<version>` tag. Set the version in `apps/desktop/package.json` and `server/Cargo.toml`, commit the change, and push it before tagging. For example, to publish `v1.4.0`:

```sh
git push origin main
git tag -a v1.4.0 -m "Lantern v1.4.0" && git push origin v1.4.0
gh run watch
```

[The release workflow](.github/workflows/release.yml) builds Apple silicon and Linux x64 and arm64. Only a tag push publishes. The release has seven packages and one shared `SHA256SUMS`:

```text
Lantern-darwin-arm64.zip
Lantern-linux-x64.deb
Lantern-linux-x64.rpm
Lantern-linux-x64.AppImage
Lantern-linux-arm64.deb
Lantern-linux-arm64.rpm
Lantern-linux-arm64.AppImage
LanternClipper.zip
```

Each package includes only its platform's server. `LANTERN_TARGET` can override the native platform with `darwin-arm64`, `linux-x64`, or `linux-arm64`. Windows and Intel Macs are not supported.

## Install on macOS

On an Apple-silicon Mac, install a published tag:

```sh
pnpm --filter @lantern/desktop install:app --release v1.4.0
```

The installer verifies the zip's checksum, asks before quitting a running Lantern, replaces `~/Applications/Lantern.app`, and opens it. On launch, the app installs or updates the sync server's login item. Closing the window leaves the server running. Omit `--release` to build and install from your checkout. A local build refuses to install while the server has uncommitted changes, because two builds with the same version could not be told apart.

The sync server runs inside `Lantern.app`, so privacy grants given to Lantern cover it. They survive updates only when every build is signed with one identity. A local build signs with the identity named by `LANTERN_CODESIGN_IDENTITY` (`security find-identity -v -p codesigning`). Without it the build is signed ad hoc and macOS asks again after each install. See [the signing guide](docs/signing.md):

```sh
LANTERN_CODESIGN_IDENTITY="Apple Development: <name> (<team id>)" pnpm --filter @lantern/desktop install:app
```

## Install on Linux

Use a desktop session with systemd user services and a running Secret Service keyring. Sync tokens never fall back to plaintext. A missing or locked keyring is reported when Lantern needs to read or save a token.

Download a published release. Choose `linux-x64` for x86_64 or `linux-arm64` for aarch64, then verify the files you downloaded:

```sh
target=linux-x64; tag=v1.4.0
gh release download "$tag" --pattern "Lantern-$target.*" --pattern SHA256SUMS --dir lantern-release
(cd lantern-release && sha256sum --ignore-missing --check SHA256SUMS)
```

Do not install if any checksum fails. Use the same `target` variable in the following commands.

On Debian, Ubuntu, or Linux Mint:

```sh
sudo apt install "./lantern-release/Lantern-$target.deb"
```

On Fedora or a compatible RPM desktop:

```sh
sudo dnf install "./lantern-release/Lantern-$target.rpm"
```

For the AppImage, no root install is needed:

```sh
chmod +x "lantern-release/Lantern-$target.AppImage"
"./lantern-release/Lantern-$target.AppImage"
```

The AppImage uses the host's GTK 3 stack, like the deb and rpm packages. Install `libgtk-3-0` on Debian/Ubuntu, `gtk3` on Fedora or Arch, or `libgtk-3-0` on openSUSE. AppRun prints these hints if it cannot find GTK.

AppImage also needs a FUSE runtime. On Ubuntu 22.04/24.04, the FUSE 2 library packages are `libfuse2`/`libfuse2t64` respectively. If FUSE is unavailable, set `APPIMAGE_EXTRACT_AND_RUN=1` before the AppImage command. Packages target glibc 2.35 or newer.

Launch Lantern from the application menu, or run the AppImage. The app installs the sync server as `lantern-sync.service` in your systemd user manager and keeps it running after the window closes. Inspect it with `systemctl --user status lantern-sync.service`; stop or restart it from Settings → Sync.

The installer requires lingering so the service can outlive logout. It tries to enable it, then checks `Linger=yes`. If policy refuses, installation fails with `linger_disabled`. An administrator must run:

```sh
sudo loginctl enable-linger "$(id -un)"
```

Then retry in Lantern. Uninstalling the service leaves lingering enabled because other user services may need it.

## Reset sync data

The sync server keeps its database, settings and logs in `~/.lantern/release` or `~/.lantern/dev`. A reset deletes one of those two folders, never `~/.lantern` itself, which also holds your exported notebooks. The server upgrades its database itself and backs it up first. A database from an unsupported older build refuses startup with `<path> is too old; export your notes, then delete <path>`. It never deletes your data. Backups and restores are in [the server's data notes](server/DEV.md#data-folders).

Stop the sync server and quit Lantern before resetting. Delete the database file named in the error with its `-wal` and `-shm` sidecars, or its data folder, then start again. Delete the whole folder only if you intend to erase all its sync data, including settings and connected devices. Exported notebooks are not in these folders; phones may need to connect again.
