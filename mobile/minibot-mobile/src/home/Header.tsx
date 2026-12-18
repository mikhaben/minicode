import { useMinibot } from "@minicode/minibot/demoReact";
import { Face } from "../ui/Face";
import { HeaderChrome } from "./HeaderChrome";
import { ConnPill } from "./ConnPill";
export function Header({ onSettings, onTasks }: { onSettings(): void; onTasks(): void }) {
  const state = useMinibot(s => s);
  const tasks = state.tasks.filter(t => !t.archived && !t.deleted);
  const attention = state.connection.kind !== "online" || state.release === "pending" || state.release === "running" || tasks.some(t => t.status.kind === "need");
  return <HeaderChrome name={state.mini.name} face={<Face size={36} live />} taskCount={tasks.length} attention={attention} connection={<ConnPill />} onSettings={onSettings} onTasks={onTasks} />;
}
