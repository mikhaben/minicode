import { wire } from "../../wire";
export const answer = wire("TextRunView", {
  runId: "fixture-commit",
  purpose: "commit",
  status: "done",
  text: '{"subject":"Polish the workspace","body":"Keep file navigation clear."}',
  blocks: [],
});
export const pr = wire("TextRunView", {
  runId: "fixture-pr",
  purpose: "pr",
  status: "done",
  text: '{"title":"Polish the workspace","body":"## Summary\\n- Keep file navigation clear.\\n\\n## Testing\\n- Mock checks passed."}',
  blocks: [],
});
