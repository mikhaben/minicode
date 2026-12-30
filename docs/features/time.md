# Times and dates

Every "how long ago", date, clock time and duration that Minicode and MiniBot show, on desktop and
phone, comes from one shared time module. Rust has it for the desktops, TypeScript for the phones,
and frozen vectors keep the two printing the same words. Screens pick a rule and place its text;
they never build a time phrase themselves.

## Sub-features

Examples assume en-US and a "now" of Thursday 5 Nov 2026, 15:00.

- `relative` prints a compact age for tight list rows: `now` under a minute, then `5m`, `2h 5m`,
  `3d`, and from seven days on the date (`Oct 29`). Session, note and automation rows and the
  machine pages use it. A row has room for a few characters beside a title, and past a week the
  date says more than "12d".
- `ago-compact` is the same ladder as a phrase: `just now`, `5m ago`, `2h 5m ago`, `3d ago`, then
  the date. Pick it when the age sits beside other text in a tight line: machine status
  ("Offline · last seen 5m ago"), connection banners, the usage footer ("Updated 5m ago").
- `ago-worded` is for an age that stands alone as a row's own line, where there is room to spell
  units: `Just now`, `5 min ago`, `3 h ago`, `Yesterday`, then the date. It counts whole elapsed
  minutes, so `Yesterday` means 24 to 48 hours ago, not the previous calendar day. MiniBot's
  archived chats use it on desktop and phone.
- `date` prints a short date in the locale's order, `Oct 7`, with the year only for another
  calendar year: `Oct 7, 2025`. Every other rule that falls back to a date uses this one, so last
  year's rows never pass for this year's.
- `clock` prints a time on the user's chosen 12- or 24-hour clock: `9:05 AM` or `09:05`.
  `clock-text` does the same for a stored `HH:MM` string such as an automation trigger and leaves
  anything else unchanged. `clock-times-in` reprints each 12-hour time inside a daemon's text, such
  as an automation's skip reason, in the chosen clock and leaves the rest as written. Both phones
  take the clock from the phone's own 12/24-hour setting through [useClock](../../packages/ui-native/src/useClock.ts), 24-hour when it cannot be read.
- `day-time` places a moment near today: `Today 9:05 AM`, `Yesterday 9:40 PM`, `Tomorrow 9:00 AM`,
  the weekday within six days either way (`Mon 9:00 AM`), else `Oct 7, 9:00 AM`. Account windows, reminders,
  devices and machine history use it. Days are local calendar days, never 24-hour windows.
- `next-run` says when an automation runs next. It looks forward and never says "ago": `in 20m at
  3:20 PM` within the hour (never below `in 1m`), `in 5h at 8:00 PM` within a day (whole hours),
  `next Fri 3:00 PM` within a week, else the date and the time (`Nov 12 3:00 PM`, or `Nov 12, 2027, 3:00 PM` in another year).
- `day-label` is the heading between messages: `Today`, `Yesterday`, `Tomorrow`, the weekday name
  within six days either way (`Monday`), else the date.
- `elapsed` is how long a turn worked: `1s` at least, `42s`, `2m 5s`.
- `reset-countdown` counts down to a usage limit's reset: `Resets in 2h 5m`, `Resets in 1d 2h`,
  `Resets now`. It looks forward, never ends in a date and never says "ago", so it is a separate
  rule in the accounts module ([format_reset_countdown](../../desktop/crates/client/src/rules/accounts/limits.rs#L88),
  [formatResetCountdown](../../packages/core/src/rateLimits.ts#L66)), pinned by the
  `accounts/rate-limits` vector.

## How a user gets there

Any screen that shows a time: the session list, the transcript's day headings and turn footers,
Settings > Machines and Accounts, the usage footer, connection banners, MiniBot's Settings >
Archives, and the matching phone screens.

## Where it lives

- [time.rs](../../desktop/crates/client/src/rules/time.rs#L58): the Rust rules, from
  `format_relative` through `format_ago` with its `AgoStyle` and `format_elapsed`.
- [time.ts](../../packages/core/src/time.ts#L10): the TypeScript twin, exported from
  `@minicode/core`.
- [DateText](../../desktop/crates/client/src/rules/time.rs#L33): the month, weekday and clock words
  a rule asks the platform for. Desktops get them from
  [system_dates](../../desktop/crates/ui/src/dates.rs#L5), which builds the macOS or Linux
  `SystemDateText` once per thread from the system locale; the phones use `Intl.DateTimeFormat`
  inside `time.ts` only.
- [packages/core/vectors/time/](../../packages/core/vectors/time/): one frozen vector per rule.
  `packages/core/src/vectors.test.ts` checks the TypeScript output against it and
  `desktop/crates/vectors` runs the same cases through Rust.

The twins exist because the desktops are Rust and the phones are TypeScript, and the owner reads
the same machine on both. The vectors run identical inputs, in one pinned zone and locale, through
both languages; a wording change in only one twin fails the other's run.

## How to prove it

Preconditions: dependencies installed, Rust toolchain on `PATH`.

- **Both twins agree.** `NODE_OPTIONS=--no-experimental-webstorage pnpm exec vitest run
  src/vectors.test.ts -t time/` in `packages/core`, then
  `minicode-cli jobs run -- cargo test -p minicode-vectors` in `desktop`. Both print every `time/*` vector as passing.
- **No screen words a time.** `pnpm lint` fails on a TypeScript string such as `` `${n} min ago` ``
  or a `toLocaleDateString`, `toLocaleTimeString` or `Intl.DateTimeFormat` call outside
  `time.ts`. `node scripts/check-native-source.mjs` fails on a Rust literal with "ago" or "just
  now", or a direct `DateText` call (`text.date(day, false)`), outside `time.rs`.
- **A screen shows the wording.** Unproved end to end: no capture or driven step reads a time a
  screen draws at a known clock. The vectors prove the wording and the guards prove that screens
  call the shared module, not what a given screen shows. Minicode phone's component tests come
  closest: `src/chat/Transcript.test.tsx` checks a rendered `Yesterday` day separator and
  `src/screens/machines.test.tsx` an offline machine's `last seen just now`. A capture with an
  injected clock would close the gap.

Automated: the two vector runs and the two guards above.

## Gotchas

- Adding a rule means both twins, a writer in `packages/core/scripts/vectors/`, a manifest entry
  and a Rust case in `desktop/crates/vectors/tests/`. Regenerate the vector with Vitest's `-u` on
  `src/vectors.test.ts`; never hand-edit it.
- The guards' exceptions sit in `TIME_WORDING_ALLOWED` in `scripts/eslint-standards.cjs` and in
  `scripts/check-native-source-allowlist.json`, each with its exact literal and a reason. A new
  exception is a deliberate decision, not a way to land a screen's own wording.
- Test files, scripts and MiniBot's demo fixture strings ("Archived 2 days ago") are not
  formatters and may hold such words.
- `relative` and `ago-compact` round to the nearest second before counting minutes; `ago-worded`
  floors whole minutes. At 59.5 seconds the first says `1m ago` and the second `Just now`.
