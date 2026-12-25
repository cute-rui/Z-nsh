import { timecode, scrub } from "./VideoTime";
import { language, libraryMessage, mergePack, parsePack } from "sync-panel";
import { fitsGpu,cellLayout,limitShift,shiftForScale } from "sync-panel";
import { dimensions,stroke } from "./Develop";
import { reveal, gain } from "./Show";
import { bindings } from "./Shortcuts";
import { expect, open, test } from "nsh/test";

test("starts empty and exposes library workflows", async () => {
  const app = await open("./App.tsx", { height: 960, platform: "linux", width: 1280 });
  expect(app.windowIds()).toContain("main");
  for (const label of ["Folders", "Browse…", "Grid", "Edit", "0 files   ·   0 selected", "Your photo library"]) {
    expect(app.texts()).toContain(label);
  }
  await app.press("text:Open");
  expect(app.texts()).toContain("Enter an absolute folder path");
  for (const [tab, label] of [["Search", "Minimum rating"], ["Import", "Start import"],
    ["Tools","Review launch"], ["Cache", "Clear folder previews"], ["Export", "Export selection"], ["Tasks", "No export tasks"],
    ["Print", "Print layout"], ["Video", "Video tools"], ["Show", "Slideshow"]]) {
    await app.press("text:" + tab);
    expect(app.texts()).toContain(label);
    if(tab==="Tools")expect(app.texts()).toContain("Review plug-in");
    if(tab==="Video") expect(app.texts()).toContain("Installed FFprobe · absolute path");
    if(tab==="Import"){
      await app.press("text:Import from a Wi-Fi camera");
      expect(app.texts()).toContain("Find on Wi-Fi");
      await app.press("text:Connect camera");
      expect(app.texts()).toContain("Open a library first");
    }
  }
  for (const label of ["Standard","Dissolve","Wipe","Random","Soundtrack","Tide","Morning","Custom"]){
    expect(app.texts()).toContain(label);
  }
  await app.press("text:Custom");
  expect(app.texts()).toContain("Audio path inside the library");
});

test("private sync exposes storage choices and the linked editing notice", async () => {
  const app = await open("./App.tsx", { platform: "linux" });
  await app.press("text:Cloud sync");
  expect(app.texts()).toContain("Folder availability");
  expect(app.texts()).toContain("Same-name RAW and JPEG in one folder share ratings, labels and adjustments. Editing either changes both.");
  for (const hidden of ["Disconnect storage","Purge after 30 days","On demand"]) {
    expect(app.texts()).not.toContain(hidden);
  }
  await app.press("text:Connect storage");
  expect(app.texts()).toContain("Private Git · HTTPS");
  expect(app.texts()).toContain("S3");
  expect(app.texts()).toContain("WebDAV");
});

test("private sync forgets the displayed library only after confirmation", async () => {
  const app = await open("./tests/PrivateLibrary.tsx", { platform:"linux" });
  await app.press("text:Cloud sync");
  for (const active of ["Sync now","On demand","Cloud only · Port.NEF","Move to trash"]) {
    expect(app.texts()).toContain(active);
  }
  await app.press("text:Disconnect storage");
  expect(app.texts()).toContain("Remove saved credentials");
  await app.press("text:Cancel");
  expect(app.texts()).not.toContain("Remove saved credentials");
  expect(app.texts()).toContain("Cloud only · Port.NEF");
  await app.press("text:Disconnect storage");
  await app.press("text:Remove saved credentials");
  for (const removed of ["Cloud only · Port.NEF","Disconnect storage","Move to trash","On demand"]) {
    expect(app.texts()).not.toContain(removed);
  }
  expect(app.texts()).toContain("Connect storage");
});

test("shortcut editor loads the full default map and rejects a collision", async () => {
  const app = await open("./App.tsx", {height: 960, width: 1280, platform:"linux"});
  await app.press("text:Settings");
  expect(app.texts()).toContain("Signed updates");
  expect(app.texts()).toContain("Library preferences");
  expect(app.texts()).toContain("Next photo   arrowright");
  const count = app.texts().find(text=>/^\d+ shortcuts$/.test(text));
  expect(Number(count?.split(" ")[0]) >= 120).toBe(true);
  await app.press("text:Defaults");
  expect(app.texts()).toContain("Decrease lens.ca   alt+j");
  expect(app.texts()).toContain("Increase lens.ca   alt+shift+j");
  expect(app.texts()).not.toContain("Error: Use a key with optional Ctrl, Alt and Shift");
  const commands = [{ action:"Next photo", key:"arrowright", run:() => {} },
    { action:"Previous photo", key:"arrowleft", run:() => {} }];
  let rejected = false;
  try { bindings(commands, {"Next photo":"ArrowLeft"}); } catch { rejected = true; }
  expect(rejected).toBe(true);
  expect(bindings(commands, {"Next photo":"shift+ctrl+N"}).get("ctrl+shift+n")?.action).toBe("Next photo");
});

test("switches the app and the private library together", async () => {
  const app = await open("./App.tsx", {height: 960, width: 1280, platform:"linux"});
  await app.press("text:Settings");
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
  const app=await open("./App.tsx",{height:960,width:960,platform:"linux"});
  await app.press("text:Privacy");
  expect(app.texts()).toContain("Data and privacy · v1");
  expect(app.texts()).toContain("Local diagnostics");
  await app.press("text:Clear report");
  expect(app.texts()).toContain("Save report");
  await app.press("text:Back");
  expect(app.texts()).toContain("Settings");
});

test("delivery targets are opt-in and distinguish resumable from single-object upload", async () => {
  const app=await open("./App.tsx",{height:1080,width:1240,platform:"linux"});
  await app.press("text:Tasks");
  expect(app.texts()).toContain("Library tasks");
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

test("image and pointer geometry use the same scale in fit and pixel views", async () => {
  const frame={width:6000,height:4000,src:""};
  const [w,h]=dimensions(frame,"Fit",300);
  expect(w).toBe(300);
  expect(h).toBe(200);
  expect(dimensions(frame,"200%",300)[0]).toBe(12000);
  const mark=stroke("gradient",[[0.25,0.5],[0.75,0.5]],w,h,0.1,0.5,0.75);
  expect(mark.geometry.x).toBe(0.25);
  expect(mark.geometry.radius).toBe(0.75);
  expect(mark.geometry.dx).toBe(1);
  expect(mark.geometry.dy).toBe(0);
  const next=stroke("gradient",[[0.25,0.5],[0.75,0.5]],6000,4000,0.1,0.5,0.75);
  expect(next.geometry.radius).toBe(mark.geometry.radius);
});


test("two and four synchronized viewports clip at the same pixel", async()=>{
  expect(fitsGpu(2048,1024,2)).toBe(true);
  expect(fitsGpu(1280,2049,2)).toBe(false);
  expect(fitsGpu(0,0,1)).toBe(false);
  const zoomed=shiftForScale(24,90,2);
  expect(zoomed).toBe(-42);
  expect(shiftForScale(zoomed,90,0.5)).toBe(24);
  expect(cellLayout(2,{width:410,height:920}).height).toBe(460);
  expect(cellLayout(2,{width:1281,height:640}).width).toBe(640);
  const cell=cellLayout(4,{width:1281,height:769});
  expect(cell.width).toBe(640);
  expect(cell.height).toBe(384);
  expect(limitShift(1,480,cell.width)).toBe(0);
  expect(limitShift(400,1080,cell.width)).toBe(220);
  expect(limitShift(-400,1080,cell.width)).toBe(-220);
  expect(limitShift(24,1080,cell.width)).toBe(24);
});

test("the empty catalog has a map, location controls, credits and display selection",async()=>{
  const app=await open("./App.tsx",{height:960,width:1280,platform:"linux"});
  await app.press("text:Map");
  expect(app.texts()).toContain("Open a library first");
  await app.press("text:Info");
  expect(app.texts()).toContain("Remove heading");
  await app.press("text:Export");
  await app.press("text:Watermark");
  expect(app.texts()).toContain("Preview watermark");
  await app.press("text:PNG");
  expect(app.texts()).toContain("Library PNG path");
  await app.press("text:Show");
  expect(app.texts()).toContain("Current display");
});

test("show keeps the previous pixels underneath each transition and fades audio both ways",()=>{
  expect(reveal("Dissolve",0).opacity).toBe(0);
  expect(reveal("Dissolve",325).opacity).toBe(0.5);
  expect(reveal("Dissolve",325).width).toBe(1);
  expect(reveal("Wipe",325).width).toBe(0.5);
  expect(reveal("Wipe",700).width).toBe(1);
  expect(reveal("Standard",0).opacity).toBe(1);
  expect(gain(0,1250,true)).toBe(0.55);
  expect(gain(0.3,2000,false)).toBe(0);
});

import { insertKnot, moveKnot, type Point } from "./CurveEditor";

test("curve gestures retain ordering, reject duplicates and stop at sixteen points",()=>{
  const initial:Point[]=[[0,0],[1,1]];
  const inserted=insertKnot(initial,[0.4,0.6]);
  expect(inserted[1][1]).toBe(0.6);
  expect(insertKnot(inserted,[0.4,0.9]).length).toBe(3);
  const dragged=moveKnot(inserted,1,1.2,-1);
  expect(dragged[1][0]<dragged[2][0]).toBe(true);
  expect(dragged[1][1]).toBe(0);
  expect(inserted[1][0]).toBe(0.4);
  let full=initial;
  for(let i=1;i<20;i++)full=insertKnot(full,[i/20,0.25]);
  expect(full.length).toBe(16);
});

test("packs localize navigation without changing credentials or confirmation prompts",()=>{
  const candidate={version:1,name:"Indigo",accent:"Indigo",translations:{"中文":{Info:"信息"}}};
  const parsed=parsePack(JSON.stringify(candidate));
  expect(parsed.translations?.["中文"].Info).toBe("信息");
  const patch=parsePack(JSON.stringify({version:1,name:"Terms",translations:{
    "中文":{Aperture:"光圈值"},"日本語":{Info:"情報"}
  }}));
  const combined=mergePack(parsed,patch);
  expect(combined.accent).toBe("Indigo");
  expect(combined.translations?.["中文"].Info).toBe("信息");
  expect(combined.translations?.["中文"].Aperture).toBe("光圈值");
  expect(combined.translations?.["日本語"].Info).toBe("情報");
  expect(parsed.translations?.["中文"].Aperture).toBe(undefined);
  const override=mergePack(combined,parsePack(JSON.stringify({...candidate,translations:{"中文":{Info:"详情"}}})));
  expect(override.translations?.["中文"].Info).toBe("详情");
  expect(override.translations?.["中文"].Aperture).toBe("光圈值");
  for(const patch of [{icons:{Import:"https://example.org/asset.png"}},{translations:{English:{Delete:"Print"}}},
    {name:"\u202ehidden"},{accent:"custom"},{executable:"anything"}]){
    let failed=false;
    try{parsePack(JSON.stringify({...candidate,...patch}));}catch{failed=true;}
    expect(failed).toBe(true);
  }
});

test("the video timeline rounds across hours and clamps both ends", () => {
  expect(timecode(3599.9999)).toBe("01:00:00.000");
  expect(timecode(scrub(12,48,1))).toBe("00:00:00.250");
  expect(scrub(-1,40,5)).toBe(0);
  expect(scrub(100,40,5)).toBe(5);
});

test("localized library messages preserve counts and leave file names alone",()=>{
  const previous=language();
  try {
    for(const [locale,expected] of [["中文","已保存 12 个本地版本"],["日本語","ローカル版を 12 件保存しました"]]){
      language.set(locale);
      expect(libraryMessage("Saved 12 local versions")).toBe(expected);
      expect(libraryMessage("Photos/Saved 12 local versions.jpg")).toBe("Photos/Saved 12 local versions.jpg");
    }
  }finally{language.set(previous);}
});
