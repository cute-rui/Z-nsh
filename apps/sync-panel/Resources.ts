import { signal, Storage } from "nsh";

export const modes=["System theme","Light theme","Dark theme"];
const languages=["English","中文","日本語"];
const labels=["Folders","Grid","List","Map","Search","Import","Cache","Tools","Edit","Info","Export","Tasks",
  "Print","Video","Show","Light","Detail","Geometry","White balance","Masks","Color","Presets","Curves",
  "Cameras","Nearby","Remote","Card","Library","Camera name","Camera model","Lens model","Capture","Optics",
  "Rating","Color label","Exposure","Location","Selected","Red","Green","Blue","Histogram","Fit","Original"];
// Navigation icons stay small. Language updates can also refine photographic
// terminology. Credential, consent and destructive actions are bundled only.
const terminology=[
  "Rendering","Manufacturer","Software","Capture time","Width","Height","Orientation","Lens manufacturer",
  "Focal length","35 mm equivalent","Digital zoom","Subject distance","Focus range","Exposure program",
  "Exposure mode","Metering","Exposure compensation","Aperture","Exposure time","ISO","Flash","Scene",
  "Light source","Color space","Contrast","Saturation","Sharpness","Quick adjustment","Output sharpening",
  "exposure","brightness","contrast","highlights","shadows","whitePoint","blackPoint","saturation","hue",
  "wb.temp","wb.tint","sharpen.amount","sharpen.radius","sharpen.threshold","midSharp","clarity","nr.luma",
  "nr.chroma","lens.vignette","lens.distortion","lens.ca"
];
export const accents=["Sea","Indigo","Amber"];
type Words=Record<string,string>;
export type Pack={version:number,name:string,accent?:string,translations?:Record<string,Words>,icons?:Words};
export const themeMode=signal(modes[0]);
export const resources=signal<Pack|null>(null);
let revision=0;
const key="appearance-resources-v1";

function object(data:any){return !!data && typeof data==="object" && !Array.isArray(data);}
function word(value:any){
  return typeof value==="string" && value.trim().length>0 && value.length<=60 &&
    !/[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2066-\u2069]/.test(value);
}
function png(data:any){
  if(typeof data!=="string"||data.length>32768||!data.startsWith("iVBORw0KGgo")||
    !/^[A-Za-z0-9+/]+={0,2}$/.test(data))return false;
  try{
    const bytes=atob(data);
    if(bytes.length<45||bytes.slice(12,16)!=="IHDR"||bytes.slice(-8,-4)!=="IEND"||bytes.includes("acTL"))return false;
    const n=(i:number)=>bytes.charCodeAt(i);
    const size=(i:number)=>n(i)*16777216+n(i+1)*65536+n(i+2)*256+n(i+3);
    return size(8)===13&&size(16)===size(20)&&size(16)>=16&&size(16)<=128&&n(24)===8&&[2,6].includes(n(25));
  }catch{return false;}
}
export function parsePack(source:string):Pack{
  if(source.length>512*1024)throw new Error();
  let bytes=0;
  for(const ch of source){
    const n=ch.codePointAt(0)!;
    bytes+=n<=127?1:n<=2047?2:n<=65535?3:4;
    if(bytes>524288)throw new Error();
  }
  const p=JSON.parse(source);
  if(!object(p)||p.version!==1||!word(p.name)||
    Object.keys(p).some(k=>!["version","name","accent","translations","icons"].includes(k)))throw new Error();
  if(p.accent!==undefined&&!accents.includes(p.accent))throw new Error();
  let entries=0;
  function table(items:Words,icon:boolean){
    if(!object(items))throw new Error();
    for(const k of Object.keys(items)){
      if(!labels.includes(k)&&(icon||!terminology.includes(k)))throw new Error();
      if(!(icon?png(items[k]):word(items[k])))throw new Error();
      entries++;
    }
  }
  if(p.icons!==undefined)table(p.icons,true);
  if(p.translations!==undefined){
    if(!object(p.translations))throw new Error();
    for(const locale of Object.keys(p.translations)){
      if(!languages.includes(locale))throw new Error();
      table(p.translations[locale],false);
    }
  }
  if(!p.accent&&!entries)throw new Error();
  return p;
}
export function mergePack(current:Pack,update:Pack):Pack{
  const translations:Record<string,Words>={};
  for(const locale of languages){
    const previous=current.translations?.[locale], next=update.translations?.[locale];
    if(previous||next)translations[locale]={...previous,...next};
  }
  // Recheck the combined payload before replacing persistent preferences.
  return parsePack(JSON.stringify({
    version:1,name:update.name,accent:update.accent??current.accent,
    icons:{...current.icons,...update.icons},translations
  }));
}
export function translated(locale:string,label:string){
  const result=resources()?.translations?.[locale]?.[label];
  return typeof result==="string"?result:"";
}
export function icon(label:string){
  const result=resources()?.icons?.[label];
  return typeof result==="string"?"data:image/png;base64,"+result:"";
}

export function restoreResources(){
  const stamp=revision;
  Storage.getItem(key).then(raw=>{
    if(!raw || stamp!==revision)return;
    const settings=JSON.parse(raw);
    const pack=settings.pack?parsePack(JSON.stringify(settings.pack)):null;
    if(!modes.includes(settings.mode))return;
    themeMode.set(settings.mode);resources.set(pack);
  }).catch(()=>{});
}
let writing=Promise.resolve();
export function changeResources(mode:string,pack:Pack|null){
  revision++;
  themeMode.set(mode);resources.set(pack);
  const text=JSON.stringify({mode,pack});
  const stamp=revision;
  const pending=writing.then(()=>Storage.setItem(key,text));
  writing=pending.catch(()=>{});
  return pending.catch(error=>{
    if(revision===stamp){
      themeMode.set(modes[0]);resources.set(null);
      restoreResources();
    }
    throw error;
  });
}
