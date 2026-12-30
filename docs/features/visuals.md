# Inline visuals

An agent in a Minicode or MiniBot session can show number tiles, meters, a chart, a callout or a drawing inside its reply. The agent sends data from a fixed catalog, never markup or code, and each app draws it in its own look. Visuals are static: nothing in one asks the user anything or switches. Tables and lists are not visuals; they stay Markdown in the reply.

The daemon stores and revises visuals. All four apps draw them: Minicode desktop and iOS, MiniBot desktop and mobile. None of the phones draws Mermaid.

## Sub-features

- `visuals-show`: `minicode-cli visuals show --title <title> --spec-file <json>` validates the description and stores it as a `visual` block where the turn is, after the tool call that ran it. Later reply text starts a new assistant block after it. The reply gives the visual's `id` and `revision`. Calls outside a running turn are refused, never stored.
- `visuals-revise`: `--id <id>` with a new `--spec-file` or `--title` replaces the visual in place with `revision + 1`, and the apps redraw it where it is. Another session's id is `not_found`.
- `visuals-catalog`: stats, meters, chart (bar, grouped or stacked bar, horizontal bar, line, area, donut), callout, svg and a two-column row. Colours come only from one closed list: `accent`, `blue`, `violet`, `pink`, `red`, `amber`, `green`. An svg drawing is static, starts at `<svg` with no declaration or comment, has a viewBox from 4 times as tall as wide to 16 times as wide as tall, and names colours exactly as `var(--token)` from the same list plus `text`, `muted`, `hairline` and `surface`. A `<use>` points at shapes, never at another `<use>` and never inside a pattern, mask, clip path or marker. Text sits in `<text>`, each attribute appears once, and a root `width` and `height` keep the viewBox limits. Chart values are 0 or more. A kind outside the catalog is refused with where its content goes instead: tables and lists stay Markdown.
- `visuals-colours`: each app resolves the seven names from its theme, through one rule on each side: `minicode-theme` in Rust and `@minicode/core` in TypeScript, held equal by the shared vectors. `accent` is the user's accent; the other six use one dark-ground and one light-ground shade each. Unnamed series take the unused names in list order from `accent`. A callout's tone, a stat change's good or bad meaning and a meter past its mark keep their status colour.
- `visuals-numbers`: numbers read the same in every app. Values keep up to two decimals and ticks one; from 1,000 they shorten to K and M; a share is a whole percent. An exact tie rounds away from zero, so 2.25 reads 2.3 and -2.25 reads -2.3. A unit starting with a letter or digit takes a space (8.3 ms, 71%).
- `visuals-drawing`: every app draws a visual in the reply column, each block in its own frame, in its own look. A chart with no values says "No data to show". A block kind the app doesn't know shows one line naming it. Mermaid diagrams in Markdown replies use the same quiet look: the app's font, hairline shapes and grey connectors, scrolling sideways when wider than the column.
- `visuals-svg-safety`: the phones do not trust that their svg parser reads what the daemon checked. They draw only the shared element and attribute lists, same-document `#id` references and text inside `text` or `tspan` from the tree react-native-svg parsed, size it from its viewBox, decode entities, and show "This drawing could not be drawn" when the root is not `svg`. A block that throws while drawing shows the same line in its own frame, and the rest of the chat draws. The desktops parse with images disabled.
- `visuals-phone-layout`: a phone column stacks a row's two blocks, wraps stat tiles to fit, puts a donut's legend under its ring, puts a bar chart's reference label above its line on a plate of the frame colour, so bars behind it do not show through, and thins x labels as the desktop does. An svg drawing shrinks to fit down to 80% of its size, then scrolls sideways. VoiceOver and TalkBack read a visual as one element: its title and a line of its data.

## How a user gets there

Inside an isolated session with its CLI environment:

```sh
minicode-cli help visuals
minicode-cli help visuals chart
minicode-cli visuals show --title 'Gate time' --spec-file visual.json
```

`help visuals` lists every block and the colour names; `help visuals <block>` gives its fields, limits, coloured parts and a minimal example that passes validation.

## Where it lives

- [VisualSpec](../../backend/crates/core/protocol/src/visuals.rs#L56) owns the catalog, wire types and receipted limits; [parse_spec](../../backend/crates/core/transcript/src/visuals.rs#L77) validates them, including the SVG safety rules.
- [VisualShow](../../backend/crates/core/sessions/src/core/visuals.rs#L19) places and revises blocks in session order; [CLI actions and help](../../backend/crates/workflows/agents/src/visuals.rs) expose that boundary.
- [Shared desktop drawing](../../desktop/crates/ui/src/visuals/mod.rs) takes each app's look. [Theme colours](../../desktop/crates/theme/src/visuals.rs), [number wording](../../desktop/crates/theme/src/visual_numbers.rs) and [SVG markup rules](../../backend/crates/core/display/src/svg_markup.rs) agree with TypeScript through the [shared vectors](../../packages/core/vectors/README.md). [Mermaid](../../desktop/crates/markdown/src/mermaid.rs) uses the same quiet look.
- [Phone drawing](../../packages/ui-native/src/visuals/Visual.tsx) uses shared [chart geometry](../../packages/core/src/visualCharts.ts), [colours](../../packages/core/src/visuals.ts) and [spoken summaries](../../packages/core/src/visualSummary.ts). Both turn rules place the visual as a reply part, checked by `session-turns/group`.
- [Mock visual fixtures](../../packages/host/src/mock/visualFixtures.ts) provide a session per block family and Mermaid kind through `serve --scenario demo --fixture visuals`.

## How to prove it

Preconditions: installed worktree dependencies, the isolated native setup in [TESTING.md](../../test/TESTING.md), and synthetic data only. Storage uses the held fake-Claude turn in the [daemon flow](../../backend/server/tests/it/flow/visuals.rs#L57); drawing uses the mock host's `visuals` fixture, not a real agent.

- **Show and revise.** In the held turn, the flow invokes `minicode-cli visuals show --title 'Gate time' --spec-file <scratch JSON>`. The transcript gains one visual after the user block. Revise the returned id to `Gate time v2`: revision becomes 2 at the same position, never a second visual. The flow also refuses unsupported kinds and excess series without adding a block.
- **Reload.** Finish the turn and restart the isolated daemon through the flow's fixture. The same visual id, position, revision 2 and title must remain. This is storage proof; no UI reload is driven by that test.
- **Draw.** The [Minicode capture driver](../../desktop/apps/minicode/src/workspace/visuals_capture_tests.rs) dismisses notices by their labels and opens fixture sessions `visual-stats` through `visual-donut`, the callout/SVG/row, unknown/empty and Mermaid sessions. The [MiniBot driver](../../desktop/apps/minibot/src/conversation/visuals_capture_tests.rs) renders synthetic conversation pages in Night and Day. These stage sessions internally; a joined CLI-to-visible-revision journey is not driven.
- **Capture.** Inspect each PNG from the command below: title and data sit inside the reply frame, charts and legends fit, empty/unknown blocks explain their state, SVG uses theme colours and Mermaid keeps the quiet look. Check meter warning/error colours against their mark/max, and MiniBot in both modes. A picture alone does not prove revision or persistence; pair it with the daemon flow.

Automated: the daemon flow proves show, revise and reload in storage, and the two capture drivers prove drawing from the mock host's fixture. No automation joins them: nothing drives a `visuals show` to a visible revision in either app, or reloads one in the UI. The focused commands, all on synthetic data with the fake Claude or mock server:

```sh
(cd backend && MINICODE_TEST=1 minicode-cli jobs run -- cargo nextest run --workspace --locked -E 'test(~visuals)')
(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minicode-ui -p minicode-theme -p minicode-markdown -E 'test(~visuals) | test(~mermaid)')
(cd desktop && minicode-cli jobs run -- cargo nextest run --locked -p minicode-vectors -E 'binary_id(minicode-vectors::vectors)')
NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @minicode/core exec vitest run src/visuals.test.ts src/vectors.test.ts
(cd packages/ui-native && NODE_OPTIONS=--no-experimental-webstorage npx jest --runInBand src/visuals)
(cd mobile/minicode-mobile && npx jest --runInBand src/chat/AgentTurn.test.tsx)
(cd mobile/minibot-mobile && npx jest --runInBand src/live/VisualPart.test.tsx src/live/Conversation.test.tsx)
```

MiniBot's development route `minibot://dev?source=host-mock&case=visuals` shows a week of visuals. Phone show/revise/reload is not driven by a checked-in suite; Minicode has no supported synthetic simulator route. See [phone proof limits](../../test/TESTING.md#ios-sim). Neither phone draws Mermaid.

Off-screen captures, one PNG per block family and Mermaid kind for Minicode, and three pages in Night and Day for MiniBot:

```sh
(cd desktop && VISUALS_CAPTURE_OUT=/tmp/inline-visuals/captures minicode-cli jobs run -- cargo nextest run --locked -p minicode-native -p minibot-native --run-ignored only -E 'test(~visuals_capture)')
```

## Gotchas

- A CLI reply proves storage, not drawing; look at the captures.
- A meter past its `mark` uses the app's warning colour whatever colour the agent picked; past `max` it uses the error colour.
- An svg drawing rasterises at the window's scale factor; a changed theme redraws it with the new token colours.
