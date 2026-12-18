import { StyleSheet, Text, View } from "react-native";
import { archivedChats } from "@minicode/minibot/demo";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import {
  Caption,
  Group,
  Toggle,
  settingsStyles,
} from "../controls";
import { ArchivedChatRow, DeleteAllAction } from "../ArchivedChats";
import { Button } from "../../ui/Button";
import { modals } from "../../modals/modals";
export function Chats() {
  const state = useMinibot((s) => s);
  const dispatch = useDispatch();
  const archives = archivedChats(state);
  return (
    <>
      <Group title="Main thread">
        <Toggle
          title="Summarize older messages"
          sub="The full history stays searchable"
          icon="history"
          value={state.chats.summarize}
          onChange={(summarize) =>
            dispatch({ type: "chats", patch: { summarize } })
          }
        />
      </Group>
      <Button
        label="Start a fresh main thread"
        variant="wide"
        onPress={async () => {
          if (
            await modals.open("confirm", {
              title: "Start a fresh main thread?",
              body: "This thread moves to the archive. Memory, routines and side chats stay.",
              yes: "Start fresh",
            })
          )
            dispatch({ type: "fresh-thread" });
        }}
      />
      <View style={styles.head}>
        <Caption>Archived</Caption>
        {archives.length > 1 ? (
          <DeleteAllAction
            label="Delete all archived"
            disabled={false}
            onPress={async () => {
              if (
                await modals.open("confirm", {
                  title: "Delete all archived chats?",
                  body: "They’re gone for good. This can’t be undone.",
                  yes: "Delete all",
                  danger: true,
                })
              )
                dispatch({ type: "delete-all-archived" });
            }}
          />
        ) : null}
      </View>
      {archives.length ? (
        <Group>
          {archives.map((chat) => (
            <ArchivedChatRow
              key={chat.id}
              title={chat.title}
              when={chat.when}
              onActions={async () => {
                const action = await modals.open("archived-chat", { title: chat.title, enabled: true });
                if (action === "restore")
                  dispatch(
                    chat.kind === "main"
                      ? { type: "restore-main", archiveId: chat.id }
                      : { type: "restore", chatId: chat.id },
                  );
                else if (
                  action === "delete" &&
                  (await modals.open("confirm", {
                    title: "Delete “" + chat.title + "”?",
                    body: "It’s gone for good. This can’t be undone.",
                    yes: "Delete",
                    danger: true,
                  }))
                )
                  dispatch({ type: "delete-archived", chatId: chat.id });
              }}
            />
          ))}
        </Group>
      ) : (
        <Text style={settingsStyles.empty}>Nothing archived.</Text>
      )}
    </>
  );
}
const styles = StyleSheet.create({
  head: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12, minHeight: 32, paddingRight: 4 },
});
