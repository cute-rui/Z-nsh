import { expect, open, test } from "nsh/test";

test("shows folders, grid, and edit", async () => {
  const app = await open("./App.tsx", {
    height: 960,
    platform: "linux",
    width: 1200,
  });
  expect(app.windowIds()).toContain("main");
  expect(app.texts()).toContain("Folders");
  expect(app.texts()).toContain("Grid");
  expect(app.texts()).toContain("Edit");
  expect(app.texts()).toContain("162");
  expect(app.texts()).toContain("4");
  expect(app.texts()).toContain("standard");
  expect(app.texts()).toContain("Dawn");
  expect(app.texts()).toContain("Ada");
  expect(app.texts()).toContain("Harbor");
  expect(app.texts()).toContain("CC-BY");
  expect(app.texts()).toContain("bird");
  expect(app.texts()).toContain("protected");
  expect(app.texts()).toContain("9");
  expect(app.texts()).toContain("1710000000");
  expect(app.texts()).toContain("37774900,-122419400");
  expect(app.texts()).toContain("10,20,30,40,0");
  expect(app.texts()).toContain('{"exposure":1.0}');
  expect(app.texts()).toContain("one.jpg");
  expect(app.texts()).toContain("two.jpg");
  expect(app.texts()).toContain("40");
  expect(app.texts()).toContain("4096");
  expect(app.texts()).toContain("2");
  expect(app.texts()).toContain("1500");
  expect(app.texts()).toContain("NETWORK");
  expect(app.texts()).toContain("4096,2,1500,NETWORK");
  expect(app.texts()).toContain("1/125");
  expect(app.texts()).toContain("2.8");
  expect(app.texts()).toContain("Daylight");
  expect(app.texts()).toContain("MF");
  expect(app.texts()).toContain("3200");
  expect(app.texts()).toContain("a+3 g-2");
  expect(app.texts()).toContain("250,750");
  expect(app.texts()).toContain("+5");
  expect(app.texts()).toContain("flash+1");
  expect(app.texts()).toContain("12s");
  expect(app.texts()).toContain("10s");
  expect(app.texts()).toContain("every 2s");
  expect(app.texts()).toContain("cap 24");
  expect(app.texts()).toContain("recording");
  expect(app.texts()).toContain("running");
  expect(app.texts()).toContain("frames 1");
});

test("private sync exposes storage choices and the linked editing notice", async () => {
  const app = await open("./App.tsx", { platform: "linux" });
  await app.press("text:Cloud sync");
  expect(app.texts()).toContain("Folder availability");
  expect(app.texts()).toContain("Same-name RAW and JPEG in one folder share ratings, labels and adjustments. Editing either changes both.");
  await app.press("text:Connect storage");
  expect(app.texts()).toContain("Private Git · HTTPS");
  expect(app.texts()).toContain("S3");
  expect(app.texts()).toContain("WebDAV");
});
