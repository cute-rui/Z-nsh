import { IndexControls, type IndexState, AdjustmentSets, type SetPage, type SetReview, PortableVersions, type VersionPage, MetadataFields, metadataKeys, exifGroups as groups, exifCaption, exifField, degrees } from "sync-panel";
import { timecode, scrub } from "./VideoTime";
import { ThemePanel, icon } from "sync-panel";
import { cameraSession } from "./CameraImport";
import { palette, focusRing, highContrast, toggleContrast, byteSize } from "sync-panel";
import { Projection, soundtrack, tracks, transitions } from "./Show";
import { Places, type PlacesPage } from "./Places";
import { CurveEditor } from "./CurveEditor";
import { DevelopCanvas, automatic, temperatures } from "./Develop";
import { bindings, chord, type Binding, type Keymap } from "./Shortcuts";
import { VoiceMemo, Comparison, Watermark, type CreditMark, LocalTrash, Updates, UploadPanel, ReleaseGate, SyncPanel, language, t, libraryMessage, libraryRevision } from "sync-panel";
import { CloudSync, Workstation } from "workstation-render";
import { cleanup, Image, shadersAvailable, mount, openUrl, Scroll, signal, Storage, Text, Video, View, type VideoRef } from "nsh";
import { Input } from "nsh/base";
import { Application, Window, displays } from "nsh/desktop";

const cloud = new CloudSync();
const backend = new Workstation();
type Fields = Record<string, any>;
type Asset = { path: string, name: string, bytes: number, format: string, location?:{gps?:string,heading?:number}, voice?:{path:string,url:string}, problem?: string, linked: boolean, savedVersion?: boolean, sequence?: number, cover?: boolean, edits: Fields, exif: Fields };
type Page = {
  cacheLimit?: number, cacheDirectory?:string, deferred?: boolean, recovered?: string | null,
  root: string, revision?: number, raw?: boolean, heif?:boolean, folders: {path: string, favorite: boolean}[], albums: string[],
  files: Asset[], total: number, offset: number, cache: number, partial?: boolean,
};
type Frame = { name: string, before?: boolean, frame: { src: string, width: number, height: number, histogram: number[][] } };
type Job = { id: number, source: string, state: string, destination?: string, error?: string };
const row = { flexDirection: "row" as const, alignItems: "center" as const, gap: 6, flexWrap: "wrap" as const };
const panel = { padding: 12, gap: 10 };
const small = () => ({ fontSize: 13, color: palette().muted });
const title = () => ({ color: palette().text, fontSize: 16, fontWeight: "600" as const });
const stars = [0, 1, 2, 3, 4, 5];
const labels = [...stars, 6, 7, 8, 9];
const colors = ["#83949b", "#db4845", "#da792e", "#dabc36", "#88b13a", "#3daf78", "#25a9bd", "#4c75d5", "#8552c5", "#bf5793"];
const baseFilter = { children: true, folder: "", sort: "Name", offset: 0 };
const editable = ["JPEG", "TIFF", "BMP", "PNG", "WebP"];
const spaces = ["sRGB", "Adobe RGB", "ProPhoto RGB", "Display P3", "BT.2020"];
const defaultPanel=Object.values(groups).flat();
// Keep each control with its default key. Reordering the panel must not
// reassign existing commands or leave the final control without a key.
const lightKeys = {
  exposure:"e", brightness:"b", contrast:"c", highlights:"h", shadows:"s",
  whitePoint:"w", blackPoint:"k", saturation:"a", hue:"t",
};
const detailKeys = {
  "wb.temp":"u", "wb.tint":"r", "sharpen.amount":"p", "sharpen.radius":"n",
  "sharpen.threshold":"d", midSharp:"q", clarity:"l", "nr.luma":"v", "nr.chroma":"z",
  "lens.vignette":"x", "lens.distortion":"y", "lens.ca":"j",
};
const tone = Object.keys(lightKeys);
const details = Object.keys(detailKeys);
function Button(props: {spoken?:string, literal?: boolean,  text: string, press: () => void, active?: boolean, dot?: string }) {
  return <View role="button" focusable focusVisibleStyle={focusRing()}
    accessibilityLabel={props.spoken || (props.literal?props.text:t(props.text))}
    accessibilityState={props.active===undefined?{}:{pressed:props.active}} onPress={props.press} style={{maxWidth:"100%",
    ...row, backgroundColor: props.active ? palette().active : palette().control, paddingVertical: 7, paddingHorizontal: 9, borderRadius: 6,
  }}>
    {!props.literal&&!highContrast()&&icon(props.text)?<Image src={icon(props.text)} style={{width:18,height:18}}/>:null}
    {props.dot ? <View style={{ backgroundColor: props.dot, width: 9, height: 9, borderRadius: 5 }} /> : null}
    <Text style={{ fontSize: 13, color: props.active ? palette().onActive : palette().text }}>{props.literal ? props.text : t(props.text)}</Text>
  </View>;
}
function Field(props: { label: string, value: string, change: (s: string) => void }) {
  return <View style={{gap: 3}}>
    <Text style={small()}>{t(props.label)}</Text>
    <Input accessibilityLabel={t(props.label)} value={props.value} autoCorrect={false} autoCapitalize="none" onChange={({value}) => props.change(value)}
      style={{ padding: 8, borderRadius: 5, fontSize: 14, color: palette().text, backgroundColor: palette().inset }} />
  </View>;
}
function Choices(props: { values: string[], value: string, choose: (s: string) => void }) {
  return <View style={row}>{props.values.map(s =>
    <Button text={s} active={props.value === s} press={() => props.choose(s)} />
  )}</View>;
}
function Histogram(props: { data: number[][] }) {
  const mode = signal("Light");
  const log = signal(false);
  const names = ["Light", "Red", "Green", "Blue"];
  const index = () => names.indexOf(mode());
  function heights() {
    const bins = props.data[index()];
    const values = Array.from({length: 64}, (_, i) => {
      const n = bins.slice(i * 4, i * 4 + 4).reduce((a, b) => a + b, 0);
      return log() ? Math.log2(1 + n) : n;
    });
    const peak = Math.max(1, ...values);
    return values.map(v => Math.round(v * 82 / peak));
  }
  return <View style={{gap: 5}}>
    <View style={{...row, height: 86, gap: 0, alignItems: "flex-end", backgroundColor: palette().inset}}>
      {heights().map(h => <View style={{height: h, flex: 1, backgroundColor: [palette().text, "#c44742", "#32984a", "#366ece"][index()]}} />)}
    </View>
    <Choices values={names} value={mode()} choose={m => mode.set(m)} />
    <Button text={log() ? "Logarithmic" : "Linear"} press={() => log.set(!log())} />
  </View>;
}

function Studio() {
  const credit=signal<CreditMark|null>(null);
  const sample=signal({token:"",src:""});
  const stampToken=()=>JSON.stringify([page().root,page().revision,selected()[0],credit()]);
  function requestStamp(){submit("creditPreview",{output:{credit:credit()},token:stampToken()});}
  const namePlan=signal<{token:string,digest:string,changes:[string,string][],albums:number}|null>(null);
  const trash=signal<{path:string,id:string,bytes:number,removed:number}[]>([]);
  const page = signal<Page>({root: "", folders: [], albums: [], files: [], total: 0, offset: 0, cache: 0});
  const selected = signal<string[]>([]);
  const scope = signal("Selection");
  const watch = signal(false);
  const preparation = signal({active:false,summary:""});
  let lastCheck = 0;
  let revision = libraryRevision();
  const active = () => page().files.find(a => a.path === selected()[0]);
  const edits = () => active()?.edits || {};
  const renderable = () => selected().length > 0 && page().files.every(a => !selected().includes(a.path) || editable.includes(a.format) || (page().heif && a.format==="HEIF") || (page().raw && a.format === "RAW"));
  function availableOnAll(test:(item:Asset)=>boolean){
    const items=page().files.filter(f=>selected().includes(f.path));
    return items.length>0 && items.length===selected().length && items.every(test);
  }
  const model=(a?:Asset)=>String(a?.exif.camera||"").trim().toLowerCase();
  const canMatch=()=>!!model(active()) && availableOnAll(a=>model(a)===model(active()));
  const canCorrect=()=>availableOnAll(a=>/fish[ -]?eye/i.test(a.exif.lens||""));
  const customPanel=signal<string[]>([]);
  const choosing=signal(false);
  const infoKeys=()=>customPanel().length?customPanel():defaultPanel;
  const exifValue=(k:string)=>exifField(active(),k);
  function moveField(i:number,step:number){
    const items=infoKeys().slice();
    const field=items.splice(i,1)[0];
    items.splice(i+step,0,field);
    customPanel.set(items);
  }
  const root = signal("");
  const directories=signal<Fields|null>(null);
  const location=signal<{folder:string,names:string[]}|null>(null);
  const browse=(target="",id=0)=>submit("directories",{target,id});
  function adopt(folder:string,names:string[]){
    root.set(folder);location.set(null);directories.set(null);open(names);
  }
  const left = signal("Folders");
  const right = signal("Edit");
  const tool = signal("Photo editor");
  const toolMode = signal("TIFF copy");
  const programs=signal<Record<string,string>>({});
  const reviewed = signal<Fields | null>(null);
  const plugin=signal<Fields|null>(null);
  const pluginReport=signal("");
  const pluginFile=signal("");
  const pluginOutput=signal("");
  const forService=()=>pluginFile().endsWith(".nxsvc");
  const pluginOptions=()=>({program:pluginFile(),copy:forService()?"":pluginOutput()});
  const pluginKey=()=>JSON.stringify([page().root,selected(),pluginOptions()]);
  function closePlugin(){
    if(plugin())submit("releasePlugin");
    plugin.set(null);pluginReport.set("");
  }
  const suggestions=signal<string[]|null>(null);
  async function vendorDownloads(){
    const pages:Record<string,string>={
      "Transfer":"https://downloadcenter.nikonimglib.com/en/download/sw/279.html",
      "Picture Control":"https://downloadcenter.nikonimglib.com/en/download/sw/279.html",
      "Tethering":"https://downloadcenter.nikonimglib.com/en/download/sw/278.html",
      "Camera setup":"https://downloadcenter.nikonimglib.com/en/download/sw/277.html"
    };
    try{
      if(!pages[tool()]||!(await openUrl(pages[tool()])).opened)failure.set(t("Could not open the download center"));
    }catch{failure.set(t("Could not open the download center"));}
  }
  const toolOptions=() => ({mode:toolMode(),program:programs()[tool()]||"",copy:lookup("converted"),digest:reviewed()?.digest || ""});
  async function loadPrograms() {
    try {
      const json=await Storage.getItem("local-programs-v1");
      if (json) programs.set(JSON.parse(json));
    } catch {failure.set("Could not load local programs");}
  }
  const notice = signal("");
  const progress = signal("");
  const failure = signal("");
  const thumbnail = signal<Record<string, string>>({});
  const batch=signal<{root:string,active:boolean,summary:string}>({root:'',active:false,summary:''});
  const jobs = signal<Job[]>([]);
  const draft=signal<Fields>({});
  const draftReview=signal<Fields|null>(null);
  const discardDraft=signal(false);
  const draftReady=()=>draft().pendingDraft && draft().draftRoot===page().root;
  function draftAction(action:string,id=0){
    if(!draftReady())return;
    submit(action,{root:page().root,name:draft().pendingDraft,id,
      token:action==="discardDraft"?draftReview()?.digest:draftReview()?.token});
  }
  const libraryJobs=signal<Fields[]>([]);
  let lastJobs="",nextJobs=0;
  function readJobs(){
    nextJobs=Date.now()+350;
    const raw=backend.command("libraryTasks");
    if(!raw||raw===lastJobs)return;
    lastJobs=raw;
    libraryJobs.set(JSON.parse(raw));
  }
  function changeJobs(command:string){
    const issue=backend.command(command);
    if(issue)failure.set(t(issue));
    readJobs();
  }
  function taskStats(job:Fields){
    const n=job.total?job.done+" / "+job.total:String(job.done);
    const rate=job.ms>=1000&&job.done?" · "+(job.done*1000/job.ms).toFixed(1)+" "+t("items/s"):"";
    return t(job.state)+" · "+n+(job.ms?" · "+(job.ms/1000).toFixed(1)+" s":"")+rate;
  }
  const volumes = signal<string[]|null>(null);
  const collision = signal("Rename");
  const postImport = signal("Stay here");
  const importReview = signal("");
  const incoming = signal<string[]>([]);
  const uploadOffset = signal(-1);
  const importErrors = signal<string[]>([]);
  const filters = signal<Fields>({...baseFilter});
  const fields = signal<Fields>({shortcut: "arrowright", tableColumns: "path,format,camera,lens,shot_at,iso,aperture,rating,label", rows: "3", columns: "2", margin: "10", gutter: "4", dpi: "300", fps: "30", seconds: "4", cache: "2048", folder: "{date}/{camera}", rename: "{stem}", exportName: "{stem}-{seq}", length: "2048"});
  const lookup = (name: string) => fields()[name] || "";
  const calibration=signal<Fields|null>(null);
  let calibrationRequest=0;
  const change = (name: string, v: string) => {
    if(name==="profileFile"){calibrationRequest++;calibration.set(null);}
    fields.set({...fields(), [name]: v});
  };
  const calibrationDigest=()=>calibration()?.profiles.find((p:Fields)=>p.style===calibration()?.selected)?.profileSha256;
  const calibrationError=(v:number)=>(v*100).toFixed(4)+"%";
  loadPrograms();
  const cacheBase=signal("");
  const cacheSizes=signal<number[]>([]);
  const reopen=signal(false);
  function saveStartup(){
    const location=reopen()?page().root:"";
    const result=location?Storage.setItem("startup-library",location):Storage.removeItem("startup-library");
    result.catch(()=>failure.set("Could not save startup preferences"));
  }
  function rememberCache(base:string){
    cacheBase.set(base);change("cacheBase",base);
    Storage.setItem("preview-base",base).catch(()=>failure.set("Could not save the preview location"));
  }
  const field = (name: string, label: string) => <Field value={lookup(name)} label={label} change={v => change(name, v)} />;
  const history = signal<string[]>([""]);
  const position = signal(0);
  const viewer = signal<Frame[]>([]);
  const before = signal(false);
  const paired=signal(false);
  const strip=signal("Hide filmstrip");
  const projecting=signal(false);
  const monitor=signal("");
  let viewId=0;
  function closeScreen(){
    projecting.set(false);
    endShow();
    expanded.set(false);
  }
  function fullScreen(){
    if(projecting()){closeScreen();return;}
    if(!viewer().length){
      if(!selected().length||selected().length>4||["Video","Audio"].includes(active()?.format||"")){
        failure.set("Select one to four images");return;
      }
      view();
    }
    projecting.set(true);
  }
  function togglePair(){
    if(!paired()&&selected().length>2){failure.set("Choose one or two files for before and after");return;}
    paired.set(!paired());before.set(false);view();
  }
  const zoom = signal("Fit");
  const gpu=signal(true);
  const warn=signal(false);
  const accelerated=()=>gpu()&&proof()==="Off"&&zoom()==="Fit"&&shadersAvailable();
  const extra = signal(false);
  const expanded = signal(false);
  const multi = signal(false);
  const layout = signal("Grid");
  const places=signal<PlacesPage|null>(null);
  const copiedPlace=signal("");
  let placeRequest=0, destinationFile="";
  function regions(cell:number|null=null,offset=0){
    if(!page().root)return;
    submit("locations",{name:cell===null?"":String(cell),id:offset,token:String(++placeRequest)});
  }
  function showPlace(path:string,index:number){
    layout.set("Grid");right.set("Info");
    destinationFile=path;
    filter({offset:Math.floor(index/48)*48});
  }
  const edge = signal(148);
  const clipboard = signal<Fields | null>(null);
  const pasteKeys = signal<string[]>([]);
  function copyEdits() {
    const settings = edits().adjust || {};
    clipboard.set(settings);
    pasteKeys.set(Object.keys(settings));
  }
  function pasteEdits() {
    const settings = clipboard();
    if (!settings) return;
    if (pasteKeys().length === Object.keys(settings).length) {
      apply("paste", {patch: settings});
    } else if (pasteKeys().length) {
      const subset: Fields = {};
      for (const key of pasteKeys()) subset[key] = settings[key];
      edit({adjust: subset});
    }
  }
  const section = signal("Light");
  const mark=signal("");
  const radius=signal(10);
  const strength=signal(0.5);
  const opacity=signal(100);
  const layers=():Fields[]=>edits().adjust?.local||[];
  const eyeToken=()=>JSON.stringify([page().root,page().revision,selected(),edits()]);
  const eyes=signal<{token:string,items:Fields[]}|null>(null);
  const proposals=()=>eyes()?.token===eyeToken()&&section()==="Masks"&&right()==="Edit"&&!before()?eyes()?.items:undefined;
  function findEyes(){
    if(selected().length!==1){failure.set(t("Choose one portrait"));return;}
    scope.set("Selection");paired.set(false);before.set(false);mark.set("");eyes.set(null);
    view();submit("detectEyes",{token:eyeToken()});
  }
  const white=()=>edits().adjust?.wb||{};
  function markPhoto(name:string){
    if(mark()===name){mark.set("");return;}
    if(selected().length!==1){failure.set("Select one photo to sample or paint");return;}
    scope.set("Selection");paired.set(false);before.set(false);mark.set(name);if(name==="heal")radius.set(1);view();
  }
  function applyWhite(mode:string){
    const [temp,tint]=temperatures[mode]||[null,null];
    edit({adjust:{wb:{mode,temp,tint,gains:null,amber:null,green:null}}});
  }
  function maskChange(index:number,patch:Fields){
    edit({adjust:{local:layers().map((l,i)=>i===index?{...l,params:{...l.params,...patch}}:l)}});
  }
  function fine(axis:string,d:number){
    const n=Math.max(-6,Math.min(6,(white()[axis]||0)+d));
    edit({adjust:{wb:{[axis]:n}}});
  }
  function mixer(){
    const parseVector=(field:string,defaults:string)=> (lookup(field)||defaults).split(",").map(Number);
    const balance=parseVector("balance","0,0,0");
    const weights=parseVector("weights","21,72,7");
    const tone=Number(lookup("tintMono")||0);
    if(balance.length!==3 || weights.length!==3 || ![...balance,...weights,tone].every(Number.isFinite)
       || balance.some(n=>Math.abs(n)>100)||weights.some(n=>n<0||n>100)||Math.abs(tone)>100||!weights.some(n=>n>0)){
      failure.set("Check RGB values, channel weights and tint");return;
    }
    edit({adjust:{balance,monochrome:mono()?{weights,tone}:null}});
  }
  const mono=signal(false);
  function readMixer(){
    const a=edits().adjust||{};
    mono.set(!!a.monochrome);
    change("balance",(a.balance||[0,0,0]).join(","));
    change("weights",(a.monochrome?.weights||[21,72,7]).join(","));
    change("tintMono",String(a.monochrome?.tone||0));
  }
  const mode = signal("rgb");
  const proof = signal("Off");
  const manageThumbnails=signal(false);
  const recipes = signal<string[]>([]);
  const recipe = signal<Fields|null>(null);
  const allMatches = signal(false);
  const isHeif=()=>String(output().format).startsWith("heif-");
  const output = signal<Fields>({space: "Source", format: "jpeg", quality: 4, size: "original", keep_icc: true});
  const media = signal("");
  const mediaSource=signal("");
  const indexed=signal(false);
  const frameLabel=signal("");
  const seekWidth=signal(0);
  let mediaToken=0;
  let player!: VideoRef;
  const paused = signal(false);
  const time = signal(0);
  const duration = signal(0);
  const playing = signal(false);
  const gridOrder=signal(false);
  const doubleSize=signal(false);
  const transition=signal("Standard");
  const music=signal("Silent");
  const score=soundtrack(()=>failure.set(t("Unable to play this soundtrack")));
  let showId=0;
  function endShow(){
    if(!playing())return;
    showId++;playing.set(false);expanded.set(false);projecting.set(false);
    score.stop();
  }
  function startShow(){
    if(playing()){endShow();return;}
    if(!page().root){failure.set("Open a library first");return;}
    showId++;
    playing.set(true);paired.set(false);expanded.set(true);
    selected.set([]);before.set(false);zoom.set("Fit");slide();
    if(playing()&&music()!=="Silent"){
      submit("soundtrack",{token:String(showId),name:music(),pattern:lookup("track")});
    }
  }
  cleanup(score.dispose);
  let lastSlide = 0;
  const sheet = signal<Fields>({paper: "A4", landscape: false, relative: false, sharpen: false});
  const proofPage = signal<Fields>({});
  const simulation=signal<Fields>({paper_white:false,gamut_warning:false,black_point:false});
  function proofOptions(refresh:boolean){
    return <View style={{gap:6}}>
      <View style={row}>
        {[["paper_white","Simulate paper white"],["gamut_warning","Gamut warning"],["black_point","Black point compensation"]].map(([key,label])=>
          <Button text={label} active={!!simulation()[key]} press={()=>{
            simulation.set({...simulation(),[key]:!simulation()[key]});
            proofPage.set({});
            if(refresh)view();
          }}/>)}
      </View>
      {simulation().gamut_warning?<Text style={small()}>{t("Magenta marks colors outside the printer gamut. Paper white and warnings appear only in previews.")}</Text>:null}
    </View>;
  }
  function printSheet(action: string) {
    submit(action, {target: lookup("pdf"), sheet: {...sheet(), simulation:simulation(),credit:credit(),profile: lookup("printer") || "sRGB", rows: Number(lookup("rows")),
      columns: Number(lookup("columns")), margin: Number(lookup("margin")), gutter: Number(lookup("gutter")), dpi: Number(lookup("dpi"))}});
  }
  function seek(seconds:number) {
    ++mediaToken;
    frameLabel.set("");
    time.set(seconds);
    player.seek(seconds);
  }
  function positionVideo(n:number, build=false, seconds=time()) {
    paused.set(true);
    if (build) indexed.set(false);
    if (indexed() || build) {
      submit(build ? "frameIndex" : "frameStep", {paths:[mediaSource()], id:n, token:String(++mediaToken),
        video:{start:seconds, program:lookup("ffprobe")}});
    } else seek(Math.max(0, Math.min(duration(), seconds+n/Math.max(1,Number(lookup("fps"))||30))));
  }
  function videoExport(frame: boolean) {
    if (!media()) {failure.set("Choose a video");return;}
    paused.set(true);
    submit("clip", {paths:[mediaSource()], scope:frame && indexed()?"indexed":"", target: lookup("videoOutput"), video: {frame, program: lookup("ffmpeg"),
      start: frame ? time() : Number(lookup("in")), end: Number(lookup("out"))}});
  }
  function stopViewing() {
    mark.set("");
    viewId++;projecting.set(false);paired.set(false);endShow(); ++mediaToken; media.set(""); viewer.set([]);
  }
  function slide() {
    const photos = page().files.filter(a => editable.includes(a.format) || a.format==="HEIF"&&page().heif || a.format === "RAW" && page().raw);
    if (!photos.length) {endShow(); failure.set("Select one to four images"); return;}
    const i = photos.findIndex(a => a.path === selected()[0]);
    if (i === photos.length - 1 && !sheet().loop) {endShow(); return;}
    selected.set([photos[(i + 1) % photos.length].path]);
    lastSlide = Date.now(); view();
  }
  const gap = signal(9);
  const custom = signal<Keymap>({});
  const binding = signal("Next photo");
  const versions=signal<VersionPage|null>(null);
  const setPage=signal<SetPage|null>(null);
  const indexing=signal<IndexState|null>(null);
  const setReview=signal<SetReview|null>(null);
  const metadata = signal<Fields>({});
  const commands: Binding[] = [];
  function bind(action: string, key: string, run: () => void) { commands.push({action, key, run}); }
  bind("Next photo", "arrowright", () => move(1));
  bind("Previous photo", "arrowleft", () => move(-1));
  bind("First photo", "home", () => move(-48));
  bind("Last photo", "end", () => move(48));
  bind("Next page", "pagedown", () => filter({offset: page().offset + 48}));
  bind("Previous page", "pageup", () => filter({offset: Math.max(0, page().offset - 48)}));
  bind("Full screen", "f11", fullScreen);
  bind("Focus", "f", () => expanded.set(!expanded()));
  bind("Close viewer", "escape", () => {expanded.set(false);stopViewing();});
  bind("View selection", "enter", view);
  bind("Before or after", "space", () => {paired.set(false);before.set(!before());view();});
  bind("Show grid", "g", () => {stopViewing();layout.set("Grid");});
  bind("Show list", "l", () => {stopViewing();layout.set("List");});
  bind("Toggle EXIF", "i", () => extra.set(!extra()));
  bind("Multi-select", "m", () => multi.set(!multi()));
  bind("Select page", "ctrl+a", () => selected.set(page().files.map(a => a.path)));
  bind("Deselect", "ctrl+d", () => selected.set([]));
  bind("Undo", "ctrl+z", () => apply("undo"));
  bind("Redo", "ctrl+shift+z", () => apply("redo"));
  bind("Copy adjustments", "ctrl+c", copyEdits);
  bind("Paste adjustments", "ctrl+v", pasteEdits);
  bind("Reset adjustments", "ctrl+backspace", () => apply("reset"));
  bind("Clear label", "backspace", () => edit({label:null}));
  bind("Protect", "p", () => edit({protect: !edits().protect}));
  bind("Refresh", "f5", () => submit("scan"));
  bind("Sort direction", "d", () => filter({descending: !filters().descending}));
  bind("Include subfolders", "s", () => filter({children: !filters().children}));
  bind("Clear filters", "alt+escape", () => {filters.set({...baseFilter}); filter({});});
  bind("Larger thumbnails", "arrowup", () => edge.set(Math.min(256,edge()+24)));
  bind("Smaller thumbnails", "arrowdown", () => edge.set(Math.max(80,edge()-24)));
  bind("Parent folder", "alt+arrowup", () => navigate(filters().folder.split("/").slice(0,-1).join("/")));
  stars.forEach(n => {
    bind("Rate " + n, String(n), () => edit({rating:n}));
    bind("Minimum rating " + n, "alt+" + n, () => filter({rating:n}));
  });
  labels.forEach(n => {
    bind("Label " + n, "shift+" + n, () => edit({label:n}));
    bind("Filter label " + n, "ctrl+" + n, () => filter({label:n}));
  });
  ["Name","Capture","Modified","Size","Type","Rating","Label","ISO","Shutter","Focal"].forEach((s,i) =>
    bind("Sort by " + s,"ctrl+alt+" + i,() => filter({sort:s})));
  [...editable, "RAW","HEIF","Video","Audio"].forEach((s,i) =>
    bind("Show " + s,"ctrl+shift+" + i,() => filter({format:s})));
  ["Folders","Search","Import","Cache","Settings","Tools"].forEach((s,i) =>
    bind("Open " + s,"alt+f" + (i+6),() => {expanded.set(false);left.set(s);}));
  ["Edit","Info","Export","Tasks","Print","Video","Show"].forEach((s,i) =>
    bind("Panel " + s,"ctrl+f" + (i+1),() => {expanded.set(false);right.set(s);}));
  ["Fit","50%","100%","200%"].forEach((s,i) =>
    bind("Zoom " + s,"alt+shift+" + i,() => {zoom.set(s);view();}));
  Object.entries({...lightKeys,...detailKeys}).forEach(([k,letter]) => {
    for (const sign of [-1,1]) {
      bind((sign > 0 ? "Increase " : "Decrease ") + k, (sign > 0 ? "alt+shift+" : "alt+") + letter,
        () => {if (renderable()) adjust(k, +(value(k) + sign * step(k)).toFixed(2));});
    }
  });
  let shortcuts = bindings(commands,custom());
  function setBindings(keymap: Keymap) {
    try {
      // A conflicting import or reassignment leaves the previous map live.
      shortcuts = bindings(commands,keymap);
      custom.set(keymap);
      change("shortcut",keymap[binding()] || commands.find(c=>c.action===binding())!.key);
      failure.set("");
      return true;
    } catch (e) { failure.set(String(e)); return false; }
  }
  function preferences(p: Fields) {
    if (!setBindings(p.shortcuts)) return;
    customPanel.set((p.panel||[]).filter((k:string)=>defaultPanel.includes(k)));choosing.set(false);
    language.set(p.language); edge.set(p.thumbnails); gap.set(p.gap); extra.set(p.info); layout.set(p.grid);
    change("display",p.monitor); change("printer",p.printer); change("seconds",String(p.seconds));
    manageThumbnails.set(!!p.color_thumbnails);
    output.set({...output(),space:p.color_space,relative:!!p.relative}); sheet.set({...sheet(),relative:!!p.relative,loop:p.loop_show});
  }
  function saveSettings(action: string) {
    submit(action,{target: lookup("settingsFile"),patch: {
      version:1, language:language(), thumbnails:edge(), gap:gap(), grid:layout(), info:extra(), panel:customPanel(),
      color_space:output().space, monitor:lookup("display"), printer:lookup("printer"),
      relative:!!output().relative,color_thumbnails:manageThumbnails(),
      shortcuts:custom(), seconds:Number(lookup("seconds")), loop_show:!!sheet().loop,
    }});
  }
  const pending = signal(0);
  function submit(action: string, options: Fields = {}) {
    failure.set("");
    if (!["open","directories","locate"].includes(action) && !page().root) { failure.set("Open a library first"); return; }
    const error = backend.command(JSON.stringify({action, durable:true,root:page().root,filter:filters(),paths:selected(),...options}));
    if (error) failure.set(error);
    else pending.set(pending() + 1);
  }
  const camera=cameraSession(()=>page().root,()=>submit("scan"));
  cleanup(camera.release);
  function poll() {
    camera.poll();
    if(right()==="Tasks"&&Date.now()>=nextJobs)readJobs();
    // Publish all images received in one tick together, dropping any from
    // the previous page if a new revision arrives midway through the tick.
    let incomingImages:Record<string,string>|undefined;
    for (let i = 0; i < 8; i++) {
      const raw = backend.command("poll");
      if (!raw) break;
      const event = JSON.parse(raw);
      if ((event.exportRoot && event.exportRoot!==page().root) || (event.cacheRoot && event.cacheRoot!==page().root)) continue;
      if (event.revision && event.revision!==page().revision) continue;
      if(event.pendingDraft!==undefined){
        draft.set({pendingDraft:event.pendingDraft,draftRoot:event.draftRoot});draftReview.set(null);discardDraft.set(false);
      }
      if(event.importForm&&event.draftRoot===page().root){
        const form=event.importForm;
        fields.set({...fields(),source:form.source,folder:form.folder,rename:form.template,backup:form.backup||"",
          defaults:JSON.stringify(form.edits||{}),cardNumber:form.card,initialPreset:form.preset});
        postImport.set("Stay here");importReview.set("");collision.set(form.collision);
        left.set("Import");expanded.set(false);notice.set(t("Review the restored import settings before starting."));
      }
      if(event.draftReview && event.draftRoot===page().root && event.draftReview.name===draft().pendingDraft){
        discardDraft.set(false);draftReview.set(event.draftReview);
      }
      if (event.recoveryChanged) submit("list");
      if(event.openedLibrary && event.openedLibrary!==page().root)camera.release();
      if(event.openedLibrary && reopen())Storage.setItem("startup-library",event.openedLibrary).catch(()=>failure.set("Could not save the library location"));
      if(event.cacheBase!==undefined)rememberCache(event.cacheBase);
      if(event.cacheBytes!=null){
        page.set({...page(),cache:event.cacheBytes});
        cacheSizes.set(event.cacheSizes||[]);
      }
      if (event.preparing!=null) preparation.set({active:event.preparing,
        summary:event.total!=null?event.done+" / "+event.total+"  ·  "+t("Skipped")+" "+event.skipped:""});
      if (event.error) {failure.set(event.error); endShow(); watch.set(false);}
      if (event.video && event.token===String(mediaToken)) {
        viewer.set([]); paused.set(false); time.set(0); duration.set(0); indexed.set(false); frameLabel.set("");
        mediaSource.set(event.source); media.set(event.video); right.set("Video");
      }
      if (event.videoPosition && event.token===String(mediaToken) && media()) {
        const frame=event.videoPosition;
        indexed.set(true); paused.set(true); seek(frame.time); frameLabel.set((frame.index+1)+" / "+frame.count);
      }
      if (event.sheet) {
        proofPage.set(event.sheet);
        if (event.sheet.url) notice.set("Saved " + event.sheet.pages + " PDF pages");
      }
      if (event.idle) { progress.set(""); pending.set(Math.max(0, pending() - 1)); }
      if (event.progress) progress.set(t(event.progress) + "  " + event.done + (event.total ? " / " + event.total : ""));
      if (event.message) notice.set(event.message);
      if(event.plugin){
        if(event.library===page().root&&event.token===pluginKey())plugin.set({...event.plugin,key:event.token});
        else if(event.library===page().root)submit("releasePlugin");
      }
      if(event.pluginReport)pluginReport.set(event.pluginReport.saved||event.pluginReport.receipt||t("Service completed"));
      if (event.tool) reviewed.set(event.tool);
      if(event.programs&&event.role===tool()&&event.library===page().root)suggestions.set(event.programs);
      if (event.viewer && event.token===String(viewId)) {
        viewer.set(event.viewer); lastSlide=Date.now();
        if(playing())projecting.set(true);
      }
      if(event.soundtrack!==undefined&&playing()&&event.token===String(showId))score.start(event.soundtrack);
      if (event.exportRoot && event.exporting!=null){
        const rate=event.elapsed?Math.round(event.done*60/event.elapsed):0;
        batch.set({root:event.exportRoot,active:event.exporting,
          summary:event.done+" / "+event.total+"   ·   "+event.elapsed+" s"+(rate?"   ·   "+rate+" / min":"")});
      }
      if (event.jobs) jobs.set(event.jobs);
      if(event.directories) directories.set(event.directories);
      if(event.location){
        if(!page().root)adopt(event.location.folder,event.location.names);
        else {location.set(event.location);expanded.set(false);}
      }
      if (event.volumes) volumes.set(event.volumes);
      if (event.ingest) {
        if(event.ingest.post==="Unmount card")postImport.set("Stay here");
        const files:string[]=event.ingest.paths;
        incoming.set(files);
        importErrors.set(event.ingest.cancelled?[t("Import stopped"),...event.ingest.errors]:event.ingest.errors);
        uploadOffset.set(-1);
        if(files.length && !event.ingest.cancelled) {
          if(event.ingest.post==="Open first folder"){
            filters.set({...baseFilter,children:false});
            navigate(files[0].slice(0,Math.max(0,files[0].lastIndexOf("/"))));
            left.set("Folders");
          } else if(event.ingest.post==="Review upload") {
            uploadOffset.set(0);right.set("Tasks");
          }
        }
      }
      if(event.openedLibrary){notice.set("");calibrationRequest++;calibration.set(null);}
      if(event.profileReport&&event.source===lookup("profileFile")&&event.root===page().root&&event.token===String(calibrationRequest)){
        calibration.set(event.profileReport);
      }
      if(event.importedProfile)change("style",event.importedProfile);
      if (event.recipes) {recipes.set(event.recipes);recipe.set(null);}
      if (event.recipe) recipe.set(event.recipe);
      if (event.preferences) preferences(event.preferences);
      if (event.indexState) indexing.set(event.indexState.active?event.indexState:null);
      if (event.presetReview!==undefined) setReview.set(event.presetReview);
      if (event.presetList) setPage.set(event.presetList);
      if (event.openedLibrary){setPage.set(null);setReview.set(null);}
      if (event.portableVersions!==undefined) versions.set(event.portableVersions);
      if (event.metadata) metadata.set(event.metadata);
      if(event.locations && event.token===String(placeRequest))places.set(event.locations);
      if(event.creditPreview) sample.set({token:event.token,src:event.creditPreview});
      if(event.eyes && event.token===eyeToken()) eyes.set({token:event.token,items:event.eyes});
      if (event.names) namePlan.set({...event.names,token:event.token});
      if (event.trashRoot===page().root && event.localTrash) trash.set(event.localTrash);
      if (event.page) {
        namePlan.set(null);
        if (event.page.root!==page().root) {places.set(null);copiedPlace.set("");trash.set([]);credit.set(null);sample.set({token:"",src:""});}
        if (event.page.root!==page().root) preparation.set({active:false,summary:""});
        if(event.page.root!==page().root||event.page.cacheLimit!==page().cacheLimit)change("cache",String(event.page.cacheLimit));
        cacheSizes.set([]);
        page.set(event.page);
        incomingImages = {};
        const stillSelected = selected().filter(s => page().files.some(a => a.path === s));
        if (stillSelected.length !== selected().length || !stillSelected.some(s => page().files.find(a => a.path === s)?.sequence)) scope.set("Selection");
        selected.set(event.page.addressed?page().files.map(f=>f.path):stillSelected);
        if(destinationFile && page().files.some(f=>f.path===destinationFile)){
          selected.set([destinationFile]);destinationFile="";
        }
        if(layout()==="Map") regions(places()?.selected??null);
        if (viewer().length && !selected().length) stopViewing();
      }
      if (event.path && event.thumbnail) {
        if (!incomingImages) incomingImages = {...thumbnail()};
        incomingImages[event.path] = event.thumbnail;
      }
    }
    if (incomingImages) thumbnail.set(incomingImages);
  }
  const timer = setInterval(() => {
    poll();
    if (revision !== libraryRevision() && pending() === 0) {
      revision = libraryRevision();
      if (page().root) submit("synced");
    }
    if (watch() && pending() === 0 && page().root && Date.now() - lastCheck >= 2000) {
      lastCheck = Date.now();
      submit("watch");
    }
    if (playing() && pending() === 0 && Date.now() - lastSlide >= Math.max(1, Number(lookup("seconds")) || 4) * 1000) slide();
  }, 75);
  cleanup(() => clearInterval(timer));
  async function startup(){
    try{
      const base=await Storage.getItem("preview-base")||"";
      const previous=await Storage.getItem("startup-library")||"";
      if(page().root||root()||pending())return;
      cacheBase.set(base);change("cacheBase",base);
      reopen.set(!!previous);
      const launch=backend.command("launch");
      if(launch){submit("locate",{paths:JSON.parse(launch)});return;}
      if(previous){root.set(previous);open();}
    }catch{failure.set("Could not read startup preferences");}
  }
  cleanup(Application.on("secondInstance",({args})=>{
    if(args[0]==="--znsh-open")submit("locate",{paths:args.slice(1)});
  }));
  startup();
  function open(addressed:string[]=[]) {
    if (!root().trim()) { failure.set("Enter an absolute folder path"); return; }
    suggestions.set(null);destinationFile="";placeRequest++;places.set(null);copiedPlace.set("");
    watch.set(false); scope.set("Selection"); reviewed.set(null); recipes.set([]); recipe.set(null); allMatches.set(false);
    filters.set({...baseFilter,addressed}); history.set([""]); position.set(0);
    plugin.set(null);pluginReport.set("");
    volumes.set(null);postImport.set("Stay here");incoming.set([]);importReview.set("");uploadOffset.set(-1);importErrors.set([]);
    selected.set([]); stopViewing(); thumbnail.set({});
    submit("open", {root: root().trim(),target:cacheBase()});
  }
  function filter(values: Fields) {
    filters.set({...filters(), offset: 0, ...values});
    if (values.folder != null || values.album != null) watch.set(false);
    scope.set("Selection"); stopViewing(); selected.set([]); submit("list");
  }
  function navigate(folder: string, index?: number) {
    if (index === undefined) {
      history.set([...history().slice(0, position() + 1), folder]);
      position.set(history().length - 1);
    } else position.set(index);
    filter({folder, album: ""});
  }
  function select(path: string) {
    mark.set("");
    scope.set("Selection");
    selected.set(multi() ? (selected().includes(path) ? selected().filter(s => s !== path) : [...selected(), path]) : [path]);
    if(section()==="Color")readMixer();
    if (viewer().length) view();
  }
  function view() {
    if (selected().length === 1 && ["Video","Audio"].includes(active()?.format || "")) {
      endShow(); submit("play",{token:String(++mediaToken)}); return;
    }
    ++mediaToken; media.set("");
    if (!selected().length || selected().length > 4) { failure.set("Select one to four images"); return; }
    if(selected().length>2)paired.set(false);
    const printer=proof()==="Printer profile";
    if(printer&&!lookup("printer")){failure.set("Choose a printer profile");return;}
    submit("view", {token:String(++viewId),compare:paired(),before: before(), original: zoom() !== "Fit",
      sheet:{simulation:simulation()},output: {space: lookup("display") || "sRGB",
      proof:printer?lookup("printer"):proof(),relative:printer?!!sheet().relative:!!output().relative}});
  }
  function apply(action: string, args: Fields = {}) {
    submit(action, {...args, scope: scope()});
    if (viewer().length) view();
  }
  function edit(patch: Fields) { apply("edit", {patch}); }
  function parse(text: string, fn: (object: Fields) => void) {
    try {
      const value = JSON.parse(text || "{}");
      if (!value || Array.isArray(value) || typeof value !== "object") throw new Error();
      fn(value);
    } catch { failure.set("Use a JSON object for the changed fields"); }
  }
  function adjust(name: string, n: number) {
    if (!Number.isFinite(n)) { failure.set("Enter a number"); return; }
    const [top, child] = name.split(".");
    const patch: Fields = child ? {[child]: n} : {};
    if (top === "wb") {patch.gains = null;patch.mode="Custom";}
    edit({adjust: {[top]: child ? patch : n}});
  }
  function value(name: string) {
    const [top, child] = name.split(".");
    const v = edits().adjust?.[top];
    return Number((child ? v?.[child] : v) ?? (name === "wb.temp" ? 6500 : name === "whitePoint" ? 100 : 0));
  }
  const step = (name: string) => name === "wb.temp" ? 100 : name === "exposure" || name === "sharpen.radius" ? 0.1 : 1;
  const planToken=()=>JSON.stringify([page().root,fields(),collision(),postImport()]);
  function ingest(action: string) {
    parse(lookup("defaults"), edits => {
      const confirmed=importReview()===planToken();
      if(action==="import"&&collision()==="Replace"&&!confirmed){importReview.set(planToken());return;}
      importReview.set("");
      submit(action, {scope:postImport()==="Unmount card"&&!volumes()?.includes(lookup("source"))?"Stay here":postImport(),import: {source: lookup("source"), folder: lookup("folder"),
        template: lookup("rename"), backup: lookup("backup") || null, edits, card:lookup("cardNumber"),
        preset:lookup("initialPreset"),collision:collision(),confirmed}});
    });
  }
  function exportImages(action: string) {
    submit(action, {name: lookup("exportName"), target: lookup("destination"), output: {...output(), credit:credit(),length: Number(lookup("length"))}});
  }
  function batchRecipe(action:string) {
    submit(action,{name:lookup("recipe").trim(),pattern:lookup("exportName"),target:lookup("destination"),
      scope:allMatches()?"Matching":"Selection",token:recipe()?.token||"",output:{...output(),credit:credit(),length:Number(lookup("length"))}});
    recipe.set(null);
    if(action==="runRecipe")right.set("Tasks");
  }
  function move(n: number) {
    scope.set("Selection");
    const files = page().files;
    if (!files.length) return;
    const i = files.findIndex(f => f.path === selected()[0]);
    selected.set([files[Math.max(0, Math.min(files.length - 1, i + n))].path]);
    if (viewer().length) view();
  }
  return <View style={{flex: 1, gap: 1, backgroundColor: palette().line}}>
    {projecting() && viewer().length ? <Window id="photo-display" title={t("Full screen")}
      defaultMode="fullScreen" display={displays().find(d=>d.id===monitor())?.id} closeOnEscape
      onOpenChange={({open})=>{if(!open)closeScreen();}}>
      <View focusable style={{flex:1,backgroundColor:"#081315"}} onKeyDown={e=>{
        const key=chord(e);
        if(key==="escape"){closeScreen();return;}
        shortcuts.get(key)?.run();
      }}>
        {playing()?<Projection src={viewer()[0].frame.src} mode={transition()} failed={()=>{
          endShow();failure.set(t("Unable to show this image"));
        }}/>:<Comparison items={viewer()} gpu={accelerated()} warn={accelerated()&&warn()} zoom={zoom()} plain/>}
      </View>
    </Window>:null}
    <View style={{flex: 1, flexDirection: "row", gap: 1}}>
      {!expanded() ? <View style={{width: 232, backgroundColor: palette().surface}}>
        <Scroll style={{flex: 1}}><View style={panel}>
          <Field label="Library · absolute path" value={root()} change={v => root.set(v)} />
          <View style={row}>
            <Button text="Open" active press={()=>open()} />
            <Button text="Browse…" press={()=>browse()} />
            <Button text="Refresh" press={() => submit("scan")} />
          </View>
          {location()?<View style={{gap:5}}>
            <Text style={title()}>{t("Requested folder")}</Text>
            <Text style={small()}>{location()!.folder}</Text>
            <Button text="Switch library" active press={()=>adopt(location()!.folder,location()!.names)}/>
            <Button text="Cancel" press={()=>location.set(null)}/>
          </View>:null}
          {directories()?<View style={{gap:6}}>
            <Text style={title()}>{directories()!.path}</Text>
            <Button text="Open this directory" active press={()=>adopt(directories()!.path,[])}/>
            <View style={row}>
              {directories()!.parent?<Button text="Up" press={()=>browse(directories()!.parent)}/>:null}
              <Button text="Cancel" press={()=>directories.set(null)}/>
            </View>
            {directories()!.items.map((item:Fields)=><Button literal text={item.name} press={()=>browse(item.path)}/>)}
            <View style={row}>
              {directories()!.offset>0?<Button text="Previous" press={()=>browse(directories()!.path,directories()!.offset-60)}/>:null}
              {directories()!.offset+60<directories()!.total?<Button text="Next" press={()=>browse(directories()!.path,directories()!.offset+60)}/>:null}
            </View>
          </View>:null}
          {filters().addressed?.length?<Button text="Show entire folder" press={()=>filter({addressed:[]})}/>:null}
          <Choices values={["Folders", "Search", "Import", "Cache", "Settings", "Tools"]} value={left()} choose={v => left.set(v)} />
          {left() === "Folders" ? <View style={{gap: 8}}>
            <View style={row}>
              <Button text="Back" press={() => { if (position() > 0) navigate(history()[position() - 1], position() - 1); }} />
              <Button text="Forward" press={() => { if (position() + 1 < history().length) navigate(history()[position() + 1], position() + 1); }} />
              <Button text="Up" press={() => navigate(filters().folder.split("/").slice(0, -1).join("/"))} />
            </View>
            <Button text="Include subfolders" active={filters().children} press={() => filter({children: !filters().children})} />
            {!filters().album ? <Button text="Watch this folder" active={watch()} press={() => {
              watch.set(!watch()); if (watch()) {lastCheck = Date.now(); submit("scan");}
            }} /> : null}
            <Text style={title()}>{t("Albums")}</Text>
            {page().albums.map(a => <Button literal text={a} active={filters().album === a} press={() => filter({album: a})} />)}
            {field("album", "New or existing album name")}
            <Button text="Save selection" press={() => submit("album", {name: lookup("album")})} />
            <Button text="Save search as smart album" press={() => submit("smart", {name: lookup("album")})} />
            <Text style={title()}>{t("Directories")}</Text>
            {page().folders.map(f => <View style={row}>
              <Button text={f.favorite ? "★" : "☆"} active={f.favorite} press={() => submit("favorite", {name: f.path})} />
              <View style={{flex: 1}}><Button literal text={f.path || t("All files")} active={!filters().album && filters().folder === f.path} press={() => navigate(f.path)} /></View>
            </View>)}
          </View> : null}
          {left() === "Search" ? <View style={{gap: 9}}>
            <View style={row}>
              <Button text="Find" active press={() => filter({query: lookup("query"), camera: lookup("camera"), lens: lookup("lens"),
                since: lookup("since"), until: lookup("until") ? lookup("until") + " 23:59:59" : "", album: ""})} />
              <Button text="Reset filters" press={() => {
                for (const k of ["query", "camera", "lens", "since", "until"]) change(k, "");
                filters.set({...baseFilter}); filter({});
              }} />
            </View>
            {field("query", "Filename, keyword or EXIF")}
            {field("camera", "Camera model")}
            {field("lens", "Lens model")}
            {field("since", "From · YYYY-MM-DD")}
            {field("until", "Until · YYYY-MM-DD")}
            <Text style={title()}>{t("Minimum rating")}</Text>
            <View style={row}>{stars.map(n => <Button text={String(n)} active={filters().rating === n} press={() => filter({rating: filters().rating === n ? null : n})} />)}</View>
            <Text style={title()}>{t("Color label")}</Text>
            <View style={row}>{labels.map(n => <Button text={String(n)} dot={colors[n]} active={filters().label === n} press={() => filter({label: filters().label === n ? null : n})} />)}</View>
            <Choices values={[...editable, "RAW", "HEIF", "Video", "Audio"]} value={filters().format} choose={v => filter({format: filters().format === v ? "" : v})} />
            {["protected", "iptc"].map(k => <Button literal text={t(k) + " · " + t(filters()[k] == null ? "any" : filters()[k] ? "yes" : "no")}
              active={filters()[k] != null} press={() => filter({[k]: filters()[k] == null ? true : filters()[k] ? false : null})} />)}
            <Text style={title()}>{t("Sort by")}</Text>
            <Choices values={["Name", "Capture", "Modified", "Size", "Type", "Rating", "Label", "ISO", "Shutter", "Focal"]} value={filters().sort} choose={v => filter({sort: v})} />
            <Button text={filters().descending ? "Descending" : "Ascending"} press={() => filter({descending: !filters().descending})} />
          </View> : null}
          {left() === "Import" ? <View style={{gap: 9}}>
            {camera.pane()}
            <Button text="Find mounted cards" press={()=>submit("volumes")}/>
            {volumes()?.length===0?<Text style={small()}>{t("No mounted cards found. Enter a folder path.")}</Text>:null}
            {(volumes()||[]).map(path=><Button literal text={path} active={lookup("source")===path} press={()=>change("source",path)}/>)}
            {field("source", "Card or volume path")}
            <Button text="Count files" press={() => ingest("inspectSource")} />
            {field("backup", "Optional second volume")}
            {field("folder", "Library subfolder template")}
            <Text style={small()}>{"{date} / {camera} / {card}"}</Text>
            {lookup("folder").includes("{card}")?field("cardNumber","Card label"):null}
            {field("rename", "Filename template")}
            {field("initialPreset","Initial adjustment set")}
            {field("defaults", "Optional edits · JSON")}
            <Text style={title()}>{t("Different content with the same name")}</Text>
            <Choices values={["Rename","Skip","Replace"]} value={collision()} choose={v=>{collision.set(v);importReview.set("");}}/>
            {collision()==="Replace"?<Text style={{color:palette().danger}}>{t("Existing originals go to local trash. Protected files, conflicting edits and existing backup files are never replaced.")}</Text>:null}
            <Text style={title()}>{t("After import")}</Text>
            <Choices values={["Stay here","Open first folder","Review upload",...(volumes()?.includes(lookup("source"))?["Unmount card"]:[])]} value={postImport()} choose={v=>postImport.set(v)} />
            {postImport()==="Unmount card"&&volumes()?.includes(lookup("source"))?<Text style={small()}>{t("Unmount only after every file is copied. Skipped or failed items leave the card mounted.")}</Text>:null}
            <Button text={importReview()===planToken()?"Confirm replacement":"Start import"} active press={() => ingest("import")} />
            {importErrors().map(error=><Text style={{color:palette().danger}}>{error}</Text>)}
            {field("reportPath","New report path · .json")}
            <Button text="Save import report" press={()=>submit("saveReport",{target:lookup("reportPath")})}/>
          </View> : null}
          {left() === "Settings" ? <View style={{gap: 9}}>
            <Text style={title()}>{t("Library preferences")}</Text>
            {page().root||reopen()?<Button text="Reopen last library at startup" active={reopen()} press={()=>{reopen.set(!reopen());saveStartup();}}/>:null}
            <ThemePanel/>
          <Button text="High contrast" active={highContrast()} press={toggleContrast}/>
            {page().root ? <View style={{gap:6}}>
              <Text style={small()}>{t("Sidecar saving for this library")}</Text>
              <Button text="Save each edit" active={!page().deferred} press={()=>submit("saveMode",{patch:{batch:false}})}/>
              <Button text="Batch edits after a pause" active={!!page().deferred} press={()=>submit("saveMode",{patch:{batch:true}})}/>
              {page().deferred ? <Button text="Save now" press={()=>submit("flushEdits")}/> : null}
            </View> : null}
            <Updates bridge={cloud}/>
            <Text style={small()}>{t("Language")}</Text>
            <Choices values={["English", "中文", "日本語"]} value={language()} choose={v => language.set(v)} />
            <Text style={small()}>{t("Save layout, spacing, profile paths, slideshow and shortcut changes across devices.")}</Text>
            <View style={row}>
              <Button text="−" press={() => gap.set(Math.max(0,gap()-2))} />
              <Text style={small()}>{gap() + " px spacing"}</Text>
              <Button text="+" press={() => gap.set(Math.min(32,gap()+2))} />
            </View>
            <Text style={title()}>{t("Color management")}</Text>
            <Choices values={["Source", ...spaces]} value={output().space} choose={space=>output.set({...output(),space})}/>
            {field("display", "Monitor ICC · library-relative path")}
            {field("printer","RGB printer ICC path · default sRGB")}
            <Button text="Use monitor profile for thumbnails" active={manageThumbnails()} press={()=>manageThumbnails.set(!manageThumbnails())}/>
            <Choices values={["Perceptual","Relative colorimetric"]} value={output().relative?"Relative colorimetric":"Perceptual"}
              choose={intent=>{
                const relative=intent==="Relative colorimetric";
                output.set({...output(),relative});sheet.set({...sheet(),relative});
              }}/>
            <Button text="Save settings" active press={() => saveSettings("preferences")} />
            {field("settingsFile","Settings JSON · absolute path")}
            <View style={row}>
              <Button text="Import file" press={() => saveSettings("settingsImport")} />
              <Button text="Export file" press={() => saveSettings("settingsExport")} />
            </View>
            <Text style={title()}>{commands.length + " shortcuts"}</Text>
            <Text style={small()}>{t("Use these keys in the image area. Select a command below to change it.")}</Text>
            {field("shortcut",binding())}
            <View style={row}>
              <Button text="Assign" press={() => setBindings({...custom(),[binding()]:lookup("shortcut")})} />
              <Button text="Defaults" press={() => setBindings({})} />
            </View>
            {field("findKey","Find command")}
            {commands.filter(c => c.action.toLowerCase().includes(lookup("findKey").toLowerCase())).map(c =>
              <Button text={c.action + "   " + (custom()[c.action] || c.key)} active={binding() === c.action} press={() => {
                binding.set(c.action);change("shortcut",custom()[c.action] || c.key);
              }} />)}
          </View> : null}
          {left() === "Tools" ? <View style={{gap:9}}>
            <Text style={title()}>{t("Pixel shift")}</Text>
            <Text style={small()}>{t("Select 1, 2, 4 or 8 matching exposures. The first photo is the motion reference.")}</Text>
            {selected().slice(0,8).map((file,i)=><Text style={small()}>{(i+1)+"  ·  "+file}</Text>)}
            <View style={row}>
              <Button text="Auto alignment" active={!gridOrder()} press={()=>gridOrder.set(false)}/>
              <Button text="Half-pixel grid" active={gridOrder()} press={()=>gridOrder.set(true)}/>
              <Button text="2× dimensions" active={doubleSize()} press={()=>doubleSize.set(!doubleSize())}/>
            </View>
            {gridOrder()?<Text style={small()}>{t("Grid order · origin, right, down, diagonal. Two frames use origin and diagonal.")}</Text>:null}
            {doubleSize()?<Text style={small()}>{t("2× output requires 2–8 frames up to 25 MP each.")}</Text>:null}
            {field("combined","New TIFF path in library")}
            <Button text="Combine to RGB16 TIFF" active press={()=>submit("combine",{name:lookup("combined"),root:page().root,
              patch:{ordered:gridOrder(),doubled:doubleSize()}})}/>
            <Text style={title()}>{t("Service and output plug-ins")}</Text>
            <Text style={small()}>{t("Choose one photo and a trusted local plug-in. It runs with your account permissions and can access files and the network.")}</Text>
            <Field label="Plug-in manifest · .nxsvc or .nxout" value={pluginFile()} change={path=>{closePlugin();pluginFile.set(path);}}/>
            {!forService()?<Field label="New plug-in output · absolute path" value={pluginOutput()} change={path=>{closePlugin();pluginOutput.set(path);}}/>:null}
            <Button text="Review plug-in" press={()=>{
              closePlugin();submit("inspectPlugin",{tool:pluginOptions(),token:pluginKey()});
            }}/>
            {plugin()&&plugin()!.key===pluginKey()?<View style={{gap:6}}>
              <Text style={title()}>{plugin()!.name+"  "+plugin()!.version}</Text>
              <Text style={small()}>{plugin()!.program}</Text>
              <Text style={small()}>{"SHA-256  "+plugin()!.digest}</Text>
              <Text style={small()}>{t("Rendered TIFF · no EXIF or XMP")}</Text>
              <Text style={small()}>{plugin()!.source+"  ·  "+plugin()!.width+" × "+plugin()!.height+" · "+byteSize(plugin()!.bytes)}</Text>
              <Text style={small()}>{forService()?t("Service receipt"):plugin()!.output}</Text>
              <Button text="Run plug-in" active press={()=>{
                submit("runPlugin",{token:plugin()!.token});plugin.set(null);
              }}/>
              <Button text="Cancel" press={closePlugin}/>
            </View>:null}
            {pluginReport()?<Text style={small()}>{pluginReport()}</Text>:null}
            <Text style={title()}>{t("External programs")}</Text>
            <Choices values={["Photo editor","Video editor","Print tool","Transfer","Tethering","Camera setup","Picture Control"]}
              value={tool()} choose={role => {
                suggestions.set(null);tool.set(role); reviewed.set(null);
                toolMode.set(role==="Photo editor" || role==="Print tool" ? "TIFF copy" : role==="Video editor" ? "Original files" : "Launch only");
              }} />
            <Button text="Find installed programs" press={()=>{
              suggestions.set(null);reviewed.set(null);submit("findTools",{name:tool()});
            }}/>
            {suggestions()?.length===0?<Text style={small()}>{t("No matches in standard locations. Choose an installed program by path.")}</Text>:null}
            {(suggestions()||[]).map(program=><Button literal text={program} press={()=>{
              reviewed.set(null);programs.set({...programs(),[tool()]:program});
            }}/>)}
            {["Transfer","Tethering","Picture Control","Camera setup"].includes(tool())?
              <Button text="Nikon Download Center" press={vendorDownloads}/>:null}
            <Field label="Program · absolute path" value={programs()[tool()]||""}
              change={program => {programs.set({...programs(),[tool()]:program});reviewed.set(null);}} />
            <Text style={small()}>{t("Only choose trusted installed programs. Program paths stay on this device.")}</Text>
            <Choices values={["Launch only","Library folder","Original files","TIFF copy"]} value={toolMode()}
              choose={mode => {toolMode.set(mode);reviewed.set(null);}} />
            {toolMode()==="TIFF copy" ? field("converted","New TIFF · absolute path") : null}
            {toolMode()==="Original files" ? <Text style={small()}>{t("The external program can change original files. Choose TIFF copy to keep them separate.")}</Text> : null}
            <Button text="Review launch" press={() => {reviewed.set(null); submit("inspectTool",{tool:toolOptions()});}} />
            {reviewed() ? <View style={{gap:6}}>
              <Text style={small()}>{reviewed()!.program}</Text>
              {reviewed()!.arguments.map((name:string) => <Text style={small()}>{name}</Text>)}
              <Text style={small()}>{"SHA-256  " + reviewed()!.digest}</Text>
              <Button text="Launch program" active press={() => {
                if (tool()==="Tethering" || tool()==="Transfer") {watch.set(true);lastCheck=Date.now();}
                submit("launchTool",{tool:toolOptions()});reviewed.set(null);
              }} />
              <Button text="Remember on this device" press={() => {
                Storage.setItem("local-programs-v1",JSON.stringify(programs())).then(() => notice.set("Program paths saved"))
                  .catch(() => failure.set("Could not save program paths"));
              }} />
            </View> : null}
            <Button text="Forget programs" press={() => {
              Storage.removeItem("local-programs-v1").then(() => {programs.set({});reviewed.set(null);})
                .catch(() => failure.set("Could not remove program paths"));
            }} />
          </View> : null}
          {left() === "Cache" ? <View style={{gap: 10}}>
            <Text style={title()}>{(page().cache / 1048576).toFixed(1) + " MiB in use"}</Text>
            <Text style={small()}>{page().cacheDirectory||cacheBase()}</Text>
            {page().root&&!indexing()?<View style={{gap:5}}>
              <Button text="Rebuild index" press={()=>submit("rebuild")}/>
              <Text style={small()}>{t("Read metadata again and refresh previews on demand. Originals, edits and history are preserved.")}</Text>
            </View>:null}
            {field("cacheBase","Preview location · existing directory")}
            <Text style={small()}>{t("Switching clears indexed previews. Originals and edits stay in place.")}</Text>
            {page().root && lookup("cacheBase").trim()?<Button text="Use this location" press={()=>submit("changeCache",{target:lookup("cacheBase").trim()})}/>:null}
            <Button text="Use library cache" press={()=>{
              if(page().root)submit("changeCache",{target:""});else rememberCache("");
            }}/>
            {field("cache", "Preview limit · MiB")}
            <Button text="Set limit" press={() => submit("limit", {id: Number(lookup("cache"))})} />
            <Button text={preparation().active?"Stop preparing previews":"Prepare library previews"}
              press={()=>submit(preparation().active?"stopPreviews":"previews")} />
            {preparation().summary?<Text style={small()}>{preparation().summary}</Text>:null}
            <Button text="Measure preview storage" press={()=>submit("cacheSizes")}/>
            {cacheSizes().length?[256,2048].map((n,i)=><Button text={t("Clear")+" "+n+" px · "+byteSize(cacheSizes()[i])}
              press={()=>submit("clear",{id:n})}/>):null}
            <Button text="Clear folder previews" press={() => submit("clear", {name: filters().folder})} />
          </View> : null}
        </View></Scroll>
      </View> : null}
      <View style={{flex: 1, backgroundColor: "#152425", gap: 8, padding: 12}}
        onKeyDown={e => {
          const command = shortcuts.get(chord(e));
          if (command) command.run();
        }}>
        <View style={row}>
          <Choices values={["Grid", "List","Map"]} value={viewer().length || media() ? "" : layout()} choose={v => {
            layout.set(v); stopViewing(); destinationFile="";
            if(v==="Map"){places.set(null);regions();}
          }} />
          <Button text="View / Compare" active={!!viewer().length} press={view} />
          <Button text={playing() ? "Stop show" : "Slideshow"} active={playing()} press={startShow}/>
          <Button text="Full screen" active={projecting()} press={fullScreen}/>
          <Button text={expanded() ? "Show panels" : "Focus"} press={() => expanded.set(!expanded())} />
        </View>
        {media() ? <View style={row}>
          <Button text={paused() ? "Play" : "Pause"} press={() => {
            ++mediaToken; frameLabel.set(""); paused.set(!paused());
          }} />
          <Button text="Restart" press={() => seek(0)} />
          {[-1,1].map(n => <Button text={n < 0 ? "−1 frame" : "+1 frame"} press={() => positionVideo(n)} />)}
          <Text style={{color:"white"}}>{timecode(time())+" / "+timecode(duration())+"  "+frameLabel()}</Text>
        </View> : !viewer().length ? <View style={row}>
          <Button text="Multi-select" active={multi()} press={() => multi.set(!multi())} />
          <Button text="Select page" press={() => selected.set(page().files.map(a => a.path))} />
          <Button text="None" press={() => selected.set([])} />
          <Button text="−" press={() => edge.set(Math.max(80, edge() - 24))} />
          <Button text="+" press={() => edge.set(Math.min(256, edge() + 24))} />
        </View> : <View style={row}>
          <Button text={before() ? "Original" : "Edited"} active={!before()} press={() => { paired.set(false);before.set(!before()); view(); }} />
          <Button text="Side by side" active={paired()} press={togglePair}/>
          <Choices values={["Fit", "50%", "100%", "200%"]} value={zoom()} choose={v => {zoom.set(v); view();}} />
          <Button text="Previous" press={() => move(-1)} /><Button text="Next" press={() => move(1)} />
        </View>}
        <View style={row}>
          <Text style={{color: "#d2e5e2", fontSize: 13}}>{(page().partial ? t("Partial results") : page().total + " " + t("files")) + "   ·   " + selected().length + " " + t("selected")}</Text>
          {viewer().length?<Choices values={["Horizontal strip","Vertical strip","Hide filmstrip"]} value={strip()} choose={strip.set}/>:null}
          <Button text="EXIF" active={extra()} press={() => extra.set(!extra())} />
          {viewer().length&&zoom()==="Fit"&&proof()==="Off"&&!mark()&&shadersAvailable()?<View style={row}>
            <Button text="GPU preview" active={gpu()} press={()=>gpu.set(!gpu())}/>
            {accelerated()?<Button text="Display clipping" active={warn()} press={()=>warn.set(!warn())}/>:null}
          </View>:null}
        </View>
        {media() ? <View style={{flex:1}}>
          <View style={{height:24,justifyContent:"center"}} onLayout={({bounds})=>seekWidth.set(bounds.size.width)}
            onStartShouldSetResponder={()=>true} onResponderGrant={()=>true}
            onResponderRelease={e=>positionVideo(0,false,scrub(e.locationX,seekWidth(),duration()))}>
            <View style={{height:6,backgroundColor:"#526069"}}>
              <View style={{height:6,width:scrub(time(),duration(),seekWidth()),backgroundColor:"#85decf"}}/>
            </View>
          </View>
          <Video ref={player} src={media()} paused={paused()} progressUpdateInterval={100}
          onLoad={e => duration.set(e.duration)} onProgress={e => {if(!paused()) time.set(e.currentTime);}}
          onEnd={() => {time.set(duration());paused.set(true);}}
          onError={() => failure.set("Playback failed. Check your platform media codecs.")}
          style={{flex: 1, objectFit: "contain", backgroundColor: "#000000"}} /></View> : viewer().length ? <View style={{flex:1,flexDirection:strip()==="Vertical strip"?"row":"column",gap:7}}>
          {viewer().length>1||(!mark()&&!proposals()?.length)?<View style={{flex:1,gap:4}}>
            {accelerated()&&warn()?<Text style={{color:"#d2e5e2",fontSize:13}}>{t("Display preview · red highlights · blue shadows")}</Text>:null}
            <Comparison items={viewer()} gpu={accelerated()} warn={accelerated()&&warn()} zoom={zoom()}/>
            {extra()&&active()?<Text style={{fontSize:13,color:"#d2e5e2"}}>
              {[active()!.name,...infoKeys().map(exifValue)].filter(Boolean).join("  ·  ")}
            </Text>:null}
          </View>:<Scroll style={{flex: 1}}>
          <Scroll horizontal>
            <View style={{flexDirection: "row", gap: 8}}>
              {viewer().map(item => <View style={{gap: 8}}>
                <Text style={{color: "#ffffff"}}>{item.name + "  ·  " + item.frame.width + " × " + item.frame.height}</Text>
                <DevelopCanvas frame={item.frame} zoom={zoom()} fitWidth={viewer().length===1?(expanded()?960:580):300}
                  mode={selected().length===1 && selected()[0]===item.name && !before() && right()==="Edit" && scope()==="Selection" ? mark() : ""}
                  proposals={selected()[0]===item.name?proposals()?.map(p=>p.geometry):undefined}
                  radius={radius()/100} exposure={strength()} opacity={opacity()/100}
                  sample={(x,y)=>{mark.set("");apply("gray",{patch:{x,y}});}}
                  paint={layer=>{
                    if(layers().length>=64){failure.set("At most 64 masks per photo");return;}
                    edit({adjust:{local:[...layers(),layer]}});
                  }}/>
                {extra() ? <Text style={{color: "#d2e5e2"}}>{JSON.stringify(page().files.find(a => a.path === item.name)?.exif)}</Text> : null}
              </View>)}
            </View>
          </Scroll>
          </Scroll>}
          {strip()!=="Hide filmstrip"?<Scroll horizontal={strip()==="Horizontal strip"}
            style={strip()==="Horizontal strip"?{height:98,flexShrink:0}:{width:116,flexShrink:0}}>
            <View style={{flexDirection:strip()==="Horizontal strip"?"row":"column",gap:5}}>
              {page().files.map(f=><View role="button" focusable accessibilityLabel={f.path}
                focusVisibleStyle={{borderColor:"#ffe297",borderWidth:2}} onPress={()=>{
                  scope.set("Selection");mark.set("");selected.set([f.path]);view();
                }} style={{gap:3,width:106,padding:5,borderRadius:6,backgroundColor:selected().includes(f.path)?"#08776b":"#26393b"}}>
                {thumbnail()[f.path]?<Image src={thumbnail()[f.path]} style={{width:96,height:60,objectFit:"contain"}}/>:
                  <Text style={{color:"#ffffff",height:60}}>{f.format}</Text>}
                <Text style={{fontSize:12,color:"#ffffff"}}>{f.name}</Text>
              </View>)}
            </View>
          </Scroll>:null}
        </View> : layout()==="Map" ? (places()?
          <Places data={places()!} load={regions} open={showPlace}/>:
          <Text style={{flex:1,color:"#d2e5e2"}}>{t(page().root?"Loading map…":"Open a library first")}</Text>
        ) : <Scroll style={{flex: 1}}>
          {!page().files.length ? <View style={{gap: 12, paddingVertical: 54, paddingHorizontal: 20}}>
            <Text style={{fontSize: 23, color: "#ffffff"}}>{t(page().root ? "No matches" : "Your photo library")}</Text>
            <Text style={{color: "#c5d6d3"}}>{t(page().root ? "Choose another folder or clear search filters." : "Enter a library path to index photos or import a card. Originals stay in place.")}</Text>
          </View> : null}
          <View style={{...row, alignItems: "flex-start", gap: gap()}}>
            {page().files.map(a => <View role="button" focusable focusVisibleStyle={{borderWidth:2,borderColor:"#ffe297"}} accessibilityLabel={a.name+" · "+a.format+" · "+(a.edits.rating||0)+" ★"} accessibilityState={{selected:selected().includes(a.path)}} onPress={() => select(a.path)} style={{
              padding: 7, borderRadius: 7, backgroundColor: selected().includes(a.path) ? "#097568" : "#26393b",
              width: layout() === "Grid" ? edge() + 14 : "100%", flexDirection: layout() === "Grid" ? "column" : "row", gap: 6,
            }}>
              {thumbnail()[a.path] ? <Image src={thumbnail()[a.path]} style={{objectFit: "contain", width: edge(), height: edge() * 0.77}} /> :
                <View style={{backgroundColor: "#1c2d2e", width: edge(), height: edge() * 0.77, alignItems: "center", justifyContent: "center"}}>
                  <Text style={{color: "#c9dad7"}}>{a.format}</Text>
                </View>}
              <View style={{gap: 3, flexShrink: 1}}>
                <Text style={{fontSize: 14, color: "#ffffff"}}>{a.name}</Text>
                <View style={row}>
                  {a.edits.label != null ? <View style={{height: 10, width: 10, backgroundColor: colors[a.edits.label], borderRadius: 5}} /> : null}
                  <Text style={{color: "#daebe6", fontSize: 12}}>{(a.edits.rating ?? 0) + " ★  " + (a.edits.protect ? "Locked  " : "") + (a.linked ? "RAW + JPEG" : a.format)}</Text>
                </View>
                {extra() || layout() === "List" ? <Text style={{fontSize: 12, color: "#c7dcd6"}}>{[a.exif.shot_at, a.exif.camera, a.exif.lens, a.exif.exposure,
                  a.exif.iso ? "ISO " + a.exif.iso : "", byteSize(a.bytes)].filter(Boolean).join("  ·  ")}</Text> : null}
                {a.sequence ? <Text style={{color:"#b9e7df", fontSize:12}}>{t(a.cover ? "Cover" : "Sequence") + " · " + a.sequence}</Text> : null}
                {a.problem ? <Text style={{color: "#ffb299"}}>{a.problem}</Text> : null}
              </View>
            </View>)}
          </View>
        </Scroll>}
        {layout()!=="Map" && page().total > 48 ? <View style={row}>
          <Button text="Previous page" press={() => filter({offset: Math.max(0, page().offset - 48)})} />
          <Text style={{color: "#ffffff"}}>{1 + page().offset / 48 + " / " + (page().partial ? "…" : Math.ceil(page().total / 48))}</Text>
          <Button text="Next page" press={() => filter({offset: page().offset + 48})} />
        </View> : null}
      </View>
      {!expanded() ? <View style={{width: 296, backgroundColor: palette().surface}}>
        <Scroll style={{flex: 1}}><View style={panel}>
          <Choices values={["Edit", "Info", "Export", "Tasks", "Print", "Video", "Show"]} value={right()} choose={v => right.set(v)} />
          {viewer().length ? <Histogram data={viewer()[0].frame.histogram} /> : null}
          {right() === "Edit" || right() === "Info" ? <View style={{gap: 9}}>
            <Text style={title()}>{active()?.name || "Select a file"}</Text>
            <Text style={{color: palette().warning, fontSize: 13}}>{t("Same-name RAW and JPEG share ratings, labels and adjustments.")}</Text>
            {selected().some(path => page().files.some(a => a.path === path && a.sequence)) ? <View style={{gap:6}}>
              <Text style={title()}>{t("Apply edits to")}</Text>
              <Choices values={["Selection","Cover","Sequence"]} value={scope()} choose={v => scope.set(v)} />
              {active()?.sequence ? <Button text="Set as cover" active={active()?.cover} press={() => submit("cover")} /> : null}
            </View> : null}
            {active()?.problem ? <Text style={{color: palette().danger}}>{active()?.problem}</Text> : null}
            <View style={row}>
              {["undo", "redo", "reset"].map(s => <Button text={s} press={() => apply(s)} />)}
            </View>
          </View> : null}
          {right() === "Edit" ? <View style={{gap: 9}}>
            <View style={row}>
              <Button text={active()?.savedVersion ? "Replace saved version" : "Save version"} press={()=>apply("saveVersion")} />
              <Button text="Restore version" press={()=>apply("restoreVersion")} />
            </View>
            <Text style={small()}>{t("Save keeps one local version per photo group. Restore and reset affect only adjustments, crop, rotation and style. Both can be undone.")}</Text>
            {selected().length===1&&active()&&!["Video","Audio"].includes(active()!.format)?
              <PortableVersions root={page().root} path={selected()[0]} page={versions()} send={(action,options)=>{
                submit(action,options);
                if(action==="restorePortable"&&viewer().length)view();
              }}/>:null}
            <Text style={small()}>{t("Rating · 0–5 stars")}</Text>
            <View style={row}>{stars.map(n => <Button text={String(n)} active={edits().rating === n} press={() => edit({rating: n})} />)}</View>
            <Text style={small()}>{t("Color label · 0–9")}</Text>
            <View style={row}>{labels.map(n => <Button text={String(n)} dot={colors[n]} active={edits().label === n} press={() => edit({label: n})} />)}</View>
            <View style={row}>
              <Button text="No label" press={() => edit({label: null})} />
              <Button text={edits().protect ? "Unprotect" : "Protect"} active={!!edits().protect} press={() => edit({protect: !edits().protect})} />
            </View>
            {page().root?<LocalTrash plan={namePlan()} root={page().root} revision={page().revision} paths={selected()} protected={!!edits().protect} items={trash()} send={submit}/>:null}
            {renderable() ? <View style={{gap: 10}}>
              <Button text="Auto contrast and white balance" press={() => apply("auto")} />
              <Choices values={["Light", "Curves", "Detail", "Geometry", "White balance", "Masks", "Color", "Presets", "Advanced"]} value={section()} choose={s => {mark.set("");section.set(s);if(s==="Color")readMixer();}} />
              {section() === "Light" || section() === "Detail" ? (section() === "Light" ? tone : details).map(k =>
                <View style={row}>
                  <View style={{flex: 1}}><Text style={small()}>{t(k)}</Text></View>
                  <Button text="−" spoken={t("Decrease")+" · "+t(k)} press={() => adjust(k, +(value(k) - step(k)).toFixed(2))} />
                  <Text style={title()}>{String(value(k))}</Text>
                  <Button text="+" spoken={t("Increase")+" · "+t(k)} press={() => adjust(k, +(value(k) + step(k)).toFixed(2))} />
                </View>
              ) : null}
              {section()==="Curves"?<CurveEditor adjust={edits().adjust||{}} selection={JSON.stringify([page().root,selected(),scope()])}
                save={(key,points)=>edit({adjust:{[key]:points}})}/>:null}
              {section()==="Light"?<View style={{gap:7}}>
                <Text style={title()}>{t("Adaptive lighting")}</Text>
                <Text style={small()}>{t("HS uses pixel brightness. HQ also measures surrounding light.")}</Text>
                <Choices values={["HS","HQ"]} value={edits().adjust?.lightQuality||"HS"}
                  choose={lightQuality=>edit({adjust:{lightQuality}})}/>
                <View style={row}>{[0,25,50,75,100].map(n=>
                  <Button text={String(n)} active={value("dynamicLight")===n} press={()=>edit({adjust:{dynamicLight:n||null}})}/>)}</View>
              </View>:null}
              {section()==="Detail"?<View style={{gap:8}}>
                <Text style={title()}>{t("Noise reduction")}</Text>
                <Choices values={["fast","hq","hq2013","camera"]} value={edits().adjust?.nr?.method||""}
                  choose={method=>edit({adjust:{nr:{method}}})}/>
                <Choices values={["A","B"]} value={edits().adjust?.nr?.mode||"A"} choose={mode=>edit({adjust:{nr:{mode}}})}/>
                {["hotPixels","edgeNoise","moire","skin","grain","diffraction","purpleFringe","flare"].map(key=><View style={{gap:4}}>
                  <Text style={small()}>{t(key)}</Text>
                  <View style={row}>{[0,25,50,75,100].map(n=>
                    <Button text={String(n)} active={value(key)===n} press={()=>edit({adjust:{[key]:n||null}})}/>)}</View>
                </View>)}
                <Text style={small()}>{t("Grain size")}</Text>
                <Choices values={["Small","Medium","Large"]} value={edits().adjust?.grainSize||"Small"}
                  choose={grainSize=>edit({adjust:{grainSize}})}/>
                <Text style={title()}>{t("Dust correction")}</Text>
                <Text style={small()}>{edits().adjust?.dustReference||t("Choose a flat-field image of the same size.")}</Text>
                {field("dust","Reference path in library")}
                <Button text="Apply reference" press={()=>edit({adjust:{dustReference:lookup("dust")||null}})}/>
                <Button text="Clear reference" press={()=>edit({adjust:{dustReference:null}})}/>
              </View>:null}
              {section() === "Geometry" ? <View style={{gap: 9}}>
                <Choices values={["Rotate90", "Rotate180", "Rotate270", "FlipHorizontal", "FlipVertical"]} value={edits().orientation}
                  choose={v => edit({orientation: v === edits().orientation ? null : v})} />
                {field("crop", "Crop · x,y,width,height,angle")}
                <Button text="Apply crop" press={() => edit({crop: lookup("crop") || null})} />
                {["perspectiveX","perspectiveY"].map(k=><View style={{gap:4}}>
                  <Text style={small()}>{t(k)+"   "+value(k)}</Text>
                  <View style={row}>{[-10,-1,0,1,10].map(n=>
                    <Button text={n>0?"+"+n:String(n)} press={()=>adjust(k,n===0?0:Math.min(100,Math.max(-100,value(k)+n)))}/>)}</View>
                </View>)}
                {canCorrect()?<View style={{gap:4}}>
                  <Text style={small()}>{t("Fisheye correction")}</Text>
                  <View style={row}>{[0,25,50,75,100].map(n=>
                    <Button text={String(n)} active={value("lens.fisheye")===n} press={()=>adjust("lens.fisheye",n)}/>)}</View>
                </View>:null}
                <Button text="Reset geometry" press={() => edit({crop:null,orientation:null,
                  adjust:{perspectiveX:null,perspectiveY:null,lens:{fisheye:null}}})} />
              </View> : null}
              {section()==="White balance"?<View style={{gap:8}}>
                <View style={row}>
                  <Button text="Sample gray" active={mark()==="sample"} press={()=>markPhoto("sample")}/>
                  <Button text="As shot" active={!edits().adjust?.wb} press={()=>{mark.set("");edit({adjust:{wb:null}});}}/>
                </View>
                {mark()==="sample"?<Text style={small()}>{t("Click a neutral area in the photo.")}</Text>:null}
                {white().gains?<Text style={small()}>{"RGB   "+white().gains.map((v:number)=>v.toFixed(3)).join(" / ")}</Text>:null}
                <Choices values={automatic} value={white().mode} choose={applyWhite}/>
                <Text style={small()}>{t("Approximate temperature presets")}</Text>
                <Choices values={Object.keys(temperatures)} value={white().mode} choose={applyWhite}/>
                {["amber","green"].map(axis=><View style={row}>
                  <Text style={small()}>{t(axis==="amber"?"Blue / amber":"Magenta / green")}</Text>
                  <Button text="−" spoken={t("Decrease")+" · "+t(axis==="amber"?"Blue / amber":"Magenta / green")} press={()=>fine(axis,-1)}/>
                  <Text style={title()}>{String(white()[axis]||0)}</Text>
                  <Button text="+" spoken={t("Increase")+" · "+t(axis==="amber"?"Blue / amber":"Magenta / green")} press={()=>fine(axis,1)}/>
                </View>)}
                {["wb.temp","wb.tint"].map(k=><View style={row}>
                  <Text style={small()}>{t(k)}</Text>
                  <Button text="−" spoken={t("Decrease")+" · "+t(k)} press={()=>adjust(k,value(k)-step(k))}/>
                  <Text style={title()}>{String(value(k))}</Text>
                  <Button text="+" spoken={t("Increase")+" · "+t(k)} press={()=>adjust(k,value(k)+step(k))}/>
                </View>)}
              </View>:null}
              {section()==="Masks"?<View style={{gap:8}}>
                <Text style={small()}>{t("Choose a tool and drag on the photo. Choose it again to pan.")}</Text>
                <Button text="Find red eyes" press={findEyes}/>
                {proposals()?<View style={{gap:5}}>
                  <Text style={small()}>{proposals()!.length?t("Check the rings on the photo")+" · "+proposals()!.length:t("No paired red eyes found. Use the red-eye brush to select a pupil.")}</Text>
                  <View style={row}>
                    {proposals()!.length?<Button active text="Correct marked eyes" press={()=>{
                      const masks=proposals();
                      if(!masks||masks.length+layers().length>64){failure.set("At most 64 masks per photo");return;}
                      scope.set("Selection");edit({adjust:{local:[...layers(),...masks]}});eyes.set(null);
                    }}/>:null}
                    <Button text="Dismiss" press={()=>eyes.set(null)}/>
                  </View>
                </View>:null}
                <Choices values={["point","radial","gradient","brush","redEye","heal","soften"]} value={mark()} choose={markPhoto}/>
                <View style={row}>{(mark()==="heal"?[0.2,0.5,1,2,3]:[1,3,5,10,20,40]).map(n=><Button text={n+"%"} active={radius()===n} press={()=>radius.set(n)}/>)}</View>
                <Text style={small()}>{t("Radius · percent of the shorter edge")}</Text>
                <View style={row}>
                  <Button text="−" press={()=>strength.set(Math.max(-5,strength()-0.25))}/>
                  <Text style={title()}>{strength().toFixed(2)+" EV"}</Text>
                  <Button text="+" press={()=>strength.set(Math.min(5,strength()+0.25))}/>
                </View>
                <Text style={small()}>{t("Opacity")}</Text>
                <View style={row}>{[25,50,75,100].map(n=><Button text={n+"%"} active={opacity()===n} press={()=>opacity.set(n)}/>)}</View>
                {layers().map((layer,i)=><View style={{padding:8,gap:6,backgroundColor:palette().inset}}>
                  <Text style={title()}>{(i+1)+"  ·  "+t(layer.type)+"  ·  "+Math.round((layer.params.opacity??1)*100)+"%"}</Text>
                  <View style={row}>
                    <Button text="Apply values" press={()=>maskChange(i,{exposure:strength(),opacity:opacity()/100})}/>
                    <Button text={layer.params.bypass?"Enable":"Bypass"} press={()=>maskChange(i,{bypass:!layer.params.bypass})}/>
                    <Button text="Remove" press={()=>edit({adjust:{local:layers().filter((_,j)=>i!==j)}})}/>
                  </View>
                </View>)}
              </View>:null}
              {section() === "Color" ? <View style={{gap: 9}}>
                {field("balance","RGB offsets · −100 to 100")}
                <Button text="Monochrome" active={mono()} press={()=>mono.set(!mono())}/>
                {mono()?<View style={{gap:6}}>
                  {field("weights","RGB weights · default 21,72,7")}
                  {field("tintMono","Cool / warm · −100 to 100")}
                </View>:null}
                <View style={row}>
                  <Button text="Apply mixer" press={mixer}/>
                  <Button text="Reset mixer" press={()=>{mono.set(false);edit({adjust:{monochrome:null,balance:null}});}}/>
                </View>
                <Text style={small()}>{t("Assign source profile")}</Text>
                <Choices values={["Embedded", ...spaces]} value={edits().adjust?.assignIcc || "Embedded"}
                  choose={s => edit({adjust: {assignIcc: s === "Embedded" ? null : s}})} />
                {field("display", "Monitor ICC · library-relative path")}
                <Text style={small()}>{t("Soft proof · preview only")}</Text>
                <Choices values={["Off", "Printer profile", ...spaces]} value={proof()} choose={s => {proof.set(s); view();}} />
                {proof()==="Printer profile"?<View style={{gap:6}}>
                  {field("printer","RGB printer ICC path · default sRGB")}
                  <Button text="Apply printer profile" press={view}/>
                </View>:null}
                {proof()!=="Off"?proofOptions(true):null}
                {field("lut", "User LUT · library-relative .cube")}
                <Choices values={["rgb", "lab"]} value={mode()} choose={s => mode.set(s)} />
                <Button text="Add LUT" press={() => {
                  if (!lookup("lut").toLowerCase().endsWith(".cube")) {failure.set("Select a .cube file");return;}
                  edit({adjust: {luts: [...(edits().adjust?.luts || []), {path: lookup("lut"), mode: mode(), bypass: false}]}});
                }} />
                {(edits().adjust?.luts || []).map((layer: Fields, i: number) => <View style={{gap: 5}}>
                  <Text style={small()}>{layer.path + "  ·  " + layer.mode}</Text>
                  <View style={row}>
                    <Button text={layer.bypass ? "Enable" : "Bypass"} press={() => edit({adjust: {
                      luts: edits().adjust.luts.map((v: Fields, j: number) => i === j ? {...v, bypass: !v.bypass} : v)}})} />
                    <Button text="Remove" press={() => edit({adjust: {luts: edits().adjust.luts.filter((_: Fields, j: number) => i !== j)}})} />
                  </View>
                </View>)}
              </View> : null}
              {section() === "Presets" ? <View style={{gap: 9}}>
                <Text style={title()}>{t("Picture Control")}</Text>
                <Text style={small()}>{t("Current studio styles")}</Text>
                <View style={row}>
                  {["Natural","Flat","Vivid","Portrait"].map(style=><Button text={style}
                    active={edits().styleId==="znsh-v1-"+style.toLowerCase()}
                    press={()=>edit({styleId:"znsh-v1-"+style.toLowerCase()})}/>)}
                  <Button text="Off" active={!edits().styleId} press={()=>edit({styleId:null})}/>
                </View>
                <Text style={small()}>{t("Profile grid for previews and exports")}</Text>
                <View style={row}>
                  <Button text="65³" active={edits().adjust?.profileGrid!==33} press={()=>edit({adjust:{profileGrid:null}})}/>
                  <Button text="33³" active={edits().adjust?.profileGrid===33} press={()=>edit({adjust:{profileGrid:33}})}/>
                </View>
                <Text style={small()}>{t("The compact grid uses less memory and can change colors. Use 65³ for calibrated work.")}</Text>
                <Text style={small()}>{t("Quick adjustment")}</Text>
                <View style={row}>{[-2,-1,0,1,2].map(n=>
                  <Button text={String(n)} press={()=>edit({adjust:{contrast:n*8,saturation:n*10,
                    sharpen:{amount:Math.max(0,25+12*n)},midSharp:n*8,clarity:n*5}})}/>)}</View>
                <Text style={small()}>{t("Quick adjustment sets contrast, saturation, sharpening and clarity.")}</Text>
                <Text style={title()}>{t("Custom and camera profiles")}</Text>
                {edits().styleId?<Text style={small()}>{edits().styleId}</Text>:null}
                {field("style", "Profile ID in color-profiles")}
                <View style={row}>
                  <Button text="Set profile" press={()=>apply("setProfile",{name:lookup("style")})}/>
                  {canMatch()?<Button text="Match camera" press={()=>apply("setProfile",{name:lookup("style"),patch:{camera:true}})}/>:null}
                </View>
                <Text style={small()}>{t("Camera mode checks the profile model against the selected files.")}</Text>
                <Text style={small()}>{t("Different sensor values can become the same sRGB color. A fitted profile cannot recover lost detail or guarantee a pixel match. See the release notes for measured camera errors and separate synthetic results.")}</Text>
                <Text style={small()}>{t("Profile targets at 65³ are neutral error ≤ 5 LSB, dominant RMSE ≤ 1.5%, median error ≤ 1% and PSNR ≥ 37 dB.")}</Text>
                {field("profileFile","Profile JSON · absolute path")}
                <View style={row}>
                  <Button text="Verify calibration set" press={()=>{
                    calibration.set(null);
                    submit("examineProfile",{target:lookup("profileFile"),token:String(++calibrationRequest)});
                  }}/>
                  {calibrationDigest()?<Button text="Import verified profile" press={()=>submit("importProfile",{target:lookup("profileFile"),token:calibrationDigest()})}/>:
                    <Button text="Import profile" press={()=>submit("importProfile",{target:lookup("profileFile")})}/>}
                  <Button text="Export active profile" press={()=>submit("exportProfile",{target:lookup("profileFile")})}/>
                </View>
                <Text style={small()}>{t("Choose a JSON profile in color-profiles. Verification reads all four styles and their paired TIFFs. It does not change the files.")}</Text>
                {calibration()?<View style={{gap:6}}>
                  <Text style={title()}>{calibration()!.camera+" · "+calibration()!.version+" · "+calibration()!.shots+" "+t("exposures")}</Text>
                  <Text style={small()}>{t("Measured on these files at 65³. Verify the source of the samples separately.")}</Text>
                  {calibration()!.profiles.map((p:Fields)=><View style={{gap:3}}>
                    <Text style={small()}>{p.style+(p.style===calibration()!.selected?" · "+t("Selected profile"):"")}</Text>
                    <Text style={small()}>{t("Neutral error")+" "+p.neutralMaxLsb+" LSB · RMSE "+calibrationError(p.rmse)+" · p50 "+calibrationError(p.p50)+" · p99 "+calibrationError(p.p99)}</Text>
                    <Text style={small()}>{t("Shadow / midtone / highlight RMSE")+" "+p.zoneRmse.map(calibrationError).join(" / ")+" · PSNR "+(p.psnrDb==="infinite"?"∞":p.psnrDb.toFixed(2))+" dB"}</Text>
                  </View>)}
                </View>:null}
                <AdjustmentSets root={page().root} paths={selected()} scope={scope()} page={setPage()} review={setReview()} send={(action,args)=>{
                  setReview.set(null);
                  submit(action,args);
                  if(action==="applyPreset"&&viewer().length)view();
                }}/>
              </View> : null}
              {section() === "Advanced" ? <View style={{gap: 9}}>
                {field("patch", "Adjustment fields · JSON")}
                <Button text="Load current values" press={() => change("patch", JSON.stringify(edits().adjust || {}))} />
                <Button text="Apply fields" press={() => parse(lookup("patch"), a => edit({adjust: a}))} />
                <Text style={small()}>{t("Use curve, redCurve, greenCurve or blueCurve with pairs of input and output values from 0 to 1.")}</Text>
              </View> : null}
              <View style={row}>
                <Button text="Copy adjustments" press={copyEdits} />
                {clipboard() ? <Button text="Paste" press={pasteEdits} /> : null}
              </View>
              <View style={row}>
                {Object.keys(clipboard() || {}).map(key => <Button text={key} active={pasteKeys().includes(key)}
                  press={() => pasteKeys.set(pasteKeys().includes(key) ? pasteKeys().filter(k => k !== key) : [...pasteKeys(),key])} />)}
              </View>
            </View> : selected().length ? <Text style={small()}>{t("The selection contains a format without a development decoder. You can still edit metadata.")}</Text> : null}
          </View> : null}
          {right() === "Info" ? <View style={{gap: 10}}>
            {selected().length===1&&active()?.voice?<VoiceMemo value={active()!.voice!}
              root={page().root} protected={!!edits().protect} send={submit}/>:null}
            <Text style={title()}>{t("Location")}</Text>
            <Text style={small()}>{active()?.location?.gps?degrees(active()!.location!.gps!):t("No coordinates")}</Text>
            {active()?.location?.heading!=null?<Text style={small()}>{t("Heading")+"  "+active()!.location!.heading!.toFixed(1)+"°"}</Text>:null}
            <View style={row}>
              {active()?.location?.gps?<Button text="Copy location" press={()=>copiedPlace.set(active()?.location?.gps||"")}/>:null}
              {copiedPlace()?<Button text="Paste location" press={()=>edit({gps:copiedPlace()})}/>:null}
              <Button text="Remove location" press={()=>edit({hideGps:"1",hideHeading:"1",gps:null})}/>
              <Button text="Remove heading" press={()=>edit({hideHeading:"1"})}/>
              <Button text="Use original location" press={()=>edit({gps:null,hideGps:null,hideHeading:null})}/>
            </View>
            {copiedPlace()?<Text style={small()}>{t("Paste location")+" · "+degrees(copiedPlace())}</Text>:null}
            <Text style={small()}>{t("Original EXIF stays unchanged. Copies omit EXIF after location edits.")}</Text>
            <MetadataFields selection={JSON.stringify([page().root,selected()])} edits={edits()} capture save={edit}/>
            <Text style={title()}>{t("Metadata templates")}</Text>
            {field("metadataName","Template name")}
            {field("metadataFields","Fields as JSON · null clears a field")}
            <Button text="Copy current fields" press={() => {
              const values: Fields = {};
              for (const k of metadataKeys) if (edits()[k] !== undefined) values[k] = edits()[k];
              change("metadataFields",JSON.stringify(values));
            }} />
            <View style={row}>
              <Button text="Save template" press={() => parse(lookup("metadataFields"),patch => submit("saveMetadata",{name:lookup("metadataName"),patch}))} />
              <Button text="Preview fields" press={() => submit("previewMetadata",{name:lookup("metadataName")})} />
            </View>
            {Object.keys(metadata()).length ? <View style={{gap: 7}}>
              <Text style={small()}>{JSON.stringify(metadata())}</Text>
              <Button literal text={t("Apply to")+" "+selected().length+" "+t("selected")} press={() => edit(metadata())} />
            </View> : null}
            <Text style={title()}>{t("Export metadata")}</Text>
            {field("tableColumns","Columns · separated by commas")}
            {field("tablePath","New CSV or TXT · absolute path")}
            <Button text={selected().length ? "Export selected rows" : "Export entire catalog"} press={() => submit("table",{target:lookup("tablePath"), name:lookup("tableColumns")})} />
            <Text style={title()}>{t("EXIF")}</Text>
            <Button text="Choose visible fields" active={choosing()} press={()=>choosing.set(!choosing())}/>
            {choosing()?<View style={{gap:6}}>
              <Text style={small()}>{t("Choose fields in display order, then save settings.")}</Text>
              {infoKeys().map((k,i)=><View style={row}>
                <Button text={exifCaption(k)} active press={()=>{
                  if(infoKeys().length>1)customPanel.set(infoKeys().filter(key=>key!==k));
                }}/>
                {i>0?<Button text="↑" press={()=>moveField(i,-1)}/>:null}
                {i<infoKeys().length-1?<Button text="↓" press={()=>moveField(i,1)}/>:null}
              </View>)}
              <View style={row}>
                {defaultPanel.filter(k=>!infoKeys().includes(k)).map(k=>
                  <Button literal text={"+ "+t(exifCaption(k))} press={()=>customPanel.set([...infoKeys(),k])}/>)}
              </View>
              <Button text="Use grouped fields" press={()=>customPanel.set([])}/>
              <Button text="Save settings" active press={()=>saveSettings("preferences")}/>
            </View>:null}
            {customPanel().length?customPanel().map(k=><Text style={small()}>{t(exifCaption(k))+"   "+(exifValue(k)||"—")}</Text>):
              Object.keys(groups).map(name=>groups[name].some(k=>!!exifValue(k))?<View style={{gap:5}}>
                <Text style={title()}>{t(name)}</Text>
                {groups[name].map(k=>exifValue(k)?<Text style={small()}>{t(exifCaption(k))+"   "+exifValue(k)}</Text>:null)}
              </View>:null)}
          </View> : null}
          {right() === "Export" ? <View style={{gap: 11}}>
            {field("destination", "Output directory · absolute path")}
            {field("exportName", "Template · {stem}, {date}, {seq}")}
            <Choices values={["jpeg", "tiff8", "tiff16",...(page().heif?["heif-hlg","heif-pq"]:[])]} value={output().format} choose={v => output.set({...output(), format: v})} />
            {!page().heif && page().root?<Text style={small()}>{t("HEIF needs the nxheif component.")}</Text>:null}
            {isHeif()?<Text style={small()}>{t("10-bit BT.2020 · up to 50 MP. SDR whites map to HDR reference white. Copies omit EXIF, XMP and ICC.")}</Text>:null}
            {output().format === "jpeg" || isHeif() ? <View style={{gap: 5}}>
              <Text style={small()}>{t(isHeif()?"HEIF quality":"JPEG quality")}</Text>
              <Choices values={["1", "2", "3", "4", "5"]} value={String(output().quality)} choose={v => output.set({...output(), quality: Number(v)})} />
            </View> : <Button text="LZW compression" active={output().lzw} press={() => output.set({...output(), lzw: !output().lzw})} />}
            {!isHeif()?<View style={{gap:5}}>
              <Text style={small()}>{t("Convert to")}</Text>
              <Choices values={["Source", ...spaces]} value={output().space} choose={s => output.set({...output(), space: s})} />
            </View>:null}
            <Text style={small()}>{t("Resize")}</Text>
            <Choices values={["original", "long", "short", "percent"]} value={output().size} choose={v => output.set({...output(), size: v})} />
            {output().size !== "original" ? field("length", output().size === "percent" ? "Percentage" : "Pixels") : null}
            {[["enlarge", "Allow enlargement"], ["keep_icc", "Embed ICC"], ["keep_xmp", "Include XMP"], ["keep_exif", "JPEG · keep EXIF and GPS"]].map(([key, label]) =>
              (isHeif()?key==="enlarge":key !== "keep_exif" || output().format === "jpeg") ? <Button text={label} active={!!output()[key]} press={() => output.set({...output(), [key]: !output()[key]})} /> : null)}
            <Text style={small()}>{t("Original EXIF stays unchanged. Copies omit EXIF after location edits.")}</Text>
            <Text style={small()}>{t("Existing files are kept. XMP may include GPS coordinates and author details.")}</Text>
            <Watermark value={credit()} set={credit.set} request={requestStamp} preview={sample().token===stampToken()?sample().src:""}/>
            <Button text="Estimate size" press={() => exportImages("estimate")} />
            <Button text="Export selection" active press={() => { exportImages("export"); right.set("Tasks"); }} />
            <Text style={title()}>{t("Batch recipes")}</Text>
            <Text style={small()}>{t("Save the adjustments of one selected photo with the export settings and filename template. Running a recipe changes only the exported copies.")}</Text>
            {field("recipe","Recipe name")}
            <View style={row}>
              <Button text="Save new recipe" press={()=>batchRecipe("saveRecipe")} />
              <Button text="List recipes" press={()=>submit("recipes")} />
              {recipes().map(name=><Button literal text={name} active={lookup("recipe")===name} press={()=>{
                fields.set({...fields(),recipe:name});recipe.set(null);
              }}/>)}
            </View>
            <Choices values={["Selection","All matching files"]} value={allMatches()?"All matching files":"Selection"}
              choose={v=>{allMatches.set(v==="All matching files");recipe.set(null);}}/>
            <Button text="Review batch" press={()=>batchRecipe("reviewRecipe")} />
            {recipe()&&recipe()!.name===lookup("recipe").trim()&&recipe()!.target===lookup("destination")?<View style={{gap:7}}>
              <Text style={title()}>{recipe()!.name+" · "+recipe()!.files+" · "+recipe()!.output.format}</Text>
              <Text style={small()}>{recipe()!.first+" … "+recipe()!.last}</Text>
              <Text style={small()}>{recipe()!.target+" · "+recipe()!.template}</Text>
              <Text style={small()}>{[recipe()!.style,...recipe()!.adjustments].filter(Boolean).join(", ")}</Text>
              <Text style={small()}>{recipe()!.output.size+" · "+recipe()!.output.length+" · "+recipe()!.output.space+" · Q"+recipe()!.output.quality}</Text>
              {recipe()!.output.credit?<Text style={small()}>{t("Watermark")+" · "+recipe()!.output.credit.content+" · "+t(recipe()!.output.credit.position)}</Text>:null}
              {recipe()!.output.keep_exif||recipe()!.output.keep_xmp?<Text style={{color:palette().danger}}>
                {t("Metadata may include GPS and author details.")+" "+(recipe()!.output.keep_exif?"EXIF ":"")+(recipe()!.output.keep_xmp?"XMP":"")}
              </Text>:null}
              <Button active text="Run reviewed batch" press={()=>batchRecipe("runRecipe")}/>
            </View>:null}
          </View> : null}
          {right() === "Show" ? <View style={{gap: 9}}>
            <Text style={title()}>{t("Display")}</Text>
            <Button text="Current display" active={!monitor()} press={()=>monitor.set("")}/>
            {displays().map(d=><Button literal text={d.name||d.id} active={monitor()===d.id} press={()=>monitor.set(d.id)}/>)}
            <Button text="Full screen" active={projecting()} press={fullScreen}/>
            <Text style={title()}>{t("Slideshow")}</Text>
            <Text style={small()}>{t("Show developed photos on this page, in the current sort order.")}</Text>
            {field("seconds", "Seconds per photo")}
            <Text style={small()}>{t("Transition")}</Text>
            <View style={row}>{transitions.map(mode=><Button text={mode} active={transition()===mode} press={()=>transition.set(mode)}/>)}</View>
            <Text style={small()}>{t("Soundtrack")}</Text>
            <View style={row}>{tracks.map(track=><Button text={track} active={music()===track} press={()=>music.set(track)}/>)}</View>
            {music()==="Custom"?field("track","Audio path inside the library"):null}
            <Button text="Start show" active press={startShow}/>
            <Button text="Loop" active={sheet().loop} press={() => sheet.set({...sheet(), loop: !sheet().loop})} />
          </View> : null}
          {right() === "Video" ? <View style={{gap: 9}}>
            <Text style={title()}>{t("Video tools")}</Text>
            <Text style={small()}>{t("Open a video with View / Compare. Index variable frame rates with FFprobe, or enter a fixed rate below. Preview accuracy depends on the system decoder.")}</Text>
            {field("ffprobe","Installed FFprobe · absolute path")}
            {media()?<Button text="Index video frames" active={indexed()} press={()=>positionVideo(0,true)}/>:null}
            {field("fps", "Frames per second")}
            {field("ffmpeg", "Installed FFmpeg · absolute path")}
            {field("videoOutput", "New .png frame or .mp4 clip path")}
            <Button text="Save current frame" press={() => videoExport(true)} />
            <View style={row}>
              <Button text={"In   " + lookup("in")} press={() => change("in", time().toFixed(3))} />
              <Button text={"Out   " + lookup("out")} press={() => change("out", time().toFixed(3))} />
            </View>
            <Text style={small()}>{t("Stream copy may start at an earlier keyframe.")}</Text>
            <Button text="Save clip" press={() => videoExport(false)} />
          </View> : null}
          {right() === "Print" ? <View style={{gap: 9}}>
            <Text style={title()}>{t("Print layout")}</Text>
            <Choices values={["A3","A4","A5","Letter","4x6"]} value={sheet().paper} choose={s => sheet.set({...sheet(),paper: s})} />
            <View style={row}>
              <Button text="Landscape" active={sheet().landscape} press={() => sheet.set({...sheet(),landscape: !sheet().landscape})} />
              <Button text="One per page" press={() => {change("rows","1"); change("columns","1");}} />
            </View>
            {field("rows","Rows")}{field("columns","Columns")}{field("margin","Margin · mm")}{field("gutter","Gutter · mm")}{field("dpi","Resolution · 72–300 dpi")}
            {field("printer","RGB printer ICC path · default sRGB")}
            <Button text={sheet().relative ? "Relative colorimetric" : "Perceptual"} press={() => sheet.set({...sheet(),relative: !sheet().relative})} />
            <Watermark value={credit()} set={credit.set} request={requestStamp} preview={sample().token===stampToken()?sample().src:""}/>
            {proofOptions(false)}
            <Button text="Output sharpening" active={sheet().sharpen} press={() => sheet.set({...sheet(), sharpen: !sheet().sharpen})} />
            <Button text="Preview first page" press={() => printSheet("sheet")} />
            {proofPage().src ? <Image src={proofPage().src} style={{width: 265,height: 350,objectFit: "contain",backgroundColor: "#dfebe9"}} /> : null}
            {proofPage().pages ? <Text style={small()}>{String(proofPage().pages) + " pages"}</Text> : null}
            {field("pdf","New PDF · absolute file path")}
            <Button active text="Save print PDF" press={() => printSheet("print")} />
            {proofPage().url ? <Button text="Open PDF to print" press={async () => {
              try { if (!(await openUrl(proofPage().url)).opened) failure.set("Open the saved PDF in your print application"); }
              catch { failure.set("Open the saved PDF in your print application"); }
            }} /> : null}
          </View> : null}
          {right() === "Tasks" ? <View style={{gap: 10}}>
            <Text style={title()}>{t("Library tasks")}</Text>
            {draftReady()?<View style={{backgroundColor:palette().background,gap:8,padding:10}}>
              <Text style={title()}>{t("Interrupted library task")}</Text>
              <Text style={small()}>{t("Review these changes against the current files. They may already have been saved.")}</Text>
              <Button text="Review interrupted task" press={()=>draftAction("reviewDraft")}/>
              {draftReview()?<View style={{gap:7}}>
                {draftReview()!.unavailable?<Text style={small()}>{t("Cannot read this draft or its source files. Restore missing files and refresh the library before trying again.")}</Text>:<View style={{gap:7}}>
                  <Text style={small()}>{draftReview()!.text}</Text>
                  <View style={row}>
                    {draftReview()!.from?<Button text="Previous" press={()=>draftAction("reviewDraft",draftReview()!.from-1400)}/>:null}
                    {draftReview()!.more?<Button text="Next" press={()=>draftAction("reviewDraft",draftReview()!.from+1400)}/>:
                      draftReview()!.kind==="import"?<Button text="Restore import form" press={()=>draftAction("applyDraft")}/>:
                      <Button literal text={(draftReview()!.kind==="applyNames"?t("Confirm file changes"):t("Apply recovered edits"))+" · "+draftReview()!.count} press={()=>draftAction("applyDraft")}/>}
                  </View>
                </View>}
                {discardDraft()?<View style={row}>
                  <Button text="Confirm discard" press={()=>draftAction("discardDraft")}/>
                  <Button text="Cancel" press={()=>discardDraft.set(false)}/>
                </View>:<Button text="Discard draft" press={()=>discardDraft.set(true)}/>}
              </View>:null}
            </View>:null}
            {libraryJobs().length?<View style={{gap:6}}>
              {libraryJobs().map(job=><View style={{padding:8,backgroundColor:palette().background,gap:4}}>
                <Text style={title()}>{"#"+job.id+" · "+t(job.name)}</Text>
                <Text style={{...small(),color:job.state==="failed"?palette().danger:palette().muted}}>{taskStats(job)}</Text>
                {job.state==="queued"?<Button literal text={t("Remove from queue")+" · #"+job.id} press={()=>changeJobs("removeQueued:"+job.id)}/>:null}
              </View>)}
              <Button text="Clear finished tasks" press={()=>changeJobs("clearLibraryTasks")}/>
            </View>:<Text style={small()}>{t("No library tasks")}</Text>}
          {incoming().length?<View style={{gap:7}}>
            <Button text="Review upload" active={uploadOffset()>=0} press={()=>uploadOffset.set(uploadOffset()>=0?-1:0)}/>
            {uploadOffset()>=0?<View style={row}>
              <Text style={small()}>{t("Imported files")+" · "+(uploadOffset()+1)+"–"+Math.min(uploadOffset()+32,incoming().length)+" / "+incoming().length}</Text>
              {uploadOffset()>0?<Button text="Previous" press={()=>uploadOffset.set(uploadOffset()-32)}/>:null}
              {uploadOffset()+32<incoming().length?<Button text="Next" press={()=>uploadOffset.set(uploadOffset()+32)}/>:null}
              <Button text="Use current selection" press={()=>uploadOffset.set(-1)}/>
            </View>:null}
          </View>:null}
          <UploadPanel library={submit} bridge={cloud} root={page().root} paths={uploadOffset()>=0?incoming().slice(uploadOffset(),uploadOffset()+32):selected()} />
            {batch().root===page().root ? <View style={row}>
              <Text style={small()}>{batch().summary}</Text>
              {batch().active?<Button text="Cancel exports" press={()=>submit("cancelExports")}/>:null}
            </View>:null}
            <Button text="Save failure report" press={() => submit("failures")} />
            {jobs().length === 0 ? <Text style={small()}>{t("No export tasks")}</Text> : null}
            {jobs().map(j => <View style={{padding: 8, backgroundColor: palette().background, gap: 5}}>
              <Text style={title()}>{j.source}</Text>
              <Text style={small()}>{j.state}</Text>
              {j.destination?<Text style={small()}>{j.destination}</Text>:null}
              {j.state==="queued"&&!batch().active?<Button text="Resume export" press={()=>submit("resumeExport",{id:j.id})}/>:null}
              {j.error ? <Text style={{color: palette().danger}}>{j.error}</Text> : null}
              {["failed", "interrupted", "cancelled"].includes(j.state) ? <View style={row}>
                <Button text="Retry" press={() => submit("retry", {id: j.id})} />
                <Button text="Skip" press={() => submit("skip", {id: j.id})} />
              </View> : null}
            </View>)}
          </View> : null}
        </View></Scroll>
      </View> : null}
    </View>
    {draftReady()&&right()!=="Tasks"?<View style={{...row,padding:8,backgroundColor:palette().surface}}>
      <Button text="Review interrupted task" press={()=>{expanded.set(false);right.set("Tasks");draftAction("reviewDraft");}}/>
    </View>:null}
    {page().recovered ? <View style={{...row,padding:10,backgroundColor:palette().surface}}>
      <Text style={{...small(),flex:1,color:palette().danger}}>{t("External edits kept. Your draft is saved separately.")+" "+page().recovered}</Text>
      <Button text="Dismiss" press={()=>submit("acknowledgeRecovery",{name:page().recovered})}/>
    </View> : null}
    <View style={{...row, padding: 10, backgroundColor: palette().surface}}>
      <Text style={{...small(), flex: 1, color: failure() ? palette().danger : palette().text}}>
        {libraryMessage(failure()) || progress() || (indexing()
          ? t("You can browse photos. Changes wait for indexing to finish or stop.")
          : libraryMessage(notice()) || (!page().root ? t("Open a folder to begin") : ""))}
      </Text>
      {indexing() ? <IndexControls inline state={indexing()!} command={op=>backend.command(op)}/>
        : pending() > 0 ? <Button text="Cancel" press={() => backend.command("cancel")} /> : null}
    </View>
  </View>;
}
function App() {
  return <Window id="main" title="Imaging workstation">
    <ReleaseGate bridge={cloud} render={()=><SyncPanel bridge={cloud}><Studio /></SyncPanel>}/>
  </Window>;
}
mount(App);
