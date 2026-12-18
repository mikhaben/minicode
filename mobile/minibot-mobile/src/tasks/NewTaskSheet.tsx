import { useEffect, useRef, useState } from "react";
import type { ModalContentProps } from "@minicode/modals";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import { Sheet } from "../modals/Sheet";
import type { MobileModalDefs } from "../modals/modals";
import { NewTaskForm } from './NewTaskForm';
let draft = "";
export function NewTaskSheet({
  resolve,
}: ModalContentProps<MobileModalDefs["new-task"]>) {
  const [text, setText] = useState(draft);
  const [context, setContext] = useState(false);
  const tasks = useMinibot((s) => s.tasks);
  const previous = useRef(new Set(tasks.map((t) => t.id)));
  const started = useRef(false);
  const dispatch = useDispatch();
  useEffect(() => {
    if (started.current) {
      const added = tasks.find((t) => !previous.current.has(t.id));
      if (added) resolve(added.id);
    }
  }, [tasks, resolve]);
  return (
    <Sheet title="New side chat">
      <NewTaskForm text={text} context={context} onText={v => { draft = v; setText(v); }} onContext={setContext} onStart={() => {
        if (started.current) return;
        started.current = true; draft = '';
        dispatch({ type: 'new-task', text, withContext: context });
      }} />
    </Sheet>
  );
}
