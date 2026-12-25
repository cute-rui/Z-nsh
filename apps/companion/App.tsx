import { IndexControls, type IndexState, AdjustmentSets, type SetPage, type SetReview, PortableVersions, type VersionPage, MetadataFields, metadataKeys, exifGroups, exifCaption, exifField, degrees } from "sync-panel";
import { ThemePanel, icon, cloudSource } from "sync-panel";
import { Application } from "nsh/desktop";
import { palette, focusRing, highContrast, toggleContrast, byteSize, distance } from "sync-panel";
import { CompareDialog, PhotoDialog, type PhotoFrame } from "./PhotoDialog";
import process from "process";
import { VoiceMemo, Watermark, type CreditMark, LocalTrash, Updates, UploadPanel, ReleaseGate, SyncPanel, language, t, libraryMessage, libraryRevision } from "sync-panel";
import { CameraLink, CloudSync, Gallery } from "companion-camera";
import { fontScale, Picker, cleanup, Image, keyboardFrame, mount, safeAreaInsets, Scroll, type ScrollRef, signal, Storage, Text, View } from "nsh";
import { Input } from "nsh/base";

const cloud = new CloudSync();
const camera = new CameraLink();
const parallel = new CameraLink();
const gallery = new Gallery();
const platform = JSON.parse(camera.command("config"));
const row = {flexDirection: "row" as const, flexWrap: "wrap" as const, alignItems: "center" as const, gap: 7};
const card = () => ({padding: 14, gap: 11, backgroundColor: palette().surface, borderRadius: 14});
const title = () => ({fontSize: 19, color: palette().text, fontWeight: "600" as const});
const note = () => ({color: palette().muted, fontSize: 13});
type Data = Record<string, any>;

function Button(props: {literal?: boolean, text: string, press: () => void, active?: boolean}) {
  return <View role="button" focusable focusVisibleStyle={focusRing()}
    accessibilityLabel={props.literal?props.text:t(props.text)}
    accessibilityState={props.active===undefined?{}:{pressed:props.active}} onPress={props.press} style={{maxWidth:"100%",minHeight: 48, minWidth: 48, alignItems: "center", justifyContent: "center", borderRadius: 9, paddingVertical: 11, paddingHorizontal: 12,
      backgroundColor: props.active ? palette().active : palette().control}}>
    {!props.literal&&!highContrast()&&icon(props.text)?<Image src={icon(props.text)} style={{width:18,height:18}}/>:null}
    <Text style={{color: props.active ? palette().onActive : palette().text, fontSize: 14}}>{props.literal ? props.text : t(props.text)}</Text>
  </View>;
}
function Field(props: {name: string, value: string, change: (v: string) => void, secret?: boolean}) {
  return <View style={{gap: 4}}>
    <Text style={note()}>{t(props.name)}</Text>
    <Input accessibilityLabel={t(props.name)} value={props.value} masked={!!props.secret} onChange={({value}) => props.change(value)} autoCorrect={false} autoCapitalize="none"
      style={{color: palette().text, minHeight:48, fontSize: 16, padding: 10, backgroundColor: palette().inset, borderRadius: 9}} />
  </View>;
}
function setting(code: number, value: number) {
  if (code === 0x5007) return "ƒ/" + (value / 100).toFixed(1);
  if (code === 0x500d) return value >= 10000 ? value / 10000 + " s" : value ? "1/" + Math.round(10000 / value) + " s" : "Auto";
  if (code === 0x500f && value === 65535) return "Auto";
  if (code === 0x5010) return (value / 1000).toFixed(2) + " EV";
  if (code === 0x5005) return ["", "Manual", "Auto", "One push", "Daylight", "Fluorescent", "Tungsten", "Flash", "Cloudy", "Shade"][value] || String(value);
  if (code === 0x500a) return ["", "Manual", "Auto", "Macro"][value] || String(value);
  return String(value);
}
function toggle<T>(list: T[], value: T) { return list.includes(value) ? list.filter(item => item !== value) : [...list, value]; }

function CloudPhotos(props:{root:string,open:(path:string)=>void}){
  const query=signal("");
  const offset=signal(0);
  const online=signal(false);
  const files=()=>{
    const source=cloudSource();
    if(!source || props.root!==source.root)return [];
    const q=query().trim().toLowerCase();
    return source.media.filter(path=>(!online()||source.online.has(path))&&(!q||path.toLowerCase().includes(q)));
  };
  const start=()=>Math.min(offset(),Math.max(0,Math.ceil(files().length/24)-1)*24);
  return <View style={card()}>
    <Text style={title()}>{t("Cloud library")}</Text>
    {!cloudSource()?<Text style={note()}>{t("Open Cloud sync to connect a library or check the latest sync.")}</Text>:
    props.root!==cloudSource()?.root?<Text style={note()}>{t("Open the same library in Settings and Cloud sync.")}</Text>:
    <View style={{gap:8}}>
      <Field name="Search synced paths" value={query()} change={s=>{query.set(s);offset.set(0);}}/>
      <View style={row}>
        <Button text="All files" active={!online()} press={()=>{online.set(false);offset.set(0);}}/>
        <Button text="Cloud only" active={online()} press={()=>{online.set(true);offset.set(0);}}/>
        <Text style={note()}>{files().length}</Text>
      </View>
      {files().slice(start(),start()+24).map(path=><View style={{gap:5}}>
        <Text style={note()}>{path}</Text>
        {cloudSource()?.online.has(path)?
          <Button literal text={t("Download")+" · "+path.split("/").pop()} press={()=>cloudSource()?.download(path)}/>:
          <Button literal text={t("Show in library")+" · "+path.split("/").pop()} press={()=>props.open(path)}/>}
      </View>)}
      <View style={row}>
        {start()>0?<Button text="Previous page" press={()=>offset.set(start()-24)}/>:null}
        {start()+24<files().length?<Button text="Next page" press={()=>offset.set(start()+24)}/>:null}
      </View>
    </View>}
  </View>;
}

function Companion() {
  const tab = signal("Cameras");
  let scanningCamera=false;
  const code=signal({id:"",qr:""});
  const scanned=signal<Data|null>(null);
  function beginScan(type:"camera"|"nfc"){
    scanned.set(null);error.set("");
    const result=JSON.parse(cloud.command("scan:"+type));
    scanningCamera=!!result.waiting;
    if(!scanningCamera)error.set(t("Scanner unavailable"));
  }
  function displayCode(id:string){
    if(code().id===id){code.set({id:"",qr:""});return;}
    const target=state().cameras[id];
    const result=JSON.parse(cloud.command(JSON.stringify({action:"cameraCode",text:target.alias,path:target.address})));
    if(result.qr)code.set({id,qr:result.qr});
    else error.set(t("Use a camera with a local IPv4 address"));
  }
  const news = signal<Data>({});
  function checkNews(){
    if(!platform.android)return;
    const current = JSON.parse(cloud.command(JSON.stringify({action:"release.features"})));
    if(JSON.stringify(news())!==JSON.stringify(current))news.set(current);
    if(current.build&&!state().recording&&!state().bracketing&&!state().remaining&&!progress()){
      camera.command(JSON.stringify({action:"radio",operation:"notice",build:current.build}));
    }
  }
  let body!: ScrollRef;
  const frame = signal<Data|null>(null);
  const grid = signal(false);
  const logFamily=signal("Library LUT");
  const backgroundShots=signal(false);
  const frozen = signal(false);
  const frameWidth = signal(240);
  const externalEdge=signal(1280);
  const elapsed = signal(0);
  let tap = [0,0];
  let acknowledged = 0;
  const state = signal<Data>({status: "Disconnected", cameras: {}, controls: [], files: [], presets: []});
  const credit=signal<CreditMark|null>(null);
  const sample=signal({token:"",src:""});
  const stampToken=()=>JSON.stringify([page().root,page().revision,paths()[0],credit()]);
  function requestStamp(){local("creditPreview",{output:{credit:credit()},token:stampToken()});}
  const namePlan=signal<{token:string,digest:string,changes:[string,string][],albums:number}|null>(null);
  const cacheSizes=signal<number[]>([]);
  const trash=signal<{path:string,id:string,bytes:number,removed:number}[]>([]);
  const page = signal<Data>({files: [], total: 0, offset: 0, albums: []});
  const controls = signal<Data>({port: String(platform.port), interval: "2", count: "1", reserve: "512"});
  const auto = signal<Data>({});
  const rule = signal<Data>({enabled:false, kind:"JPEG", protected:false, rating:0, from:"", until:"", wifi_only:true});
  const revise = (patch: Data) => rule.set({...rule(),...patch});
  let attempted = "";
  let lastNetwork = "";
  let requestedRetry = "";
  async function remember(id: string) {
    const preference = id ? {id, root:currentRoot(), address:state().cameras[id].address} : {};
    try {
      if (id) await Storage.setItem("camera-link", JSON.stringify(preference));
      else await Storage.removeItem("camera-link");
      auto.set(preference);
      attempted = state().connected ? lastNetwork : "";
    } catch { error.set("Could not save the camera preference"); }
  }
  const paths = signal<string[]>([]);
  const fix=signal<Data>({});
  let fixId=0;
  let fixSelection="";
  const locationSelection=()=>JSON.stringify([currentRoot(),...paths()]);
  function locate() {
    fixSelection=locationSelection();
    fixId=Date.now();
    fix.set({});
    radio("locate",{fixId});
  }
  const handles = signal<number[]>([]);
  const cardFile=()=>handles().length===1?state().files.find((f:Data)=>f.handle===handles()[0]):null;
  const fileReview=()=>JSON.stringify([state().id,state().cardRevision,cardFile()]);
  function cardWrite(remove:boolean) {
    if (!cardFile() || (remove && (confirm()!==fileReview()||cardFile().protected))) return;
    doCamera(remove?"deleteFile":"protectFile",{photo:cardFile(),id:state().id,revision:state().cardRevision,confirmed:remove});
    confirm.set("");handles.set([]);remote.set({});
  }
  const viewer = signal<PhotoFrame[]>([]);
  const enlarged = signal(false);
  const pair=signal(false);
  let viewId=0;
  function dismissViewer(){
    viewId++;enlarged.set(false);pair.set(false);viewer.set([]);
  }
  function movePhoto(step:number) {
    const images=page().files.filter((a: Data) => ["JPEG","PNG","TIFF","WebP","BMP","HEIF","RAW"].includes(a.format)&&(!["HEIF","RAW"].includes(a.format)||!!thumbnails()[a.path]||a.path===viewer()[0]?.name));
    const next=images[images.findIndex((a:Data)=>a.path===viewer()[0]?.name)+step];
    if (next) {
      paths.set([next.path]);view(false);
    }
  }
  const full = signal(false);
  const thumbnails = signal<Data>({});
  const galleryWidth=signal(268);
  function tileWidth(){
    const available=Math.max(1,Math.floor(galleryWidth()));
    const minimum=Math.max(122,Math.min(238,122*fontScale()));
    const columns=Math.max(1,Math.floor((available+row.gap)/(minimum+row.gap)));
    return Math.floor((available-(columns-1)*row.gap)/columns);
  }
  const tileHeight=()=>Math.max(60,Math.floor((tileWidth()-12)*0.75));
  const versions=signal<VersionPage|null>(null);
  const setPage=signal<SetPage|null>(null);
  const indexing=signal<IndexState|null>(null);
  const setReview=signal<SetReview|null>(null);
  const template = signal<Data>({});
  const scores = signal<[string,number][]>([]);
  const batch=signal<{root:string,active:boolean,summary:string}>({root:'',active:false,summary:''});
  const exports = signal<Data[]>([]);
  const quality = signal(4);
  const exportEdge=signal(0);
  const localMessage = signal("");
  const arranging=signal("");
  const remote = signal<Data>({});
  const delay = signal(0);
  const error = signal("");
  const confirm = signal("");
  const album = signal("");
  const password = signal("");
  const progress = signal("");
  const memo=signal<Data>({});
  let releasedMemo="";
  function recordMemo(){
    const file=original();
    if(!file || !file.exif.sha1_head || file.voice || memo().id)return;
    const id=String(Date.now());
    memo.set({id,path:file.path,identity:file.exif.sha1_head,root:page().root});
    radio("recordMemo",{id,title:t("Recording voice memo"),stop:t("Stop memo"),cancel:t("Cancel")});
  }
  function releaseMemo(id:string){
    releasedMemo=id;
    radio("releaseMemo",{id});
    if(id===memo().id)memo.set({});
  }
  const phoneReview=signal<Data|null>(null);
  const shared=signal<string[]>([]);
  const acceptedShare=signal<string[]>([]);
  let shareId=0;
  const picked=signal<Data>({});
  const ingestId=signal("");
  function phoneSettings(){
    return {version:1,language:language(),quality:quality(),reserve:Number(get("reserve")),
      grid:grid(),count:Number(get("count")),interval:Number(get("interval"))};
  }
  async function readSettings(){
    phoneReview.set(null);
    try{
      const [item]=await Picker.pickFiles({filters:[{name:"JSON",extensions:["json"]}],maxSize:8192});
      if(!item)return;
      if(!item.file)throw new Error();
      local("reviewPhoneSettings",{patch:JSON.parse(await item.file.text())});
    }catch{error.set(t("Unsupported companion settings file"));}
  }
  function importShare(){
    if(!currentRoot()||ingestId()||!shared().length)return;
    const token="shared-"+(++shareId);
    acceptedShare.set([...shared()]);ingestId.set(token);
    local("import",{scope:"shared",token,root:currentRoot(),paths:acceptedShare()});
  }
  function discardPicker(){
    const id=picked().id;
    if(id)radio("releaseMedia",{id});
    picked.set({});ingestId.set("");
  }
  function importPicked(){
    if(!picked().source||ingestId()||!currentRoot())return;
    ingestId.set(picked().id);
    local("import",{scope:"picker",root:currentRoot(),import:{source:picked().source,folder:"Pictures/Imported/{date}",template:"{stem}"}});
  }
  const root = signal(process.dataDir ? process.dataDir + "/Library" : "");
  const currentRoot = signal("");
  const original = () => page().files.find((f: Data) => f.path === paths()[0]);
  const get = (k: string) => controls()[k] ?? "";
  const set = (k: string, v: string) => controls.set({...controls(), [k]: v});
  const field = (k: string, label: string) => <Field name={label} value={get(k)} change={v => set(k, v)} />;
  const doCamera = (action: string, options: Data = {}) => {
    const problem = camera.command(JSON.stringify({action, ...options}));
    if (problem || !["status","updates"].includes(options.operation)) error.set(problem);
  };
  const secondary=signal<Data>({});
  const secondId=signal("");
  const groupIds=signal<string[]>([]);
  const groupReview=signal<Data|null>(null);
  const groupResults=signal<Data[]>([]);
  const groupRunning=signal(false);
  const groupCandidates=()=>Object.keys(state().cameras).filter(id=>{
    const cam=state().cameras[id];
    return cam.serial && cam.model===state().info?.model && id!==secondId() && (id===state().id || cam.address);
  });
  const extraFiles=signal<number[]>([]);
  const extraProgress=signal("");
  function secondaryCommand(action:string,options:Data={}){
    const problem=parallel.command(JSON.stringify({action,...options}));
    if(problem)error.set(problem);
  }
  function closeSecondary(){
    secondaryCommand("disconnect");
    secondId.set("");secondary.set({});extraFiles.set([]);extraProgress.set("");
  }
  function attach(id:string){
    if(!currentRoot()||id===state().id&&state().connected||!state().cameras[id]?.address)return;
    secondary.set({status:"Connecting…"});secondId.set(id);extraFiles.set([]);extraProgress.set("");
    secondaryCommand("init",{root:currentRoot(),transferOnly:true});
    secondaryCommand("connect",{id,expectedAddress:state().cameras[id].address});
  }
  function pollSecondary(){
    for(let i=0;i<16;i++){
      const raw=parallel.command("poll");if(!raw)break;
      const event=JSON.parse(raw);
      if(!secondId()||event.idle||event.preview||event.cameras||event.root)continue;
      if(event.error){error.set(event.error);extraProgress.set("");continue;}
      if(event.connected===false||event.files)extraFiles.set([]);
      if(event.connected===false){secondary.set({status:event.status});extraProgress.set("");continue;}
      if(event.id&&event.id!==secondId())continue;
      if(event.file)extraProgress.set(event.file+"  "+Math.floor(event.received*100/event.bytes)+"%");
      if(event.downloaded||event.clear_progress)extraProgress.set("");
      if(event.downloaded)local("scan");
      secondary.set({...secondary(),...event});
    }
  }
  function local(action: string, options: Data = {}) {
    const problem = gallery.command(JSON.stringify({action, root: page().root || currentRoot(), paths: paths(), filter: {children: true, offset: page().offset,
      album: album(), query: get("query"), sort: "Modified", descending: true}, ...options}));
    error.set(problem);
    if(problem && action==="import")ingestId.set("");
    if(problem && action==="saveMemo")memo.set({...memo(),saving:false});
  }
  function openLibrary() {
    if (!root().trim()) {error.set("Enter a library folder"); return;}
    if(secondId())closeSecondary();
    doCamera("init", {root: root().trim()});
  }
  function radio(operation: string, options: Data = {}) {
    doCamera("radio", {operation, language:language(), ...options});
  }
  function chooseLanguage(name:string) {
    language.set(name);
    if (platform.android) radio("updates");
  }
  function browse(offset: number,indexed=false) {
    handles.set([]); remote.set({}); doCamera("browse", {offset,indexed});
  }
  let revision = libraryRevision();
  function update() {
    pollSecondary();
    if (revision !== libraryRevision()) {
      revision = libraryRevision();
      if (currentRoot()) local("synced");
    }
    for (let i = 0; i < 12; i++) {
      const raw = camera.command("poll");
      if (!raw) break;
      const event = JSON.parse(raw);
      if(event.connected===false||event.root){groupIds.set([]);groupReview.set(null);groupRunning.set(false);groupResults.set([]);}
      if(event.groupReview)groupReview.set(event.groupReview);
      if(event.groupResults)groupResults.set(event.groupResults);
      if(event.groupRunning!=null)groupRunning.set(event.groupRunning);
      if (event.error) {error.set(event.error); progress.set("");groupRunning.set(false);}
      if (event.connected===false || event.files) {confirm.set("");handles.set([]);remote.set({});}
      if (event.rule) {
        rule.set(event.rule);
        if (event.reserve || event.rule.enabled) set("reserve", String(event.reserve));
      }
      if(event.updates) picked.set(event.updates.importBatch||{});
      const clip=event.updates?.voice;
      if(clip&&clip.id!==releasedMemo){
        if(clip.id!==memo().id||clip.state!=="ready"){
          releaseMemo(clip.id);
          if(clip.state==="denied")error.set(t("Allow microphone access to record a memo"));
          if(clip.state==="failed")error.set(t("Could not record memo"));
        }else if(!memo().pcm){memo.set({...memo(),pcm:clip.path});if(tab()==="Library")body?.scrollTo({y:0,animated:false});}
      }
      if(event.updates)delete event.updates.voice;
      const location=event.location||event.updates?.location;
      if(location && location.id===fixId && tab()==="Library" && fixSelection===locationSelection()){
        fix.set(location);
      }
      delete event.location;
      if (event.updates) {
        delete event.updates.location;
        const network = event.updates.network;
        lastNetwork = network;
        if (!network) attempted = "";
        const saved = auto();
        if (network && attempted !== network && !state().connected && !state().external && !state().usb && saved.id && saved.id!==secondId() && saved.root === currentRoot() &&
            saved.address === state().cameras[saved.id]?.address) {
          attempted = network;
          doCamera("connect", {id:saved.id, expectedAddress:saved.address});
        }
        if(event.updates.task===":system"||event.updates.task===":camera"){
          switchTab(event.updates.task===":system"?"Settings":"Cameras");
        }else if (event.updates.task) {
          switchTab("Tasks");
          requestedRetry = event.updates.task === "open" ? "" : event.updates.task;
          if(requestedRetry&&requestedRetry===secondId()&&secondary().connected){
            secondaryCommand("retry",{id:requestedRetry});requestedRetry="";
          }
          if (requestedRetry && !state().connected) error.set("Reconnect the camera to retry");
        }
      }
      if (requestedRetry && state().connected && requestedRetry === state().id) {
        doCamera("retry", {id:requestedRetry});
        requestedRetry = "";
      }
      if (event.recording != null) {
        acknowledged = event.recording ? Date.now() : 0; elapsed.set(0);
        if (!event.recording) state.set({...state(),unknownRecording:false});
      }
      if (event.live === false || event.connected === false) {frame.set(null);frozen.set(false);}
      if (event.snapshot) local("scan");
      if (event.live && tab() !== "Remote" && !event.recording) doCamera("live",{on:false});
      if (event.connected === false) {
        state.set({...state(), protection:"",live:false,recording:false, liveControls:null, files: [], cardScan:null,cardGroups:[], cardIndexed:false, offset:0,total:0,controls: [], brackets:[],bracketing:false,bracketDone:0, info: null, queue: null, remaining: 0, heartbeat:null, clock:"",presets:[]});
        remote.set({}); handles.set([]);
      }
      if (event.preview) remote.set({...remote(), [event.handle]: event.preview});
      if (event.clear_progress) progress.set("");
      if (event.file) progress.set(event.file + "  " + Math.floor(event.received * 100 / event.bytes) + "%");
      if (event.downloaded) {progress.set(""); local("scan");}
      if (event.root) {
        currentRoot.set(event.root);
        scores.set([]); exports.set([]); template.set({}); localMessage.set("");
        set("destination", event.root + "/Exports");
        set("filename", "{stem}-{seq}");
        if (platform.android) Storage.setItem("camera-root", event.root).catch(() => error.set("Could not remember the library"));
        paths.set([]); dismissViewer(); album.set("");
        local("open", {root: event.root});
      }
      if (!event.preview && !event.idle && !event.error) state.set({...state(), ...event});
    }
    let incomingImages:Record<string,string>|undefined;
    for (let i = 0; i < 6; i++) {
      const raw = gallery.command("poll");
      if (!raw) break;
      const event = JSON.parse(raw);
      if (event.error && ingestId()) ingestId.set("");
      if(event.ingest?.post==="shared"&&event.ingest.token===ingestId()){
        if(event.ingest.cancelled||event.ingest.errors.length)error.set(event.ingest.errors[0]||t("Import stopped"));
        else shared.set(shared().filter(path=>!acceptedShare().includes(path)));
        ingestId.set("");acceptedShare.set([]);
      }
      if (event.ingest?.post==="picker") {
        if(event.ingest.cancelled||event.ingest.errors.length){
          ingestId.set("");
          error.set(event.ingest.errors[0]||t("Import stopped"));
        }else if(ingestId()===picked().id)discardPicker();
      }
      if (event.progress?.startsWith("Organizing"))arranging.set(t(event.progress)+"   "+event.done+" / "+event.total);
      if (event.idle)arranging.set("");
      if (event.scores) scores.set(event.scores);
      if (event.indexState) {
        if (event.indexState.active) localMessage.set("");
        indexing.set(event.indexState.active?event.indexState:null);
      }
      if (event.presetReview!==undefined) setReview.set(event.presetReview);
      if (event.presetList) setPage.set(event.presetList);
      if (event.openedLibrary){setPage.set(null);setReview.set(null);}
      if (event.portableVersions!==undefined) versions.set(event.portableVersions);
      if (event.metadata) template.set(event.metadata);
      if (event.exportRoot && event.exportRoot!==currentRoot()) continue;
      if (event.exportRoot && event.exporting!=null){
        const rate=event.elapsed?Math.round(event.done*60/event.elapsed):0;
        batch.set({root:event.exportRoot,active:event.exporting,
          summary:event.done+" / "+event.total+"   ·   "+event.elapsed+" s"+(rate?"   ·   "+rate+" / min":"")});
      }
      if (event.jobs) exports.set(event.jobs);
      if (event.message) localMessage.set(event.message);
      if(event.memoSaved)releaseMemo(event.memoSaved);
      if(event.error&&memo().saving)memo.set({...memo(),saving:false});
      if(event.phoneReview)phoneReview.set(event.phoneReview);
      if(event.phoneExport)radio("report",{settings:true,report:event.phoneExport});
      if (event.preferences){
        chooseLanguage(event.preferences.language);
        const phone=event.preferences.companion;
        if(phone){
          quality.set(phone.quality);grid.set(phone.grid);
          set("reserve",String(phone.reserve));set("count",String(phone.count));set("interval",String(phone.interval));
        }
      }
      if(event.creditPreview) sample.set({token:event.token,src:event.creditPreview});
      if (event.names) namePlan.set({...event.names,token:event.token});
      if (event.trashRoot===page().root && event.localTrash) trash.set(event.localTrash);
      if (event.page) {
        namePlan.set(null);
        if (event.page.root!==page().root) {trash.set([]);credit.set(null);sample.set({token:"",src:""});}
        cacheSizes.set([]);page.set(event.page); incomingImages = {};
        paths.set(paths().filter(s => page().files.some((f: Data) => f.path === s)));
        if(!paths().length) dismissViewer();
      }
      if (event.viewer && event.token===String(viewId)) viewer.set(event.viewer);
      if ((event.revision===page().revision || (event.cacheSizes && event.cacheRoot===page().root)) && event.cacheBytes!=null) {
        page.set({...page(),cache:event.cacheBytes});cacheSizes.set(event.cacheSizes||[]);
      }
      if (event.thumbnail && event.revision===page().revision) {
        if (!incomingImages) incomingImages = {...thumbnails()};
        incomingImages[event.path] = event.thumbnail;
      }
      if (event.error) error.set(event.error);
    }
    if (incomingImages) thumbnails.set(incomingImages);
  }
  const viewTimer = setInterval(() => {
    if (state().live && tab()==="Remote") {
      const packet=camera.command("frame");
      if (packet && !frozen()) frame.set(JSON.parse(packet));
      if (state().recording) elapsed.set(Math.max(0,Math.floor((Date.now()-acknowledged)/1000)));
    }
  },33);
  checkNews();
  const policyTimer = setInterval(checkNews, 15000);
  cleanup(()=>clearInterval(policyTimer));
  const timer = setInterval(update, 95);
  const discovery = setInterval(() => {
    if(scanningCamera){
      const result=JSON.parse(cloud.command("scan:take-camera"));
      scanningCamera=!!result.waiting;
      if(result.host)scanned.set(result);
      if(result.error)error.set(t("Scanner unavailable"));
    }
    if (platform.android && !progress() && !state().bracketing) {
      radio("updates");
      if (tab() === "Nearby") radio("status");
    }
  }, 1500);
  cleanup(() => {clearInterval(viewTimer); clearInterval(timer); clearInterval(discovery);});
  async function start() {
    if (platform.android) {
      try {
        const saved = await Storage.getItem("camera-root");
        if (saved) root.set(saved);
        const device = await Storage.getItem("camera-link");
        if (device) auto.set(JSON.parse(device));
      } catch { error.set("Could not load camera preferences"); }
    }
    if (root()) openLibrary();
  }
  start();
  if(platform.android){
    cleanup(Application.on("openFiles",event=>{
      // Keep a running capture in front. The user confirms the exact list in Library.
      shared.set(Array.from(new Set([...shared(),...event.paths])).slice(0,64));
      if(!state().recording&&!state().live) switchTab("Library");
    }));
  }
  function switchTab(name: string) {
    if (state().recording && name!=="Remote") {error.set(t("Stop recording before leaving Remote"));return;}
    if (name!=="Remote" && state().live) doCamera("live",{on:false});
    if(name==="Remote"&&platform.android&&!state().connected&&!state().external)radio("externalList");
    if(tab()!==name)body?.scrollTo({y:0,animated:false});
    code.set({id:"",qr:""});scanned.set(null);
    error.set(""); tab.set(name); confirm.set(""); password.set("");
    fixId=0; fixSelection=""; fix.set({});
    if (name === "Library" && currentRoot()) local("scan");
    if (name === "Card" && state().connected) browse(0);
    if (name === "Nearby" && platform.android) radio("status");
  }
  function connect(id = "") {
    if (!currentRoot()) {error.set("Choose a library in Settings"); return;}
    if (!id && !get("host")) {error.set("Enter the camera IP address"); return;}
    if(id&&id===secondId()){error.set(t("Disconnect the second session first"));return;}
    doCamera("connect", {host: get("host"), port: Number(get("port")), name: get("alias"), id});
  }
  function changePhoto(patch: Data) {
    local("edit",{patch});
    if (viewer().length) view(full());
  }
  function view(original: boolean,compare=pair(),before=false) {
    if(!paths().length||paths().length>4){error.set(t("Select one to four images"));return;}
    full.set(original);
    pair.set(compare&&paths().length<=2);
    local("view", {original,compare:pair(),before,token:String(++viewId)});
  }
  function header(){
    return <View style={{gap:9}}>
    <View style={fontScale()>1.25?{width:"100%",gap:5}:{...row,justifyContent:"space-between"}}>
      <Text style={{...title(),maxWidth:"100%"}}>{state().info?.model || t("Camera companion")}</Text>
      <Text style={{...note(),maxWidth:"100%"}}>{progress() || t(state().status)}</Text>
    </View>
    <View style={row}>
      {["Cameras", "Nearby", "Remote", "Card", "Library", "Cloud", "Tasks", "Settings"].map(s =>
        <Button text={s} active={tab() === s} press={() => switchTab(s)} />)}
    </View>
    {arranging()?<View style={row}><Text style={note()}>{arranging()}</Text><Button text="Cancel" press={()=>gallery.command("cancel")}/></View>:null}
    {shared().length&&tab()!=="Library"?<Text style={note()}>{t("Shared files in Library")+" · "+shared().length}</Text>:null}
    {error() ? <Text style={{fontSize: 14, color: palette().danger}}>{t(error())}</Text> : null}
    </View>;
  }
  return <View style={{flex: 1, paddingHorizontal: 12, gap: 9}}>
    {enlarged() && viewer().length>1?<CompareDialog items={viewer()} close={()=>enlarged.set(false)}/>:null}
    {enlarged() && viewer().length===1 ? <PhotoDialog image={viewer()[0]}
      metadata={page().files.find((file:Data)=>file.path===viewer()[0].name)?.exif || {}}
      close={()=>enlarged.set(false)} move={movePhoto} /> : null}
    {fontScale()<=1.25?header():null}
    <Scroll ref={body} style={{flex: 1}}>
      {fontScale()>1.25?header():null}
      <View style={{gap: 12, paddingBottom: 26}}>
        {tab() === "Cameras" ? <View style={{gap: 12}}>
          <View style={card()}>
            <Text style={title()}>{t("Saved cameras")}</Text>
            {!Object.keys(state().cameras).length ? <Text style={note()}>{t("No cameras saved")}</Text> : null}
            {Object.keys(state().cameras).map(id => <View style={{gap: 6}}>
              <Text style={title()}>{state().cameras[id].alias}</Text>
              <Text style={note()}>{state().cameras[id].model + "  ·  " + (state().cameras[id].address || "USB")}</Text>
              {state().cameras[id].address?<Button text="Camera QR code" active={code().id===id} press={()=>displayCode(id)}/>:null}
              {code().id===id?<View style={{gap:5}}>
                <Image src={code().qr} style={{width:224,height:224,alignSelf:"center"}}/>
                <Text style={note()}>{t("Contains the name, local IP and port. No password.")}</Text>
              </View>:null}
              <View style={row}>
                <Button text="Reconnect" press={() => connect(id)} />
                {news().parallel!==false&&state().cameras[id].address&&(!state().connected||state().id!==id)&&!secondId()?
                  <Button text="Download in parallel" press={()=>{attach(id);switchTab("Tasks");}}/>:null}
                {id===secondId()?<Button text="Second camera" active press={()=>switchTab("Tasks")}/>:null}
                {state().cameras[id].address ? <Button text="Auto-connect on Wi-Fi" active={auto().id === id && auto().root === currentRoot()}
                  press={() => remember(auto().id === id && auto().root === currentRoot() ? "" : id)} /> : null}
                <Button text="Rename" press={() => doCamera("rename", {id, name: get("alias")})} />
                <Button text={confirm() === id ? "Confirm removal" : "Forget"} press={() => {
                  if (confirm() === id) {if (auto().id===id) remember(""); doCamera("forget", {id}); confirm.set("");} else confirm.set(id);
                }} />
              </View>
            </View>)}
            {state().connected ? <View style={{gap: 8}}>
              <Text style={note()}>{state().info.make + "  ·  "+t("Firmware")+" " + state().info.firmware + "  ·  " + state().info.serial}</Text>
              <Text style={note()}>{(state().usb ? "USB PTP  ·  " : "PTP/IP  ·  ") + state().address + "  ·  "+t("Connected in")+" " + state().connect_ms + " ms"}</Text>
              {!state().usb && state().heartbeat?<Text style={note()}>{"RTT "+state().heartbeat.rtt+" ms   ·   "+t("Missed heartbeats")+" "+state().heartbeat.missed+"/"+state().heartbeat.sent}</Text>:null}
              {!state().usb && state().updates?.rssi?<Text style={note()}>{"Wi-Fi   "+state().updates.rssi+" dBm"}</Text>:null}
              <Button text="Export connection metrics" press={()=>radio("report",{report:JSON.stringify({
                  transport:state().usb?"USB":"PTP/IP",connect_ms:state().connect_ms,
                  heartbeat:state().usb?null:state().heartbeat||null,wifi_dbm:state().usb?null:state().updates?.rssi||null
              },null,2)})}/>
              <Button text="Disconnect" press={() => {attempted = lastNetwork; doCamera("disconnect");}} />
            </View> : null}
          </View>
          <View style={card()}>
            <Text style={title()}>{t("Connect over Wi-Fi")}</Text>
            <Text style={note()}>{t("Enable network control on the camera and join its Wi-Fi. Approve the connection on the camera if prompted.")}</Text>
            {field("alias", "Camera name · also used for Rename")}
            {field("host", "Camera IP address")}
            {field("port", "PTP port")}
            <Button text="Connect camera" active press={() => connect()} />
          </View>
        </View> : null}
        {tab() === "Nearby" ? <View style={{gap: 10}}>
          <View style={card()}>
            <Text style={title()}>{t("Nearby cameras")}</Text>
            {platform.android?<View style={row}>
              <Button text="Scan camera QR" press={()=>beginScan("camera")}/>
              <Button text="Read NFC tag" press={()=>beginScan("nfc")}/>
            </View>:null}
            {scanned()?<View style={{gap:7}}>
              <Text style={title()}>{scanned()!.name}</Text>
              <Text style={note()}>{scanned()!.host+"  ·  "+scanned()!.port}</Text>
              <Text style={note()}>{t("Check the address on your camera before connecting.")}</Text>
              <Button text="Use camera address" active press={()=>{
                const values=scanned()!;
                set("alias",values.name);set("host",values.host);set("port",String(values.port));switchTab("Cameras");
              }}/>
              <Button text="Cancel" press={()=>scanned.set(null)}/>
            </View>:null}
            <Text style={note()}>{state().radio?.wifi || t("Select a camera access point")}</Text>
            <Text style={note()}>{t("Older Android versions require location to discover devices. Choose Only this time if offered. Discovery never tags photos.")}</Text>
            <Text style={note()}>{t("Bluetooth identifies nearby cameras. You can connect by Wi-Fi address without Bluetooth.")}</Text>
            <View style={row}>
              <Button text="Allow discovery" press={() => radio("permissions", {purpose: "ble"})} />
              <Button text="Scan Bluetooth" press={() => radio("scan")} />
              <Button text="Find on Wi-Fi" press={() => radio("discover")} />
            </View>
            <Text style={note()}>{state().radio?.ble?.status || ""}</Text>
            {(state().radio?.ble?.devices || []).map((d: Data) => <View style={{gap: 4}}>
              <Button literal text={d.name + "  ·  " + d.rssi + " dBm"} press={() => radio("identify", {address: d.address})} />
              <Text style={note()}>{[d.make, d.model, d.serial, d.firmware].filter(Boolean).join("  ·  ")}</Text>
            </View>)}
            <Text style={note()}>{state().radio?.discovery || ""}</Text>
            {(state().radio?.services || []).map((service: Data) => <Button literal text={service.name + "  ·  " + service.host} press={() => {
              set("alias", service.name); set("host", service.host); set("port", String(service.port)); switchTab("Cameras");
            }} />)}
          </View>
          <View style={card()}>
            <Text style={title()}>{t("USB cameras")}</Text>
            <Text style={note()}>{t("Connect a camera in PTP mode. Allow access and refresh before connecting.")}</Text>
            <Button text="Refresh USB" press={() => radio("usbList")} />
            {state().usbList?.status ? <Text style={note()}>{t(state().usbList.status)}</Text> : null}
            {state().usbList?.devices?.length===0 ? <Text style={note()}>{t("No USB camera found")}</Text> : null}
            {(state().usbList?.devices || []).map((device:Data) => <View style={{gap:6}}>
              <Text style={note()}>{(device.name || "USB") + " · " + device.vendor + "/" + device.product}</Text>
              <Button text={device.allowed ? "Connect USB" : "Allow USB access"} active={!!device.allowed} press={() => {
                if (!device.allowed) { radio("usbAccess",{device:device.device}); return; }
                attempted=lastNetwork;
                doCamera("connect",{usb:device.device,name:get("alias")});
                switchTab("Cameras");
              }} />
            </View>)}
          </View>
          <View style={card()}>
            <Text style={title()}>{t("Camera Wi-Fi")}</Text>
            <Button text="Allow nearby Wi-Fi" press={() => radio("permissions", {purpose: "wifi"})} />
            {field("ssid", "Network name")}
            <Field name="WPA2 password · only used to join" value={password()} secret change={v => password.set(v)} />
            <View style={row}>
              <Button text="Join" active press={() => {radio("join", {ssid: get("ssid"), password: password()}); password.set("");}} />
              <Button text="Release network" press={() => radio("release")} />
            </View>
          </View>
        </View> : null}
        {tab()==="Remote"&&platform.android&&!state().connected&&!state().external?<View style={card()}>
          <Text style={title()}>{t("External video")}</Text>
          <Text style={note()}>{t("Use an Android external camera or choose direct USB for an MJPEG or YUY2 capture device. Built-in cameras stay off.")}</Text>
          <View style={row}>
            {!state().videoSources?.allowed?<Button text="Allow camera access" press={()=>radio("permissions",{purpose:"external"})}/>:null}
            <Button text="Find external cameras" press={()=>radio("externalList")}/>
          </View>
          {state().videoSources?.status?<Text style={note()}>{t(state().videoSources.status)}</Text>:null}
          {state().videoSources?.allowed&&!state().videoSources.devices.length&&!state().videoSources.usb?.length?<Text style={note()}>{t("No external video source found")}</Text>:null}
          {state().videoSources?.devices?.length||state().videoSources?.usb?.length?<View style={row}>
            {[1280,1920].map(edge=><Button text={edge===1280?"720p":"1080p"} active={externalEdge()===edge} press={()=>externalEdge.set(edge)}/>)}
          </View>:null}
          {(state().videoSources?.devices||[]).map((id:string)=><Button literal text={t("Start external video")+" · "+id}
            press={()=>doCamera("external",{id,edge:externalEdge()})}/>)}
          {(state().videoSources?.usb||[]).map((device:Data)=><Button literal
            text={t(device.allowed?"Start direct USB video":"Allow USB access")+" · "+device.name}
            press={()=>device.allowed?doCamera("external",{id:device.id,edge:externalEdge()}):radio("directAccess",{id:device.id})}/>)}
        </View>:null}
        {(tab() === "Card" || tab() === "Remote") && !state().connected && !state().external ? <View style={card()}>
          <Text style={title()}>{t("Connect a camera first")}</Text>
          <Button text="Choose camera" active press={() => switchTab("Cameras")} />
        </View> : null}
        {tab() === "Remote" && (state().connected||state().external) ? <View style={{gap: 10}}>
          {state().unknownRecording ? <View style={card()}>
            <Text style={note()}>{t("Recording state unknown. Check the camera before continuing.")}</Text>
            {state().liveControls?.record ? <Button text="Stop recording" press={() => doCamera("movie",{on:false})} /> : null}
            <Button text="Checked on camera" press={() => state.set({...state(),unknownRecording:false})} />
          </View> : null}
          {state().liveControls?.view ? <View style={card()}>
            <View style={row}>
              <Button text={state().live ? "Stop live view" : "Start live view"} active={!!state().live}
                press={() => doCamera("live",{on:!state().live})} />
              {state().live ? <Button text="Grid" active={grid()} press={() => grid.set(!grid())} /> : null}
            </View>
            {state().live ? <View style={{gap:7}}>
              <Text style={note()}>{t("Downloads wait while live view is active.")}</Text>
              {frame()?.src ? <View style={{width:"100%",height:frameWidth()*frame()!.height/frame()!.width,backgroundColor:"#101817"}}
                onLayout={({bounds}) => {if (bounds.size.width>0) frameWidth.set(bounds.size.width);}}
                onTouchStart={e => {tap = [e.locationX,e.locationY];}}
                onPress={() => {
                  if (!frozen() && frame()?.position && state().liveControls.position) doCamera("focus",{
                    x:tap[0]/frameWidth(), y:tap[1]/(frameWidth()*frame()!.height/frame()!.width)
                  });
                }}>
                <Image src={frame()!.src} style={{width:"100%",height:"100%",objectFit:"contain"}} />
                {grid() ? [1,2].map(n => <View style={{pointerEvents:"none",position:"absolute",left:n*frameWidth()/3,
                  top:0,width:1,height:"100%",backgroundColor:"#ffffff",opacity:0.6}} />) : null}
                {grid() ? [1,2].map(n => <View style={{pointerEvents:"none",position:"absolute",left:0,
                  top:n*frameWidth()*frame()!.height/frame()!.width/3,width:"100%",height:1,backgroundColor:"#ffffff",opacity:0.6}} />) : null}
              </View> : <Text style={note()}>{t("Waiting for preview")}</Text>}
              {frame() ? <Text style={note()}>{frame()!.width + " × " + frame()!.height +
                (frame()!.position && !frozen() && state().liveControls.position ? " · " + t("Tap to focus") : "")+
                " · "+t("Fetch")+" "+frame()!.fetchMs+" ms · "+t("Processing")+" "+frame()!.processingMs+" ms"+
                (frame()!.reduced?" · "+t("Reduced preview"):"")}</Text> : null}
              {frame()?.histogram?<View style={{height:55,flexDirection:"row",alignItems:"flex-end",backgroundColor:"#17302d",gap:1}}>
                {frame()!.histogram.map((count:number)=><View style={{flex:1,backgroundColor:"#8cd7bc",
                  height:50*Math.sqrt(count/Math.max(1,...frame()!.histogram))}}/>)}
              </View>:null}
              <View style={row}>
                {["Original","Histogram","Zebra","FalseColor","Peaking"].map(mode=>
                  <Button text={mode==="FalseColor"?"False color":mode} active={state().monitor===mode} press={()=>{
                    frozen.set(false);doCamera("monitor",{mode});
                  }}/>)}
              </View>
              <View style={row}>
                {["Library LUT","N-Log","Log3G10"].map(family=><Button text={family} active={logFamily()===family} press={()=>logFamily.set(family)}/>)}
              </View>
              {logFamily()==="Library LUT"?field("look","Library LUT · .cube"):<View style={{gap:6}}>
                <Text style={note()}>{t("Z-nsh preview looks. Use only with matching log input. Choose Original for a normal camera preview.")}</Text>
                <View style={row}>
                  {(platform.logViews||[]).filter((l:Data)=>l.family===logFamily()).map((l:Data)=>
                    <Button text={l.label} active={state().logView===l.id} press={()=>{
                      frozen.set(false);doCamera("monitor",{mode:state().monitor==="Compare"?"Compare":"Look",path:"monitor:"+l.id});
                    }}/>)}
                </View>
              </View>}
              <View style={row}>
                {logFamily()==="Library LUT"||(platform.logViews||[]).some((l:Data)=>l.family===logFamily()&&l.id===state().logView)?["Look","Compare"].map(mode=><Button text={mode==="Compare"?"Split LUT":"View LUT"} active={state().monitor===mode} press={()=>{
                  frozen.set(false);doCamera("monitor",{mode,path:logFamily()==="Library LUT"?get("look").trim():"monitor:"+state().logView});
                }}/>):null}
                {frame()?.src?<Button text={frozen()?"Resume":"Freeze frame"} press={()=>frozen.set(!frozen())}/>:null}
                {frozen()&&frame()?.src?<Button text="Save preview copy" press={()=>doCamera("saveView",{src:frame()!.src})}/>:null}
              </View>
              {state().snapshot?<Text style={note()}>{"Monitor/"+state().snapshot}</Text>:null}
              <View style={row}>
                {state().liveControls.autofocus ? <Button text="Autofocus" press={() => doCamera("focus")} /> : null}
                {state().liveControls.record && !state().unknownRecording ?
                  <Button text={state().recording ? "Stop recording" : "Record on card"} active={!!state().recording}
                    press={() => doCamera("movie",{on:!state().recording})} /> : null}
              </View>
              {state().recording ? <Text style={note()}>{t("Time since camera acknowledgement") + " · " + elapsed() + " s"}</Text> : null}
            </View> : null}
          </View> : null}
        </View>:null}
        {tab() === "Remote" && state().connected ? <View style={{gap:10}}>
          {state().info.operations.includes(0x100e) ? <View style={card()}>
            <Text style={title()}>{t("Shutter")}</Text>
            <View style={row}>{[0, 2, 5, 10].map(n => <Button text={n ? n + " s" : "Now"} active={delay() === n} press={() => delay.set(n)} />)}</View>
            {field("count", "Number of shots")}
            {field("interval", "Interval · seconds")}
            {platform.android&&Number(get("count"))>1&&!state().remaining?<View style={{gap:6}}>
              <Button text="Keep shooting in background" active={backgroundShots()} press={()=>backgroundShots.set(!backgroundShots())}/>
              {backgroundShots()?<View style={{gap:6}}>
                <Text style={note()}>{t("The connected camera can keep shooting with the screen off. This uses battery. Stop from the camera notification or here. Closing the task ends the sequence.")}</Text>
                <View style={row}>
                  <Button text="Allow notifications" press={()=>radio("permissions",{purpose:"notifications"})}/>
                  <Button text="Battery optimization settings" press={()=>radio("powerSettings")}/>
                </View>
              </View>:null}
            </View>:null}
            <View style={row}>
              {!state().remaining&&!state().bracketing?<Button text="Take photo" active press={() => doCamera("capture", {background:backgroundShots()&&Number(get("count"))>1,language:language(),count: Number(get("count")), delay: delay(), interval: Number(get("interval"))})} />:null}
              <Button text="Stop" press={() => doCamera("stop")} />
              {state().remaining ? <Text style={note()}>{t("Remaining")+" · "+state().remaining}</Text> : null}
            </View>
            {(news().bracket!==false||state().bracketing) && !state().live && !state().recording && !state().remaining && state().brackets?.length?<View style={{gap:6}}>
              <Text style={title()}>{t("Three-shot exposure bracket")}</Text>
              <Text style={note()}>{t("Camera compensation values in capture order. The middle value is restored after shooting.")}</Text>
              {state().bracketing?<Text style={title()}>{(state().bracketDone||0)+" / 3"}</Text>:
              state().brackets.map((values:number[])=><Button text={confirm()===JSON.stringify(values)?
                t("Confirm capture")+" · "+values.join(" / "):values.join(" / ")} press={()=>{
                if(confirm()===JSON.stringify(values)){
                  confirm.set("");doCamera("bracket",{values,id:state().id});
                }else confirm.set(JSON.stringify(values));
              }}/>)}
            </View>:null}
          </View> : null}
          <View style={card()}>
            <Text style={title()}>{t("Camera settings")}</Text>
            <Button text="Refresh controls" press={() => doCamera("controls")} />
            {state().info.properties.includes(0x5011) && state().info.operations.includes(0x1014) && state().info.operations.includes(0x1016)?<View style={{gap:7}}>
              <Text style={note()}>{t("Use the phone's local time. The UTC offset is sent only when the camera supports it.")}</Text>
              <Button text={confirm()==="clock"?"Confirm clock change":"Sync camera clock"} press={()=>{
                if (confirm()==="clock"){doCamera("clock");confirm.set("");}else confirm.set("clock");
              }}/>
              {state().clock?<Text style={note()}>{state().clock}</Text>:null}
            </View>:null}
            {[["Exposure",0x5007,0x500d,0x500e,0x500f,0x5010],["Color and focus",0x5005,0x500a],["Capture and power",0x5001,0x500c,0x5013,0x5018]].map(group=>
              state().controls.some((p:Data)=>group.includes(p.code))?<View style={{gap:8}}>
              <Text style={title()}>{t(String(group[0]))}</Text>
              {state().controls.filter((p:Data)=>group.includes(p.code)).map((p: Data) => <View style={{gap: 7}}>
              <Text style={title()}>{t(p.name) + "   " + setting(p.code, p.current)}</Text>
              {p.writable && p.choices.length ? <View style={row}>
                {p.choices.map((v: number) => <Button text={setting(p.code, v)} active={p.current === v} press={() => doCamera("set", {code: p.code, value: v})} />)}
              </View> : p.writable ? <View style={{gap: 6}}>
                {field("prop" + p.code, p.range ? t("Raw value · min / max / step")+" " + p.range.join(" / ") : "Raw camera value")}
                <Button literal text={t("Set")+" · "+t(p.name)} press={() => doCamera("set", {code: p.code, value: Number(get("prop" + p.code))})} />
              </View> : null}
            </View>)}
            </View>:null)}
            <Text style={title()}>{t("Presets for this model")}</Text>
            <Text style={note()}>{state().info.make+" · "+state().info.model}</Text>
            {state().legacy?<Text style={note()}>{t("Older presets have no model identity. Save the controls again to enable them.")}</Text>:null}
            {field("preset", "Preset name")}
            <Button text={confirm()==="preset:"+get("preset").trim()?"Confirm replacement":"Save current controls"} press={()=>{
              const name=get("preset").trim();
              if(state().presets.includes(name)&&confirm()!=="preset:"+name){confirm.set("preset:"+name);return;}
              confirm.set("");doCamera("savePreset",{name});
            }}/>
            {state().presets.map((name: string) => <Button literal text={t("Apply")+" · "+name} press={() => doCamera("loadPreset", {name})} />)}
            {state().presets.length>0 && groupCandidates().length>1?<View style={{gap:7}}>
              <Text style={title()}>{t("Apply to saved cameras")}</Text>
              <Text style={note()}>{t("Choose up to eight cameras of this model. Disconnect parallel downloads first. Stop recording and shooting on every body.")}</Text>
              {!groupReview()&&!groupRunning()?<View style={{gap:8}}>
                <View style={row}>{groupCandidates().map(id=>{
                  const cam=state().cameras[id];
                  return <Button literal active={groupIds().includes(id)} text={cam.alias+" · "+cam.serial+" · "+(cam.address||"USB")}
                    press={()=>groupIds.set(toggle(groupIds(),id))}/>;
                })}</View>
                {groupIds().length>0&&groupIds().length<=8?<View style={row}>{state().presets.map((name:string)=>
                  <Button literal text={t("Review preset")+" · "+name} press={()=>doCamera("reviewGroup",{name,ids:groupIds()})}/>)}</View>:null}
              </View>:null}
              {groupReview()?<View style={{gap:6}}>
                <Text style={title()}>{groupReview()!.name}</Text>
                {groupReview()!.cameras.map((cam:Data)=><Text style={note()}>{cam.model+" · "+cam.alias+" · "+cam.serial+" · "+(cam.address||"USB")}</Text>)}
                {groupReview()!.controls.map((p:Data)=><Text style={note()}>{t(p.name)+" · "+t(setting(p.code,p.value))}</Text>)}
                <Text style={note()}>{t("Changes are verified on each camera. A failure will not undo changes on other cameras.")}</Text>
                <View style={row}>
                  <Button text="Apply to listed cameras" active press={()=>{
                    const token=groupReview()!.token;
                    groupReview.set(null);groupResults.set([]);
                    doCamera("applyGroup",{token});
                    groupRunning.set(!error());
                  }}/>
                  <Button text="Cancel" press={()=>groupReview.set(null)}/>
                </View>
              </View>:null}
              {groupRunning()?<View style={row}>
                <Text style={note()}>{t("Checking camera settings…")}</Text>
                <Button text="Stop after this camera" press={()=>doCamera("cancelGroup")}/>
              </View>:null}
              {groupResults().map(body=><Text style={{fontSize:14,color:body.verified?palette().text:palette().danger}}>
                {body.alias+" · "+body.serial+" · "+(body.verified?t("Camera preset verified")+" · "+body.changed:t(body.error))}
              </Text>)}
            </View>:null}

          </View>
        </View> : null}
        {tab() === "Card" && state().connected ? <View style={card()}>
          <Text style={title()}>{t("Camera storage")}</Text>
          <View style={row}>
            {state().cardScan?<View style={row}>
              <Text style={note()}>{t("Scanning camera card")+"  "+state().cardScan.join(" / ")}</Text>
              <Button text="Stop" press={()=>doCamera("cancelCardScan")}/>
            </View>:<View style={row}>
              <Button text="Refresh card" press={() => browse(0)} />
              <Button text="Group entire card" active={!!state().cardIndexed} press={()=>doCamera("scanCard")}/>
              <Text style={note()}>{state().cardIndexed?t("Showing groups across all pages"):t("Quick browse pairs files on this page. Scan the entire card to match RAW and JPEG across pages.")}</Text>
            </View>}
            <Button text="Select page" press={() => handles.set(state().files.map((f: Data) => f.handle))} />
            <Button text="JPEG only" press={() => handles.set(state().files.filter((f: Data) => /\.jpe?g$/i.test(f.name)).map((f: Data) => f.handle))} />
            <Button literal text={t("Download")+" "+handles().length} active press={() => {
              doCamera("download", {ids: handles(), reserve: Number(get("reserve"))}); switchTab("Tasks");
            }} />
          </View>
          <View style={row}>
            {cardFile()?<View style={{gap:7}}>
              <Text style={note()}>{cardFile().name}</Text>
              {state().info.operations.includes(0x1012)?<Button text={cardFile().protected?"Unprotect":"Protect"} press={()=>cardWrite(false)}/>:null}
              {!cardFile().protected&&state().info.operations.includes(0x100b)?
                confirm()===fileReview()?<View style={{gap:7}}>
                  <Text style={{color:palette().danger}}>{t("Permanently delete this file from the camera card? This cannot be undone.")}</Text>
                  <Button text="Delete permanently" press={()=>cardWrite(true)}/>
                  <Button text="Cancel" press={()=>confirm.set("")}/>
                </View>:<Button text="Delete from camera" press={()=>confirm.set(fileReview())}/>:null}
            </View>:null}
          </View>
          <View style={row}>
            {(state().cardGroups||[]).map((indices:number[])=>{
              const files:Data[]=indices.map(i=>state().files[i]);
              const ids=files.map(file=>file.handle);
              const full=()=>ids.every(id=>handles().includes(id));
              const jpeg=files.find(file=>/\.jpe?g$/i.test(file.name));
              const pair=files.length===2;
              const preview=()=>remote()[jpeg?.handle]||remote()[files[0].handle]||remote()[files[1]?.handle];
              return <View style={{padding:7,gap:5,width:pair?"100%":140,borderRadius:8,backgroundColor:palette().inset}}>
                {preview()?<View role="button" focusable focusVisibleStyle={focusRing()}
                  accessibilityLabel={files.map(f=>f.name).join(" + ")} accessibilityState={{selected:full()}}
                  onPress={()=>{
                    confirm.set("");
                    const others=handles().filter(id=>!ids.includes(id));
                    handles.set(full()?others:others.concat(ids));
                  }}><Image src={preview()} style={{width:"100%",height:105,objectFit:"contain"}}/></View>:null}
                {pair?<View style={row}>
                  <Button text="RAW + JPEG" active={full()} press={()=>{
                    confirm.set("");
                    const others=handles().filter(id=>!ids.includes(id));
                    handles.set(full()?others:others.concat(ids));
                  }}/>
                  <Button text="JPEG only" active={handles().includes(jpeg?.handle)&&!full()} press={()=>{
                    confirm.set("");handles.set(handles().filter(id=>!ids.includes(id)).concat(jpeg!.handle));
                  }}/>
                </View>:null}
                {files.map(f=><View role="button" focusable focusVisibleStyle={focusRing()}
                  accessibilityLabel={f.name+" · "+byteSize(f.bytes)+(f.protected?" · "+t("Protected"):"")}
                  accessibilityState={{selected:handles().includes(f.handle)}}
                  onPress={()=>{confirm.set("");handles.set(toggle(handles(),f.handle));}}
                  style={{padding:5,gap:4,minHeight:48,borderRadius:6,backgroundColor:handles().includes(f.handle)?palette().selection:palette().control}}>
                  <Text style={note()}>{f.name}</Text>
                  <Text style={note()}>{byteSize(f.bytes)+(f.protected?" · "+t("Protected"):"")}</Text>
                </View>)}
              </View>;
            })}
          </View>
          <View style={row}>
            {state().offset ? <Button text="Previous" press={() => browse(state().offset - 24,state().cardIndexed)} /> : null}
            {state().offset + 24 < state().total ? <Button text="Next" press={() => browse(state().offset + 24,state().cardIndexed)} /> : null}
          </View>
        </View> : null}
        {tab() === "Tasks" ? <View style={card()}>
          <UploadPanel library={local} mobile bridge={cloud} root={currentRoot()} paths={paths()} />
            {batch().root===currentRoot() ? <View style={row}>
              <Text style={note()}>{batch().summary}</Text>
              {batch().active?<Button text="Cancel exports" press={()=>local("cancelExports")}/>:null}
            </View>:null}
          {exports().length ? <View style={{gap:6}}>
            <Text style={title()}>{t("Export")}</Text>
            {exports().map(job => <View style={{gap:5}}>
              <Text style={note()}>{job.source + " · " + t(job.state)}</Text>
              {job.destination?<Text style={note()}>{job.destination}</Text>:null}
              {job.state==="queued"&&!batch().active?<Button text="Resume export" press={()=>local("resumeExport",{id:job.id})}/>:null}
              {job.error ? <Text style={note()}>{job.error}</Text> : null}
              {["failed","interrupted","cancelled"].includes(job.state) ?
                <Button text="Retry" press={() => local("retry",{id:job.id})} /> : null}
            </View>)}
          </View> : null}
          {secondId()?<View style={{gap:7}}>
            <Text style={title()}>{t("Second camera")+" · "+(state().cameras[secondId()]?.alias||"")}</Text>
            <Text style={note()}>{extraProgress()||t(secondary().status||"Disconnected")}</Text>
            <View style={row}>
              <Button text="Disconnect" press={closeSecondary}/>
              {!secondary().connected?<Button text="Reconnect" press={()=>attach(secondId())}/>:null}
            </View>
            {secondary().connected?<View style={{gap:6}}>
              <Text style={note()}>{(secondary().queue?.pending?.length||0)+" "+t("Pending")+" · "+(secondary().queue?.failed?.length||0)+" "+t("Failed")}</Text>
              <View style={row}>
                <Button text={secondary().queue?.paused?"Resume":"Pause"} press={()=>secondaryCommand(secondary().queue?.paused?"resume":"pause")}/>
                <Button text="Retry failed" press={()=>secondaryCommand("retry",{id:secondId()})}/>
                <Button text="Browse second card" press={()=>secondaryCommand("browse",{offset:0})}/>
              </View>
              {secondary().downloaded?<Text style={note()}>{secondary().downloaded.name+" · "+byteSize(secondary().downloaded.bytes)}</Text>:null}
              {secondary().files?.length?<View style={{gap:5}}>
                <View style={row}>
                  <Button text="Select page" press={()=>extraFiles.set(secondary().files.map((f:Data)=>f.handle))}/>
                  {extraFiles().length?<Button active text={t("Download")+" · "+extraFiles().length} press={()=>{
                    secondaryCommand("download",{ids:extraFiles(),reserve:Number(get("reserve"))});extraFiles.set([]);
                  }}/>:null}
                </View>
                {secondary().files.map((f:Data)=><Button literal active={extraFiles().includes(f.handle)}
                  text={f.name+" · "+byteSize(f.bytes)} press={()=>extraFiles.set(extraFiles().includes(f.handle)?
                    extraFiles().filter(h=>h!==f.handle):[...extraFiles(),f.handle])}/>)}
                <View style={row}>
                  {secondary().offset>0?<Button text="Previous" press={()=>secondaryCommand("browse",{offset:secondary().offset-24})}/>:null}
                  {secondary().offset+24<secondary().total?<Button text="Next" press={()=>secondaryCommand("browse",{offset:secondary().offset+24})}/>:null}
                </View>
              </View>:null}
            </View>:null}
          </View>:null}
          <Text style={title()}>{t("Camera downloads")}</Text>
          {state().protection?<Text style={{color:palette().warning}}>{t(state().protection)}</Text>:null}
          {state().queue?.records?<View style={{gap:5}}>
            <Text style={note()}>{t("Recent transfer attempts")+" · "+state().queue.records}</Text>
            <View style={row}>
              <Button text="Save transfers as CSV" press={()=>doCamera("exportTransfers")}/>
              <Button text={confirm()==="clearLog"?"Confirm clear log":"Clear log"} press={()=>{
                if(confirm()==="clearLog"){doCamera("clearTransfers");confirm.set("");}else confirm.set("clearLog");
              }}/>
            </View>
          </View>:null}
          <Text style={note()}>{(state().queue?.pending?.length || 0) + " "+t("Pending")+"  ·  " + (state().queue?.failed?.length || 0) + " "+t("Failed")}</Text>
          <View style={row}>
            <Button text={state().queue?.paused ? "Resume" : "Pause"} press={() => doCamera(state().queue?.paused ? "resume" : "pause")} />
            <Button text="Retry failed" press={() => doCamera("retry")} />
          </View>
          {state().downloaded ? <Text style={note()}>{t("Last verified")+"   " + state().downloaded.name + "  ·  " + byteSize(state().downloaded.bytes)}</Text> : null}
          {state().queue?.remaining ? <Text style={note()}>{t("Checking camera files") + "  " + state().queue.remaining}</Text> : null}
          {(state().queue?.pending || []).map((file: Data) => <View style={{gap:5}}>
            <Text style={note()}>{file.name}</Text>
            <View style={row}>
              <Button text="Move up" press={() => doCamera("prioritize",{handle:file.handle})} />
              <Button text="Cancel" press={() => doCamera("cancelFile",{handle:file.handle})} />
            </View>
          </View>)}
          {(state().queue?.failed || []).map((file: Data) => <Text style={{color: palette().danger}}>{file.name}</Text>)}
        </View> : null}
        {tab()==="Cloud"?<CloudPhotos root={currentRoot()} open={path=>{
          dismissViewer(); paths.set([]); album.set("");set("query",path.split("/").pop()||"");
          switchTab("Library");
          local("list",{filter:{children:true,offset:0,album:"",query:get("query"),sort:"Modified",descending:true}});
        }}/>:null}
        {tab() === "Library" ? <View style={{gap: 10}}>
          <View style={card()}>
            <Text style={title()}>{t("Local library")+"  ·  " + (page().partial ? t("Partial results") : page().total)}</Text>
            {indexing()?<IndexControls state={indexing()!} command={op=>gallery.command(op)}/>:null}
            {memo().id?<View style={{gap:7}}>
              <Text style={title()}>{t("Voice memo")}</Text>
              <Text style={note()}>{memo().path}</Text>
              {memo().pcm&&!memo().saving&&memo().root===page().root?<Button text="Save voice memo" active press={()=>{
                const clip=memo();
                memo.set({...clip,saving:true});
                local("saveMemo",{paths:[clip.path],name:clip.identity,root:clip.root,target:clip.pcm,token:clip.id});
              }}/>:null}
              {!memo().saving?<Button text="Discard recording" press={()=>releaseMemo(memo().id)}/>:null}
            </View>:null}
            {shared().length?<View style={{gap:6}}>
              <Text style={title()}>{t("Shared files in Library")}</Text>
              {shared().map(path=><Text style={note()}>{path.split("/").pop()}</Text>)}
              <Text style={note()}>{t("Copies in synced folders follow your original upload policy.")}</Text>
              <Text style={note()}>{currentRoot()+"/Pictures/Shared"}</Text>
              {ingestId()?<Text style={note()}>{t("Preparing selected files")}</Text>:<View style={row}>
                {currentRoot()?<Button active text="Import shared copies" press={importShare}/>:null}
                <Button text="Dismiss" press={()=>shared.set([])}/>
              </View>}
            </View>:null}
            {platform.android&&currentRoot()?<View style={{gap:8}}>
              {picked().busy||ingestId()?<Text style={note()}>{t("Preparing selected files")}</Text>:
              picked().id?<View style={{gap:6}}>
                {picked().failed?<Text style={{color:palette().danger}}>{t("Check available space and select up to 250 supported files with distinct names.")}</Text>:<View style={{gap:5}}>
                  <Text style={note()}>{picked().count+" · "+byteSize(picked().bytes)}</Text>
                  <Text style={note()}>{currentRoot()+"/Pictures/Imported"}</Text>
                  <Text style={note()}>{t("Copies in synced folders follow your original upload policy.")}</Text>
                  <Button active text="Import selected copies" press={importPicked}/>
                </View>}
                <Button text="Cancel" press={discardPicker}/>
              </View>:<View style={row}>
                <Button text="Choose photos" press={()=>radio("pickMedia",{photos:true})}/>
                <Button text="Files or SD card" press={()=>radio("pickMedia",{photos:false})}/>
              </View>}
            </View>:null}
            {field("query", "Search names and metadata")}
            {page().root?<LocalTrash plan={namePlan()} root={page().root} revision={page().revision} paths={paths()} protected={!!original()?.edits.protect} items={trash()} send={local}/>:null}
            <View style={row}>
              <Button text="Search" press={() => local("list")} />
              <Button text="All files" active={!album()} press={() => {album.set(""); set("query", ""); local("list");}} />
              {page().albums.map((name: string) => <Button literal text={name} active={album() === name} press={() => {album.set(name); local("list");}} />)}
            </View>
            {viewer().length ? <View style={{gap: 7}}>
              <View style={row}>
                <Button text="Full screen" press={()=>enlarged.set(true)} />
                <Button text="Back to grid" press={dismissViewer} />
                <Button text={full() ? "Fit" : "Detail preview"} press={() => view(!full())} />
                <Button text="Before" press={() => view(full(),false,true)} />
                <Button text="After" press={() => view(full(),false)} />
                {paths().length<=2?<Button text="Side by side" active={pair()} press={()=>view(full(),!pair())}/>:null}
              </View>
              {viewer().map(item => <View style={{gap: 5}}>
                <Text style={note()}>{t(item.before?"Before":"After")+"  ·  "+item.name+"  ·  "+item.frame.width+" × "+item.frame.height}</Text>
                {full() ? <Scroll horizontal><Image src={item.frame.src} style={{width: item.frame.width, height: item.frame.height}} /></Scroll>
                  : <Image src={item.frame.src} style={{width: "100%", height: 300, objectFit: "contain"}} />}
              </View>)}
            </View> : <View style={{...row,alignItems:"stretch"}} onLayout={e=>{if(e.bounds.size.width>0)galleryWidth.set(e.bounds.size.width);}}>
              {page().files.map((f: Data) => <View role="button" focusable focusVisibleStyle={focusRing()} accessibilityLabel={f.name+" · "+(f.linked?"RAW + JPEG":f.format)+" · "+t("Rating")+" "+(f.edits.rating||0)} accessibilityState={{selected:paths().includes(f.path)}} onPress={() => paths.set(toggle(paths(), f.path))}
                style={{width: tileWidth(), padding: 6, borderRadius: 9, gap: 4, backgroundColor: paths().includes(f.path) ? palette().selection : palette().inset}}>
                <View style={{width:"100%",height:tileHeight()}}>
                  {thumbnails()[f.path] ? <Image src={thumbnails()[f.path]} style={{width: "100%", height: "100%", objectFit: "contain"}} /> : null}
                </View>
                <Text style={note()}>{f.name}</Text>
                {f.format==="RAW"&&!thumbnails()[f.path]?<Text style={note()}>{t("RAW needs a compatible system decoder")}</Text>:null}
                {f.format==="HEIF"&&!thumbnails()[f.path]?<Text style={note()}>{t("HEIF needs a compatible system decoder")}</Text>:null}
                <Text style={note()}>{(f.edits.rating || 0) + " ★   " + (f.linked ? "RAW + JPEG" : f.format)}</Text>
              </View>)}
            </View>}
            <View style={row}>
              {page().offset ? <Button text="Previous page" press={() => local("list", {filter: {children: true, offset: page().offset - 48, album: album(), query: get("query"), sort: "Modified", descending: true}})} /> : null}
              {page().offset + 48 < page().total ? <Button text="Next page" press={() => local("list", {filter: {children: true, offset: page().offset + 48, album: album(), query: get("query"), sort: "Modified", descending: true}})} /> : null}
            </View>
          </View>
          {paths().length ? <View style={card()}>
            <Text style={title()}>{paths().length + " "+t("Selected")}</Text>
            <View style={row}>
              <Button text="View / Compare" active press={() => view(false)} />
              <Button text="Deselect" press={() => {paths.set([]); dismissViewer();}} />
              <Button text="Undo" press={() => local("undo")} />
              <Button text="Redo" press={() => local("redo")} />
            </View>
            <Text style={{color: palette().warning}}>{t("Same-name RAW and JPEG share ratings, labels and adjustments.")}</Text>
            {paths().length===1&&original()&&!["Video","Audio"].includes(original().format)?
              <PortableVersions root={page().root} path={paths()[0]} page={versions()} send={local}/>:null}
            <Text style={note()}>{t("Rating")}</Text>
            <View style={row}>{[0,1,2,3,4,5].map(n => <Button text={String(n)} active={original()?.edits.rating === n} press={() => local("edit", {patch: {rating: n}})} />)}</View>
            <Text style={note()}>{t("Color label")}</Text>
            <View style={row}>{[0,1,2,3,4,5,6,7,8,9].map(n => <Button text={String(n)} active={original()?.edits.label === n} press={() => local("edit", {patch: {label: n}})} />)}</View>
            <Button text={original()?.edits.protect ? "Unprotect" : "Protect"} press={() => local("edit", {patch: {protect: !original()?.edits.protect}})} />
            {paths().length===1&&original()?.voice?<VoiceMemo value={original().voice} protected={!!original().edits.protect}
              root={page().root} send={local}/>:null}
            {platform.android&&paths().length===1&&original()&&!original().voice&&!memo().id&&
              !["Video","Audio"].includes(original().format)?<View style={{gap:6}}>
                <Text style={note()}>{t("Record up to one minute. A local WAV belongs to photos of the same name. Cloud sync excludes WAV files.")}</Text>
                <Button text="Record voice memo" press={recordMemo}/>
              </View>:null}
            <Text style={title()}>{t("Location")}</Text>
            <Text style={note()}>{t("Read one phone location. Confirm to save it to the selected sidecars. Linked files share coordinates.")}</Text>
            {original()?.location?.gps?<Text style={note()}>{degrees(original().location.gps)}</Text>:null}
            <Text style={note()}>{t("Original EXIF stays unchanged. Copies omit EXIF after location edits.")}</Text>
            <View style={row}>
              <Button text="Allow location" press={()=>radio("permissions",{purpose:"location"})}/>
              <Button text="Read phone location" press={locate}/>
              <Button text="Remove location" press={()=>changePhoto({gps:null,hideGps:"1",hideHeading:"1"})}/>
              <Button text="Use original location" press={()=>changePhoto({gps:null,hideGps:null,hideHeading:null})}/>
            </View>
            {fix().id && fixSelection===locationSelection()?<View style={{gap:5}}>
              {fix().message?<Text style={note()}>{t(fix().message)}</Text>:<View style={{gap:6}}>
                <Text style={note()}>{(fix().lat/1000000).toFixed(6)+", "+(fix().lon/1000000).toFixed(6)+"  ±"+distance(fix().meters)}</Text>
                <Button text="Save location to selection" press={()=>{
                  if(fixSelection===locationSelection()) changePhoto({gps:String(fix().lat)+","+fix().lon});
                  fix.set({});fixId=0;
                }}/>
              </View>}
            </View>:null}
            {field("album", "Album name")}
            <Button text="Save selection as album" press={() => local("album", {name: get("album")})} />
            <Text style={title()}>{t("Geometry")}</Text>
            <View style={row}>
              {["Rotate90","Rotate180","Rotate270","FlipHorizontal","FlipVertical"].map(v =>
                <Button text={v} active={original()?.edits.orientation===v}
                  press={() => changePhoto({orientation:original()?.edits.orientation===v ? null : v})} />)}
            </View>
            {field("crop","Crop · x,y,width,height,angle")}
            <View style={row}>
              <Button text="Apply crop" press={() => changePhoto({crop:get("crop") || null})} />
              <Button text="Reset geometry" press={() => changePhoto({crop:null,orientation:null})} />
            </View>
            <Button text="Auto contrast and white balance" press={() => {local("auto"); if (viewer().length) view(full());}} />
            <Button text="Rank by sharpness" press={() => local("rank")} />
            {scores().filter(([name]) => paths().includes(name)).map(([name,value]) =>
              <Button literal text={name + "  ·  " + value.toFixed(1)} press={() => {paths.set([name]);view(false);}} />)}
            {field("look","Library LUT · .cube")}
            <View style={row}>
              <Button text="Add LUT to edits" press={()=>{
                const path=get("look").trim();
                if(!path.toLowerCase().endsWith(".cube")){error.set(t("Library LUT · .cube"));return;}
                local("appendLut",{name:path});
                if(viewer().length)view(full());
              }}/>
              <Button text="Clear LUTs" press={()=>changePhoto({adjust:{luts:null}})}/>
            </View>
            <AdjustmentSets root={page().root} paths={paths()} scope="" page={setPage()} review={setReview()} send={(action,args)=>{
              setReview.set(null);
              local(action,args);
              if(action==="applyPreset"&&viewer().length)view(full());
            }}/>
            <MetadataFields selection={JSON.stringify([page().root,paths()])} edits={original()?.edits||{}}
              save={patch=>local("edit",{patch})}/>
            <Text style={title()}>{t("Metadata templates")}</Text>
            {field("metadataName","Template name")}
            <View style={row}>
              <Button text="Save template" press={() => {
                const patch:Data={};
                for (const key of metadataKeys) {
                  const value=original()?.edits[key];
                  if (value != null) patch[key]=value;
                }
                local("saveMetadata",{name:get("metadataName"),patch});
              }} />
              <Button text="Preview fields" press={() => local("previewMetadata",{name:get("metadataName")})} />
            </View>
            {Object.keys(template()).length ? <View style={{gap:7}}>
              <Text style={note()}>{JSON.stringify(template())}</Text>
              <Button text="Apply fields" press={() => local("edit",{patch:template()})} />
            </View> : null}
            <Text style={title()}>{t("Export")}</Text>
            {field("destination","Output directory · absolute path")}
            {field("filename","Template · {stem}, {date}, {seq}")}
            <Watermark value={credit()} set={credit.set} request={requestStamp} preview={sample().token===stampToken()?sample().src:""}/>
            {page().files.some((file:Data)=>file.format==="RAW"&&paths().includes(file.path))?
              <Text style={{color:palette().warning}}>{t("RAW conversion tries the device decoder first. It may use an embedded preview. Some uncompressed DNGs can also be developed here.")}</Text>:null}
            <Text style={note()}>{t("Maximum long edge")}</Text>
            <View style={row}>
              {[0,3072,2048].map(edge=><Button literal text={edge?edge+" px":t("Original size")} active={exportEdge()===edge} press={()=>exportEdge.set(edge)}/>)}
            </View>
            <Text style={note()}>{t("For large images, choose a smaller copy if the device cannot export at original size.")}</Text>
            <Text style={note()}>{t("JPEG quality")}</Text>
            <View style={row}>{[1,2,3,4,5].map(n => <Button text={String(n)} active={quality()===n} press={() => quality.set(n)} />)}</View>
            <Button text="Export selection" active press={() => {
              local("export",{target:get("destination"), name:get("filename"), output:{format:"jpeg",size:exportEdge()?"long":"original",length:exportEdge(),credit:credit(),quality:quality(),space:"sRGB",keep_icc:true}});
              switchTab("Tasks");
            }} />
            <Text style={note()}>{libraryMessage(localMessage())}</Text>
            <Text style={title()}>{t("EXIF")}</Text>
            {Object.keys(exifGroups).map(name=>exifGroups[name].some(k=>!!exifField(original(),k))?
              <View style={{gap:5}}>
                <Text style={title()}>{t(name)}</Text>
                {exifGroups[name].map(k=>exifField(original(),k)?
                  <Text style={note()}>{t(exifCaption(k))+"   "+exifField(original(),k)}</Text>:null)}
              </View>:null)}
          </View> : null}
        </View> : null}
        {tab() === "Settings" ? <View style={card()}>
          <Text style={title()}>{t("Language")}</Text>
          <View style={row}>{["English","中文","日本語"].map(name =>
            <Button text={name} active={language() === name} press={() => chooseLanguage(name)} />)}</View>
          <ThemePanel/>
          <Button text="High contrast" active={highContrast()} press={toggleContrast}/>
          <Button text="Save settings" press={() => local("phoneSettings", {patch: phoneSettings()})} />
          {platform.android?<View style={{gap:7}}>
            <Text style={note()}>{t("Transfer language, JPEG quality, grid, capture interval, count and space reserve. Accounts and connections stay on this device.")}</Text>
            <View style={row}>
              <Button text="Export phone settings" press={()=>local("exportPhoneSettings",{patch:phoneSettings()})}/>
              <Button text="Import phone settings" press={readSettings}/>
            </View>
            {phoneReview()?<View style={{gap:5}}>
              <Text style={note()}>{JSON.stringify(phoneReview(),null,2)}</Text>
              <Text style={note()}>{t("Saving updates settings on synced devices.")}</Text>
              <View style={row}>
                <Button text="Apply settings" press={()=>{local("phoneSettings",{patch:phoneReview()});phoneReview.set(null);}}/>
                <Button text="Cancel" press={()=>phoneReview.set(null)}/>
              </View>
            </View>:null}
            {localMessage()?<Text style={note()}>{libraryMessage(localMessage())}</Text>:null}
          </View>:null}
          <Text style={title()}>{t("Storage and transfers")}</Text>
          <Field name="Library directory" value={root()} change={v => root.set(v)} />
          <Text style={note()}>{t("Changing the folder disconnects the camera. Use the same folder in Cloud sync to share edits.")}</Text>
          <Button text="Open library" active press={openLibrary} />
          {field("reserve", "Minimum free space after download · MiB")}
          <Text style={note()}>{t("Preview cache")+" · "+byteSize(Number(page().cache||0))}</Text>
          <Text style={title()}>{t("Automatic downloads")}</Text>
          {!state().connected ? <Text style={note()}>{t("Connect a camera first")}</Text> : <View style={{gap:9}}>
            <Text style={note()}>{state().info.model}</Text>
            {state().usb && rule().wifi_only ? <Text style={note()}>{t("To import automatically over USB, turn off Wi-Fi only for this camera.")}</Text> : null}
            <Text style={note()}>{t("When enabled, check the entire card and new photos. Files with unavailable ratings cannot pass a minimum rating.")}</Text>
            <View style={row}>
              <Button text="Enabled" active={rule().enabled} press={() => revise({enabled:!rule().enabled})} />
              <Button text="Protected only" active={rule().protected} press={() => revise({protected:!rule().protected})} />
              <Button text="Wi-Fi only" active={rule().wifi_only} press={() => revise({wifi_only:!rule().wifi_only})} />
            </View>
            <View style={row}>{["JPEG","RAW","Photo","Video","All"].map(kind =>
              <Button text={kind} active={kind===rule().kind} press={() => revise({kind})} />)}</View>
            <Text style={note()}>{t("Minimum rating")}</Text>
            <View style={row}>{[0,1,2,3,4,5].map(rating => <Button text={String(rating)} active={rule().rating===rating}
              press={() => revise({rating})} />)}</View>
            <Field name="From · YYYY-MM-DD" value={rule().from} change={from => revise({from})} />
            <Field name="Until · YYYY-MM-DD" value={rule().until} change={until => revise({until})} />
            <Button text="Save camera rule" active press={() => doCamera("rule", {rule:rule(),reserve:Number(get("reserve"))})} />
          </View>}
          <Button text="Measure preview storage" press={()=>local("cacheSizes")}/>
          {cacheSizes().length?[256,2048].map((n,i)=><Button text={t("Clear")+" "+n+" px · "+byteSize(cacheSizes()[i])}
            press={()=>local("clear",{id:n})}/>):null}
          <Button text="Clear previews" press={() => local("clear", {name: ""})} />
          <Updates bridge={cloud} model={state().info?.model} firmware={state().info?.firmware}/>
          {news().expires||news().refreshes?<View style={{gap:5}}>
            <Text style={note()}>{t("Update hints / refreshes / errors")+"   "+news().hints+" / "+news().refreshes+" / "+news().failures}</Text>
            {news().build?<Text style={title()}>{t("Check for an available update")}</Text>:null}
          </View>:null}
          {platform.android?<View style={{gap:8}}>
            <Text style={title()}>{t("Before uninstalling")}</Text>
            <Text style={note()}>{t("Keep a separate copy of local photos, videos and voice memos. Download online-only originals first. Back up your recovery key separately.")}</Text>
            {currentRoot()&&currentRoot()===page().root?<Button text="Keep media outside this app"
              press={()=>radio("keepMedia",{root:currentRoot(),language:language()})}/>:null}
            <Text style={note()}>{t("Clearing app storage removes private media and connections. Check your copy first.")}</Text>
            <Button text="Open Android app settings" press={()=>radio("storageSettings")}/>
          </View>:null}
          <Button text="Allow transfer notifications" press={() => radio("permissions", {purpose: "notifications"})} />
        </View> : null}
      </View>
    </Scroll>
  </View>;
}

function App() {
  const insets = safeAreaInsets();
  return <View style={{flex: 1, backgroundColor: palette().background, paddingTop: insets().top,
      paddingBottom: keyboardFrame().height > 0 ? 0 : insets().bottom,
      paddingLeft: insets().left, paddingRight: insets().right}}>
    <ReleaseGate bridge={cloud} render={()=><SyncPanel android={platform.android} scanner={platform.android} bridge={cloud} saveReport={report => camera.command(JSON.stringify({action:"radio", operation:"report",report}))}><Companion /></SyncPanel>}/>
  </View>;
}
mount(App);
