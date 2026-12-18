import { useState } from "react";
import { Text, View, StyleSheet } from "react-native";
import { useMinibot, useDispatch } from "@minicode/minibot/demoReact";
import {
  Group,
  Row,
  Toggle,
  Field,
  IconButton,
  settingsStyles,
} from "../controls";
import { Button } from "../../ui/Button";
import { Face } from "../../ui/Face";
import { Icon } from "../../ui/Icon";
import { modals } from "../../modals/modals";
import { colors, themed } from "../../theme/tokens";
import { type } from "../../theme/type";
export function Memory() {
  const memory = useMinibot((s) => s.memory);
  const name = useMinibot((s) => s.mini.name);
  const dispatch = useDispatch();
  const [search, setSearch] = useState("");
  const count = memory.groups.reduce((n, g) => n + g.items.length, 0);
  const groups = memory.groups
    .map((g) => ({
      ...g,
      items: g.items.filter((i) =>
        i.text.toLowerCase().includes(search.toLowerCase()),
      ),
    }))
    .filter((g) => g.items.length);
  async function add() {
    const text = await modals.open("edit-text", {
      title: "Add to memory",
      value: "",
      placeholder: `Something ${name} should remember`,
      yes: "Save",
    });
    if (text !== undefined) dispatch({ type: "memory-add", text });
  }
  return (
    <>
      <Group>
        <Toggle
          title="Learn from our chats"
          icon="brain"
          value={memory.learn}
          onChange={(on) => dispatch({ type: "memory-learn", on })}
        />
      </Group>
      {memory.suggestion ? (
        <View style={styles.suggest}>
          <View style={styles.label}>
            <Icon name="sparkles" size={16} color={colors.accent} />
            <Text style={styles.suggestLabel}>{name} wants to remember</Text>
          </View>
          <Text style={styles.suggestion}>{memory.suggestion.text}</Text>
          <Text style={type.meta}>{memory.suggestion.source}</Text>
          <View style={styles.buttons}>
            <Button
              label="Remember"
              onPress={() => dispatch({ type: "suggestion", keep: true })}
            />
            <Button
              label="Not this"
              variant="ghost"
              onPress={() => dispatch({ type: "suggestion", keep: false })}
            />
          </View>
        </View>
      ) : null}
      {count ? (
        <>
          <View style={styles.tools}>
            <View style={styles.search}>
              <Icon name="search" size={16} />
              <Field
                accessibilityLabel="Search memory"
                placeholder="Search"
                value={search}
                onChangeText={setSearch}
              />
            </View>
            <Button
              label="Add"
              variant="quiet"
              onPress={() => {
                void add();
              }}
            />
          </View>
          {groups.map((g) => (
            <Group key={g.name} title={g.name}>
              {g.items.map((item) => (
                <Row
                  key={item.id}
                  title={item.text}
                  sub={item.source}
                  end={
                    <View style={styles.buttons}>
                      <IconButton
                        label={"Edit " + item.text}
                        icon="pencil"
                        onPress={async () => {
                          const text = await modals.open("edit-text", {
                            title: "Edit memory",
                            value: item.text,
                            placeholder: `Something ${name} should remember`,
                            yes: "Save",
                          });
                          if (text !== undefined)
                            dispatch({
                              type: "memory-edit",
                              id: item.id,
                              text,
                            });
                        }}
                      />
                      <IconButton
                        label={"Forget " + item.text}
                        icon="x"
                        onPress={async () => {
                          if (
                            await modals.open("confirm", {
                              title: "Forget this?",
                              body: item.text,
                              yes: "Forget",
                              danger: true,
                            })
                          )
                            dispatch({ type: "memory-forget", id: item.id });
                        }}
                      />
                    </View>
                  }
                />
              ))}
            </Group>
          ))}
          {!groups.length ? (
            <Text style={settingsStyles.empty}>Nothing matches.</Text>
          ) : null}
          <View style={settingsStyles.actions}>
            <Button
              label="Forget everything"
              variant="danger"
              onPress={async () => {
                if (
                  await modals.open("confirm", {
                    title: "Forget everything?",
                    body:
                      name + " forgets all " +
                      count +
                      " things it remembers. Your chats stay.",
                    yes: "Forget everything",
                    danger: true,
                  })
                )
                  dispatch({ type: "memory-forget-all" });
              }}
            />
          </View>
        </>
      ) : (
        <View style={styles.empty}>
          <Face size={56} />
          <Text style={styles.emptyText}>
            {
              `${name} doesn't remember anything yet. It learns as you talk, or you can add things yourself.`
            }
          </Text>
          <Button
            label="Add"
            variant="quiet"
            onPress={() => {
              void add();
            }}
          />
        </View>
      )}
    </>
  );
}
const styles = themed(() => StyleSheet.create({
  suggest: {
    gap: 6,
    paddingTop: 18,
    paddingHorizontal: 18,
    paddingBottom: 16,
    borderRadius: 26,
    backgroundColor: `${colors.accent}1F`,
    borderWidth: 1.5,
    borderColor: `${colors.accent}61`,
  },
  label: { flexDirection: "row", gap: 7, alignItems: "center" },
  suggestLabel: { ...type.label, fontSize: 13, color: colors.accent },
  suggestion: { ...type.label, fontSize: 17, letterSpacing: -0.17 },
  buttons: { flexDirection: "row", gap: 8, alignItems: "center" },
  tools: { flexDirection: "row", gap: 8 },
  search: {
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    height: 50,
    paddingHorizontal: 18,
    borderRadius: 999,
    backgroundColor: colors.surface,
  },
  empty: {
    alignItems: "center",
    gap: 14,
    paddingVertical: 40,
    paddingHorizontal: 30,
    borderRadius: 30,
    backgroundColor: colors.surface,
  },
  emptyText: { ...type.body, color: colors.ink2, textAlign: "center" },
}));
