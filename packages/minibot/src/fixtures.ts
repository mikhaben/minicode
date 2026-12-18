import type { MinibotFixture, ThreadItem, TaskItem } from "./types";
export const RELEASE_RULE = {
  id: "field-notes",
  title: [{ code: "pnpm release:mac --skip-upload" }],
  where: "In Field Notes",
};

const bot = (id: string, text: string): ThreadItem => ({
  kind: "bot",
  id,
  text: [{ text }],
});
export const NOTARY_DONE: TaskItem = {
  kind: "bot",
  id: "notary-result",
  text: [
    {
      text: "Four of five poll every 20–30 seconds and give up after 45–60 minutes. Tauri's own action calls ",
    },
    { code: "notarytool submit --wait" },
    { text: ", which has no fixed cap. Sent to your main thread." },
  ],
};
export const FIXTURE: MinibotFixture = {
  copy: {
    release: {
      title: "Rerun the macOS release?",
      command: "pnpm release:mac --skip-upload",
      directory: "~/Examples/field-notes",
      allowed: "Allowed once · pnpm release:mac",
      denied: "Denied · pnpm release:mac",
      done: "Release built and notarized in 11 minutes. I skipped the upload, as the command said.",
      stopped: "Stopped the release before notarization finished.",
      denyReply:
        "OK, I won't run it. The notarize.sh fix is still in place if you want to release later.",
      steps: [
        { kind: "ok", text: "Built Field Notes 2.4.1" },
        { kind: "now", text: "Waiting for Apple's notary · 4 min" },
        { kind: "later", text: "Staple and verify" },
      ],
    },
    task: {
      clean: "Starts clean with this brief",
      context: "Starts with this thread's context",
      contextReply:
        "I read the main thread, so I know about the Field Notes release and the Bergen trip.",
      portoReply: "Renaming all 212 now, oldest first.",
      notaryDone: NOTARY_DONE,
    },
    reply: { main: "Got it. I'll get back to you here.", task: "On it." },
    empty: {
      tasks: "No side chats yet.",
      rail: "Side chats show up here.",
      memory: "Nothing matches.",
      search: "Nothing found.",
      archives: "Nothing archived.",
    },
    hello: "Hi Alex. What should I take off your plate?",
  },
  user: "Alex",
  machine: "Desk Mac",
  model: "Claude Opus 5.5 · High",
  mini: {
    name: "Mini",
    color: "#3EF0B1",
    shape: "squircle",
    persona: "Warm",
    mind: "Call me Alex. Put decisions first and keep the context I need to act on them.",
  },
  thread: [
    { kind: "note", text: "Older messages are summarized" },
    { kind: "day", text: "Yesterday" },
    { kind: "card", card: "flights" },
    bot(
      "tap",
      "SAS at €148 is the one I'd take: direct, bag included, and you land before noon.",
    ),
    { kind: "day", text: "Today" },
    { kind: "card", card: "brief", routine: "morning-brief" },
    {
      kind: "user",
      id: "usage-ask",
      text: "How much of my Claude limit did I burn this week?",
    },
    bot(
      "usage-reply",
      "64%, and Tuesday was the heavy day. At this pace you run out on Saturday afternoon.",
    ),
    { kind: "card", card: "usage" },
    {
      kind: "user",
      id: "notary-ask",
      text: "Make a side chat: how do other Tauri apps poll the notary? Keep it out of here.",
    },
    { kind: "task-card", taskId: "notary" },
    {
      kind: "user",
      id: "release-ask",
      text: "Why did the Field Notes build fail? Fix it if it's small.",
    },
    {
      kind: "trace",
      summary: "Read 6 files · Ran 3 commands · 48 s",
      lines: [
        { icon: "file-text", text: "field-notes/scripts/notarize.sh" },
        { icon: "file-text", text: ".github/workflows/release.yml" },
        { icon: "terminal", text: "gh run view 18842 --log-failed" },
        { icon: "terminal", text: "xcrun notarytool history" },
      ],
    },
    {
      kind: "bot",
      id: "release-fix",
      text: [
        { text: "Apple's notary queue said " },
        { bold: "In Progress" },
        { text: " for 14 minutes, and " },
        { code: "notarize.sh" },
        {
          text: " gives up after 10. I raised the wait to 30 minutes, checking every 20 seconds.",
        },
      ],
    },
    { kind: "file", name: "notarize.sh", added: 3, removed: 1 },
    { kind: "release" },
  ],
  tasks: [
    {
      id: "notary",
      tone: "t1",
      short: "Notary polling",
      title: "Notary polling in other Tauri apps",
      brief:
        "How do other Tauri apps poll Apple's notary service in CI? Compare wait limits and retry intervals.",
      withContext: false,
      status: { kind: "run", text: "Reading release scripts" },
      when: "7 min",
      archived: false,
      thread: [
        {
          kind: "steps",
          steps: [
            { kind: "ok", text: "Found 5 Tauri apps that notarize in CI" },
            { kind: "now", text: "Reading their release scripts" },
            { kind: "later", text: "Compare wait and retry settings" },
          ],
        },
      ],
    },
    {
      id: "porto",
      tone: "t2",
      short: "Lighthouse photos",
      title: "Rename lighthouse photos",
      brief:
        "Rename the 212 photos in ~/Examples/photos/lighthouse so they sort by when they were taken.",
      withContext: false,
      status: { kind: "need", text: "Date first or place first?" },
      when: "09:20",
      archived: false,
      thread: [
        bot(
          "porto-ask",
          "All 212 have a capture date. Before I rename anything:",
        ),
      ],
      question: {
        title: "Date first or place first?",
        choices: ["2026-09-14 Lighthouse 001.heic", "Lighthouse 2026-09-14 001.heic"],
      },
    },
    {
      id: "lisbon",
      tone: "t3",
      short: "Bergen flights",
      title: "Bergen flights, 14–18 Nov",
      brief:
        "Flights to Bergen, out 14 Nov, back 18 Nov, under €160, morning departures.",
      withContext: false,
      status: { kind: "done", text: "3 options under €160" },
      when: "Yesterday",
      archived: false,
      thread: [
        { kind: "card", card: "flights" },
        bot("lisbon-sent", "Sent to your main thread."),
      ],
    },
    {
      id: "hotels",
      tone: "t3",
      short: "Bergen hotels",
      title: "Bergen hotels, 14–18 Nov",
      brief: "Hotels in Bergen for 14–18 Nov, near the station, under €140 a night",
      withContext: false,
      status: { kind: "done", text: "Archived" },
      when: "Archived 2 days ago",
      archived: true,
      archivedAt: "Archived 2 days ago",
      archivedOrder: 2,
      thread: [],
    },
    {
      id: "trail-reviews",
      tone: "t4",
      short: "Trail Planner reviews",
      title: "Replies to Trail Planner reviews",
      brief: "Draft replies to the two new Trail Planner App Store reviews",
      withContext: false,
      status: { kind: "done", text: "Archived" },
      when: "Archived last week",
      archived: true,
      archivedAt: "Archived last week",
      archivedOrder: 1,
      thread: [],
    },
  ],
  archives: [
    {
      id: "main",
      archivedOrder: 3,
      kind: "main",
      title: "Main thread, 1 Sep – 2 Oct",
      when: "Archived 2 Oct",
      items: [
        { kind: "note", text: "Older messages are summarized" },
        { kind: "day", text: "2 Oct" },
      ],
    },
  ],
  usage: [
    { d: "Mon", v: 18 },
    { d: "Tue", v: 21 },
    { d: "Wed", v: 15 },
    { d: "Thu", v: 10, today: true },
    { d: "Fri" },
    { d: "Sat" },
    { d: "Sun" },
  ],
  brief: [
    {
      icon: "triangle-alert",
      hot: true,
      text: [
        { bold: "Field Notes' nightly build failed" },
        { text: " at 02:14, during notarization" },
      ],
    },
    {
      icon: "star",
      text: [
        { bold: "Trail Planner got 2 App Store reviews." },
        { text: " One is 2★, about offline maps" },
      ],
    },
    {
      icon: "activity",
      text: [
        { bold: "64% of your Claude week" },
        { text: " is used. It resets Monday at 09:00" },
      ],
    },
  ],
  flights: [
    {
      airline: "SAS",
      desc: "Direct · bag included",
      depart: "08:40",
      arrive: "11:05",
      price: "148",
      best: true,
    },
    {
      airline: "Norwegian",
      desc: "Direct · no bag",
      depart: "06:15",
      arrive: "08:30",
      price: "96",
      best: false,
    },
    {
      airline: "Widerøe",
      desc: "Via Oslo · bag included",
      depart: "10:10",
      arrive: "15:45",
      price: "159",
      best: false,
    },
  ],
  cards: [
    {
      id: "usage",
      name: "Usage",
      title: "Claude this week",
      icon: "chart-column",
    },
    { id: "brief", name: "Brief", title: "Today’s brief", icon: "sun" },
    { id: "flights", name: "Flights", title: "Bergen flights", icon: "send" },
  ],
  stage: {
    usage: {
      value: "64.2%",
      sub: "of the weekly limit · resets Monday at 09:00",
      stats: [
        ["Heaviest day", "Tue · 21%"],
        ["Codex", "22%"],
      ],
    },
    brief: [
      {
        title: "Field Notes nightly build",
        icon: "triangle-alert",
        time: "02:14",
        value: "Failed",
        sub: "Notarization gave up after 10 minutes",
      },
      {
        title: "Trail Planner reviews",
        icon: "star",
        time: "2 new",
        value: "2/5",
        sub: "“The route disappeared when I went offline.” The other review gave 5.",
      },
      {
        title: "Claude week",
        icon: "activity",
        time: "Mon 09:00",
        value: "64%",
        sub: "",
      },
    ],
  },
  personas: [
    ["Brief", "Build’s green. 11 minutes, upload skipped."],
    [
      "Warm",
      "Good news: the build is green. It took 11 minutes, and I skipped the upload like you asked.",
    ],
    [
      "Thorough",
      "Green after 11 minutes. Notarization took 9 of them, so the 30-minute limit has room. Upload skipped.",
    ],
  ],
  memory: {
    learn: true,
    groups: [
      {
        name: "You",
        items: [
          {
            id: "memory-0-0",
            text: "Release builds run on Desk Mac; use Travel Mac for drafts",
            source: "From chat · 12 Oct",
          },
          {
            id: "memory-0-1",
            text: "Put decisions first in written updates",
            source: "You added · 3 Oct",
          },
          {
            id: "memory-0-2",
            text: "Keep Friday afternoons free for editing photos",
            source: "From chat · Yesterday",
          },
        ],
      },
      {
        name: "Work",
        items: [
          {
            id: "memory-1-0",
            text: "Uses pnpm for the sample workspaces",
            source: "You added · 3 Oct",
          },
          {
            id: "memory-1-1",
            text: "Keep changelog entries grouped by release",
            source: "From chat · 9 Oct",
          },
          {
            id: "memory-1-2",
            text: "Field Notes lives in ~/Examples/field-notes",
            source: "From a side chat · Today",
          },
        ],
      },
      {
        name: "Travel",
        items: [
          {
            id: "memory-2-0",
            text: "Prefers a direct flight if the price is close",
            source: "From a side chat · Yesterday",
          },
        ],
      },
    ],
    suggestion: {
      text: "Prefers morning flights, even when they cost a little more",
      source: "From the Bergen flights side chat",
    },
  },
  routines: [
    {
      id: "morning-brief",
      name: "Morning brief",
      on: true,
      sched: "Daily",
      time: "08:00",
      prompt:
        "Check the Field Notes nightly build, new Trail Planner reviews and my Claude usage. Lead with anything that needs me.",
      quiet: false,
      runs: [
        { kind: "ok", when: "Today, 08:00", what: "Posted the brief · 41 s" },
        {
          kind: "ok",
          when: "Yesterday, 08:00",
          what: "Posted the brief · 38 s",
        },
        {
          kind: "fail",
          when: "Tue, 08:00",
          what: "GitHub didn’t answer, so the build check was skipped",
        },
      ],
      day: "Monday",
      running: "idle",
    },
    {
      id: "build-watch",
      name: "Build watch",
      on: true,
      sched: "Hourly",
      prompt:
        "Watch GitHub Actions for Field Notes and Trail Planner. When a run fails, find out why and tell me.",
      quiet: true,
      runs: [
        {
          kind: "ok",
          when: "Today, 10:00",
          what: "All green · nothing posted",
        },
        {
          kind: "need",
          when: "Today, 03:00",
          what: "Field Notes nightly failed · posted to the thread",
        },
        {
          kind: "ok",
          when: "Today, 02:00",
          what: "All green · nothing posted",
        },
      ],
      day: "Monday",
      time: "09:00",
      running: "idle",
    },
    {
      id: "usage-report",
      name: "Usage report",
      on: false,
      sched: "Weekly",
      time: "09:00",
      day: "Monday",
      prompt:
        "Summarize last week’s Claude and Codex usage and say which days ran hot.",
      quiet: false,
      runs: [
        {
          kind: "ok",
          when: "Mon 20 Oct, 09:00",
          what: "Posted the report · 22 s",
        },
      ],
      running: "idle",
    },
  ],
  connectors: [
    {
      id: "connector-0",
      name: "GitHub",
      desc: "Repos, runs and pull requests",
      icon: "git-branch",
      color: "#2A2F36",
      allowed: true,
    },
    {
      id: "connector-1",
      name: "Files",
      desc: "Folders you choose",
      icon: "folder",
      color: "#2F8CFF",
      allowed: true,
    },
    {
      id: "connector-2",
      name: "Calendar",
      desc: "See your day and add events",
      icon: "calendar",
      color: "#F2453D",
      allowed: false,
    },
    {
      id: "connector-3",
      name: "Mail",
      desc: "Read and draft replies",
      icon: "mail",
      color: "#1E88FF",
      allowed: false,
    },
    {
      id: "connector-4",
      name: "Messages",
      desc: "Read and send messages",
      icon: "message-circle",
      color: "#30C759",
      allowed: false,
    },
  ],
  plugins: [
    {
      id: "plugin-0",
      name: "Computer use",
      desc: "Sees and clicks on your Mac",
      icon: "monitor",
      color: "#3A3A40",
      on: false,
    },
    {
      id: "plugin-1",
      name: "Browser",
      desc: "Opens pages and fills forms",
      icon: "globe",
      color: "#5B5BF5",
      on: true,
    },
    {
      id: "plugin-2",
      name: "Research",
      desc: "Reads several sources before answering",
      icon: "book-open",
      color: "#E8643B",
      on: true,
    },
    {
      id: "plugin-3",
      name: "Images",
      desc: "Makes and edits pictures",
      icon: "image",
      color: "#D63AA0",
      on: true,
    },
  ],
  approvals: [
    {
      id: "approval-0",
      name: "Run commands",
      sub: "",
      icon: "terminal",
      value: "Ask me",
    },
    {
      id: "approval-1",
      name: "Change files",
      sub: "Every change can be undone",
      icon: "file-text",
      value: "Allow",
    },
    {
      id: "approval-2",
      name: "Send messages or email",
      sub: "",
      icon: "send",
      value: "Ask me",
    },
    {
      id: "approval-3",
      name: "Use the computer",
      sub: "",
      icon: "monitor",
      value: "Ask me",
    },
  ],
  alwaysAllowed: [
    RELEASE_RULE,
    {
      id: "pull-requests",
      title: [{ text: "Create pull requests" }],
      where: "GitHub",
    },
    {
      id: "projects",
      title: [{ text: "Edit files in ~/Examples" }],
      where: "Files",
    },
  ],
  chats: { summarize: true },
  notifications: {
    needs: true,
    finished: true,
    routines: true,
    quiet: true,
    quietFrom: "23:00",
    quietUntil: "08:00",
  },
  engine: {
    harness: "Claude Code",
    model: "Claude Opus 5.5",
    effort: "High",
    sideModel: "Same as Mini",
    rotate: true,
    accounts: [
      { name: "Claude", plan: "Max", used: 64, reset: "Resets Mon 09:00" },
      { name: "Codex", plan: "Pro", used: 22, reset: "Resets Tue 14:00" },
    ],
  },
  machines: {
    thisName: "Desk Mac",
    others: [
      {
        id: "air",
        name: "Travel Mac",
        via: "Over SSH · offline",
        status: "offline",
      },
    ],
    autoUpdate: true,
  },
  devices: {
    thisName: "Alex’s iPhone",
    paired: [
      {
        id: "iphone",
        name: "Alex’s iPhone",
        seen: "Paired 3 Oct · active now",
      },
      { id: "ipad", name: "Studio iPad", seen: "Paired 20 Sep · seen 4 days ago" },
    ],
    pairCode: "418 207",
  },
  phone: {
    machineVia: "Through Desk Mac · offline",
    deviceName: "Alex’s iPhone",
  },
  pages: [
    [
      ["mini", "Mini", null],
      ["memory", "Memory", "brain"],
      ["routines", "Routines", "clock"],
    ],
    [
      ["connectors", "MCP servers", "link"],
      ["plugins", "Plugins", "package"],
      ["approvals", "Approvals", "shield-check"],
    ],
    [
      ["chats", "Chats", "messages-square"],
      ["notifications", "Notifications", "bell"],
    ],
    [
      ["engine", "Engine", "cpu"],
      ["machines", "Machines", "monitor"],
      ["devices", "Devices", "smartphone"],
    ],
  ],
  editors: [
    ["morning-brief", "Morning brief"],
    ["build-watch", "Build watch"],
    ["usage-report", "Usage report"],
    ["new-routine", "New routine"],
  ],
  schedules: ["Hourly", "Daily", "Weekdays", "Weekly"],
  days: [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
  ],
  askNotes: [
    "Mini waits for your OK each time",
    "Mini goes ahead and tells you after",
  ],
  harnesses: [
    ["Claude Code", "Signed in · Max", true, "#D97757"],
    ["Codex", "Signed in · Pro", false, "#2A2F36"],
    ["Pi", "Not signed in", false, "#5B5BF5"],
    ["OpenCode", "Not installed", false, "#3A3A40"],
  ],
  models: [
    ["Claude Opus 5.5", "Best for hard work", true],
    ["Claude Sonnet 5.5", "Faster, easier on your limit", false],
    ["Claude Haiku 5.5", "Quick answers", false],
  ],
  firstRunChips: [
    {
      text: "Brief me every morning at 8",
      fill: "Brief me every morning at 8",
      icon: "clock",
    },
    {
      text: "Watch my GitHub builds",
      fill: "Watch my GitHub builds and tell me when one breaks",
      icon: "git-branch",
    },
    {
      text: "Remember how I work",
      fill: "Remember to put decisions first in written updates",
      icon: "brain",
    },
  ],
  search: [
    [
      "Main thread",
      [
        [
          "message-square",
          "Why did the Field Notes build fail? Fix it if it’s small.",
          "You · Today",
          "Why did the Field Notes",
        ],
        [
          "message-square",
          "How much of my Claude limit did I burn this week?",
          "You · Today",
          "How much of my Claude",
        ],
        [
          "message-square",
          "SAS at €148 is the one I’d take: direct, bag included",
          "Mini · Yesterday",
          "SAS at €148",
        ],
      ],
    ],
    [
      "Side chats",
      [
        [
          "t1",
          "Notary polling in other Tauri apps",
          "Reading release scripts",
          "notary",
        ],
        [
          "t2",
          "Rename lighthouse photos",
          "Date first or place first?",
          "porto",
        ],
        ["t3", "Bergen flights, 14–18 Nov", "3 options under €160", "lisbon"],
      ],
    ],
    [
      "Archived",
      [
        ["t3", "Bergen hotels, 14–18 Nov", "Archived 2 days ago", "hotels"],
        ["t4", "Replies to Trail Planner reviews", "Archived last week", "trail-reviews"],
        ["", "Main thread, 1 Sep – 2 Oct", "Archived 2 Oct", "main"],
      ],
    ],
  ],
};

export const PREVIEW_SCENARIOS = ["long-values", "populated", "empty", "loading", "error", "offline", "permission-denied"] as const;
export function createPreviewData(scenario: import("./types").PreviewScenario): import("./types").PreviewData {
  const data = structuredClone(FIXTURE);
  const messages = {
    "long-values": "Long-value sample preview · changes last only in this preview.",
    populated: "Sample data · changes last only in this preview. No backend is connected.",
    empty: "Empty preview · no saved records. Changes last only in this preview.",
    loading: "Loading preview · waiting for sample records. No backend is connected.",
    error: "Error preview · sample records could not be loaded. No backend is connected.",
    offline: "Offline preview · showing cached sample data. No machine is connected.",
    "permission-denied": "Permission preview · access was denied. No system permission was requested.",
  };
  if (scenario === "empty" || scenario === "loading" || scenario === "error") {
    data.thread = []; data.tasks = []; data.archives = [];
    data.memory.groups = []; data.memory.suggestion = null;
    data.routines = []; data.connectors = []; data.plugins = []; data.alwaysAllowed = [];
    data.engine.accounts = []; data.machines.others = []; data.devices.paired = [];
    data.usage = []; data.brief = []; data.flights = []; data.stage.brief = [];
    data.stage.usage = { value: "—", sub: "No usage records", stats: [] };
    data.search = [];
  }
  if (scenario === "long-values") {
    data.machines.thisName = "Synthetic Desk Mac with a deliberately long machine name for wrapping";
    data.tasks[0].title = "Investigate token refresh across several machines while preserving every attached conversation and its pending approvals";
    data.routines[0].name = "Morning briefing across every connected project and machine";
    data.memory.groups[0].items[0].text = "Prefers a complete explanation of failed builds, with the relevant file names, retry intervals and a clear account of what changed before any new release is approved.";
    data.engine.accounts[0].name = "preview-account-with-a-deliberately-long-email@example.invalid";
  }
  if (scenario === "empty" || scenario === "loading" || scenario === "error") {
    data.harnesses = data.harnesses.map(([name, , , color]) => [name, name === "OpenCode" ? "Not installed" : "Not signed in", false, color]);
    data.engine.harness = ""; data.engine.model = "";
  }
  if (scenario === "permission-denied") {
    data.connectors = data.connectors.map(row => ({ ...row, allowed: false }));
    data.plugins = data.plugins.map(row => ({ ...row, on: false }));
  }
  return { scenario, message: messages[scenario], data };
}

export const PREVIEW_IMAGE_URI = "data:image/png;base64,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";
