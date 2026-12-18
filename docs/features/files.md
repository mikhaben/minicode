# Explorer and file editor

Minicode desktop opens machine files in tabs. Text is editable; images have a read-only viewer.

## Sub-features

- `source`: UTF-8 text opens even with an unknown extension, a dotfile name or no extension.
- `document-preview`: Markdown opens as a preview; SVG opens as XML source. Both have Source and
  Preview controls and remember the chosen view while the app runs.
- `images`: supported raster images open with fit and zoom controls. Scroll in either direction
  when the image is larger than the preview. Click anywhere in the preview to toggle Fit and 100%.
- `unreadable`: binary and non-UTF-8 files show their byte count, not an empty editor. Failed size
  inspection keeps the original read error and explains why the size is unavailable.
- `phone-preview`: both phones open SVG as source, unknown-extension UTF-8 as text and unreadable
  files as a byte-count state. Supported photos and Markdown retain their existing renderers.

## How a user gets there

- Open a session, select Explorer and click a file. Clicking another file can replace a clean
  preview tab; editing pins it.
- Go to File and file references in the conversation also open the editor. A line reference opens
  the source view, including Markdown and SVG.
- Changes opens a review tab with the source and Git baseline.

## Where it lives

- [tree_event](../../desktop/apps/minicode/src/workspace/filesystem.rs#L364) routes
  Explorer events into tabs; [sync_preview](../../desktop/apps/minicode/src/workspace/panes.rs#L5)
  selects the image viewer or editor.
- [EditorPane](../../desktop/apps/minicode/src/files/editor_pane.rs) reads, edits, saves and reports
  unreadable files; [DocumentPreview](../../desktop/apps/minicode/src/files/document_preview.rs)
  draws Markdown and SVG, its Markdown as rows of the shared
  [DocumentList](../../desktop/crates/ui/src/document.rs), which the artifact pane also uses.
- [ImageFile](../../desktop/apps/minicode/src/files/preview.rs) draws raster images;
  [file preview rules](../../desktop/crates/client/src/rules/file_preview.rs) classify their paths
  and sniff their bytes.
- [Editor language registry](../../desktop/crates/syntax/src/editor.rs) maps file names to bundled
  highlight grammars; [daemon file reads](../../backend/crates/features/workspace/src/files/read.rs#L81)
  enforce UTF-8 and the text size limit.
- [Phone preview rules](../../packages/core/src/filePreview.ts) and
  [FilePreviewPage](../../packages/ui-native/src/FilePreview.tsx) own the separate read-only phone
  surface.

## How to prove it

Use the isolated mock world and off-screen native tools in [test/TESTING.md](../../test/TESTING.md).

- Click `icon.svg` in Explorer: XML is visible and highlighted. Click Preview: the drawing appears.
  Click Source: the same editable text returns.
- Open `notes.unregistered`, `LICENSE` and a dotfile: the text appears without requiring a known
  language. Open `Cargo.lock`, `Makefile`, `.env`, `.mts`, `.cts`, `.nix`, `.luau` and `.zig` files:
  the editor selects the bundled grammar.
- Expand `assets`, click `logo.png`: the image viewer appears. Click `archive.bin`: the editor
  reports `Binary file, 4 bytes` without a text buffer or save action.
- With a large raster open at 100%, scroll to each edge and back, including left. Click the
  preview margin of a wide image after panning to restore Fit.
- Capture the SVG source, SVG preview, raster viewer and binary state.
- `capture_explorer_file_kinds` uses `EXPLORER_CAPTURE_OUT` and the [off-screen capture convention](../../test/TESTING.md#native-test-clocks-and-isolation). Its driver waits for Explorer and clicks each file; a parity editor expectation alone does not open one.
- On either phone, tap an SVG, unknown-extension text or binary attachment. The read-only File
  page shows source, text or a byte-count state and keeps Close available; SVG must not open Photo.

Automated: `files::preview::tests`, `files::editor_pane::file_kind_tests`, the `minicode-syntax` `file_kinds` integration
target and `desktop/apps/minicode/tests/editor_pane.rs`.
Phone checks: `packages/core/src/filePreview.test.ts`, `packages/ui-native/src/FilePreview.test.tsx`,
`mobile/minicode-mobile/src/chat/attachments/MessageAttachments.test.tsx` and
`mobile/minibot-mobile/src/live/Attachment.test.tsx`.

## Gotchas

- When deliberately reviewing highlighting differences, `MINICODE_WRITE_SYNTAX_LEDGER=1` enables the [syntax corpus test](../../desktop/crates/syntax/tests/corpus.rs) to rewrite `known-differences.json`. Review the changes before accepting them; normal runs must reject new, changed or stale differences.

- A rendered SVG can be visually empty even when its source is valid. Source remains available
  if its image cannot be decoded.
- Raster routing is extension-based; byte sniffing validates the image after opening. A raster
  image with an unknown extension is not automatically routed to the image viewer.
- The daemon's text cap is shared by known and unknown extensions. The syntax corpus ledgers pin
  grammar differences; extending file-name recognition does not rewrite the frozen React vectors.
- The phones have no Explorer or editable file tabs. Their shared preview classifies unknown
  files by contents, not extension: the initial text choice does not mean a binary is readable.
