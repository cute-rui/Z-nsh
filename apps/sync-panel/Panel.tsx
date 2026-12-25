export { exifGroups, exifCaption, exifField, degrees } from "./Exif";
export { ThemePanel } from "./ThemePanel";
export { icon, parsePack, mergePack } from "./Resources";
import { palette, focusRing, byteSize, dateTime, restoreContrast } from "./Appearance";
export { palette, focusRing, highContrast, toggleContrast, byteSize, distance } from "./Appearance";
export { Comparison, fitsGpu, cellLayout, limitShift, shiftForScale } from "./Compare";
import { language, t } from "./Messages";
export { language, t };
export { libraryMessage } from "./Messages";
export const libraryRevision = signal(0);
// The gallery can request one known original. Keep connection credentials,
// document contents and account controls inside the private sync panel.
type CloudSource = {root:string, media:string[], online:Set<string>, download:(path:string)=>void};
export const cloudSource=signal<CloudSource|null>(null);
import process from "process";
import { AudioPlayer, effect, cleanup, Image, network, openUrl, Picker, Scroll, signal, Storage, Text, View, type JSX } from "nsh";
import { Input } from "nsh/base";

type Bridge = { command(request: string): string };
type Report = {
  items: string[], conflicts: string[], trash: string[], online: string[],
  uploaded: number, downloaded: number, applied?:number, local_recoveries?:number, deferred: Record<string, string>,
};
type Status = {
  state: string, report?: Report, revision?:string, root?: string, media?: string,
  folders?: Record<string, string>, time?: number, key?: string, qr?: string,
  shares?:{id:string,path:string,expires:number}[],ready?:string,link?:string,
  diagnostics?: Diagnostics, saved?:boolean, destination?:string, regions?:string[],delivery?:{state:string,interruption?:number},
};

const messages: Record<string, string> = {
  LinksUpdated:"Sharing updated",
  HostKey:"Host key changed or unconfirmed. Check the server fingerprint.",
  Idle: "Choose a library to start",
  NoProfile: "Choose a library to start",
  CheckingStorage: "Checking secure storage…",
  Connecting: "Connecting…", Syncing: "Checking edits and originals…",
  Synced: "Up to date", WaitingForWifi: "Edits synced · originals waiting for Wi-Fi",
  Paused: "Automatic sync paused", Deferred: "Edits synced · retry pending media", Locked: "Library is busy. Retry shortly.",
  Keyring: "Unlock your system keyring and try again.",
  WrongKey: "Check the recovery key or QR image.",
  VaultMismatch: "Check the sync branch. Create only on a new branch.",
  Network: "Connection interrupted. Retry to resume.", Auth: "Check account and access token.",
  Conflict: "This item changed. Check both copies before continuing.",
  InvalidPath: "Choose a valid library or a relative path inside it.",
  NeedsMedia: "Configure media storage and connect to Wi-Fi.",
  Integrity: "Verification failed. Existing originals were kept.",
  NotFound: "Item unavailable. Sync and check the selected path.",
  InvalidDocument: "Check the edit, label or JSON document.",
  InvalidConfig: "Check the HTTPS endpoint and required fields.",
  CatalogLimit: "The encrypted catalog exceeds the Git sync limit. Use a separate library for new files.",
  Quota: "Remote storage is full.", RateLimit: "Service is busy. Retry later.",
  LocalIo: "Check folder permissions and free space.", TooLarge: "File exceeds the size limit.",
};

const row = { flexDirection: "row" as const, flexWrap: "wrap" as const, gap: 8, alignItems: "center" as const };
const card = () => ({ backgroundColor: palette().surface, borderRadius: 14, padding: 16, gap: 10 });
const note = () => ({ color: palette().muted, fontSize: 13 });
const heading = () => ({ color: palette().text, fontSize: 17, fontWeight: "600" as const });

function Action(props: { text: string, spoken?: string, press: () => void, active?: boolean, danger?: boolean }) {
  return (
    <View role="button" focusable focusVisibleStyle={focusRing()} accessibilityLabel={props.spoken||t(props.text)}
      accessibilityState={props.active===undefined?{}:{pressed:props.active}} onPress={props.press} style={{
      minHeight: 48, minWidth:48, maxWidth:"100%", justifyContent: "center", paddingHorizontal: 13, paddingVertical: 10, borderRadius: 9,
      backgroundColor: props.danger ? palette().alert : props.active ? palette().active : palette().control,
    }}>
      <Text style={{ fontSize: 14, color: props.danger ? palette().danger : props.active ? palette().onActive : palette().accent }}>{t(props.text)}</Text>
    </View>
  );
}

function Field(props: { label: string, value: string, set: (value: string) => void, secret?: boolean }) {
  return (
    <View style={{ gap: 4 }}>
      <Text style={note()}>{t(props.label)}</Text>
      <Input accessibilityLabel={t(props.label)} value={props.value} masked={!!props.secret} autoCorrect={false} autoCapitalize="none"
        onChange={({ value }) => props.set(value)}
        style={{ color: palette().text, backgroundColor: palette().inset, borderRadius: 7, minHeight:48, padding: 10, fontSize: 15 }} />
    </View>
  );
}

const descriptionKeys = ["title","headline","caption","author","rights","subject","sublocation","city","province","country","event","sceneCodes"];
const contactLabels:Record<string,string> = {
  contactEmail:"Work email", contactPhone:"Work phone", contactWeb:"Website",
  contactAddress:"Mailing address", contactCity:"Contact city", contactRegion:"Contact region",
  contactPostalCode:"Postal code", contactCountry:"Contact country"
};
const contactKeys = Object.keys(contactLabels);
const captureKeys = ["gps","captureTime"];
export const metadataKeys = [...descriptionKeys,...contactKeys,...captureKeys];
const metadataLabels:Record<string,string> = {
  ...contactLabels, subject:"Keywords · comma-separated", sceneCodes:"Scene codes · six digits, comma-separated",
  gps:"Latitude,longitude · µ°",captureTime:"Capture time"
};

export function MetadataFields(props:{
  selection:string, edits:Record<string,any>, capture?:boolean,
  save:(patch:Record<string,any>)=>void
}) {
  const showContact = signal(false);
  const drafts=signal<Record<string,{selection:string,original:string,text:string}>>({});
  function original(key:string){
    const value=props.edits[key];
    return Array.isArray(value)?value.join(", "):String(value??"");
  }
  function draft(key:string){
    const item=drafts()[key];
    if(item?.selection===props.selection && item.original===original(key))return item.text;
    return undefined;
  }
  function save(key:string){
    const text=draft(key);
    if(text===undefined)return;
    const value=key==="sceneCodes"?text.replace(/\s/g,""):key==="subject"?text.split(",").map(v=>v.trim()).filter(Boolean):text;
    props.save({[key]:value.length?value:null});
  }
  const render=(key:string)=><View style={{gap:5}}>
    <Field label={metadataLabels[key]||key} value={draft(key)??original(key)}
      set={text=>drafts.set({...drafts(),[key]:{selection:props.selection,original:original(key),text}})}/>
    <Action text={t("Save")+" "+t(metadataLabels[key]||key)} press={()=>save(key)}/>
  </View>;
  return <View style={{gap:10}}>
    {descriptionKeys.map(render)}
    {props.capture?captureKeys.map(render):null}
    <Action text="Creator contact details" active={showContact()} press={()=>showContact.set(!showContact())}/>
    {showContact()?<View style={{gap:9}}>
      <Text style={note()}>{t("These details travel with the sidecar and any template copied from it.")}</Text>
      {contactKeys.map(render)}
    </View>:null}
  </View>;
}

export type IndexState={id:number,active:boolean,paused:boolean,rebuild:boolean,done:number};
export function IndexControls(props:{state:IndexState,command:(control:string)=>void,inline?:boolean}){
  const send=(action:string)=>props.command(action+":"+props.state.id);
  return <View style={props.inline?row:{gap:6}}>
    <Text style={note()}>{t(props.state.paused?"Indexing paused":props.state.rebuild?"Rebuilding index":"Indexing")+" · "+props.state.done}</Text>
    {props.inline?null:<Text style={note()}>{t("Showing available results. You can browse and view photos. Changes wait until indexing finishes or stops.")}</Text>}
    <View style={row}>
      <Action text={props.state.paused?"Resume indexing":"Pause indexing"} active={props.state.paused}
        press={()=>send(props.state.paused?"resumeIndex":"pauseIndex")}/>
      <Action text="Stop indexing" press={()=>send("stopIndex")}/>
    </View>
  </View>;
}

export type SetPage={root:string,query:string,offset:number,total:number,pageSize:number,items:string[]};
export type SetReview={root:string,paths:string[],scope:string,file:string,name:string,token:string,
  fields:string[],required:string[],groups:number,style?:string,problem?:string};
export function AdjustmentSets(props:{
  root:string,paths:string[],scope:string,page:SetPage|null,review:SetReview|null,
  send:(action:string,args:Record<string,any>)=>void
}){
  const open=signal("");
  const query=signal("");
  const label=signal("");
  const chosen=signal("");
  const replace=signal("");
  const page=()=>props.page?.root===props.root&&props.page.query===query()?props.page:null;
  const review=()=>props.review?.root===props.root&&props.review.file===chosen()&&props.review.scope===props.scope&&
    JSON.stringify(props.review.paths)===JSON.stringify(props.paths)?props.review:null;
  function send(action:string,args:Record<string,any>={}){
    replace.set("");
    chosen.set("");
    props.send(action,{root:props.root,paths:props.paths,scope:props.scope,pattern:query(),...args});
  }
  function browse(id=0){
    send("presetList",{id});
  }
  function commit(action:string){
    const item=review();
    if(item)send(action,{token:item.token,name:item.file,id:page()?.offset||0});
  }
  return <View style={{gap:7}}>
    <Action text="Adjustment sets" active={open()===props.root} press={()=>{
      if(open()===props.root)open.set("");
      else {open.set(props.root);query.set("");label.set("");browse();}
    }}/>
    {open()===props.root?<View style={{gap:7}}>
      <Text style={note()}>{t("Sets in presets/ sync with your edits. Install custom profiles and LUT files separately on each device.")}</Text>
      {props.paths.length===1?<View style={{gap:6}}>
        <Field label="Adjustment set name" value={label()} set={label.set}/>
        {label().trim()?<Action text="Save set" press={()=>{
          query.set("");send("savePreset",{name:label().trim()});
        }}/>:null}
      </View>:<Text style={note()}>{t("Select one photo to save an adjustment set.")}</Text>}
      <Field label="Filter by file name" value={query()} set={v=>{query.set(v);chosen.set("");replace.set("");}}/>
      <Action text="Refresh adjustment sets" press={()=>browse()}/>
      {page()?.total===0?<Text style={note()}>{t("No matching adjustment sets")}</Text>:null}
      {(page()?.items||[]).map(file=><View style={{gap:5}}>
        <Text style={note()}>{file}</Text>
        <Action text="Review adjustment set" spoken={t("Review adjustment set")+" · "+file} active={chosen()===file} press={()=>{
          send("reviewPreset",{name:file});chosen.set(file);
        }}/>
        {review()?.file===file?<View style={{gap:5,padding:10,backgroundColor:palette().inset,borderRadius:8}}>
          <Text style={heading()}>{review()!.name}</Text>
          <Text style={note()}>{t("Photo groups")+" · "+review()!.groups}</Text>
          <Text style={note()}>{t("Applying replaces adjustments in each group. Ratings, labels and captions stay unchanged. You can undo the edit.")}</Text>
          {review()!.style?<Text style={note()}>{t("Picture style")+" · "+review()!.style}</Text>:null}
          <Text style={note()}>{review()!.fields.join("\n")||t("Clear all adjustments")}</Text>
          {review()!.required.length?<Text style={note()}>{t("Required files")+" · "+review()!.required.join(" · ")}</Text>:null}
          {review()!.problem?<Text style={{...note(),color:palette().danger}}>{t(review()!.problem!)}</Text>:
            <Action text="Apply set" spoken={t("Apply set")+" · "+file} press={()=>commit("applyPreset")}/>}
          {props.paths.length===1&&(!props.scope||props.scope==="Selection")?
            replace()===review()!.token?<View style={{gap:5}}>
              <Text style={note()}>{t("Replace this set with the selected photo’s adjustments and style? This change will sync.")}</Text>
              <View style={row}>
                <Action text="Confirm replacement" danger press={()=>commit("replacePreset")}/>
                <Action text="Cancel" press={()=>replace.set("")}/>
              </View>
            </View>:<Action text="Replace set" spoken={t("Replace set")+" · "+file} press={()=>replace.set(review()!.token)}/>:null}
        </View>:null}
      </View>)}
      <View style={row}>
        {page()?.offset?<Action text="Previous page" press={()=>browse(page()!.offset-page()!.pageSize)}/>:null}
        {page()&&page()!.offset+page()!.pageSize<page()!.total?<Action text="Next page" press={()=>browse(page()!.offset+page()!.pageSize)}/>:null}
      </View>
    </View>:null}
  </View>;
}
export type VersionPage={
  root:string,path:string,offset:number,pageSize:number,more:boolean,invalid:number,
  items:{id:string,name:string,created:number,token:string}[]
};
export function PortableVersions(props:{
  root:string,path:string,page:VersionPage|null,send:(action:string,args:Record<string,any>)=>void
}){
  const expanded=signal("");
  const key=()=>JSON.stringify([props.root,props.path]);
  const label=signal("");
  const confirm=signal("");
  const current=()=>props.page?.root===props.root&&props.page.path===props.path?props.page:null;
  function send(action:string,args:Record<string,any>={}){
    confirm.set("");
    props.send(action,{root:props.root,paths:[props.path],...args});
  }
  function browse(offset=0){
    send("portableVersions",{id:offset});
  }
  return <View style={{gap:7}}>
    <Action text="Portable versions" active={expanded()===key()} press={()=>{
      confirm.set("");label.set("");
      if(expanded()===key())expanded.set("");
      else {expanded.set(key());browse();}
    }}/>
    {expanded()===key()?<View style={{gap:7}}>
      <Text style={note()}>{t("Save a named copy of the adjustments, crop, orientation and style. It syncs with presets. Restore keeps current ratings and metadata.")}</Text>
      <Text style={note()}>{t("Download every original in the photo group on both devices. Checking large files may take a moment.")}</Text>
      <Field label="Version name" value={label()} set={label.set}/>
      <View style={row}>
        {label().trim()?<Action text="Save portable version" press={()=>send("savePortable",{name:label().trim()})}/>:null}
        <Action text="Refresh versions" press={()=>browse()}/>
      </View>
      {current()&&current()!.items.length===0?<Text style={note()}>{t("No matching portable versions")}</Text>:null}
      {current()?.invalid?<Text style={{...note(),color:palette().danger}}>{t("Some versions could not be read.")}</Text>:null}
      {(current()?.items||[]).map(v=><View style={{gap:5}}>
        <Text style={note()}>{v.name+" · "+dateTime(v.created/1000)}</Text>
        {confirm()===v.token?<View style={row}>
          <Action text="Restore portable version" spoken={t("Restore portable version")+" · "+v.name} press={()=>send("restorePortable",{name:v.id,token:v.token})}/>
          <Action text="Cancel" press={()=>confirm.set("")}/>
        </View>:<Action text="Restore" spoken={t("Restore")+" · "+v.name} press={()=>confirm.set(v.token)}/>}
      </View>)}
      <View style={row}>
        {current()?.offset?<Action text="Previous page" press={()=>browse(Math.max(0,current()!.offset-current()!.pageSize))}/>:null}
        {current()?.more?<Action text="Next page" press={()=>browse(current()!.offset+current()!.pageSize)}/>:null}
      </View>
    </View>:null}
  </View>;
}

type SessionCounts={known:number,crashes:number,anrs:number,missing:number};
function sessionSummary(sample:SessionCounts){
  const counts=t("Known exits / crashes / ANRs / unknown")+"   "+[sample.known,sample.crashes,sample.anrs,sample.missing].join(" / ");
  if(!sample.known)return counts;
  const pct=(n:number)=>Math.round(10000*n/sample.known)/100+"%";
  return counts+"   ·   "+t("Crash-free")+" "+pct(sample.known-sample.crashes)+"   ·   ANR "+pct(sample.anrs);
}
type Diagnostics = {sessions?:SessionCounts,schema:number, level:string, architecture:string, platform:string, lastWorkerPanic:number|null,
  events:{at:number, area:string, operation:string, outcome:string, ms:number}[]};
export function SyncPanel(props: { android?:boolean, scanner?:boolean, bridge: Bridge, children: JSX.Element, saveReport?:(report:string) => string }) {
  restoreContrast();
  const privacy = signal(false);
  const snapshot = signal<Diagnostics | null>(null);
  const saved = signal("");
  const reportTo=signal("");
  const reportRegion=signal("");
  const reportRegions=signal<string[]>([]);
  const changingRegion=signal(false);
  const permissionKey=()=>JSON.stringify([reportRegion(),reportTo()]);
  const automaticSummary=signal(false);
  const measureExits=signal(false);
  const confirmReport=signal(false);
  const sendingReport=signal(false);
  const output = signal("");
  const noticeVersion = "1";
  const accepted = signal(false);
  const loaded = signal(false);
  const readNotice = signal(false);
  const opened = signal(false);
  const setup = signal(false);
  const removing = signal(false);
  const root = signal(process.dataDir ? process.dataDir + "/Library" : "");
  const git = signal("");
  const branch = signal("znsh-sync");
  const user = signal("");
  const token = signal("");
  const media = signal("Git");
  const endpoint = signal("");
  const prefix = signal("");
  const account = signal("");
  const password = signal("");
  const bucket = signal("");
  const region = signal("us-east-1");
  const virtualHost = signal(false);
  const recovery = signal("");
  const qr = signal("");
  const folder = signal("");
  const item = signal("");
  const group=signal("All files");
  const offset=signal(0);
  const search=signal("");
  const matches=signal<string[]>([]);
  let remoteOnly=new Set<string>();
  function refreshList(){
    const report=previous().report;
    const files=group()==="All files"?report?.items:group()==="Conflicts"?report?.conflicts:
      group()==="Cloud only"?report?.online:group()==="Cloud trash"?report?.trash:Object.keys(report?.deferred||{});
    const q=search().trim().toLowerCase();
    matches.set((files||[]).filter(path=>!q||path.toLowerCase().includes(q)));
    offset.set(0);
  }
  const adjust = signal("");
  const shareTtl=signal(3600);
  const shareReview=signal("");
  const visibleLink=signal("");
  let visibleUntil=0;
  let handledLink="";
  function share(action:string,path:string){
    visibleLink.set("");shareReview.set("");
    send(action,{path,value:shareTtl(),text:previous().root||""});
  }
  const confirm = signal("");
  const document = signal("");
  const keyringCheck = signal("");
  const current = signal<Status>({ state: "Idle" });
  const previous = signal<Status>({ state: "Idle" });
  const hasLibrary = () => !!previous().root;
  const hasMedia = () => hasLibrary() && ["S3","WebDAV"].includes(previous().media || "");
  const canRetry = () => hasLibrary() ||
    !["Idle","CheckingStorage","NoProfile","Disconnected","Connecting","WrongKey"].includes(current().state);
  const command = (action: string, args: Record<string, unknown> = {}): Status =>
    JSON.parse(props.bridge.command(JSON.stringify({ action, wifi: network().kind === "wifi", ...args })));
  function readRegion(choice:string){
    const data=command("reportDestination",{report_region:choice});
    reportRegions.set(data.regions||[]);
    reportRegion.set(data.destination?choice:"");
    reportTo.set(data.destination||"");
  }
  async function selectRegion(choice:string){
    if(changingRegion()||sendingReport()||reportRegion()===choice)return;
    changingRegion.set(true);
    automaticSummary.set(false);confirmReport.set(false);
    try{
      await Storage.removeItem("summary-destination");
      await Storage.removeItem("reported-interruption");
      await Storage.setItem("diagnostics-region",choice);
      readRegion(choice);
      inspect();
    }catch{saved.set("Could not save the diagnostic setting");}
    finally{changingRegion.set(false);}
  }
  function checkDelivery(status:Status){
    sendingReport.set(status.delivery?.state==="Sending");
    if(sendingReport()) return;
    if(status.delivery?.state==="Sent"){
      saved.set("Report sent");
      if(status.delivery.interruption && automaticSummary())Storage.setItem("reported-interruption",JSON.stringify([reportTo(),status.delivery.interruption])).catch(()=>saved.set("Could not save the diagnostic setting"));
    }else saved.set("Report could not be delivered");
  }
  function submitReport(summary:boolean){
    if(!accepted()||!reportTo()||changingRegion()||sendingReport()||snapshot()?.level==="Off")return;
    if(summary?!automaticSummary():!confirmReport()) return;
    confirmReport.set(false);
    checkDelivery(command(summary?"sendInterruption":"sendReport",{text:reportTo(),report_region:reportRegion()}));
  }
  async function chooseSummary(enable:boolean){
    if(changingRegion()||sendingReport())return;
    try{
      await Storage.setItem("summary-destination",enable?permissionKey():"");
      automaticSummary.set(enable);
    }catch{saved.set("Could not save the diagnostic setting");}
  }
  function inspect(action = "reviewReport", level = "") {
    confirmReport.set(false);
    const result=command(action,{path:process.dataDir || "", text:level,session_stats:measureExits()});
    saved.set("");
    if(action==="clearReport")Storage.removeItem("reported-interruption").catch(()=>saved.set("Could not save the diagnostic setting"));
    if (result.diagnostics) snapshot.set(result.diagnostics);
    else saved.set(messages[result.state] || result.state);
  }
  async function exitPreference(on:boolean) {
    try {
      if(!on){measureExits.set(false);inspect();}
      if(on)await Storage.setItem("measure-process-exits","yes");
      else await Storage.removeItem("measure-process-exits");
      if(on){measureExits.set(true);inspect();}
    } catch {saved.set("Could not save the diagnostic setting");}
  }
  async function preference(level: string) {
    try {
      if(level==="Off"){
        automaticSummary.set(false);measureExits.set(false);inspect("diagnosticLevel","Off");
        await Storage.removeItem("measure-process-exits");
        await Storage.removeItem("summary-destination");await Storage.removeItem("reported-interruption");
      }
      await Storage.setItem("diagnostic-level",level);
      inspect("diagnosticLevel",level);
    } catch { saved.set("Could not save the diagnostic setting"); }
  }
  async function acknowledge() {
    try {
      const revoke=accepted();
      if (revoke) {
        await Storage.removeItem("privacy-version");
        await Storage.removeItem("diagnostics-region");readRegion("");
        await preference("Off");
      } else await Storage.setItem("privacy-version",noticeVersion);
      accepted.set(!revoke); readNotice.set(true);
    } catch { saved.set("Could not save the privacy setting"); }
  }
  async function restorePreferences() {
    try {
      accepted.set(await Storage.getItem("privacy-version")===noticeVersion);
      readRegion(accepted()?(await Storage.getItem("diagnostics-region")||""):"");
      if (accepted()){
        const level=await Storage.getItem("diagnostic-level") || "Off";
        measureExits.set(!!props.android && level!=="Off" && await Storage.getItem("measure-process-exits")==="yes");
        inspect("diagnosticLevel",level);
        if(reportTo()&&snapshot()?.level!=="Off" && await Storage.getItem("summary-destination")===permissionKey()){
          automaticSummary.set(true);
          const at=snapshot()?.lastWorkerPanic;
          if(at && await Storage.getItem("reported-interruption")!==JSON.stringify([reportTo(),at]))submitReport(true);
        }
      }
    } finally { loaded.set(true); }
  }
  restorePreferences().catch(() => saved.set("Could not read privacy settings"));
  function exportReport() {
    if (!snapshot()) return;
    if (props.saveReport) {
      saved.set(props.saveReport(JSON.stringify(snapshot(),null,2)));
    } else {
      const result=command("exportReport",{path:output()});
      saved.set(result.saved ? "Report saved" : "Choose a new JSON file");
    }
  }
  function send(action: string, args: Record<string, unknown> = {}) {
    if(visibleLink()&&Date.now()>=visibleUntil)visibleLink.set("");
    const status = command(action, args);
    if(status.state==="LinksUpdated" && status.root===previous().root && status.shares && status.revision!==handledLink){
      handledLink=status.revision||"";
      previous.set({...previous(),shares:status.shares,revision:status.revision});
      if(opened()&&!privacy()&&status.ready){
        const result=command("takeShare",{path:status.ready});
        visibleUntil=Date.now()+60000;
        visibleLink.set(result.link||"");
      }
    }
    current.set(status);
    if (["Disconnected","NoProfile"].includes(status.state) && previous().root) {
      cloudSource.set(null);previous.set({state:"Idle"}); remoteOnly.clear();search.set("");refreshList();
      removing.set(false);group.set("All files");
      confirm.set(""); folder.set(""); item.set(""); adjust.set(""); document.set("");
      git.set(""); user.set(""); account.set(""); endpoint.set(""); bucket.set(""); prefix.set("");
      branch.set("znsh-sync"); region.set("us-east-1"); media.set("Git"); virtualHost.set(false);
      clearSecrets();
    }
    if (status.report) {
      if (status.revision !== previous().revision && (status.report.downloaded||status.report.applied)) libraryRevision.set(libraryRevision()+1);
      previous.set(status);
      remoteOnly=new Set(status.report.online);
      if(props.android && status.root){
        const library=status.root, revision=status.revision;
        const media=status.report.items.filter(path=>!/[.](?:nxs|nxa|json)$/i.test(path));
        cloudSource.set({root:library,media,online:remoteOnly,download:path=>{
          if(previous().revision===revision && previous().root===library && remoteOnly.has(path))send("download",{path});
        }});
      }
      refreshList();
    }
  }
  let scanningKey=false;
  function scanKey(){
    const result=JSON.parse(props.bridge.command("scan:recovery"));
    scanningKey=!!result.waiting;
    if(!scanningKey) current.set({state:"WrongKey"});
  }
  const timer = setInterval(() => {
    if(scanningKey){
      const result=JSON.parse(props.bridge.command("scan:take-recovery"));
      scanningKey=!!result.waiting;
      if(!scanningKey&&setup()){
        if(result.key){recovery.set(result.key);qr.set("");}
        else if(result.error)current.set({state:"WrongKey"});
      }
    }
    if(sendingReport())checkDelivery(command("reportDestination",{report_region:reportRegion()}));
    if(keyringCheck()==="Checking")keyringCheck.set(command("keyringStatus").state);
    send("poll",{known:previous().revision||""});
  }, 2000);
  cleanup(() => {clearInterval(timer);if(props.android)cloudSource.set(null);});
  function clearSecrets() {
    scanningKey=false;
    visibleLink.set("");shareReview.set("");
    token.set(""); password.set(""); recovery.set(""); qr.set("");
  }
  function connect() {
    send(qr() ? "create" : "connect", { profile: {
      root: root(), git: git(), branch: branch(), user: user(), media: media(),
      endpoint: endpoint(), prefix: prefix(), account: account(), bucket: bucket(),
      region: region(), virtual_host: virtualHost(),
      credentials: { git_token: token(), media_secret: password(), recovery: recovery() },
    } });
    clearSecrets();
    setup.set(false);
  }
  async function pickQR() {
    try {
      const [picked] = await Picker.pickImages({ maxDimension: 1600, quality: 0.95 });
      if (!picked) return;
      const bytes = new Uint8Array(await picked.file.arrayBuffer());
      let binary = "";
      for (let i = 0; i < bytes.length; i += 4096) binary += String.fromCharCode(...bytes.subarray(i, i + 4096));
      const result = command("readQR", { text: btoa(binary) });
      if (result.key) { recovery.set(result.key); qr.set(""); }
      else current.set(result);
    } catch { current.set({ state: "WrongKey" }); }
  }
  function onItem(action: string, value = 0) {
    if (["trash", "purge", "evict"].includes(action) && confirm() !== action) {
      confirm.set(action);
      return;
    }
    confirm.set("");
    send(action, { path: item(), value, text: adjust() });
  }
  function select(path: string) {
    item.set(path);
    visibleLink.set("");shareReview.set("");
    confirm.set("");
  }
  return (
    <View style={{ flex: 1, backgroundColor: palette().background }}>
      <View style={{ ...row, paddingHorizontal: 14, paddingVertical: 9, justifyContent: "space-between" }}>
        <Action text={opened() ? "Back to library" : "Cloud sync"} active press={() => {
          privacy.set(false);
          keyringCheck.set("");
          if(!opened())send("status");
          if (opened() && previous().root) libraryRevision.set(libraryRevision() + 1);
          clearSecrets(); removing.set(false); setup.set(false); opened.set(!opened());
        }} />
        <Action text={privacy() ? "Back" : "Privacy"} active={privacy()} press={() => {
          clearSecrets(); setup.set(false); removing.set(false); privacy.set(!privacy());
          if (privacy()) { inspect(); readNotice.set(true); }
        }} />
        {opened() || hasLibrary() || !["Idle", "CheckingStorage", "NoProfile", "Keyring"].includes(current().state) ?
          <Text style={{ ...note(), flexShrink: 1 }}>{t(messages[current().state] || current().state)}</Text> : null}
      </View>
      {!props.saveReport && loaded() && !readNotice() && !accepted() ?
        <View style={{...row,paddingHorizontal:14,paddingBottom:8}}>
          <Text style={{...note(), flex:1}}>{t("Your photos and edits stay on this device until you choose to sync. Review storage and privacy before connecting.")}</Text>
          <Action text="Review" press={() => {inspect(); privacy.set(true); readNotice.set(true);}} />
        </View> : null}
      <View style={{flex:1, display: opened() || privacy() ? "none" : "flex"}}>{props.children}</View>
      {privacy() ? <Scroll style={{flex:1}}>
        <View style={{padding:14,gap:14,maxWidth:760,width:"100%",alignSelf:"center"}}>
          <View style={card()}>
            <Text style={heading()}>{t("Data and privacy · v1")}</Text>
            {props.saveReport?<Text style={note()}>{t("Record up to one minute. A local WAV belongs to photos of the same name. Cloud sync excludes WAV files.")}</Text>:null}
            <Text style={note()}>{t("Only work with files and storage accounts you have permission to use. Keep an independent backup of originals and recovery keys.")}</Text>
            <Text style={note()}>{t("Edits and albums stay beside your library until you delete them. Clear previews in the app. Forget a camera to remove its saved connection and queue.")}</Text>
            <Text style={note()}>{t("Cloud storage is optional. Git receives encrypted settings and edits. Enabled folders send unencrypted media, including GPS, to your selected endpoint. Disconnect storage to remove local credentials.")}</Text>
            <Action text={accepted() ? "Withdraw acknowledgement" : "Acknowledge notice"} press={acknowledge} />
          </View>
          <View style={card()}>
            <Text style={heading()}>{t("Local diagnostics")}</Text>
            <Text style={note()}>{t("Up to 256 events stay in memory. A worker interruption time can persist until cleared. Reports exclude filenames and credentials.")}</Text>
            <View style={row}>
              {(accepted() ? ["Off","Errors","Activity"] : ["Off"]).map(mode =>
                <Action text={mode} active={(snapshot()?.level || "Off")===mode} press={() => preference(mode)} />)}
              <Action text="Refresh" press={() => inspect()} />
              <Action text="Clear report" press={() => inspect("clearReport")} />
            </View>
            {snapshot() ? <View style={{gap:8}}>
              <Text style={note()}>{snapshot()!.platform + " · " + snapshot()!.architecture + " · " + snapshot()!.events.length}</Text>
              {props.android&&accepted()&&snapshot()!.level!=="Off"?<View style={{gap:6}}>
                <Text style={note()}>{t("Android 11+ can count process exits. Only totals appear in reviewed reports. Restart summaries exclude them. Turning this off clears local counts.")}</Text>
                <Action text="Count crashes and ANRs" active={measureExits()} press={()=>exitPreference(!measureExits())}/>
                {measureExits()?<Text style={note()}>{snapshot()?.sessions ? sessionSummary(snapshot()!.sessions!) : t("Refresh to see available exit records.")}</Text>:null}
              </View>:null}
              {snapshot()!.lastWorkerPanic ? <Text style={note()}>{t("Worker interruption") + " · " + dateTime(snapshot()!.lastWorkerPanic!)}</Text> : null}
              {snapshot()!.events.map(event => <Text style={note()}>{dateTime(event.at) + " · " +
                event.area + " · " + event.operation + " · " + event.outcome + " · " + event.ms + " ms"}</Text>)}
              {!props.saveReport ? <Field label="New JSON report · absolute path" value={output()} set={output.set} /> : null}
              <Action text="Save report" press={exportReport} />
              {accepted()&&reportRegions().length>0&&snapshot()?.level!=="Off"?<View style={{gap:6}}>
                <Text style={note()}>{t("Report region")}</Text>
                <Text style={note()}>{t("Choose a publisher endpoint before sending reports. Changing region turns off automatic restart summaries.")}</Text>
                <View style={row}>{reportRegions().map(code=><Action text={code} active={reportRegion()===code} press={()=>selectRegion(code)}/>)}</View>
              </View>:null}
              {accepted()&&reportTo()&&snapshot()?.level!=="Off"?<View style={{gap:8}}>
                <Text selectable style={note()}>{t("Report destination")+" · "+reportTo()}</Text>
                <Text style={note()}>{t("An optional restart summary sends only platform, architecture and the last interruption time. The server also sees your network address.")}</Text>
                <Action text="Send interruption summaries on restart" active={automaticSummary()} press={()=>chooseSummary(!automaticSummary())}/>
                {sendingReport()?<Text style={note()}>{t("Sending report…")}</Text>:
                <Action text={confirmReport()?"Confirm sending these events":"Send reviewed report"} press={()=>{
                  if(confirmReport())submitReport(false);else confirmReport.set(true);
                }}/>}
              </View>:null}
            </View> : null}
            {saved() ? <Text style={note()}>{t(saved())}</Text> : null}
          </View>
        </View>
      </Scroll> : null}
      {opened() && !privacy() ? (
        <Scroll style={{ flex: 1 }}>
          <View style={{ padding: 14, gap: 14, maxWidth: 760, width: "100%", alignSelf: "center" }}>
            <View style={card()}>
              <Text style={{ color: palette().text, fontSize: 23, fontWeight: "600" }}>{t("Private library")}</Text>
              <Text style={note()}>{t("Encrypted edits, ratings, albums, presets and settings · original files are off by default.")}</Text>
              <View style={row}>
                <Action text={keyringCheck()==="Verified"?"Keyring check passed":
                  keyringCheck()==="Checking"?"Checking secure storage…":"Check system keyring"}
                  press={()=>keyringCheck.set(command("checkKeyring").state)}/>
                {keyringCheck()&&!["Verified","Checking"].includes(keyringCheck())?<Text style={{...note(),color:palette().danger}}>
                  {t(keyringCheck()==="Locked"?"Library is busy. Retry shortly.":"Unlock your system keyring and try again.")}
                </Text>:null}
              </View>
              {previous().root ? <Text style={note()}>{previous().root} · {previous().media}</Text> : null}
              {previous().report ? (
                <View style={{gap:6}}>
                  <Text style={note()}>{t("Files")+" · "+String(previous().report?.items.length)+"   "+t("Uploaded")+" · "+String(previous().report?.uploaded)+"   "+t("Downloaded")+" · "+String(previous().report?.downloaded)}</Text>
                  {previous().report?.local_recoveries?<Text style={{...note(),color:palette().warning}}>{t("Files removed from the cloud while this device was offline are in Local trash.")+" · "+String(previous().report?.local_recoveries)}</Text>:null}
                </View>
              ) : null}
              <View style={row}>
                {canRetry() ? <Action text="Sync now" active press={() => send("sync")} /> : null}
                {hasLibrary() || current().state === "Paused" || current().state === "Syncing" ?
                  <Action text={current().state === "Paused" ? "Resume" : "Pause"} press={() => send(current().state === "Paused" ? "resume" : "pause")} /> : null}
                <Action text={setup() ? "Close setup" : "Connect storage"} active={!canRetry()} press={() => { clearSecrets(); removing.set(false); setup.set(!setup()); }} />
                {canRetry() && current().state !== "Keyring" ? <Action text="Disconnect storage" danger press={() => {
                  clearSecrets(); setup.set(false); removing.set(true);
                }} /> : null}
              </View>
              {removing() ? <View style={{gap:9}}>
                <Text style={note()}>{t("Keep your recovery key before disconnecting. This removes credentials from this device. Local files, remote files and Git history stay in place.")}</Text>
                <View style={row}>
                  <Action text="Remove saved credentials" danger press={() => {removing.set(false); send("disconnect");}} />
                  <Action text="Cancel" press={() => removing.set(false)} />
                </View>
              </View> : null}
              <View style={{gap:4}}>
                <Text style={note()}>{t("The app contacts your chosen providers while open. Pause to stop automatic sync. Device paths, cache and download tasks stay local.")}</Text>
              </View>
            </View>
            {setup() ? (
              <View style={card()}>
                <Text style={heading()}>{t("Private Git · HTTPS")}</Text>
                <Field label="Local library · absolute path" value={root()} set={root.set} />
                <Field label="Private repository URL" value={git()} set={git.set} />
                <Field label="Dedicated branch" value={branch()} set={branch.set} />
                <Field label="Git username" value={user()} set={user.set} />
                <Field label="Access token" secret value={token()} set={token.set} />
                <Text style={heading()}>{t("Originals")}</Text>
                <View style={row}>
                  {["Git", "S3", "WebDAV"].map((kind) =>
                    <Action text={kind === "Git" ? "Off" : kind} active={media() === kind} press={() => media.set(kind)} />
                  )}
                </View>
                {media() === "Git" ? null : (
                  <View style={{ gap: 9 }}>
                    <Text style={{ color: palette().danger }}>{t("Originals are stored unencrypted, including EXIF and GPS. Use private storage. Android transfers originals on Wi-Fi.")}</Text>
                    <Field label="HTTPS endpoint" value={endpoint()} set={endpoint.set} />
                    <Field label="Folder prefix · optional" value={prefix()} set={prefix.set} />
                    {media() === "S3" ? (
                      <View style={{ gap: 8 }}>
                        <Field label="Bucket" value={bucket()} set={bucket.set} />
                        <Field label="Region" value={region()} set={region.set} />
                        <Action text={virtualHost() ? "Virtual host style" : "Path style"} press={() => virtualHost.set(!virtualHost())} />
                      </View>
                    ) : null}
                    <Field label={media() === "S3" ? "Access key ID" : "WebDAV username"} value={account()} set={account.set} />
                    <Field label={media() === "S3" ? "Secret access key" : "App password"} secret value={password()} set={password.set} />
                  </View>
                )}
                <Text style={heading()}>{t("Recovery key")}</Text>
                <Text style={note()}>{t("Keep an offline copy. Anyone with this key and repository access can read your library.")}</Text>
                <View style={row}>
                  <Action text="Generate new key" press={() => {
                    const generated = command("generate");
                    recovery.set(generated.key || ""); qr.set(generated.qr || "");
                  }} />
                  {props.scanner?<Action text="Scan recovery key" press={scanKey}/>:null}
                  <Action text="Read QR image" press={() => { void pickQR(); }} />
                </View>
                {qr() ? (
                  <View style={{ gap: 8 }}>
                    <Image src={qr()} style={{ height: 240, width: 240, alignSelf: "center" }} />
                    <Text style={{ color: palette().text, fontSize: 14 }} selectable>{recovery()}</Text>
                  </View>
                ) : <Field label="Enter recovery key" secret value={recovery()} set={recovery.set} />}
                <Action text={qr() ? "Key backed up · create library" : "Connect existing library"} active press={connect} />
              </View>
            ) : null}
            <View style={card()}>
              <Text style={heading()}>{t("Folder availability")}</Text>
              {hasMedia() ? <View style={{gap:8}}>
                <Text style={note()}>{t("Choose a relative folder. A blank field selects the entire library. Enabling originals uploads existing files in this folder in plaintext.")}</Text>
                <Field label="Folder" value={folder()} set={folder.set} />
                <View style={row}>
                  {["Off", "OnDemand", "Offline"].map((policy) =>
                    <Action text={policy === "OnDemand" ? "On demand" : policy === "Offline" ? "Always offline" : "Off"}
                      active={(previous().folders?.[folder()] || "Off") === policy}
                      press={() => send("policy", { path: folder(), policy })} />
                  )}
                </View>
                {Object.entries(previous().folders || {}).map(([path, policy]) =>
                  <Action text={(path || "All folders") + " · " + policy} press={() => folder.set(path)} />
                )}
              </View> : <Text style={note()}>{t("Connect S3 or WebDAV to choose folders for original photos and videos.")}</Text>}
            </View>
            <View style={card()}>
              <Text style={heading()}>{t("Library and trash")}</Text>
              <Text style={note()}>{t("Same-name RAW and JPEG in one folder share ratings, labels and adjustments. Editing either changes both.")}</Text>
              {hasLibrary() ? <View style={{gap:8}}>
                <Field label="Relative file path" value={item()} set={select} />
                <View style={row}>
                  {hasMedia() ? <Action text="Download" press={() => onItem("download")} /> : null}
                  {hasMedia() ? <Action text="Remove local copy" press={() => onItem("evict")} /> : null}
                  <Action text="Move to trash" danger press={() => onItem("trash")} />
                  <Action text="Restore" press={() => onItem("restore")} />
                  {previous().report?.conflicts.includes(item()) ? <Action text="Keep as separate copy" press={() => onItem("keep")} /> : null}
                  <Action text="Purge after 30 days" danger press={() => onItem("purge")} />
                </View>
                {confirm() ? (
                  <View style={{ gap: 8 }}>
                    <Text style={note()}>{t(confirm() === "purge" ? "Permanently remove the managed object. Encrypted history remains in Git." : confirm() === "evict" ? "Remove only the verified local copy." : "Move to recoverable trash on all connected devices.")}</Text>
                    <Action danger text={"Confirm " + confirm() + " · " + item()} press={() => onItem(confirm())} />
                    <Action text="Cancel" press={() => confirm.set("")} />
                  </View>
                ) : null}
                {previous().media==="S3"?<View style={{gap:7}}>
                  <Text style={heading()}>{t("Read-only S3 links")}</Text>
                  <Text style={note()}>{t("Anyone with the link can download an unencrypted copy, including EXIF and GPS. Revoke it here on this device.")}</Text>
                  <View style={row}>
                    {[[900,"15 min"],[3600,"1 h"],[86400,"24 h"],[604800,"7 d"]].map(([seconds,label])=>
                      <Action text={String(label)} active={shareTtl()===Number(seconds)} press={()=>{shareReview.set("");shareTtl.set(Number(seconds));}}/>)}
                  </View>
                  {item()&&previous().report?.items.includes(item())&&!remoteOnly.has(item())?
                    shareReview()===item()?<View style={{gap:5}}>
                      <Text style={note()}>{item()}</Text>
                      <View style={row}>
                        <Action text="Upload sharing copy" danger press={()=>share("share",item())}/>
                        <Action text="Cancel" press={()=>shareReview.set("")}/>
                      </View>
                    </View>:<Action text="Review link" press={()=>shareReview.set(item())}/>:null}
                  {visibleLink()?<View style={{gap:4}}>
                    <Text selectable style={note()}>{visibleLink()}</Text>
                    <Action text="Hide link" press={()=>visibleLink.set("")}/>
                  </View>:null}
                  {(previous().shares||[]).map(entry=><View style={{gap:4}}>
                    <Text style={note()}>{entry.path+" · "+(entry.expires?t("Expires")+" "+dateTime(entry.expires):t("Cleanup pending"))}</Text>
                    <View style={row}>
                      {entry.expires*1000>Date.now()?<Action text="Show link" press={()=>share("revealShare",entry.id)}/>:null}
                      <Action text="Revoke link" danger press={()=>share("revokeShare",entry.id)}/>
                    </View>
                  </View>)}
                </View>:null}
                <Text style={note()}>{t("Rating")}</Text>
                <View style={row}>{[0,1,2,3,4,5].map(n => <Action text={String(n) + " ★"} press={() => onItem("rating", n)} />)}</View>
                <Text style={note()}>{t("Color label")}</Text>
                <View style={row}>{[0,1,2,3,4,5,6,7,8,9].map(n => <Action text={String(n)} press={() => onItem("label", n)} />)}</View>
                <Field label="Adjustment set · JSON" value={adjust()} set={adjust.set} />
                <Action text="Apply adjustments" press={() => onItem("adjust")} />
                <Text style={note()}>{t("Albums, presets and settings use relative paths such as albums/trip.json, presets/film.nxa and settings/editor.json. Leave passwords and device paths out.")}</Text>
                <Field label="Library document · JSON" value={document()} set={document.set} />
                <Action text="Save document at selected path" press={() => send("save", {path: item(), text: document()})} />
                <View style={row}>
                  {["All files","Cloud only","Conflicts","Cloud trash","Deferred transfers"].map(g=>
                    <Action text={g} active={group()===g} press={()=>{group.set(g);refreshList();}}/>)}
                </View>
                <Field label="Search synced paths" value={search()} set={v=>{search.set(v);refreshList();}} />
                <View style={row}>
                  <Text style={note()}>{matches().length?(offset()+1)+"–"+Math.min(offset()+40,matches().length)+" / "+matches().length:"0"}</Text>
                  {offset()>0?<Action text="Previous page" press={()=>offset.set(offset()-40)}/>:null}
                  {offset()+40<matches().length?<Action text="Next page" press={()=>offset.set(offset()+40)}/>:null}
                </View>
                {matches().slice(offset(),offset()+40).map(path=><View style={{gap:4}}>
                  <Action text={(remoteOnly.has(path)?t("Cloud only")+" · ":"")+path} active={item()===path} press={()=>select(path)} />
                  {previous().report?.deferred[path]?<Text style={note()}>{t(messages[previous().report!.deferred[path]]||previous().report!.deferred[path])}</Text>:null}
                </View>)}
              </View> : null}
            </View>
          </View>
        </Scroll>
      ) : null}
    </View>
  );
}

type Upload = { completed?:number,uploaded_sha256?:string,page?:string,id:string, path:string, host:string, bytes:number, sent:number, state:string, error:string, retries:number };
type Outbox = { probe?:{proxy?:string,error?:string,pin?:string,url?:string,busy?:boolean,trusted?:boolean}, root?:string, jobs?:Upload[], active?:string[], workers?:number, shared?:boolean, limit?:number, error?:string, state?:string, host?:string, accepted?:boolean };
export function UploadPanel(props:{bridge:Bridge,root:string,paths:string[],mobile?:boolean,library?:(action:string,options:Record<string,any>)=>void}) {
  const cleanupId=signal("");
  const eligible=(job:Upload)=>!!props.library && status().root===props.root &&
    job.state==="Done" && !!job.uploaded_sha256 && !(status().jobs||[]).some(j=>
      j.path===job.path && !["Done","Cancelled"].includes(j.state));
  function moveUploaded(job:Upload){
    if(!eligible(job)||cleanupId()!==job.id)return;
    cleanupId.set("");
    props.library?.("trashUploaded",{root:props.root,name:job.path,paths:[job.path],patch:{digest:job.uploaded_sha256}});
  }
  const status=signal<Outbox>({});
  const expanded=signal(false);
  const message=signal("");
  const mode=signal("Put");
  const user=signal("");
  const folder=signal("");
  const camera=signal("");
  const date=signal("");
  const replace=signal(false);
  const pin=signal("");
  const proxy=signal("");
  const certificates=signal("");
  const files=()=>mode()==="Sftp" || mode()==="Ftps";
  const observed=()=>status().probe?.url===url() && status().probe?.proxy===proxy().trim()?status().probe?.pin||"":"";
  const verify=()=>mode()==="Sftp" && (!pin() || pin()!==observed());
  const url=signal("");
  const auth=signal("");
  const header=signal("");
  const value=signal("");
  const mime=signal("");
  const storage=signal("");
  const uploadTitle=signal("");
  const description=signal("");
  const visibility=signal("private");
  type Login={state:string,id?:string,origin?:string,code?:string,url?:string,issuer?:string,error?:string};
  const login=signal<Login>({state:"Idle"});
  const useLogin=signal(false);
  const issuer=signal("");
  const client=signal("");
  const permissions=signal("");
  const deviceCode=signal(false);
  function account(action:string){
    const reply=props.bridge.command(JSON.stringify({action:"account."+action,...(action==="login"?
      {issuer:issuer().trim(),client:client().trim(),scope:permissions().trim(),device:deviceCode(),origin:url().trim()}: {})}));
    login.set(JSON.parse(reply));
  }
  const pendingAuth=()=>["Starting","Updating","Browser","Device"].includes(login().state);
  async function openLogin(){
    const dest=login().url;
    if(!dest||!dest.startsWith("https://"))return;
    try{if(!(await openUrl(dest)).opened)message.set("Auth");}
    catch{message.set("Auth");}
  }
  const workers=signal("1");
  const rate=signal("0");
  const sharedRate=signal(false);
  const host=signal("");
  const reviewed=signal<string[]>([]);
  let root="";
  function send(action:string, options:Record<string,unknown>={}):Outbox {
    const text=props.bridge.command(JSON.stringify({action:"delivery."+action,root:props.root,...options}));
    const result:Outbox=text?JSON.parse(text):{};
    if (action!=="status") message.set(result.state || "");
    return result;
  }
  function clear(){
    if(useLogin()&&pendingAuth())account("cancel");
    useLogin.set(false);
    user.set("");folder.set("");camera.set("");date.set("");replace.set(false);pin.set("");proxy.set("");certificates.set("");
    storage.set("");uploadTitle.set("");description.set("");visibility.set("private");
    auth.set(""); url.set(""); header.set(""); value.set(""); mime.set(""); host.set(""); reviewed.set([]);
  }
  function poll(){
    if(useLogin()&&pendingAuth())account("status");
    if (root!==props.root) {
      clear(); cleanupId.set(""); status.set({}); root=props.root;
      send("open");
    }
    if (!props.root) return;
    const data=send("status");
    if (data.root===props.root) {
      if (data.workers && !status().workers){
        workers.set(String(data.workers));rate.set(String(data.limit||0));sharedRate.set(!!data.shared);
      }
      status.set(data);
    }
    else if(data.root && data.error==="Locked" && !data.active?.length) send("open");
  }
  poll();
  const timer=setInterval(poll,500);
  cleanup(()=>{clearInterval(timer);clear();});
  function submit(review:boolean){
    if (!props.root || root!==props.root) {message.set("Open a library first");return;}
    const paths=review ? [...props.paths] : reviewed();
    if (!paths.length || paths.length>32 || (mode()==="Put" && paths.length!==1)) {
      message.set("Choose one original for PUT or up to 32 for other targets."); return;
    }
    if (verify()){message.set("HostKey");return;}
    if(useLogin()&&!login().id){message.set("Auth");return;}
    const data=send(review?"review":"add",{paths,target:{mode:mode(),url:url(),
      storage:storage().trim(),title:uploadTitle(),description:description(),visibility:visibility(),account:useLogin()?login().id:"",proxy:proxy().trim(),certificates:certificates().trim(),auth:auth(),header:header(),value:value(),mime:mime(),pin:pin(),user:user(),camera:camera(),date:date(),folder:folder(),replace:replace()}});
    if (review && data.host) {host.set(data.host);reviewed.set(paths);}
    if (!review && data.accepted) {clear();expanded.set(false);}
  }
  const problem=()=>message()||status().error||"";
  return <View style={{gap:9,padding:10,backgroundColor:palette().inset,borderRadius:10}}>
    <Text style={heading()}>{t("Uploads")}</Text>
    <View style={row}>
      <Action text={expanded()?"Close upload setup":"Upload originals"} active={!expanded()} press={()=>{clear();expanded.set(!expanded());message.set("");}}/>
      {props.root ? <Action text="Reload queue" press={()=>send("open")}/> : null}
    </View>
    {expanded() ? <View style={{gap:8}}>
      <Text style={note()}>{t("Original files may contain GPS and camera details. Uploads use the current network.")}</Text>
      {host() ? <View style={{gap:7}}>
        <Text style={heading()}>{host()}</Text>
        {files()?<Text style={note()}>{folder()+"  ·  "+t(replace()?"Replace matching names":"Use unique names")}</Text>:null}
        {mode()==="Sftp"?<Text style={note()}>{pin()}</Text>:null}
        {mode()==="Cloud"?<View style={{gap:4}}>
          <Text style={note()}>{storage()+" · "+t(visibility())}</Text>
          {uploadTitle()?<Text style={note()}>{uploadTitle()}</Text>:null}
          {description()?<Text style={note()}>{description()}</Text>:null}
        </View>:null}
        {useLogin()?<Text style={note()}>{"OAuth · "+login().issuer+" → "+login().origin}</Text>:null}
        {proxy()?<Text style={note()}>{proxy()}</Text>:null}
        {certificates()?<Text style={note()}>{certificates()}</Text>:null}
        {reviewed().map(path=><Text style={note()}>{path}</Text>)}
        <View style={row}>
          <Action text="Start upload" active press={()=>submit(false)}/>
          <Action text="Back" press={()=>host.set("")}/>
        </View>
      </View> : <View style={{gap:7}}>
        <View style={row}>{[["Put","Presigned PUT"],["Form","Multipart POST"],["Tus","Resumable · tus"],["Cloud","Cloud delivery"],["Sftp","SFTP"],["Ftps","Explicit FTPS"]].map(([id,label])=>
          <Action text={label} active={mode()===id} press={()=>{clear();mode.set(id);}}/>)}</View>
        <View style={{gap:3}}>
          <Field label="Proxy · optional" value={proxy()} set={v=>{proxy.set(v);pin.set("");}}/>
          <Text style={note()}>{"http://host:port · socks5://host:port"}</Text>
        </View>
        {files()?<View style={{gap:7}}>
          <Field label={mode()==="Sftp"?"sftp://host:22":"ftps://host:21"} value={url()} set={v=>{url.set(v);pin.set("");}}/>
          {mode()==="Sftp"?<View style={{gap:6}}>
            <Action text={status().probe?.busy?"Checking server…":"Read host fingerprint"} press={()=>{pin.set("");send("probe",{endpoint:url(),proxy:proxy().trim()});}}/>
            {status().probe?.error?<Text style={{fontSize:14,color:palette().danger}}>{t(messages[status().probe?.error||""]||status().probe?.error||"")}</Text>:null}
            {observed()?<View style={{gap:7}}>
              <Text style={note()}>{t(status().probe?.trusted?"Matches saved fingerprint":"Verify this SHA-256 fingerprint with the server owner before trusting it.")}</Text>
              <Text style={note()}>{observed()}</Text>
              <Action text="Trust this fingerprint" active={!verify()} press={()=>pin.set(observed())}/>
            </View>:null}
          </View>:null}
          {!verify()?<View style={{gap:7}}>
            <Field label="Username" value={user()} set={user.set}/>
            <Field label="Password" value={auth()} set={auth.set} secret/>
            <Field label="Remote folder · {camera}/{date}/{name}" value={folder()} set={folder.set}/>
            {folder().includes("{camera}")?<Field label="Camera folder" value={camera()} set={camera.set}/>:null}
            {folder().includes("{date}")?<Field label="Date folder" value={date()} set={date.set}/>:null}
            <View style={row}>
              <Action text="Use unique names" active={!replace()} press={()=>replace.set(false)}/>
              <Action text="Replace matching names" danger={replace()} press={()=>replace.set(true)}/>
            </View>
          </View>:null}
        </View>:<View style={{gap:7}}>
        <Field label={mode()==="Tus"?"HTTPS collection URL":"HTTPS upload URL"} value={url()} set={url.set} secret/>
        {mode()==="Cloud"?<View style={{gap:6}}>
          <Text style={note()}>{t("Requires a compatible upload service. Each part goes to the storage origin shown here.")}</Text>
          <Field label="Storage origin · https://host" value={storage()} set={storage.set}/>
          <Field label="Title" value={uploadTitle()} set={uploadTitle.set}/>
          <Field label="Description" value={description()} set={description.set}/>
          <View style={row}>
            {["private","unlisted","public"].map(v=><Action text={v} active={visibility()===v} press={()=>visibility.set(v)}/>)}
          </View>
        </View>:null}
        <Action text="Use OAuth account" active={useLogin()} press={()=>{
          if(useLogin()&&pendingAuth())account("cancel");
          useLogin.set(!useLogin());auth.set("");
          if(useLogin())account("load");
        }}/>
        {useLogin()?<View style={{gap:6}}>
          {login().id?<View style={{gap:6}}>
            <Text style={note()}>{login().issuer+" → "+login().origin}</Text>
            <Action text="Sign out" press={()=>account("logout")}/>
          </View>:pendingAuth()?<View style={{gap:5}}>
            {login().url?<View style={{gap:6}}>
              <Text style={note()}>{t("Only approve this request for your chosen upload destination.")}</Text>
              <Text style={note()}>{issuer()+" → "+login().origin}</Text>
              <Text style={note()}>{login().url!.split("?")[0]}</Text>
              {login().code?<Text selectable style={heading()}>{login().code}</Text>:null}
              <Action text="Open sign-in page" press={openLogin}/>
            </View>:<Text style={note()}>{t("Connecting…")}</Text>}
            <Action text="Cancel" press={()=>account("cancel")}/>
          </View>:<View style={{gap:5}}>
            <Text style={note()}>{t("Use a public client from the upload provider. Never enter a client secret.")}</Text>
            <Field label="OAuth issuer URL" value={issuer()} set={issuer.set}/>
            <Field label="Client ID" value={client()} set={client.set}/>
            <Field label="Scopes" value={permissions()} set={permissions.set}/>
            {!props.mobile?<View style={row}>
              <Action text="Browser · PKCE" active={!deviceCode()} press={()=>deviceCode.set(false)}/>
              <Action text="Device code" active={deviceCode()} press={()=>deviceCode.set(true)}/>
            </View>:null}
            <Action text="Sign in" press={()=>account("login")}/>
            {login().error?<Text style={{color:palette().danger}}>{t(messages[login().error!]||login().error!)}</Text>:null}
          </View>}
        </View>:<Field label="Authorization · optional" value={auth()} set={auth.set} secret/>}
        <Field label="Header name · X-… or API-Key" value={header()} set={header.set}/>
        <Field label="Header value" value={value()} set={value.set} secret/>
        {mode()!=="Tus"?<Field label="Content-Type · optional" value={mime()} set={mime.set}/>:null}
        </View>}
        {mode()!=="Sftp"?<View style={{gap:3}}>
          <Field label="TLS certificate SHA-256 · optional" value={certificates()} set={certificates.set}/>
          <Text style={note()}>{t("Enter the server certificate fingerprint from its owner. Use a comma to add a backup fingerprint.")}</Text>
        </View>:null}
        <Text style={note()}>{t("Choose one original for PUT or up to 32 for other targets.")}</Text>
        <Field label="Simultaneous uploads · 1–4" value={workers()} set={workers.set}/>
        <View style={row}>
          <Action text="Per transfer" active={!sharedRate()} press={()=>sharedRate.set(false)}/>
          <Action text="Entire queue" active={sharedRate()} press={()=>sharedRate.set(true)}/>
        </View>
        <Field label="Upload limit · KiB/s · 0 for unlimited" value={rate()} set={rate.set}/>
        <Text style={note()}>{t("Speed changes apply during transfers. Running uploads can finish when you reduce concurrency.")}</Text>
        <View style={row}>
          <Action text="Save upload limits" press={()=>send("limits",{workers:Number(workers()),limit:Number(rate()),shared:sharedRate()})}/>
          <Action text="Review upload" active press={()=>submit(true)}/>
        </View>
      </View>}
    </View> : null}
    {problem()?<Text style={{color:palette().danger,fontSize:14}}>{t(messages[problem()]||problem())}</Text>:null}
    {status().workers?<Text style={note()}>{t("Simultaneous uploads · 1–4")+"   "+status().workers+"   ·   "+(status().limit?status().limit+" KiB/s · "+(status().shared?t("Entire queue"):t("Per transfer")):"∞")}</Text>:null}
    {(status().jobs||[]).map(job=><View style={{gap:6,padding:8,backgroundColor:palette().surface,borderRadius:6}}>
      <Text style={heading()}>{job.path}</Text>
      <Text style={note()}>{job.host}</Text>
      {job.state==="Done"&&job.completed?<Text style={note()}>{t("Uploaded")+" · "+dateTime(job.completed)}</Text>:null}
      {eligible(job)?cleanupId()===job.id?<View style={{gap:6}}>
        <Text style={{...note(),color:palette().danger}}>{t("Check the remote copy before moving this original to local trash. Synced media may download again.")}</Text>
        <Action danger text="Confirm move to local trash" press={()=>moveUploaded(job)}/>
        <Action text="Keep original" press={()=>cleanupId.set("")}/>
      </View>:<Action text="Review local copy" press={()=>cleanupId.set(job.id)}/>:null}
      {job.state==="Done"&&job.page?<Text selectable style={note()}>{job.page}</Text>:null}
      <Text style={note()}>{t(job.state)+"   "+Math.floor(job.sent*100/job.bytes)+"%   ·   "+t("Retry")+" "+job.retries}</Text>
      {job.error?<Text style={note()}>{t(messages[job.error]||job.error)}</Text>:null}
      <View style={row}>
        {["Queued","Running","Waiting"].includes(job.state)?<Action text="Pause" press={()=>send("pause",{id:job.id})}/>:null}
        {["Queued","Waiting"].includes(job.state)?<Action text="Move up" press={()=>send("up",{id:job.id})}/>:null}
        {["Paused","Waiting","Failed"].includes(job.state) && !status().active?.includes(job.id)?
          <Action text="Resume" press={()=>send("resume",{id:job.id})}/>:null}
        {!["Done","Cancelled"].includes(job.state)?<Action text="Cancel" danger press={()=>send("cancel",{id:job.id})}/>:
          !status().active?.includes(job.id)?<Action text="Clear task" press={()=>send("clear",{id:job.id})}/>:null}
      </View>
    </View>)}
  </View>;
}

type Release = {state:string,previous?:number,prepared?:boolean,scheduled?:boolean,reused?:number,required?:boolean,expires?:number,error?:string,product?:string,model?:string,version?:string,notes?:string,
  path?:string,install?:boolean,message?:string,received?:number,size?:number};
// Keep the library and camera controls unmounted while an authenticated
// minimum-build policy is in force. An unconfigured build opens immediately.
export function ReleaseGate(props:{bridge:Bridge,render:()=>JSX.Element}){
  const request=(action:string):Release=>JSON.parse(props.bridge.command(JSON.stringify({
    action:"release."+action,root:process.dataDir||""
  })));
  const check=request("status").state==="Ready";
  const ready=signal(!check);
  const blocked=signal(false);
  if(check){
    request("start");
    const timer=setInterval(()=>{
      const result=request("status");
      if(result.state==="Checking"||result.state==="Downloading")return;
      if(result.required && Number(result.expires||0)*1000>Date.now()){
        blocked.set(true);
        return;
      }
      if(blocked() && result.error && result.required && !result.expires)return;
      clearInterval(timer);
      ready.set(true);
    },150);
    cleanup(()=>clearInterval(timer));
  }
  return <View style={{flex:1,backgroundColor:palette().background}}>
    {ready()?props.render():<Scroll style={{flex:1}}>
      <View style={{gap:12,padding:24,maxWidth:640,width:"100%",alignSelf:"center"}}>
        <Text style={heading()}>{t(blocked()?"Update required":"Checking release…")}</Text>
        {blocked()?<View style={{gap:10}}>
          <Text style={note()}>{t("This build is below the publisher's minimum version. Install a current build or check again.")}</Text>
          <Updates bridge={props.bridge}/>
        </View>:null}
      </View>
    </Scroll>}
  </View>;
}

export function Updates(props:{bridge:Bridge,model?:string,firmware?:string}) {
  const result=signal<Release>({state:"Ready"});
  const request=(action:string,camera=false)=>{
    const response=props.bridge.command(JSON.stringify({action:"release."+action,
      root:process.dataDir||"",model:camera?props.model:"",firmware:camera?props.firmware:""}));
    if(response)result.set(JSON.parse(response));
  };
  request("status");
  const timer=setInterval(()=>{
    if(["Checking","Downloading"].includes(result().state)) request("status");
  },450);
  cleanup(()=>clearInterval(timer));
  const working=()=>["Checking","Downloading"].includes(result().state);
  const issue=()=>result().error||"";
  return <View style={{gap:8}}>
    <Text style={heading()}>{t("Signed updates")}</Text>
    {result().state==="Unconfigured"?<Text style={note()}>{t("No publisher feed is configured for this build.")}</Text>:
    <View style={{gap:8}}>
      {!working()?<View style={row}>
        <Action text="Check for updates" press={()=>request("check")}/>
        {props.model && props.firmware?<Action text="Check camera firmware" press={()=>request("check",true)}/>:null}
      </View>:null}
      {working()?<Text style={note()}>{t("Checking release…")+(result().size?" "+Math.floor((result().received||0)*100/(result().size||1))+"%":"")}</Text>:null}
      {result().state==="Downloading"?<Action text="Pause" press={()=>request("pause")}/>:null}
      {result().state==="Current"?<Text style={note()}>{t("No newer release in this catalog.")}</Text>:null}
      {result().product?<View style={{gap:6}}>
        <Text style={heading()}>{result().product+"  ·  "+result().version}</Text>
        <Text style={note()}>{result().notes||""}</Text>
        <Text style={note()}>{byteSize(result().size||0)}</Text>
        {result().model?<Text style={note()}>{t("Download only. Follow the manufacturer's upgrade instructions.")}</Text>:null}
        {result().state==="Available"?<Action text="Download and verify" active press={()=>request("download")}/>:null}
        {result().state==="Verified"?<View style={{gap:7}}>
          {result().reused?<Text style={note()}>{t("Reused from previous package")+"  "+byteSize(result().reused||0)}</Text>:null}
          <Text style={note()}>{t("Verified file")+"  "+result().path}</Text>
          {result().previous&&!result().scheduled?<View style={{gap:6}}>
            <Text style={note()}>{t("Keep the current installer for rollback")+"  "+byteSize(result().previous||0)}</Text>
            {result().prepared?<View style={{gap:6}}>
              <Text style={note()}>{t("The update runs after you quit. If setup fails, it will try to reinstall this version.")}</Text>
              <Action text="Install on exit" active press={()=>request("install")}/>
            </View>:<Action text="Download rollback package" press={()=>request("prepare")}/>}
          </View>:null}
          {result().install?<Action text="Install" active press={()=>request("install")}/>:null}
          {result().message?<Text style={note()}>{t(result().message||"")}</Text>:null}
        </View>:null}
      </View>:null}
      {issue()?<Text style={{color:palette().danger,fontSize:14}}>{issue()==="Paused"?t("Paused"):t("Update check failed")+" · "+issue()}</Text>:null}
    </View>}
  </View>;
}

// These commands only reach the local catalog, even in a connected library.
export function LocalTrash(props:{
  plan:{token:string,digest:string,changes:[string,string][],albums:number}|null,
  root:string, revision?:number, paths:string[], protected:boolean,
  items:{path:string,id:string,bytes:number,removed:number,cloudCleanup?:boolean}[],
  send:(action:string,options:Record<string,any>)=>void
}) {
  const open=signal(false);
  const review=signal("");
  const page=signal(0);
  const token=()=>JSON.stringify([props.root,props.revision,props.paths]);
  const placement=signal("Rename");
  const folder=signal("");
  const pattern=signal("Trip-{date}-{seq}");
  const changes=()=>({root:props.root,pattern:pattern(),placement:placement(),name:folder().trim()});
  const rename=signal(false);
  const start=signal(0);
  const key=()=>JSON.stringify([token(),changes()]);
  const preview=()=>props.plan?.token===key()?props.plan:null;
  return <View style={{gap:8}}>
    <View style={row}>
      <Action text="Local trash" active={open()} press={()=>{
        open.set(!open());page.set(0);review.set("");
        if(open())props.send("localTrash",{root:props.root});
      }} />
      {props.paths.length&&!props.protected?<Action text="Copy, move or rename" active={rename()} press={()=>{
        rename.set(!rename());review.set("");start.set(0);
      }}/>:null}
      {props.paths.length===1&&!props.protected&&review()!==token()?
        <Action danger text="Move to local trash" press={()=>review.set(token())}/>:null}
    </View>
    {rename()&&props.paths.length>0&&!props.protected?<View style={{gap:7}}>
      <View style={row}>{["Rename","Copy","Move"].map(mode=>
        <Action text={mode} active={placement()===mode} press={()=>{
          if(placement()!==mode){placement.set(mode);pattern.set(mode==="Rename"?"Trip-{date}-{seq}":"{stem}");start.set(0);}
        }}/>)}</View>
      {placement()!=="Rename"?<View style={{gap:6}}>
        <Field label="Existing folder in this library" value={folder()} set={v=>{folder.set(v);start.set(0);}}/>
        <Text style={note()}>{t("Leave blank for the library root. The destination folder may upload original files under its cloud settings.")}</Text>
      </View>:null}
      <Field label="Name template" value={pattern()} set={value=>{pattern.set(value);start.set(0);}}/>
      <Text style={note()}>{"{date} · {camera} · {seq} · {stem}"}</Text>
      <Text style={note()}>{t(placement()==="Copy"?"Copy all same-stem files and edits. The new files have separate history and album membership.":"Files with the same stem move together. Cloud copies keep their old names and may download again.")}</Text>
      {preview()?<View style={{gap:6}}>
        <Text style={note()}>{preview()!.changes.length+" · "+t("Files")+"   "+preview()!.albums+" · "+t("Albums")}</Text>
        {preview()!.changes.slice(start(),start()+10).map(change=><Text style={note()}>{change[0]+" → "+change[1]}</Text>)}
        <View style={row}>
          {start()>0?<Action text="Previous" press={()=>start.set(start()-10)}/>:null}
          {start()+10<preview()!.changes.length?<Action text="Next" press={()=>start.set(start()+10)}/>:null}
          <Action text={placement()==="Rename"?"Confirm rename":placement()==="Copy"?"Confirm copy":"Confirm move"} active press={()=>{
            const current=preview();if(!current)return;
            props.send("applyNames",{...changes(),token:current.digest});
            rename.set(false);
          }}/>
        </View>
      </View>:null}
      <View style={row}>
        <Action text="Review names" press={()=>{start.set(0);props.send("reviewNames",{...changes(),token:key()});}}/>
        <Action text="Cancel" press={()=>rename.set(false)}/>
      </View>
    </View>:null}
    {review()===token()&&props.paths.length===1&&!props.protected?<View style={{gap:7}}>
      <Text style={note()}>{props.paths[0]}</Text>
      <Text style={note()}>{t("Move this original on this device only. Shared edits and cloud files stay in place. Offline folders may download it again.")}</Text>
      <View style={row}>
        <Action danger text="Confirm move" press={()=>{
          if(review()!==token())return;
          props.send("trashLocal",{root:props.root,name:props.paths[0]});
          review.set("");open.set(true);page.set(0);
        }}/>
        <Action text="Cancel" press={()=>review.set("")}/>
      </View>
    </View>:null}
    {open()?<View style={{gap:6}}>
      <Text style={note()}>{t("Local trash")+" · "+props.items.length}</Text>
      {props.items.slice(page(),page()+12).map(item=><View style={{gap:4}}>
        <Text style={note()}>{item.path+" · "+byteSize(item.bytes)}</Text>
        <Text style={note()}>{dateTime(item.removed)}</Text>
        {item.cloudCleanup?<Text style={{...note(),color:palette().warning}}>{t("Previously removed from cloud storage. Restoring may sync this file again.")}</Text>:null}
        <Action text="Restore" press={()=>{props.send("restoreLocal",{root:props.root,name:item.id});page.set(0);}}/>
      </View>)}
      <View style={row}>
        {page()>0?<Action text="Previous" press={()=>page.set(page()-12)} />:null}
        {props.items.length>page()+12?<Action text="Next" press={()=>page.set(page()+12)} />:null}
      </View>
    </View>:null}
  </View>;
}

export type CreditMark={content:string,image:boolean,width:number,opacity:number,position:string};
const initialCredit:CreditMark={content:"",image:false,width:25,opacity:75,position:"Bottom right"};
export function Watermark(props:{
  value:CreditMark|null, set:(value:CreditMark|null)=>void, preview:string, request:()=>void
}) {
  const update=(patch:Partial<CreditMark>)=>props.set({...initialCredit,...props.value,...patch});
  return <View style={{gap:7}}>
    <Action text="Watermark" active={!!props.value} press={()=>props.set(props.value?null:{...initialCredit})}/>
    {props.value?<View style={{gap:7}}>
      <View style={row}>
        <Action text="Credit text" active={!props.value.image} press={()=>{if(props.value?.image)update({image:false,content:""});}}/>
        <Action text="PNG" active={props.value.image} press={()=>{if(!props.value?.image)update({image:true,content:""});}}/>
      </View>
      <Field label={props.value.image?"Library PNG path":"Credit text"} value={props.value.content} set={content=>update({content})}/>
      <Text style={note()}>{t("Width")}</Text>
      <View style={row}>{[10,25,40,60].map(width=>
        <Action text={width+"%"} active={props.value?.width===width} press={()=>update({width})}/>)}</View>
      <Text style={note()}>{t("Opacity")}</Text>
      <View style={row}>{[25,50,75,100].map(opacity=>
        <Action text={opacity+"%"} active={props.value?.opacity===opacity} press={()=>update({opacity})}/>)}</View>
      <View style={row}>{["Top left","Top right","Center","Bottom left","Bottom right"].map(position=>
        <Action text={position} active={props.value?.position===position} press={()=>update({position})}/>)}</View>
      <Action text="Preview watermark" press={props.request}/>
      {props.preview?<Image src={props.preview} style={{width:"100%",height:188,objectFit:"contain"}}/>:null}
    </View>:null}
  </View>;
}

export function VoiceMemo(props:{
  value:{url:string,path:string},root:string,protected:boolean,
  send:(action:string,options:Record<string,unknown>)=>void
}){
  const playing=signal("");
  const confirm=signal("");
  const failure=signal(false);
  const current=()=>props.root+"/"+props.value.path;
  let player:AudioPlayer|undefined;
  function stop(){
    const previous=player;
    player=undefined;
    playing.set("");
    previous?.dispose();
  }
  function play(){
    if(player){stop();return;}
    failure.set(false);
    try{
      const audio=new AudioPlayer(props.value.url);
      player=audio;
      playing.set(current());
      audio.on("end",()=>{if(player===audio)stop();});
      const failed=()=>{if(player===audio){stop();failure.set(true);}};
      audio.on("error",failed);
      audio.play().catch(failed);
    }catch{stop();failure.set(true);}
  }
  effect(()=>{if(playing()&&playing()!==current())stop();});
  cleanup(stop);
  return <View style={{gap:6}}>
    <Text style={note()}>{t("Voice memo")+"  ·  "+props.value.path}</Text>
    <View style={row}>
      <Action text={playing()?"Stop memo":"Play memo"} active={!!playing()} press={play}/>
      {!props.protected?<Action text={confirm()===current()?"Confirm move to trash":"Remove memo"} danger press={()=>{
        stop();
        if(confirm()!==current()){confirm.set(current());return;}
        confirm.set("");
        props.send("trashLocal",{root:props.root,name:props.value.path,paths:[props.value.path]});
      }}/>:null}
      {confirm()===current()?<Action text="Cancel" press={()=>confirm.set("")}/>:null}
    </View>
    {failure()?<Text style={{color:palette().danger}}>{t("Could not play memo")}</Text>:null}
  </View>;
}
