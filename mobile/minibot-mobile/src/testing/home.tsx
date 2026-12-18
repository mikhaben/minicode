import { act, render } from "@testing-library/react-native";
import { createMockMinibot, type Scenario } from "@minicode/minibot/demo";
import { manualScheduler } from "@minicode/minibot/testing";
import { Root } from "../app/Root";
import { appSource } from "../demo/source";
import { navigation } from "../app/navigation";
afterAll(() => appSource.dispose());
export async function home(scenario: Scenario = "needs-you") {
  const scheduler = manualScheduler();
  const source = createMockMinibot({ scenario, scheduler });
  const ui = await render(<Root source={source} />);
  return {
    ...ui,
    source,
    navigation,
    advance: async (ms: number) => {
      await act(async () => scheduler.advance(ms));
    },
  };
}
