/** expo-task-manager and expo-background-task without iOS: what a test defined and registered. */
export const backgroundTasks = {
  defined: new Map<string, () => unknown>(),
  registered: new Map<string, { minimumInterval?: number }>(),
  status: 2,
  reset() { backgroundTasks.registered.clear(); backgroundTasks.status = 2; },
};
export const expoTaskManagerModule = {
  defineTask: (name: string, task: () => unknown) => { backgroundTasks.defined.set(name, task); },
};
export const expoBackgroundTaskModule = {
  BackgroundTaskResult: { Success: 1, Failed: 2 },
  BackgroundTaskStatus: { Restricted: 1, Available: 2 },
  getStatusAsync: async () => backgroundTasks.status,
  registerTaskAsync: async (name: string, options: { minimumInterval?: number } = {}) => { backgroundTasks.registered.set(name, options); },
};
