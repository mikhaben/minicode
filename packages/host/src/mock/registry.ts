import { machinesDomain } from "./domains/machines";
import { environmentsDomain } from "./domains/environments";
import { lifecycleDomain } from "./domains/lifecycle";
import { backendDomain } from "./domains/backend";
import { permissionsDomain } from "./domains/permissions";
import { monitorDomain } from "./domains/monitor";
import { settingsDomain } from "./domains/settings";
import { accountsDomain } from "./domains/accounts";
import { usageDomain } from "./domains/usage";
import { providersDomain } from "./domains/providers";
import { notesDomain } from "./domains/notes";
import { skillsDomain } from "./domains/skills";
import { pluginsDomain } from "./domains/plugins";
import { mcpDomain } from "./domains/mcp";
import { filesDomain } from "./domains/files";
import { gitDomain } from "./domains/git";
import { textRunsDomain } from "./domains/textRuns";
import { projectsDomain } from "./domains/projects";
import { sessionsDomain } from "./domains/sessions";
import { foldersDomain } from "./domains/folders";
import { pinsDomain } from "./domains/pins";
import { blobsDomain } from "./domains/blobs";
import { documentsDomain } from "./domains/documents";
import { searchDomain } from "./domains/search";
import { modelsDomain } from "./domains/models";
import { commandsDomain } from "./domains/commands";
import { inboxDomain } from "./domains/inbox";
import { presentationDomain } from "./domains/presentation";
import { terminalsDomain } from "./domains/terminals";
import { checkpointsDomain } from "./domains/checkpoints";
import { worktreesDomain } from "./domains/worktrees";
import { automationsDomain } from "./domains/automations";
import { notificationsDomain } from "./domains/notifications";
import { pushDomain } from "./domains/push";
import { agentsDomain } from "./domains/agents";
import { artifactsDomain } from "./domains/artifacts";
import { sessionFilesDomain } from "./domains/sessionFiles";
import { objectivesDomain } from "./domains/objectives";
import { sessionNotesDomain } from "./domains/sessionNotes";
import { minibotDomain } from "./domains/minibot";
import type { TopicName, WebviewMethodName } from "@minicode/protocol";
import type { MethodHandler, MockDomain, MockSlices, TopicHandler } from "./state";
import type { ScenarioName } from "./scenario";
import { localWorld, type FixtureWorld } from "./worldDescriptor";

// Client responses use onClientRequest in-process, not the connector's wire method.
type MockMethodName = Exclude<WebviewMethodName, "client.respond">;
// Client requests use onClientRequest in-process, not the connector's wire topic.
type MockTopicName = Exclude<TopicName, "client.requests">;

export const domains: MockDomain[] = [backendDomain, permissionsDomain, monitorDomain, machinesDomain, environmentsDomain, lifecycleDomain, settingsDomain, accountsDomain, usageDomain, providersDomain, notesDomain, skillsDomain, pluginsDomain, mcpDomain, filesDomain, gitDomain, textRunsDomain, searchDomain, projectsDomain, sessionsDomain, foldersDomain, pinsDomain, blobsDomain, documentsDomain, modelsDomain, commandsDomain, inboxDomain, presentationDomain, terminalsDomain, checkpointsDomain, worktreesDomain, automationsDomain, notificationsDomain, pushDomain, agentsDomain, artifactsDomain, sessionFilesDomain, objectivesDomain, sessionNotesDomain, minibotDomain];
export function createSlices(scenario: ScenarioName, workspace?: string, world: FixtureWorld = localWorld(scenario)): MockSlices {
  return Object.assign({}, ...domains.map((domain) => domain.createSlice(scenario, workspace, world))) as MockSlices;
}
export function methodHandlers(): MockDomain["methods"] {
  const methods = {
    ...backendDomain.methods, ...permissionsDomain.methods, ...machinesDomain.methods, ...environmentsDomain.methods,
    ...lifecycleDomain.methods, ...settingsDomain.methods, ...accountsDomain.methods,
    ...usageDomain.methods, ...providersDomain.methods, ...notesDomain.methods,
    ...skillsDomain.methods, ...mcpDomain.methods, ...filesDomain.methods,
    ...pluginsDomain.methods,
    ...gitDomain.methods, ...textRunsDomain.methods, ...searchDomain.methods,
    ...projectsDomain.methods, ...sessionsDomain.methods, ...foldersDomain.methods, ...pinsDomain.methods,
    ...blobsDomain.methods, ...documentsDomain.methods, ...modelsDomain.methods,
    ...commandsDomain.methods, ...inboxDomain.methods, ...presentationDomain.methods,
    ...terminalsDomain.methods, ...checkpointsDomain.methods, ...worktreesDomain.methods,
    ...automationsDomain.methods, ...notificationsDomain.methods, ...pushDomain.methods, ...agentsDomain.methods,
    ...artifactsDomain.methods, ...sessionFilesDomain.methods, ...objectivesDomain.methods, ...sessionNotesDomain.methods, ...minibotDomain.methods,
  } satisfies { [M in MockMethodName]: MethodHandler<M> };
  return Object.assign(methods, ...domains.map(domain => domain.methods));
}
export function topicHandlers(): MockDomain["topics"] {
  const topics = {
    ...monitorDomain.topics,
    ...backendDomain.topics, ...permissionsDomain.topics, ...machinesDomain.topics, ...environmentsDomain.topics,
    ...lifecycleDomain.topics, ...settingsDomain.topics, ...accountsDomain.topics,
    ...usageDomain.topics, ...providersDomain.topics, ...notesDomain.topics,
    ...skillsDomain.topics, ...mcpDomain.topics, ...filesDomain.topics,
    ...gitDomain.topics, ...textRunsDomain.topics, ...searchDomain.topics,
    ...projectsDomain.topics, ...sessionsDomain.topics, ...foldersDomain.topics, ...pinsDomain.topics,
    ...blobsDomain.topics, ...documentsDomain.topics, ...modelsDomain.topics,
    ...commandsDomain.topics, ...inboxDomain.topics, ...presentationDomain.topics,
    ...terminalsDomain.topics, ...checkpointsDomain.topics, ...worktreesDomain.topics,
    ...automationsDomain.topics, ...notificationsDomain.topics, ...agentsDomain.topics,
    ...artifactsDomain.topics, ...sessionFilesDomain.topics, ...sessionNotesDomain.topics, ...minibotDomain.topics,
  } satisfies { [T in MockTopicName]: TopicHandler<T> };
  return Object.assign(topics, ...domains.map(domain => domain.topics));
}
