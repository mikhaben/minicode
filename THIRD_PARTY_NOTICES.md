# Third-party notices

Minicode is under the [MIT license](LICENSE). This file lists the third-party code and assets that this repository carries as copies or that its generators bundle into the desktop apps, with the license or notice file for each. The Rust crates compiled into each binary are listed with their license texts in a generated `crates.NOTICE`; `node scripts/crate-notices.mjs` regenerates them, as [DEV.md](DEV.md#third-party-notices) describes. Other npm packages in `pnpm-lock.yaml` are not compiled into the desktop apps or the daemon.

## Included in the apps

Every Minicode and Mini package carries the files below in a `licenses` folder, at the same paths as in this repository: `Contents/Resources/licenses` in the macOS apps and `usr/lib/<product>/licenses` in the Linux packages.

| Component | Version | License | Notice |
| --- | --- | --- | --- |
| Minicode, including portions of monocode | this release | MIT | [LICENSE](LICENSE) |
| Rust crates in the `minicode-host` daemon each app embeds | `backend/Cargo.lock` | per crate | [crates.NOTICE](backend/crates.NOTICE) |
| Rust crates in the Minicode app | `desktop/Cargo.lock` | per crate | [crates.NOTICE](desktop/apps/minicode/crates.NOTICE) |
| Rust crates in the Mini app | `desktop/Cargo.lock` | per crate | [crates.NOTICE](desktop/apps/minibot/crates.NOTICE) |
| GPUI from Zed Industries, vendored | see `desktop/vendor/PATCHES.md` | Apache-2.0 | [LICENSE-APACHE](desktop/vendor/gpui-pre/LICENSE-APACHE) |
| syntaxmate, vendored without its grammar assets | see `desktop/vendor/syntaxmate/SOURCE` | MIT | [LICENSE](desktop/vendor/syntaxmate/LICENSE) |
| Hugeicons free icons | `@hugeicons/core-free-icons` 4.3.5 | MIT | [hugeicons.LICENSE](desktop/crates/ui/assets/hugeicons.LICENSE) |
| Lucide icons, including icons derived from Feather | `lucide-react` 1.61.0 | ISC and MIT | [lucide.LICENSE](desktop/crates/ui/assets/lucide.LICENSE) |
| Material Icon Theme file icons | `react-material-icon-theme` 1.2.0 | MIT | [material-icons.LICENSE](desktop/crates/ui/assets/material-icons.LICENSE) |
| Simple Icons website marks | 16.0.0 and 13.21.0; [per-mark sources](desktop/crates/ui/assets/websites/SOURCES.json) | CC0-1.0 | [SimpleIcons.LICENSE](desktop/crates/ui/assets/websites/SimpleIcons.LICENSE) |
| Lobe Icons website marks | source URLs in the per-mark inventory above | MIT | [LobeHub.LICENSE](desktop/crates/ui/assets/websites/LobeHub.LICENSE) |
| Shiki language registrations and theme | `shiki` 3.23.0 | MIT | [shiki.LICENSE](desktop/crates/syntax/shiki.LICENSE) |
| TextMate grammars, one license per grammar | `tm-grammars` 1.31.0, bundled by Shiki 3.23.0 | per grammar | [grammars.NOTICE](desktop/crates/syntax/grammars.NOTICE) |
| GitHub Dark theme | `tm-themes` 1.12.0, bundled by Shiki 3.23.0 | MIT | [themes.NOTICE](desktop/crates/syntax/themes.NOTICE) |
| Prettier and the code it bundles, in the editor's formatter | `prettier` 3.9.6 | MIT and others | [native-format.LICENSE](desktop/crates/editor/assets/native-format.LICENSE) |
| CodeMirror completion lists, in the editor's completions | `@codemirror/lang-*` 6 | MIT | [completions.LICENSE](desktop/crates/editor/assets/completions.LICENSE) |
| Inter font, in Mini | Inter 4.001 (`git-66647c0bb`), from `@fontsource-variable/inter` 5.3.0, converted to TTF | OFL-1.1 | [LICENSE](desktop/apps/minibot/assets/fonts/inter/LICENSE) |
| IBM Plex Mono font, in Mini | IBM Plex Mono 2.3, from `@fontsource/ibm-plex-mono` 5.3.0, converted to TTF | OFL-1.1 | [LICENSE](desktop/apps/minibot/assets/fonts/ibm-plex-mono/LICENSE) |

## Daemon release assets

The standalone `minicode-host` binaries and payload files on each release page carry [LICENSE](LICENSE) as the release asset `LICENSE` and the daemon's crate notices, [crates.NOTICE](backend/crates.NOTICE), as the release asset `crates.NOTICE`. None of the other components listed above are part of them.

## Test fixtures

The syntax and editor test inputs in `desktop/parity/corpus` include copies of third-party samples. They are not part of the apps. [Fixture notices](desktop/parity/corpus/NOTICE.md)
