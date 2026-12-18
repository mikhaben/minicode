/** What the app wrote to the widgets' App Group in a test, by key, and how many widget reloads it asked for. */
export const widgetStorage = { values: new Map<string, string>(), reloads: 0 };

class FakeExtensionStorage {
  set(key: string, value: string) { widgetStorage.values.set(key, value); }
  get(key: string) { return widgetStorage.values.get(key) ?? null; }
  remove(key: string) { widgetStorage.values.delete(key); }
  static reloadWidget() { widgetStorage.reloads++; }
}
export const appleTargetsModule = { ExtensionStorage: FakeExtensionStorage };
