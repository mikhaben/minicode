import { minibotNameProblem } from ".";

test("MiniBot names use the daemon's 64 Unicode scalar limit after trimming", () => {
  expect(minibotNameProblem("😀".repeat(64))).toBeUndefined();
  expect(minibotNameProblem(` \uFEFF${"😀".repeat(64)}\uFEFF `)).toBeUndefined();
  expect(minibotNameProblem("😀".repeat(65))).toBe("The MiniBot name is too long: minibot_name_chars=64, asked for 65");
  expect(minibotNameProblem("a\u0301".repeat(33))).toBe("The MiniBot name is too long: minibot_name_chars=64, asked for 66");
});
