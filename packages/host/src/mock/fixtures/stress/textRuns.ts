import { wire } from "../../wire";
export const answer = wire("TextRunView", {
  runId: "fixture-commit",
  purpose: "commit",
  status: "done",
  text: '{"subject":"Handle long workspace names","body":"Keep the full file paths."}',
  blocks: [],
});
export const pr = wire("TextRunView", {
  runId: "fixture-pr",
  purpose: "pr",
  status: "done",
  text: '{"title":"Handle long workspace names","body":"## Summary\\n- Preserve full paths.\\n\\n## Testing\\n- Mock checks passed."}',
  blocks: [],
});
