import { exifCaption, exifField, exifGroups } from "sync-panel";
import { expect, open, test } from "nsh/test";

test("starts disconnected and provides gallery and transfer controls", async () => {
  const app = await open("./App.tsx", { platform: "android", height: 940, width: 440 });
  expect(app.texts()).toContain("Saved cameras");
  expect(app.texts()).toContain("No cameras saved");
  for (const [tab, text] of [
    ["Nearby", "Scan Bluetooth"], ["Nearby","Refresh USB"], ["Remote", "Connect a camera first"],
    ["Card", "Choose camera"], ["Cloud","Open Cloud sync to connect a library or check the latest sync."], ["Library", "Search names and metadata"],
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

test("switches the app and the private library together", async () => {
  const app = await open("./App.tsx", {height: 960, width: 1280, platform:"android"});
  await app.press("text:Settings");
  expect(app.texts()).toContain("Signed updates");
  await app.press("text:中文");
  expect(app.texts()).toContain("保存设置");
  expect(app.texts()).toContain("云同步");
  await app.press("text:日本語");
  expect(app.texts()).toContain("設定を保存");
  await app.press("text:クラウド同期");
  expect(app.texts()).toContain("フォルダの同期設定");
  await app.press("text:ライブラリに戻る");
  await app.press("text:English");
  expect(app.texts()).toContain("Settings");
});

test("inspect and clear a private diagnostic snapshot without connecting", async () => {
  const app=await open("./App.tsx",{height:960,width:960,platform:"android"});
  await app.press("text:Privacy");
  expect(app.texts()).toContain("Data and privacy · v1");
  expect(app.texts()).toContain("Local diagnostics");
  await app.press("text:Clear report");
  expect(app.texts()).toContain("Save report");
  await app.press("text:Back");
  expect(app.texts()).toContain("Settings");
});

test("delivery targets are opt-in and distinguish resumable from single-object upload", async () => {
  const app=await open("./App.tsx",{height:1080,width:1240,platform:"android"});
  await app.press("text:Tasks");
  expect(app.texts()).toContain("Upload originals");
  await app.press("text:Upload originals");
  expect(app.texts()).toContain("Presigned PUT");
  await app.press("text:Resumable · tus");
  expect(app.texts()).toContain("HTTPS collection URL");
  expect(app.texts()).not.toContain("Start upload");
  await app.press("text:SFTP");
  expect(app.texts()).toContain("Read host fingerprint");
  expect(app.texts()).not.toContain("Password");
  await app.press("text:Explicit FTPS");
  expect(app.texts()).toContain("Use unique names");
});

test("dark appearance, named controls and a device-local contrast preference",async()=>{
  const app=await open("./App.tsx",{platform:"android",colorScheme:"dark",width:360,height:840});
  const cloud="role:button[Cloud sync]";
  const start=app.viewStyle(cloud)?.backgroundColor;
  expect(start).toBe("#8ce3ccff");
  await app.press("role:button[Settings]");
  await app.press("role:button[Light theme]");
  expect(app.viewStyle(cloud)?.backgroundColor).toBe("#086a61ff");
  await app.press("role:button[Dark theme]");
  expect(app.viewStyle(cloud)?.backgroundColor).toBe(start);
  await app.press("role:button[System theme]");
  await app.press("role:button[High contrast]");
  expect(app.viewStyle(cloud)?.backgroundColor).toBe("#ffffffff");
  await app.press("role:button[High contrast]");
  expect(app.viewStyle(cloud)?.backgroundColor).toBe(start);
});

test("EXIF panels use the edited location and never fall back to suppressed GPS tags",()=>{
  const photo={exif:{gpsLatitude:"51",coordinates:"raw",heading:5,camera:"Model A",iso:200},location:null};
  expect(exifField(photo,"camera")).toBe("Model A");
  expect(exifCaption("whiteBalance")).toBe("White balance");
  expect(exifField(photo,"iso")).toBe("200");
  for(const key of [...exifGroups.Location,"gpsLatitude","coordinates"])expect(exifField(photo,key)).toBe("");
  const edited={...photo,location:{gps:"-1234567,5555555",heading:0}};
  expect(exifField(edited,"gps")).toBe("-1.234567°, 5.555555°");
  expect(exifField(edited,"heading")).toBe("0.0°");
});
