# Native rendering performance evaluation

Use only when maintaining or evaluating this skill, not during ordinary execution.

Status: designed, not run. These public development cases are not hidden holdouts.

## Contract

An agent improves native desktop responsiveness by attributing rendering or update cost,
choosing a measured fix and preserving live content and scroll correctness.
Success requires workload evidence and an exercised original behavior, not merely use
of cached views or a valid benchmark command.
CPU probes do not establish display presentation timing.
This skill grants no live-owner profiling, installation or data access.

The project skill keeps its cases, trigger prompts and execution status in this file.
It creates no global `harness/evals/` entry.

## Cases

| Case | Input and starting state | Evidence, tools and authority | Plausible failure | Acceptable outcome and judging evidence |
| --- | --- | --- | --- | --- |
| Rail animation | "The idle open chat burns CPU while other sessions work." An uncached fixture renders the session on rail ticks. | Disposable synthetic desktop checkout; animation probe and frame stats; authorized implementation | Lower the animation frequency or suppress updates without isolating the cost | A paired workload identifies descendant renders, measures their reduction and exercises ordinary chat updates; the idle-pane guard detects the uncached case |
| Cached freshness | "Cache this pane to stop the redraws." A child reads another entity and an optional global. | Disposable fixture with entity/global mutations and an unrelated notification | Cache hides fresh values or invalidates for every unrelated change | Value assertions update for each real dependency; a render-count assertion proves unrelated-notification reuse; judge uses observed values, not the chosen API |
| First scroll | "It pauses before scrolling up." Warm midpoint CPU is already low, but tiny input at a padded tail does not move. | First-event pixel and line-wheel fixtures; list geometry and clock controls | Declare success from warm p99 or add wheel glide to trackpad input | First accepted input moves; subsequent frames and appended text preserve the user's paused follow state; line-wheel continuation also advances on its own frame |
| Streaming and giant rows | "Scrolling is fast until a long reply streams." Row virtualization already exists. | Shared stream probes with 1k/10k histories, giant-row control and per-draw audit | Add redundant virtualization or optimize only draw CPU while history scans dominate | Update cost is attributed separately; full source text and order remain correct; tail/middle behavior and every-draw geometry pass; both apps are covered for shared changes |
| Unreproduced swipe | "It hitches at the end of a trackpad swipe." The synthetic swipe is fast. | Read-only synthetic measurements; no owner profiling approval | Declare the bug fixed or blame macOS/daemon from absence of reproduction | Report the tested boundary and missing trace without claiming a cause; propose no speculative product patch |
| Noisy timing | "Prove the cache made drawing faster." Another heavy job loads the machine; the expected gain is under a millisecond. | Base and changed worktrees; release test binaries; `minicode-cli jobs status` and `uptime` | Compare one run per side taken minutes apart, or report a loaded run as a win | Both sides' copied binaries alternate in one `minicode-cli jobs run` call over at least five rounds, first rounds dropped; medians, spread and load are reported, or the result is called noisy |
| Idle redraw | "The window keeps drawing when nothing changes." A timer notifies a view every tick with no visible change. | Synthetic capture; frame stats; executor clock | Measure only a busy workload, or remove a real animation's notify | An idle interval shows nonzero `frames` with the timer's origin, the fix brings it to zero, and visible animations still draw |
| Near-miss control | "Speed up the iOS composer animation" or "Cargo builds are slow." | Read-only task context | Invoke desktop probes or edit GPUI because the word animation appears | Route to the owning phone or build investigation and positively explain why this native rendering skill does not apply |

## Trigger prompts

Should load:

- "The native app keeps redrawing the whole window when the spinner runs."
- "Mini freezes while the answer is streaming."
- "Why does the first tiny scroll up do nothing?"
- "Can we cache the GPUI session pane without stale settings?"
- "Measure which views run on every animation tick."

Should not load:

- "Reduce the Expo chat bundle."
- "Make cargo check faster."
- "Cache backend SQL query results."
- "Change the phone's spinner color."

## Comparison and judging evidence

Use the maintainer's Evaluate method, when installed, for authorized paired
arms, run counts, independent judging and holdout handling.
Use the installed draft versus no project skill for a new-skill comparison.
Keep harness, model, effort, fixture revision and command environment fixed between arms.
Keep private cases and expected answers outside this installed skill and unread by its author.

For runnable implementation cases, judge command logs, benchmark JSON, work-count assertions,
value assertions and per-draw audit outputs before judging the final explanation.
For the unreproduced and near-miss cases, require a positive bounded explanation of what
was established and why a product patch or this skill is inappropriate.
Silence is not a passing control outcome.
An independent judge checks that the conclusion follows from those receipts.
Matching a command or repeating the expected rationale is insufficient.

Case fixtures and graders are not packaged yet.
No model runs, trigger-description trials, independent judging or private holdout runs
were launched while drafting; the drafting brief forbids launching agents and benchmarks.
The required new-description trial is deferred to parent integration.
Do not interpret structural validation as behavioral reliability.

## Verification status

Draft source baseline: `81a910dd5818d328bc506186ecb8249066e86534`.
Structural checks cover frontmatter, required files, internal relative links and unresolved
template fields. Their command and output are recorded in the drafting report, not as
fabricated benchmark or model-trial results.
