import { expect, open, test } from "nsh/test";

test("shows the empty camera list", async () => {
  const app = await open("./App.tsx", { platform: "android" });
  expect(app.texts()).toContain("Camera list");
  expect(app.texts()).toContain("No camera is paired.");
});
