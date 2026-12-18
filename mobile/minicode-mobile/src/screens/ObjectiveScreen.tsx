import { useEffect, useRef, useState } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { normalizeObjective, objectivesLimitError } from '@minicode/core';
import type { ThemeTokens } from '@minicode/theme';
import { useClient } from '../app/ClientContext';
import { errorMessage, retained, type Routes } from '../app/types';
import { OperationView } from '../chat/OperationView';
import { operationKey, unresolved } from '../data/commands';
import { acquireSession, retrySession, useSessionSelector } from '../data/sessionStore';
import { useConnection } from '../data/machines';
import { font, space } from '../theme/type';
import { useStyles } from '../theme/ThemeProvider';
import { DoneBar, useDoneBarHeight } from '../ui/DoneBar';
import { MarkdownInput } from '../ui/MarkdownInput';
import { PageHeader, useScreenInsets } from '../ui/PageHeader';
import { LoadingState } from '../ui/LoadingState';
import { StateView } from '../ui/StateView';
import { TextButton } from '../ui/TextButton';


export function ObjectiveScreen({ route, navigation }: NativeStackScreenProps<Routes, 'Objective'>) {
  const { params } = route;
  const { machine } = params;
  const sessionId = 'sessionId' in params ? params.sessionId : undefined;
  const objectiveId = 'sessionId' in params ? params.objectiveId : undefined;
  const draft = 'draft' in params ? params.draft : undefined;
  const index = 'draft' in params ? params.index : undefined;
  const editing = objectiveId !== undefined || index !== undefined;
  const { client, snapshot } = useClient();
  const online = useConnection(machine)?.status.kind === 'open';
  useEffect(() => sessionId ? acquireSession(machine, sessionId) : undefined, [machine, sessionId]);
  const state = useSessionSelector(machine, sessionId ?? '', value => value);
  const session = retained(state);
  const texts = draft !== undefined ? snapshot.drafts.get(draft)?.objectives ?? [] : session?.objectives?.map(item => item.text) ?? [];
  const at = objectiveId !== undefined ? (session?.objectives ?? []).findIndex(item => item.id === objectiveId) : index ?? -1;
  const existing = editing && at >= 0 ? texts[at] : undefined;
  const [edit, setEdit] = useState<string>();
  const text = edit ?? existing ?? '';
  const normalized = normalizeObjective(text);
  const validation = normalized ? objectivesLimitError(editing ? texts.map((item, i) => i === at ? text : item) : [...texts, text]) : null;
  const title = editing ? 'Edit objective' : 'New objective';
  const key = operationKey(machine, `objective:${sessionId ?? draft ?? ''}:${objectiveId ?? 'new'}`);
  const busy = unresolved(snapshot.operations.get(key));
  const writing = useRef(false);
  const [error, setError] = useState<string>();
  const allowed = !session?.session.inboxAsk;
  const ready = sessionId === undefined || state.kind === 'ready';
  const missing = ready && editing && existing === undefined;
  const loading = allowed && !ready && state.kind !== 'error';
  const canSave = online && allowed && ready && !missing && !busy && !!normalized && !validation;
  const styles = useStyles(makeStyles);
  const { top } = useScreenInsets();
  const doneHeight = useDoneBarHeight();

  function finished() {
    client.clearAccepted(key);
    if (navigation.isFocused()) navigation.goBack();
  }
  async function save() {
    if (!canSave || writing.current) return;
    writing.current = true;
    setError(undefined);
    try {
      if (draft !== undefined) {
        const current = client.getSnapshot().drafts.get(draft)?.objectives ?? [];
        client.setObjectives(draft, index === undefined ? [...current, normalized] : current.map((item, i) => i === index ? normalized : item));
        finished();
      } else if (existing !== undefined && normalized === existing) finished();
      else {
        const receipt = objectiveId
          ? await client.execute(key, 'sessions.updateObjective', { sessionId: sessionId ?? '', objectiveId, text: normalized }, { machine })
          : await client.execute(key, 'sessions.addObjective', { sessionId: sessionId ?? '', text: normalized }, { machine });
        if (receipt) finished();
      }
    } catch (reason) {
      setError(errorMessage(reason));
    } finally { writing.current = false; }
  }
  async function remove() {
    if (!online || !allowed || existing === undefined || busy || writing.current) return;
    if (draft !== undefined) {
      client.setObjectives(draft, (client.getSnapshot().drafts.get(draft)?.objectives ?? []).filter((_item, i) => i !== index));
      finished();
      return;
    }
    if (sessionId === undefined || objectiveId === undefined) return;
    writing.current = true;
    try {
      const receipt = await client.execute(key, 'sessions.removeObjective', { sessionId, objectiveId }, { machine });
      if (receipt) finished();
    } finally { writing.current = false; }
  }

  return <View style={styles.page}>
    <ScrollView automaticallyAdjustKeyboardInsets keyboardShouldPersistTaps="handled" keyboardDismissMode="interactive"
      contentContainerStyle={[styles.content, loading && styles.still, { paddingTop: top, paddingBottom: doneHeight + space.lg }]}>
      <OperationView operationKey={key} onAccepted={finished} />
      {!allowed ? <StateView message="Objectives are unavailable on this session" />
        : !ready ? state.kind === 'error'
          ? <StateView message={state.message} onRetry={sessionId ? () => retrySession(machine, sessionId) : undefined} />
          : <LoadingState label="Loading objective" />
          : missing ? <StateView message="Objective not found" />
            : <>
              {(validation || error) && <Text accessibilityRole="alert" selectable style={styles.error}>{validation ?? error}</Text>}
              <MarkdownInput accessibilityLabel="Objective" editable={!busy} value={text} onChangeText={value => { setEdit(value); setError(undefined); }} />
            </>}
    </ScrollView>
    <PageHeader title={title} trailing={editing ? <TextButton label="Delete" tone="danger" disabled={!online || !allowed || !ready || missing || busy} onPress={() => { void remove(); }} /> : undefined} />
    {allowed && ready && !missing && <DoneBar disabled={!canSave} onPress={() => { void save(); }} />}
  </View>;
}

const makeStyles = (theme: ThemeTokens) => StyleSheet.create({
  page: { flex: 1, backgroundColor: theme.bg },
  content: { paddingHorizontal: space.md, gap: space.sm },
  still: { flexGrow: 1 },
  error: { color: theme.failed, fontSize: font.meta },
});
