import { act, render } from "@testing-library/react-native";
import { createMockMinibot, SHAPES } from "@minicode/minibot/demo";
import { MinibotProvider } from "@minicode/minibot/demoReact";
import { Face } from "./Face";
import { processColor } from "react-native";
test("M13: changing Mini to star changes its path and retains its color", async () => {
  const source = createMockMinibot({ scenario: "needs-you" });
  const ui = await render(
    <MinibotProvider source={source}>
      <Face size={36} />
    </MinibotProvider>,
  );
  await act(async () =>
    source.dispatch({ type: "mini", patch: { shape: "star" } }),
  );
  const path = ui.getByTestId("mini-shape");
  expect(path.props.d).toBe(SHAPES.find((s) => s.id === "star")!.d);
  expect(path.props.fill).toEqual({
    type: 0,
    payload: processColor("#3EF0B1"),
  });
  source.dispose();
});
