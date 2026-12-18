export type Tone = "t1" | "t2" | "t3" | "t4";
export type ShapeId =
  | "circle"
  | "squircle"
  | "triangle"
  | "bean"
  | "arch"
  | "blob"
  | "flower"
  | "star"
  | "drop"
  | "pill";
export type Shape = {
  id: ShapeId;
  name: string;
  d: string;
  eyes: readonly [number, number];
};
export type Inline = { text: string } | { bold: string } | { code: string };
export type TaskStatus = { kind: "need" | "run" | "done"; text: string };
export type CardId = "usage" | "brief" | "flights";
export type Attachment = { uri: string; name: string; mimeType: string; size?: number };
export type ThreadItem =
  | { kind: "note"; text: string }
  | { kind: "day"; text: string }
  | { kind: "user"; id: string; text: string; attachments?: Attachment[] }
  | { kind: "bot"; id: string; text: Inline[] }
  | { kind: "card"; card: CardId; routine?: string }
  | { kind: "task-card"; taskId: string }
  | {
      kind: "trace";
      summary: string;
      lines: { icon: "file-text" | "terminal"; text: string }[];
    }
  | { kind: "file"; name: string; added: number; removed: number }
  | { kind: "release" };
export type TaskItem =
  | ThreadItem
  | { kind: "steps"; steps: { kind: "ok" | "now" | "later"; text: string }[] };
export type SideTaskState = {
  id: string;
  tone: Tone;
  short: string;
  title: string;
  brief: string;
  withContext: boolean;
  status: TaskStatus;
  when: string;
  archived: boolean;
  archivedAt?: string;
  archivedOrder?: number;
  deleted?: boolean;
  thread: TaskItem[];
  question?: { title: string; choices: string[] } | null;
};
export type ArchivedMain = {
  archivedOrder?: number;
  id: string;
  kind: "main";
  title: string;
  when: string;
  items: ThreadItem[];
  deleted?: boolean;
};
export type Run = { kind: "ok" | "need" | "fail"; when: string; what: string };
export type RoutineState = {
  id: string;
  name: string;
  prompt: string;
  sched: "Hourly" | "Daily" | "Weekdays" | "Weekly";
  day: string;
  time: string;
  quiet: boolean;
  on: boolean;
  runs: Run[];
  running: "idle" | "running" | "ran";
};
export type FixtureSettings = {
  mini: {
    name: string;
    color: string;
    shape: ShapeId;
    persona: "Brief" | "Warm" | "Thorough";
    mind: string;
  };
  alwaysAllowed: { id: string; title: Inline[]; where: string }[];
  memory: {
    learn: boolean;
    groups: {
      name: string;
      items: { id: string; text: string; source: string }[];
    }[];
    suggestion: { text: string; source: string } | null;
  };
  routines: RoutineState[];
  connectors: {
    id: string;
    name: string;
    desc: string;
    icon: string;
    color: string;
    allowed: boolean;
  }[];
  plugins: {
    id: string;
    name: string;
    desc: string;
    icon: string;
    color: string;
    on: boolean;
  }[];
  approvals: {
    id: string;
    name: string;
    sub: string;
    icon: string;
    value: "Ask me" | "Allow";
  }[];
  chats: {
    summarize: boolean;
  };
  notifications: {
    needs: boolean;
    finished: boolean;
    routines: boolean;
    quiet: boolean;
    quietFrom: string;
    quietUntil: string;
  };
  engine: {
    harness: string;
    model: string;
    effort: "Low" | "Medium" | "High" | "Max";
    sideModel: string;
    rotate: boolean;
    accounts: { name: string; plan: string; used: number; reset: string }[];
  };
  machines: {
    thisName: string;
    others: {
      id: string;
      name: string;
      via: string;
      status: "offline" | "connecting" | "online";
    }[];
    autoUpdate: boolean;
  };
  devices: {
    thisName: string;
    paired: { id: string; name: string; seen: string }[];
    pairCode: string;
  };
};
export type MinibotFixture = FixtureSettings & {
  user: string;
  machine: string;
  model: string;
  thread: ThreadItem[];
  tasks: SideTaskState[];
  archives: ArchivedMain[];
  usage: { d: string; v?: number; today?: boolean }[];
  brief: { icon: string; hot?: boolean; text: Inline[] }[];
  flights: {
    airline: string;
    desc: string;
    depart: string;
    arrive: string;
    price: string;
    best: boolean;
  }[];
  cards: { id: CardId; name: string; title: string; icon: string }[];
  stage: {
    usage: { value: string; sub: string; stats: [string, string][] };
    brief: {
      title: string;
      icon: string;
      time: string;
      value: string;
      sub: string;
    }[];
  };
  personas: [string, string][];
  schedules: RoutineState["sched"][];
  days: string[];
  pages: [string, string, string | null][][];
  editors: [string, string][];
  harnesses: [string, string, boolean, string][];
  models: [string, string, boolean][];
  askNotes: string[];
  firstRunChips: { text: string; fill: string; icon: string }[];
  search: [string, [string, string, string, string][]][];
  phone: { machineVia: string; deviceName: string };
  copy: {
    release: {
      title: string;
      command: string;
      directory: string;
      allowed: string;
      denied: string;
      done: string;
      stopped: string;
      denyReply: string;
      steps: { kind: "ok" | "now" | "later"; text: string }[];
    };
    task: {
      clean: string;
      context: string;
      contextReply: string;
      portoReply: string;
      notaryDone: TaskItem;
    };
    reply: { main: string; task: string };
    empty: {
      tasks: string;
      rail: string;
      memory: string;
      search: string;
      archives: string;
    };
    hello: string;
  };
};

export type PreviewScenario = "long-values" | "populated" | "empty" | "loading" | "error" | "offline" | "permission-denied";
/** Injected only by explicit development sources; never a live-data fallback. */
export type PreviewData = {
  scenario: PreviewScenario;
  message: string;
  data: MinibotFixture;
};
