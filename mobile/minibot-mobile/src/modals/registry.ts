import { questionEntries } from "./ModalsHost";
import { SideTasksSheet } from "../tasks/SideTasksSheet";
import { NewTaskSheet } from "../tasks/NewTaskSheet";
import { AttachSheet } from "../composer/AttachSheet";
import { MessageMenuSheet } from "../home/MessageMenu";
import { ArchivedChatSheet } from "../settings/ArchivedChats";
export const mobileEntries = {
  ...questionEntries,
  attach: { component: AttachSheet, config: {} },
  "message-menu": { component: MessageMenuSheet, config: {} },
  "side-tasks": {
    component: SideTasksSheet,
    config: {},
  },
  "new-task": { component: NewTaskSheet, config: {} },
  "archived-chat": { component: ArchivedChatSheet, config: {} },
} as const;
