import { expect, open, test } from "nsh/test";

test("starts disconnected and provides gallery and transfer controls", async () => {
  const app = await open("./App.tsx", { platform: "android", height: 940, width: 440 });
  expect(app.texts()).toContain("Saved cameras");
  expect(app.texts()).toContain("No cameras saved");
  for (const [tab, text] of [
    ["Nearby", "Scan Bluetooth"], ["Remote", "Connect a camera first"],
    ["Card", "Choose camera"], ["Library", "Search names and metadata"],
    ["Tasks", "Camera downloads"], ["Settings", "Storage and transfers"],
  ]) {
    await app.press("text:" + tab);
    expect(app.texts()).toContain(text);
  }
  expect(app.texts()).not.toContain("Take photo");
});

test("private sync exposes storage choices and the linked editing notice", async () => {
  const app = await open("./App.tsx", { platform: "android" });
  await app.press("text:Cloud sync");
  expect(app.texts()).toContain("Folder availability");
  expect(app.texts()).toContain("Same-name RAW and JPEG in one folder share ratings, labels and adjustments. Editing either changes both.");
  await app.press("text:Connect storage");
  expect(app.texts()).toContain("Private Git · HTTPS");
  expect(app.texts()).toContain("S3");
  expect(app.texts()).toContain("WebDAV");
});
