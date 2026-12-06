import { expect, open, test } from "nsh/test";

test("pairs the mock and shows the put handle", async () => {
  const app = await open("./App.tsx", { platform: "android" });
  expect(app.texts()).toContain("Camera list");
  expect(app.texts()).toContain("4");
  expect(app.texts()).toContain("protected");
  expect(app.texts()).toContain("one.jpg");
  expect(app.texts()).toContain("two.jpg");
  expect(app.texts()).toContain("No camera is paired.");
  expect(app.texts()).not.toContain("Handle(1)");
  expect(app.texts()).not.toContain("1/125");
  expect(app.texts()).not.toContain("2.8");
  expect(app.texts()).not.toContain("Daylight");
  expect(app.texts()).not.toContain("MF");
  expect(app.texts()).not.toContain("10s");

  await app.press("text:Pair");
  await app.waitFor("text:mock");
  expect(app.texts()).toContain("mock");
  expect(app.texts()).toContain("3");
  expect(app.texts()).toContain("+5");
  expect(app.texts()).toContain("3200");
  expect(app.texts()).toContain("1/125");
  expect(app.texts()).toContain("2.8");
  expect(app.texts()).toContain("Daylight");
  expect(app.texts()).toContain("MF");
  expect(app.texts()).toContain("10s");
  expect(app.texts()).toContain("protected");
  expect(app.texts()).not.toContain("No camera is paired.");
  expect(app.texts()).not.toContain("Handle(1)");

  await app.press("text:Shutter");
  await app.waitFor("text:Handle(1)");
  expect(app.texts()).toContain("Handle(1)");
  expect(app.texts()).toContain("3");
  expect(app.texts()).toContain("+5");
  expect(app.texts()).toContain("3200");
  expect(app.texts()).toContain("1/125");
  expect(app.texts()).toContain("2.8");
  expect(app.texts()).toContain("Daylight");
  expect(app.texts()).toContain("MF");
  expect(app.texts()).toContain("10s");
  expect(app.texts()).toContain("protected");
  expect(app.texts()).toContain("one.jpg");
  expect(app.texts()).toContain("two.jpg");
});
