import type { ScenarioName } from "./scenario";
import { localWorld, type FixtureWorld } from "./worldDescriptor";
import { wire } from "./wire";
import { decodeBase64 } from "./base64";

export const mediaUrl =
  "https://github.com/user-attachments/assets/inbox-demo.png";
export const mediaBytes = decodeBase64(
  "iVBORw0KGgoAAAANSUhEUgAAAkAAAACQCAIAAABvWUNnAAAE3ElEQVR4nO3dMW5kRRRA0dkFIRIhAYEz9uNkJHbCOtjGJMQTsh8SRx53q93Ur8+/7xy9Dbj1qq4stctffmael5eXnwAu7svZdyknEDAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAgQMAmEjAg4KGA/c0iR5fpQQIGBAjYVkeX6UECBgQI2FZHl+lBAgYECNhWR5fpQQIGBAjYVkeX6UECBgQI2FZHl+lBAgYE+Br9RMsD9h22W7vDXJGATSRgBKzdYa5IwCYSMALW7jBXJGATCRgBa3eYKxKwiQSMgLU7zBUJ2EQCRsDaHeaKBGwiASNg7Q5zRQI2kYARsHaHuSIBm0jACFi7w1yRgE0kYASs3WGuSMAm8pQUECBgEwkYECBgEwkYECBgEwkYECBgEwkYECBgEwkYEHAzYL/9+rsJjIABVQIWHwEDqgQsPgIGVAlYfAQMqBKw+AgYUCVg8REwoErA4iNgQJWAxUfAgKodAfvGbY2AfQUua+1tsNPnAvbnH//cGQF7goAB51p7G+wkYCcTMOBca2+DnQTsZAIGnGvtbbCTgJ2sETCA/XYEzJw4AgZUCVh8BAyoErD4CBhQJWDxETCgakfAXi/o9PAIGMB9Avax08MjYAD37XhK6uwYPeP08AgYwH0e843PnoCd/YeYULD2VE4gYPERMLiKtadyAgGLj4DBVaw9lRMIWHwEDK5i7amcQMDisydgAPsJWHwEDKgSsPgIGFAlYPERMKDqZsAIEzAgQMAmEjAgQMAmEjAgQMAmEjAg4GbAfiFBwIAqAYsTMKBKwOIEDKgSsDgBA6oELE7AgCoBixMwoErA4gQMqBKwOAEDqnYE7Bu3LfycPyRgQNXnAnb/34neukPPbsT/2mHleiNgQJWAneywcr0RMKBKwE52WLneCBhQJWAnO6xcb/YE7AXgB2vvmR/tCBgn8hsYUCVgcQIGVAlYnIABVQIWJ2BA1Y6AvV7QYUHZTcCAKgH72GFB2U3AgKodT0mdHaNnLPzxzyVgQJXHfOMEDKgSsDgBA6oELE7AgCoBixMwoErA4gQMqBKwOAEDqgQsTsCAKgGLEzCg6mbACFsesL+4uLX7AHsI2EQCxjtr9wH2ELCJBIx31u4D7CFgEwkY76zdB9jDlzjiBIxHrN0H2EPA4gSMR6zdB9hDwOL2BAxgPwGLEzCgSsDiBAyoErA4AQOqBCxOwIAqAYsTMKBqR8C+5Sz8cI4mYEDV5wL29a5bd+jZuVnvsNysJ2BAlYA947DcrCdgQJWAPeOw3KwnYECVgD3jsNysJ2BA1Y6AcSIBA6oELG5PwO4vBvDfrT2zDQIWJ2DQsPbMNghYnIBBw9oz27AjYK8XdFhQdhMwaFh7ZhsE7GOHBWW3PQED2G/HU1Jnx+gZC3/8cwkYUOUx3zgBA6oELE7AgCoBixMwoErA4gQMqBKwOAEDqgQsTsCAKgGLEzCgSsDiBAyouhkwwgQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCBCwiQQMCPgXM5SbLI3Lrr8AAAAASUVORK5CYII=",
);
const avatarUrl =
  "data:image/svg+xml," +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="#6d5cc2"/><text x="16" y="23" font-family="sans-serif" font-size="22" text-anchor="middle" fill="white">D</text></svg>',
  );
export function inboxFixtures(scenario: ScenarioName, world: FixtureWorld = localWorld(scenario)) {
  const items = world.projects.flatMap((project, index) =>
    ["github", "gitlab"].flatMap((provider) =>
      ["pr", "issue"].map((kind, n) =>
        wire("InboxItem", {
          provider,
          kind: kind as "pr" | "issue",
          number: 42 + index * 10 + n,
          title: n
            ? `Keep ${project.name} keyboard navigation accessible`
            : `Polish ${project.name} session sidebar`,
          repo: `minicode/${project.name}`,
          projectPath: project.cwd,
          url: `https://${provider === "github" ? "github.com" : "gitlab.example.invalid"}/minicode/${project.name}/${kind === "issue" ? "issues" : provider === "github" ? "pull" : "-/merge_requests"}/${42 + index * 10 + n}`,
          state: index === 1 && n === 1 ? "closed" : "open",
          updatedAt: "2026-10-08T12:00:00Z",
          createdAt: "2026-10-07T09:00:00Z",
          labels: [{ name: "desktop", color: "8b5cf6" }],
          assignees: n ? [] : [{ login: "demo", avatarUrl }],
          draft: false,
          ...(provider === "gitlab"
            ? { attentionReason: "review_requested" }
            : // Stress holds unread GitHub threads; demo's are all read.
              scenario === "stress" && index < 2 && !n
              ? { unread: true, notificationId: String(9001 + index) }
              : { unread: false }),
        }),
      ),
    ),
  );
  // Stress pages GitHub's search past its 1,000 results (D247): older items of the first
  // project's repository that only `inbox.list` pages reach, which the topic never carries.
  const first = world.projects[0];
  const older = scenario === "stress" && first
    ? Array.from({ length: 1_150 }, (_, n) =>
        wire("InboxItem", {
          provider: "github",
          kind: "pr",
          number: 1_000 + n,
          title: `Older change ${n + 1}`,
          repo: `minicode/${first.name}`,
          projectPath: first.cwd,
          url: `https://github.com/minicode/${first.name}/pull/${1_000 + n}`,
          state: "open",
          updatedAt: new Date(Date.parse("2026-10-01T00:00:00Z") - n * 60_000).toISOString(),
          labels: [],
          assignees: [],
          draft: false,
          unread: false,
        }),
      )
    : [];
  return {
    items,
    older,
    status: {
      github: wire("ProviderStatus", {
        connected: scenario !== "empty",
        installed: true,
        authenticated: scenario !== "empty",
      }),
      gitlab: wire("ProviderStatus", {
        connected: scenario !== "empty",
        url: "https://gitlab.example.invalid",
      }),
    },
    details: wire("ItemDetails", {
      body: `## Sidebar review\n\nKeep the project identity visible and make sessions easier to scan.\n\n- Preserve keyboard navigation.\n- Verify the worktree context.\n\n![Sidebar reference](${mediaUrl})`,
      author: "demo",
      authorAvatarUrl: avatarUrl,
      baseRefName: "main",
      headRefName: "ui/sidebar-polish",
      reviewDecision: "REVIEW_REQUIRED",
    }),
    thread: wire("InboxThread", {
      comments: [
        wire("InboxComment", {
          id: "comment-demo",
          kind: "comment",
          author: "reviewer",
          authorAvatarUrl: avatarUrl,
          body: "The spacing looks good. Please keep focus visible when moving between sessions.",
          createdAt: "2026-10-08T10:00:00Z",
          url: "https://github.com/minicode/minicode/pull/42#issuecomment-demo",
          state: "",
          path: "",
          line: null,
          resolved: false,
          threadId: "",
          replies: [],
        }),
      ],
      commits: [],
      truncated: scenario === "stress",
      reviewDecision: "REVIEW_REQUIRED",
      baseRefName: "main",
      headRefName: "ui/sidebar-polish",
    }),
    diff: wire("InboxDiff", {
      additions: 1,
      deletions: 1,
      files: [{ path: "src/main.ts", additions: 1, deletions: 1 }],
      patch:
        scenario === "stress"
          ? ""
          : "diff --git a/src/main.ts b/src/main.ts\n--- a/src/main.ts\n+++ b/src/main.ts\n@@ -1 +1 @@\n-const compact = false;\n+const compact = true;\n",
      truncated: scenario === "stress",
    }),
    checks: wire("GithubChecks", {
      headOid: "demo-head",
      checks: [
        {
          name: "Typecheck",
          workflow: "CI",
          state: "pass",
          url: "https://github.com/minicode/minicode/actions/runs/1/job/101",
        },
        {
          name: "Tests",
          workflow: "CI",
          state: scenario === "stress" ? "fail" : "pass",
          url: "https://github.com/minicode/minicode/actions/runs/1/job/102",
        },
      ],
    }),
    checkDetails: wire("GithubCheckDetails", {
      steps: [
        {
          name: "Run focused tests",
          state: scenario === "stress" ? "fail" : "pass",
        },
      ],
      annotations:
        scenario === "stress"
          ? [
              {
                level: "failure",
                path: "src/main.ts",
                line: 1,
                message: "Keyboard focus is missing",
              },
            ]
          : [],
    }),
    snapshot: wire("InboxSnapshot", {
      items: items
        .filter((item) => scenario !== "stress" || item.provider !== "gitlab")
        .map((item) => ({ ...item, unseen: false })),
      errors:
        scenario === "stress"
          ? { gitlab: "GitLab rate limit reached: API rate limit exceeded for user ID 1. The Inbox asks again in 60 s." }
          : {},
      seen: {
        seeded: items.length > 0,
        items: Object.fromEntries(
          items.map((item) => [
            `${item.provider}:${item.repo.toLowerCase()}:${item.kind}:${item.number}`,
            Date.parse(item.updatedAt),
          ]),
        ),
      },
      linkedItems: [],
    }),
    preview: wire("LinkPreview", {
      title: "Desktop sidebar review",
      faviconDataUrl: null,
    }),
  };
}
